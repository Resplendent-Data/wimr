//! Linux procfs counters. No root access, shell commands or per-PID subprocesses.
mod gpu;
mod power;

use super::Machine;
use crate::model::{PlatformStats, Process, Reading, Sample, System, Usage};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

fn mem_mb(info: &str, key: &str) -> Option<f32> {
    info.lines().find_map(|line| {
        let value = line.strip_prefix(key)?.split_ascii_whitespace().next()?;
        Some(value.parse::<u64>().ok()? as f32 / 1024.)
    })
}

impl Machine {
    pub fn current() -> Self {
        let info = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let chip = info.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            matches!(key.trim(), "model name" | "Hardware").then(|| value.trim().to_owned())
        });
        Self {
            chip: chip.unwrap_or_else(|| std::env::consts::ARCH.into()),
            cores: unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1) as i32,
            memory_mb: mem_mb(
                &fs::read_to_string("/proc/meminfo").unwrap_or_default(),
                "MemTotal:",
            )
            .unwrap_or_default(),
        }
    }
}

// /proc/stat: guest time is already included in user and nice.
type Ticks = [u64; 8];

fn ticks(stat: &str) -> Option<Ticks> {
    let mut fields = stat
        .lines()
        .next()?
        .strip_prefix("cpu ")?
        .split_ascii_whitespace();
    let mut ticks = [0; 8];
    for n in &mut ticks {
        *n = fields.next()?.parse().ok()?;
    }
    Some(ticks)
}

fn system(info: &str, old: Option<Ticks>, now: Ticks) -> Option<System> {
    let available = mem_mb(info, "MemAvailable:")?;
    let mut result = System {
        usage: Usage {
            mb: (mem_mb(info, "MemTotal:")? - available).max(0.),
            ..Default::default()
        },
        swap: mem_mb(info, "SwapTotal:")
            .zip(mem_mb(info, "SwapFree:"))
            .map(|(total, free)| (total - free).max(0.)),
        details: PlatformStats {
            available,
            cached: mem_mb(info, "Cached:")?,
            ..Default::default()
        },
        ..Default::default()
    };
    if let Some(prev) = old {
        // iowait may decrease; never interpret a negative delta as a wrap.
        let delta: [f32; 8] = std::array::from_fn(|i| now[i].saturating_sub(prev[i]) as f32);
        let total = delta.iter().sum::<f32>();
        if total > 0. {
            let [user, nice, kernel, _, _, irq, soft, steal] = delta;
            let sys = kernel + irq + soft;
            result.user = Some((user + nice) * 100. / total);
            result.system = Some(sys * 100. / total);
            result.usage.cpu = Some((user + nice + sys + steal) * 100. / total);
        }
    }
    Some(result)
}

struct Stat<'a> {
    name: &'a str,
    start: u64,
    ticks: u64,
    pages: u64,
}

fn process_stat(stat: &str) -> Option<Stat<'_>> {
    // comm (field 2) can contain spaces, newlines and ')' characters.
    let (_, rest) = stat.split_once('(')?;
    let (name, rest) = rest.rsplit_once(')')?;
    let mut fields = rest.split_ascii_whitespace();
    let user: u64 = fields.nth(11)?.parse().ok()?; // 14: utime
    let system: u64 = fields.next()?.parse().ok()?;
    let start = fields.nth(6)?.parse().ok()?; // 22: starttime
    let pages = fields.nth(1)?.parse().ok()?; // 24: rss
    Some(Stat {
        name,
        start,
        ticks: user + system,
        pages,
    })
}

struct Previous {
    reading: Arc<Reading>,
    ticks: u64,
}

pub struct Sampler {
    ticks_per_sec: f64,
    page_mb: f32,
    last: Option<Instant>,
    cpu: Option<Ticks>,
    previous: HashMap<i32, Previous>,
    gpu: gpu::Gpu,
    power: power::Sensor,
}

impl Sampler {
    pub fn new() -> Self {
        Self {
            ticks_per_sec: unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64,
            page_mb: unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as f32 / 1_048_576.,
            last: None,
            cpu: None,
            previous: HashMap::new(),
            gpu: gpu::Gpu::new(),
            power: power::Sensor::discover(Path::new("/sys/class")),
        }
    }

    fn reading(
        &self,
        mut path: PathBuf,
        pid: i32,
        elapsed: Option<f64>,
        buffer: &mut Vec<u8>,
    ) -> Option<(Reading, u64)> {
        // procfs reports zero-length files. Reuse the same read buffer for
        // every PID instead of growing a new allocation for each stat file.
        buffer.clear();
        path.push("stat");
        fs::File::open(&path).ok()?.read_to_end(buffer).ok()?;
        let text = String::from_utf8_lossy(buffer);
        let stat = process_stat(&text)?;
        let previous = self
            .previous
            .get(&pid)
            .filter(|p| p.reading.process.start == stat.start);
        let cpu = previous
            .and_then(|p| stat.ticks.checked_sub(p.ticks))
            .zip(elapsed)
            .map(|(ticks, secs)| (100. * ticks as f64 / (secs * self.ticks_per_sec)) as f32);
        path.set_file_name("exe");
        let exe = fs::read_link(path).ok();
        let name = exe
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .unwrap_or(stat.name);
        // procfs adds this suffix when an update replaces a running executable.
        let name = name.strip_suffix(" (deleted)").unwrap_or(name);
        let process = previous
            .filter(|p| p.reading.process.name == name)
            .map(|p| p.reading.process.clone())
            .unwrap_or_else(|| Arc::new(Process::new(pid, stat.start, name.into(), "")));
        let usage = Usage {
            mb: stat.pages as f32 * self.page_mb,
            cpu,
            gpu: None,
        };
        Some((Reading { process, usage }, stat.ticks))
    }

    pub fn sample(&mut self) -> Result<Sample, &'static str> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let now = Instant::now();
        let elapsed = self
            .last
            .map(|t| now.duration_since(t).as_secs_f64())
            .filter(|dt| *dt > 0.);
        let cpu = fs::read_to_string("/proc/stat")
            .ok()
            .and_then(|s| ticks(&s))
            .ok_or("CPU statistics unavailable")?;
        let mut system = fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|info| system(&info, self.cpu, cpu))
            .ok_or("Memory statistics unavailable")?;
        system.details.stall = fs::read_to_string("/proc/pressure/memory")
            .ok()
            .and_then(|s| {
                s.strip_prefix("some avg10=")?
                    .split_ascii_whitespace()
                    .next()?
                    .parse()
                    .ok()
            });
        let mut readings = Vec::with_capacity(self.previous.len());
        let mut ticks = Vec::with_capacity(self.previous.len());
        let mut buffer = Vec::with_capacity(1024);
        let mut inaccessible = 0;
        for entry in fs::read_dir("/proc")
            .map_err(|_| "Cannot list processes")?
            .flatten()
        {
            let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse().ok()) else {
                continue;
            };
            if let Some((reading, total)) = self.reading(entry.path(), pid, elapsed, &mut buffer) {
                ticks.push(total);
                readings.push(reading);
            } else {
                inaccessible += 1;
            }
        }
        self.gpu.sample(&mut system, &mut readings, now);
        system.watts = self.power.watts();
        system.details.battery_draw = matches!(self.power, power::Sensor::Batteries(_));
        let mut next = HashMap::with_capacity(readings.len());
        let mut readings: Vec<_> = readings
            .into_iter()
            .zip(ticks)
            .map(|(r, ticks)| {
                let pid = r.process.pid;
                let reading = r.shared(self.previous.get(&pid).map(|p| &p.reading));
                next.insert(
                    pid,
                    Previous {
                        reading: reading.clone(),
                        ticks,
                    },
                );
                reading
            })
            .collect();
        readings.sort_unstable_by(|a, b| {
            let (a, b) = (&a.process, &b.process);
            (a.group_key(), a.pid).cmp(&(b.group_key(), b.pid))
        });
        self.previous = next;
        self.cpu = Some(cpu);
        self.last = Some(now);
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
    fn proc_fields_with_parentheses_and_spaces() {
        let stat = process_stat(
            "14 (foo ) bar) R 1 2 3 4 5 6 7 8 9 10 123 456 16 17 18 19 20 21 10002 23 777 25",
        )
        .unwrap();
        assert_eq!(
            (stat.name, stat.ticks, stat.start, stat.pages),
            ("foo ) bar", 579, 10002, 777)
        );
        assert!(process_stat("14 (exited) X").is_none());
    }

    #[test]
    fn cpu_and_memory_units() {
        let info = "MemTotal: 8192 kB\nMemAvailable: 2048 kB\nCached: 1024 kB\nSwapTotal: 3072 kB\nSwapFree: 1024 kB";
        let cpu = ticks("cpu  20 5 10 50 10 3 2 0 8 0\ncpu0 1 2").unwrap();
        let sample = system(info, Some([0; 8]), cpu).unwrap();
        assert_eq!(
            (sample.usage.mb, sample.details.cached, sample.swap),
            (6., 1., Some(2.))
        );
        assert_eq!(
            (sample.usage.cpu, sample.user, sample.system),
            (Some(40.), Some(25.), Some(15.))
        );
        assert!(system(info, Some(cpu), cpu).unwrap().usage.cpu.is_none());
    }

    #[test]
    fn live_counters() {
        let mut sampler = Sampler::new();
        let first = sampler.sample().unwrap();
        assert!(first.system.usage.cpu.is_none());
        std::thread::sleep(std::time::Duration::from_millis(250));
        let second = sampler.sample().unwrap();
        assert!((0.0..=100.0).contains(&second.system.usage.cpu.unwrap()));
        assert!(second.system.usage.mb > 0.);
        let me = second
            .readings
            .iter()
            .find(|r| r.process.pid == std::process::id() as i32)
            .unwrap();
        assert!(me.usage.mb > 0. && me.usage.cpu.is_some());
        assert!(first.lookup(&me.process, false).is_some());
    }
}
