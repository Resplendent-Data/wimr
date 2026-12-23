//! Read-only macOS counters. Only processes that deny libproc access use ps estimates.
use super::Machine;
use crate::model::{Battery, BatteryState, PlatformStats, Process, Reading, Sample, System, Usage};
use mach2::{
    mach_init::mach_host_self, mach_port::mach_port_deallocate, mach_time::mach_timebase_info,
    traps::mach_task_self,
};
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_void},
    mem::{size_of, zeroed},
    process::Command,
    ptr,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MIB: f32 = 1_048_576.;
const RSS_INTERVAL: Duration = Duration::from_secs(10);

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct ProcessId {
    pid: i32,
    start: u64,
}

#[repr(C)]
#[derive(Default)]
struct BatteryInfo {
    percent: i32,
    remaining: i32,
    full: i32,
    mv: i32,
    ma: i32,
    charging: i32,
    charged: i32,
    external: i32,
    minutes: i32,
}

impl BatteryInfo {
    fn reading(&self, system_watts: Option<f32>) -> Option<Battery> {
        use BatteryState::*;
        let state = if self.ma < 0 || self.external == 0 {
            Discharging
        } else if self.charged != 0 {
            Full
        } else if self.charging != 0 {
            Charging
        } else {
            Idle
        };
        // mAh × mV / 1e6 = Wh. Use actual battery current for net charge
        // rate; adapter input also powers the rest of the machine.
        let factor = self.mv as f32 / 1e6;
        let watts = match state {
            Charging if self.ma > 0 => Some(self.ma as f32 * factor),
            Discharging if self.ma < 0 && self.mv > 0 => Some(-(self.ma as f32) * factor),
            Discharging => system_watts,
            _ => None,
        };
        let mut battery = Battery::new(
            self.percent as f32,
            state,
            watts,
            Some((self.remaining as f32 * factor, self.full as f32 * factor)),
        )?;
        if battery.minutes.is_none()
            && matches!(state, Charging | Discharging)
            && (1..65535).contains(&self.minutes)
        {
            battery.minutes = Some(self.minutes as u32);
        }
        Some(battery)
    }
}

unsafe extern "C" {
    fn wimr_usage(pid: i32, info: *mut libc::rusage_info_v0, energy: *mut u64) -> bool;
    fn wimr_battery(info: *mut BatteryInfo) -> bool;
    fn wimr_power_open() -> u32;
    fn wimr_power_close(connection: u32);
    fn wimr_watts(connection: u32) -> f32;
    fn wimr_processes(ids: *mut ProcessId, capacity: usize) -> usize;
    fn wimr_gpu(
        stats: *mut i32,
        context: *mut c_void,
        record: extern "C" fn(*mut c_void, i32, u64, u64),
    );
    fn wimr_icon(path: *const libc::c_char, rgba: *mut u8, side: i32) -> bool;
}

pub fn icon(path: &str) -> Option<rune::Pixels> {
    const SIDE: usize = 48;
    let path = CString::new(path).ok()?;
    let mut data = vec![0; SIDE * SIDE * 4];
    if !unsafe { wimr_icon(path.as_ptr(), data.as_mut_ptr(), SIDE as i32) } {
        return None;
    }
    let pixels = rune::Pixels::new();
    pixels.set(SIDE as u32, SIDE as u32, data);
    Some(pixels)
}

fn sysctl(name: &CStr, buffer: &mut [u8]) -> Option<usize> {
    let mut len = buffer.len();
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    (result == 0).then_some(len)
}

fn integer(name: &CStr) -> Option<i32> {
    let mut bytes = [0; 4];
    sysctl(name, &mut bytes)?;
    Some(i32::from_ne_bytes(bytes))
}

impl Machine {
    pub fn current() -> Self {
        let mut chip = [0; 128];
        let mut bytes = [0; 8];
        sysctl(c"hw.memsize", &mut bytes);
        sysctl(c"machdep.cpu.brand_string", &mut chip);
        Self {
            chip: CStr::from_bytes_until_nul(&chip)
                .unwrap_or(c"Mac")
                .to_string_lossy()
                .into_owned(),
            cores: integer(c"hw.logicalcpu").unwrap_or(1),
            memory_mb: u64::from_ne_bytes(bytes) as f32 / MIB,
        }
    }
}

fn process(pid: i32, start: u64) -> Process {
    let mut path = [0u8; 4096];
    let mut name = [0u8; 256];
    unsafe {
        libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32);
        libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32);
    }
    let path = CStr::from_bytes_until_nul(&path)
        .unwrap_or(c"")
        .to_string_lossy();
    let mut name = CStr::from_bytes_until_nul(&name)
        .unwrap_or(c"")
        .to_string_lossy()
        .into_owned();
    if name.is_empty() || name.len() >= 30 {
        name = match (pid, path.is_empty()) {
            (0, _) => "kernel_task".into(),
            (_, false) => path.rsplit('/').next().unwrap().to_owned(),
            _ => format!("Process {pid}"),
        };
    }
    Process::new(pid, start, name, &path)
}

// macOS ps reports cumulative CPU in minutes:seconds.hundredths and RSS in KiB.
fn parse_ps(line: &str) -> Option<(i32, (u64, f32))> {
    let mut words = line.split_ascii_whitespace();
    let pid = words.next()?.parse().ok()?;
    let mb = words.next()?.parse::<f32>().ok()? / 1024.;
    let (minutes, secs) = words.next()?.split_once(':')?;
    let seconds = minutes.parse::<f64>().ok()? * 60. + secs.parse::<f64>().ok()?;
    Some((pid, ((seconds * 1e9).round() as u64, mb)))
}

// One scan costs less than passing hundreds of -p selectors to macOS ps.
// Don't request command lines or environment data.
fn restricted_processes() -> HashMap<i32, (u64, f32)> {
    let Ok(output) = Command::new("/bin/ps")
        .env("LC_ALL", "C")
        .args(["-A", "-o", "pid=,rss=,time="])
        .output()
    else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(parse_ps)
        .collect()
}

type Clients = HashMap<u64, (i32, u64)>;

fn gpu_counters() -> ([Option<f32>; 3], Option<i32>, Clients) {
    extern "C" fn record(context: *mut c_void, pid: i32, client: u64, time: u64) {
        // The native enumeration is synchronous and never retains this pointer.
        unsafe { &mut *context.cast::<Clients>() }.insert(client, (pid, time));
    }
    let mut stats = [-1; 4];
    let mut clients = Clients::new();
    unsafe { wimr_gpu(stats.as_mut_ptr(), (&raw mut clients).cast(), record) };
    let [device, renderer, tiler, cores] = stats;
    let load = [device, renderer, tiler].map(|n| (0..=100).contains(&n).then_some(n as f32));
    (load, (cores > 0).then_some(cores), clients)
}

fn gpu_rates(before: &Clients, after: &Clients, ns: f64) -> HashMap<i32, f32> {
    let mut rates = HashMap::new();
    for (client, &(pid, time)) in after {
        if let Some(&(old_pid, prev)) = before.get(client)
            && old_pid == pid
            && time >= prev
        {
            *rates.entry(pid).or_default() += ((time - prev) as f64 * 100. / ns) as f32;
        }
    }
    rates
}

struct Previous {
    reading: Arc<Reading>,
    ticks: u64,
    energy: u64,
    uuid: [u8; 16],
}

impl Previous {
    fn restricted(
        &self,
        id: ProcessId,
        fresh: Option<&HashMap<i32, (u64, f32)>>,
        elapsed: Option<Duration>,
        gpu: Option<f32>,
    ) -> Option<Self> {
        let process = &self.reading.process;
        if !process.rss || process.start != id.start {
            return None;
        }
        let (ticks, mut usage) = match fresh {
            Some(values) => {
                let &(ticks, mb) = values.get(&id.pid)?;
                let cpu = ticks
                    .checked_sub(self.ticks)
                    .zip(elapsed)
                    .map(|(delta, dt)| (delta as f64 * 100. / dt.as_nanos() as f64) as f32);
                (
                    ticks,
                    Usage {
                        mb,
                        cpu,
                        gpu,
                        cpu_watts: None,
                    },
                )
            }
            None => (self.ticks, self.reading.usage),
        };
        usage.gpu = gpu;
        let reading = Reading {
            process: process.clone(),
            usage,
        }
        .shared(Some(&self.reading));
        Some(Self {
            reading,
            ticks,
            energy: 0,
            uuid: [0; 16],
        })
    }
}

fn cpu_watts(previous: u64, energy: u64, ns: f64) -> Option<f32> {
    // Zero lifetime energy is also returned by unsupported kernels.
    if previous == 0 || ns <= 0. {
        return None;
    }
    Some((energy.checked_sub(previous)? as f64 / ns) as f32)
}

pub struct Sampler {
    host: u32,
    power: u32,
    page_mb: f32,
    ns_per_tick: f64,
    last: Option<Instant>,
    cpu: Option<[u32; 4]>,
    clients: Clients,
    previous: HashMap<i32, Previous>,
    ids: Vec<ProcessId>,
    last_rss: Option<Instant>,
}

impl Drop for Sampler {
    fn drop(&mut self) {
        unsafe {
            wimr_power_close(self.power);
            mach_port_deallocate(mach_task_self(), self.host);
        }
    }
}

impl Sampler {
    pub fn new() -> Self {
        let mut scale = mach_timebase_info { numer: 0, denom: 0 };
        unsafe { mach_timebase_info(&mut scale) };
        Self {
            host: unsafe { mach_host_self() },
            power: unsafe { wimr_power_open() },
            page_mb: unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as f32 / MIB,
            ns_per_tick: scale.numer as f64 / scale.denom as f64,
            last: None,
            cpu: None,
            clients: Clients::new(),
            previous: HashMap::new(),
            ids: vec![ProcessId::default(); 1024],
            last_rss: None,
        }
    }

    fn system(&mut self) -> Result<System, &'static str> {
        let mut vm: libc::vm_statistics64 = unsafe { zeroed() };
        let mut cpu: libc::host_cpu_load_info = unsafe { zeroed() };
        let mut swap: libc::xsw_usage = unsafe { zeroed() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        let swap = unsafe {
            if libc::host_statistics64(
                self.host,
                libc::HOST_VM_INFO64,
                (&raw mut vm).cast(),
                &mut count,
            ) != 0
            {
                return Err("Memory statistics unavailable");
            }
            count = libc::HOST_CPU_LOAD_INFO_COUNT;
            if libc::host_statistics(
                self.host,
                libc::HOST_CPU_LOAD_INFO,
                (&raw mut cpu).cast(),
                &mut count,
            ) != 0
            {
                return Err("CPU statistics unavailable");
            }
            let mut size = size_of::<libc::xsw_usage>();
            (libc::sysctlbyname(
                c"vm.swapusage".as_ptr(),
                (&raw mut swap).cast(),
                &mut size,
                ptr::null_mut(),
                0,
            ) == 0)
                .then_some(swap.xsu_used as f32 / MIB)
        };
        let watts = unsafe { wimr_watts(self.power) };
        let watts = (watts.is_finite() && watts > 0.).then_some(watts);
        let mut battery = BatteryInfo::default();
        let mut system = System {
            watts,
            battery: if unsafe { wimr_battery(&mut battery) } {
                battery.reading(watts)
            } else {
                None
            },
            details: PlatformStats {
                wired: vm.wire_count as f32 * self.page_mb,
                compressed: vm.compressor_page_count as f32 * self.page_mb,
                pressure: integer(c"kern.memorystatus_vm_pressure_level"),
                ..Default::default()
            },
            swap,
            ..System::default()
        };
        let app_pages = vm.internal_page_count.saturating_sub(vm.purgeable_count);
        system.usage.mb =
            app_pages as f32 * self.page_mb + system.details.wired + system.details.compressed;
        if let Some(old) = self.cpu.replace(cpu.cpu_ticks) {
            let [user, kernel, idle, nice]: [f32; 4] =
                std::array::from_fn(|i| cpu.cpu_ticks[i].wrapping_sub(old[i]) as f32);
            let total = user + kernel + idle + nice;
            if total > 0. {
                system.user = Some(100. * (user + nice) / total);
                system.system = Some(100. * kernel / total);
                system.usage.cpu = Some(100. * (total - idle) / total);
            }
        }
        Ok(system)
    }

    pub fn sample(&mut self) -> Result<Sample, &'static str> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let now = Instant::now();
        let mut system = self.system()?;
        let ([device, renderer, tiler], cores, clients) = gpu_counters();
        system.details.gpu_cores = cores;
        system.usage.gpu = device;
        system.details.renderer = renderer;
        system.details.tiler = tiler;
        let elapsed = self
            .last
            .replace(now)
            .map(|t| now.duration_since(t).as_secs_f64() * 1e9);
        let gpu = elapsed
            .map(|ns| gpu_rates(&self.clients, &clients, ns))
            .unwrap_or_default();
        self.clients = clients;

        let count = loop {
            let count = unsafe { wimr_processes(self.ids.as_mut_ptr(), self.ids.len()) };
            if count == 0 {
                return Err("Cannot list processes");
            }
            if count <= self.ids.len() {
                break count;
            }
            if self.ids.len() >= 1 << 20 {
                return Err("Process table too large");
            }
            self.ids.resize(self.ids.len() * 2, ProcessId::default());
        };
        let mut readings = Vec::with_capacity(count);
        let mut next = HashMap::with_capacity(count);
        let rss_elapsed = self.last_rss.map(|t| now.duration_since(t));
        let refresh = rss_elapsed.is_none_or(|dt| dt >= RSS_INTERVAL);
        let mut estimates = None;
        for &id in &self.ids[..count] {
            let pid = id.pid;
            let mut info: libc::rusage_info_v0 = unsafe { zeroed() };
            let mut energy = 0;
            if !unsafe { wimr_usage(pid, &mut info, &mut energy) } {
                if pid <= 0 {
                    continue;
                }
                if refresh && estimates.is_none() {
                    estimates = Some(restricted_processes());
                    self.last_rss = Some(now);
                }
                let gpu = gpu.get(&pid).copied();
                let prev = self
                    .previous
                    .get(&pid)
                    .and_then(|p| p.restricted(id, estimates.as_ref(), rss_elapsed, gpu));
                let value = if let Some(prev) = prev {
                    prev
                } else if let Some(&(ticks, mb)) = estimates.as_ref().and_then(|m| m.get(&pid)) {
                    let mut p = process(pid, id.start);
                    p.rss = true;
                    Previous {
                        reading: Arc::new(Reading {
                            process: Arc::new(p),
                            usage: Usage {
                                mb,
                                cpu: None,
                                gpu,
                                cpu_watts: None,
                            },
                        }),
                        ticks,
                        energy: 0,
                        uuid: [0; 16],
                    }
                } else {
                    continue;
                };
                readings.push(value.reading.clone());
                next.insert(pid, value);
                continue;
            }
            system.app_power |= energy > 0;
            let ticks = info.ri_user_time + info.ri_system_time;
            let start = info.ri_proc_start_abstime;
            let uuid = info.ri_uuid;
            let prev = self.previous.get(&pid).filter(|p| {
                !p.reading.process.rss && p.reading.process.start == start && p.uuid == uuid
            });
            let cpu = prev
                .and_then(|p| ticks.checked_sub(p.ticks))
                .zip(elapsed)
                .map(|(delta, ns)| (delta as f64 * self.ns_per_tick * 100. / ns) as f32);
            let process = prev
                .map(|p| p.reading.process.clone())
                .unwrap_or_else(|| Arc::new(process(pid, start)));
            let reading = Reading {
                process,
                usage: Usage {
                    mb: info.ri_phys_footprint as f32 / MIB,
                    cpu,
                    cpu_watts: prev
                        .zip(elapsed)
                        .and_then(|(p, ns)| cpu_watts(p.energy, energy, ns)),
                    gpu: gpu.get(&pid).copied(),
                },
            }
            .shared(prev.map(|p| &p.reading));
            readings.push(reading.clone());
            next.insert(
                pid,
                Previous {
                    reading,
                    ticks,
                    energy,
                    uuid,
                },
            );
        }
        let inaccessible = count.saturating_sub(readings.len());
        self.previous = next;
        readings.sort_unstable_by(|a, b| {
            a.process
                .group_key()
                .cmp(b.process.group_key())
                .then(a.process.pid.cmp(&b.process.pid))
        });
        Ok(Sample {
            time,
            system,
            readings,
            inaccessible,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_energy_uses_elapsed_nanoseconds_and_rejects_resets() {
        assert_eq!(cpu_watts(100, 3_000_000_100, 2e9), Some(1.5));
        assert_eq!(cpu_watts(10, 10, 1e9), Some(0.));
        assert_eq!(cpu_watts(10, 2, 1e9), None);
        assert_eq!(cpu_watts(0, 0, 1e9), None);
        assert_eq!(cpu_watts(1, 2, 0.), None);
    }

    #[test]
    fn battery_uses_net_charge_and_can_fall_back_to_system_draw_on_battery() {
        let mut b = BatteryInfo {
            percent: 60,
            remaining: 3000,
            full: 5000,
            mv: 12000,
            ma: 1000,
            charging: 1,
            external: 1,
            minutes: 65535,
            ..Default::default()
        };
        assert_eq!(b.reading(Some(36.)).unwrap().minutes, Some(120));
        b.charging = 0;
        b.ma = 0;
        assert_eq!(b.reading(Some(36.)).unwrap().minutes, None);
        b.external = 0;
        assert_eq!(b.reading(Some(36.)).unwrap().minutes, Some(60));
        b.ma = -1500;
        assert_eq!(b.reading(Some(36.)).unwrap().minutes, Some(120));
    }

    #[test]
    fn fallback_units_and_launch_identity() {
        let (pid, (cpu_ns, mb)) = parse_ps("  412  2048 124:06.52").unwrap();
        assert_eq!((pid, cpu_ns, mb), (412, 7_446_520_000_000, 2.));
        assert!(parse_ps("412 2048").is_none());
        let mut p = Process::new(pid, 10, "restricted".into(), "");
        p.rss = true;
        let prev = Previous {
            reading: Arc::new(Reading {
                process: Arc::new(p),
                usage: Usage {
                    mb,
                    ..Default::default()
                },
            }),
            ticks: cpu_ns,
            energy: 0,
            uuid: [0; 16],
        };
        let id = ProcessId { pid, start: 10 };
        let held = prev.restricted(id, None, None, None).unwrap();
        assert!(Arc::ptr_eq(&held.reading, &prev.reading));
        assert!(
            prev.restricted(ProcessId { pid, start: 11 }, None, None, None)
                .is_none()
        );
        let next = HashMap::from([(pid, (cpu_ns + 2_000_000_000, 3.))]);
        let refreshed = held
            .restricted(id, Some(&next), Some(RSS_INTERVAL), Some(7.))
            .unwrap();
        assert_eq!(
            refreshed.reading.usage,
            Usage {
                mb: 3.,
                cpu: Some(20.),
                gpu: Some(7.),
                cpu_watts: None,
            }
        );
        assert!(
            held.restricted(id, Some(&HashMap::new()), Some(RSS_INTERVAL), None)
                .is_none()
        );
    }

    #[test]
    fn gpu_rates_match_clients_not_just_pids() {
        let before = Clients::from([(1, (5, 100)), (2, (5, 200)), (3, (6, 700)), (4, (7, 400))]);
        let after = Clients::from([
            (1, (5, 300)),
            (2, (5, 500)),
            (3, (8, 800)),
            (4, (7, 1)),
            (5, (8, 900)),
        ]);
        assert_eq!(gpu_rates(&before, &after, 1000.), HashMap::from([(5, 50.)]));
    }

    #[test]
    fn live_counters() {
        let mut sampler = Sampler::new();
        let baseline = sampler.sample().unwrap();
        assert_eq!(baseline.system.usage.cpu, None);
        // Mach can return the same tick counters twice. Match the worker cadence
        // and require a fresh interval within three samples.
        let sample = (0..3)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let sample = sampler.sample().unwrap();
                sample.system.usage.cpu.is_some().then_some(sample)
            })
            .expect("host CPU ticks did not advance");
        assert!(sample.system.usage.mb > 0.);
        assert!((0.0..=100.0).contains(&sample.system.usage.cpu.unwrap()));
        assert!(
            sample
                .readings
                .iter()
                .any(|r| r.process.pid == std::process::id() as i32
                    && r.usage.mb > 0.
                    && r.usage.cpu.is_some())
        );
    }
}
