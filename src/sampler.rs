//! Read-only macOS counters. Only processes that deny libproc access use ps.
use crate::model::{Process, Reading, Sample, System, Usage};
use mach2::{
    mach_init::mach_host_self, mach_port::mach_port_deallocate, mach_time::mach_timebase_info,
    traps::mach_task_self,
};
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_void},
    hash::{DefaultHasher, Hash, Hasher},
    mem::{size_of, zeroed},
    process::Command,
    ptr,
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const MIB: f32 = 1_048_576.;

unsafe extern "C" {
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

pub struct Machine {
    pub chip: String,
    pub cores: i32,
    pub memory_mb: f32,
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

pub fn clock(time: u64) -> String {
    let secs = (time / 1000) as libc::time_t;
    let mut tm = unsafe { zeroed::<libc::tm>() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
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
// Include launch time to avoid carrying a rate across PID reuse.
fn parse_ps(line: &str) -> Option<(i32, u64, u64, f32)> {
    let mut words = line.split_ascii_whitespace();
    let pid = words.next()?.parse().ok()?;
    let mb = words.next()?.parse::<f32>().ok()? / 1024.;
    let (minutes, secs) = words.next()?.split_once(':')?;
    let seconds = minutes.parse::<f64>().ok()? * 60. + secs.parse::<f64>().ok()?;
    let mut hash = DefaultHasher::new();
    for _ in 0..5 {
        words.next()?.hash(&mut hash);
    }
    Some((pid, hash.finish(), (seconds * 1e9).round() as u64, mb))
}

fn restricted_processes(pids: &[String]) -> Vec<(i32, u64, u64, f32)> {
    if pids.is_empty() {
        return vec![];
    }
    let Ok(output) = Command::new("/bin/ps")
        .env("LC_ALL", "C")
        .args(["-p", &pids.join(","), "-o", "pid=,rss=,time=,lstart="])
        .output()
    else {
        return vec![];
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
    process: Arc<Process>,
    ticks: u64,
    uuid: [u8; 16],
}

pub struct Sampler {
    host: u32,
    page_mb: f32,
    ns_per_tick: f64,
    last: Option<Instant>,
    cpu: Option<[u32; 4]>,
    clients: Clients,
    previous: HashMap<i32, Previous>,
}

impl Drop for Sampler {
    fn drop(&mut self) {
        unsafe { mach_port_deallocate(mach_task_self(), self.host) };
    }
}

impl Sampler {
    pub fn new() -> Self {
        let mut scale = mach_timebase_info { numer: 0, denom: 0 };
        unsafe { mach_timebase_info(&mut scale) };
        Self {
            host: unsafe { mach_host_self() },
            page_mb: unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as f32 / MIB,
            ns_per_tick: scale.numer as f64 / scale.denom as f64,
            last: None,
            cpu: None,
            clients: Clients::new(),
            previous: HashMap::new(),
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
        let mut system = System {
            wired: vm.wire_count as f32 * self.page_mb,
            compressed: vm.compressor_page_count as f32 * self.page_mb,
            swap,
            pressure: integer(c"kern.memorystatus_vm_pressure_level"),
            ..System::default()
        };
        let app_pages = vm.internal_page_count.saturating_sub(vm.purgeable_count);
        system.usage.mb = app_pages as f32 * self.page_mb + system.wired + system.compressed;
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
        system.gpu_cores = cores;
        system.usage.gpu = device;
        system.renderer = renderer;
        system.tiler = tiler;
        let elapsed = self
            .last
            .replace(now)
            .map(|t| now.duration_since(t).as_secs_f64() * 1e9);
        let gpu = elapsed
            .map(|ns| gpu_rates(&self.clients, &clients, ns))
            .unwrap_or_default();
        self.clients = clients;

        let capacity = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
        if capacity < 1 {
            return Err("Cannot list processes");
        }
        let mut pids = vec![0i32; capacity as usize + 128];
        let count = unsafe {
            libc::proc_listallpids(
                pids.as_mut_ptr().cast(),
                size_of_val(pids.as_slice()) as i32,
            )
        };
        if count < 1 {
            return Err("Cannot list processes");
        }
        let mut readings = Vec::with_capacity(count as usize);
        let mut next = HashMap::with_capacity(count as usize);
        let mut restricted = Vec::new();
        for &pid in pids.iter().take(count as usize) {
            let mut info: libc::rusage_info_v0 = unsafe { zeroed() };
            if unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V0, (&raw mut info).cast()) }
                != 0
            {
                if pid > 0 {
                    restricted.push(pid.to_string());
                }
                continue;
            }
            let ticks = info.ri_user_time + info.ri_system_time;
            let start = info.ri_proc_start_abstime;
            let uuid = info.ri_uuid;
            let prev = self
                .previous
                .get(&pid)
                .filter(|p| p.process.start == start && p.uuid == uuid);
            let cpu = prev
                .and_then(|p| ticks.checked_sub(p.ticks))
                .zip(elapsed)
                .map(|(delta, ns)| (delta as f64 * self.ns_per_tick * 100. / ns) as f32);
            let process = prev
                .map(|p| p.process.clone())
                .unwrap_or_else(|| Arc::new(process(pid, start)));
            next.insert(
                pid,
                Previous {
                    process: process.clone(),
                    ticks,
                    uuid,
                },
            );
            readings.push(Reading {
                process,
                usage: Usage {
                    mb: info.ri_phys_footprint as f32 / MIB,
                    cpu,
                    gpu: gpu.get(&pid).copied(),
                },
            });
        }
        for (pid, start, ticks, mb) in restricted_processes(&restricted) {
            let prev = self
                .previous
                .get(&pid)
                .filter(|p| p.process.rss && p.process.start == start);
            let cpu = prev
                .and_then(|p| ticks.checked_sub(p.ticks))
                .zip(elapsed)
                .map(|(delta, ns)| (delta as f64 * 100. / ns) as f32);
            let process = prev.map(|p| p.process.clone()).unwrap_or_else(|| {
                let mut p = process(pid, start);
                p.rss = true;
                Arc::new(p)
            });
            next.insert(
                pid,
                Previous {
                    process: process.clone(),
                    ticks,
                    uuid: [0; 16],
                },
            );
            readings.push(Reading {
                process,
                usage: Usage {
                    mb,
                    cpu,
                    gpu: gpu.get(&pid).copied(),
                },
            });
        }
        let inaccessible = (count as usize).saturating_sub(readings.len());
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
    fn fallback_units_and_launch_identity() {
        let (pid, start, cpu_ns, mb) =
            parse_ps("  412  2048 124:06.52 Sat Dec 12 08:00:09 2026").unwrap();
        assert_eq!((pid, cpu_ns, mb), (412, 7_446_520_000_000, 2.));
        assert_ne!(
            start,
            parse_ps("412 2048 0:01.00 Sat Dec 12 08:00:10 2026")
                .unwrap()
                .1
        );
        assert!(parse_ps("412 2048").is_none());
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
