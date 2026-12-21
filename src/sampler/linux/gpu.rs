//! Optional driver counters. DRM accounting: https://docs.kernel.org/gpu/drm-usage-stats.html
mod nvml;
use crate::model::{Reading, System};
use std::{collections::HashMap, fs, path::PathBuf, time::Instant};

type Owner = (i32, u64); // PID and start tick

#[derive(Hash, PartialEq, Eq)]
struct Engine {
    device: String,
    client: u64,
    name: String,
}

struct Counter {
    owner: Owner,
    busy: u64,
    capacity: u64,
}

type Counters = HashMap<Engine, Counter>;

fn record(text: &str, owner: Owner, counters: &mut Counters) {
    let field = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key).map(str::trim))
    };
    let Some(client) = field("drm-client-id:").and_then(|s| s.parse().ok()) else {
        return;
    };
    let Some(device) = field("drm-pdev:").or_else(|| field("drm-driver:")) else {
        return;
    };
    for line in text.lines() {
        let Some((name, value)) = line
            .strip_prefix("drm-engine-")
            .and_then(|l| l.split_once(':'))
        else {
            continue;
        };
        let Some(busy) = value
            .trim()
            .strip_suffix(" ns")
            .and_then(|s| s.parse().ok())
        else {
            continue;
        };
        let capacity = field(&format!("drm-engine-capacity-{name}:"))
            .and_then(|s| s.parse().ok())
            .unwrap_or(1)
            .max(1);
        let key = Engine {
            device: device.into(),
            client,
            name: name.into(),
        };
        // Shared descriptors may occur repeatedly, even under different PIDs.
        // Attribute once, deterministically, to the lowest visible PID.
        let counter = counters.entry(key).or_insert(Counter {
            owner,
            busy,
            capacity,
        });
        counter.owner = counter.owner.min(owner);
        counter.busy = counter.busy.max(busy);
    }
}

fn rates(
    previous: &Counters,
    current: &mut Counters,
    ns: f64,
) -> (HashMap<Owner, f32>, Option<f32>) {
    let mut owners = HashMap::new();
    let mut engines = HashMap::new();
    for (key, counter) in current {
        let Some(old) = previous.get(key).filter(|c| c.owner == counter.owner) else {
            continue;
        };
        // Drivers can temporarily report a smaller value. Keep the high-water mark.
        counter.busy = counter.busy.max(old.busy);
        let rate = ((counter.busy - old.busy) as f64 * 100. / ns) as f32;
        *owners.entry(counter.owner).or_default() += rate;
        *engines.entry((&key.device, &key.name)).or_default() += rate / counter.capacity as f32;
    }
    let busiest = engines.into_values().reduce(f32::max).map(|v| v.min(100.));
    (owners, busiest)
}

fn descriptors(pid: i32) -> Vec<PathBuf> {
    let root = PathBuf::from(format!("/proc/{pid}"));
    let mut paths = vec![];
    if let Ok(entries) = fs::read_dir(root.join("fd")) {
        for entry in entries.flatten() {
            if fs::read_link(entry.path()).is_ok_and(|path| path.starts_with("/dev/dri")) {
                paths.push(root.join("fdinfo").join(entry.file_name()));
            }
        }
    }
    paths
}

pub struct Gpu {
    device: Option<PathBuf>,
    nvidia: Option<nvml::Device>,
    drm: bool,
    phase: i32,
    paths: HashMap<Owner, Vec<PathBuf>>,
    counters: Counters,
    last: Option<Instant>,
}

impl Gpu {
    pub fn new() -> Self {
        let mut devices = Vec::new();
        if let Ok(entries) = fs::read_dir("/sys/class/drm") {
            for entry in entries.flatten() {
                if let Some(index) = entry
                    .file_name()
                    .to_str()
                    .and_then(|s| s.strip_prefix("card"))
                    .and_then(|s| s.parse::<u32>().ok())
                {
                    devices.push((index, entry.path().join("device")));
                }
            }
        }
        devices.sort_unstable();
        let drm = !devices.is_empty() && std::path::Path::new("/dev/dri").exists();
        let device = devices
            .into_iter()
            .map(|(_, path)| path)
            .find(|d| d.join("gpu_busy_percent").exists());
        let nvidia = if device.is_none() {
            nvml::Device::open()
        } else {
            None
        };
        Self {
            device,
            nvidia,
            drm,
            phase: 0,
            paths: HashMap::new(),
            counters: Counters::new(),
            last: None,
        }
    }

    pub fn sample(&mut self, system: &mut System, readings: &mut [Reading], now: Instant) {
        if let Some(device) = &self.device {
            let read = |file: &str| {
                fs::read_to_string(device.join(file))
                    .ok()?
                    .trim()
                    .parse::<u64>()
                    .ok()
            };
            system.usage.gpu = read("gpu_busy_percent")
                .filter(|&n| n <= 100)
                .map(|n| n as f32);
            system.details.vram_used = read("mem_info_vram_used").map(|n| n as f32 / 1_048_576.);
            system.details.vram_total = read("mem_info_vram_total").map(|n| n as f32 / 1_048_576.);
            system.details.gpu_source = Some("DRM");
        } else if let Some(device) = &self.nvidia {
            device.sample(system);
        }
        if !self.drm {
            return;
        }
        let mut current = Counters::new();
        let mut paths = HashMap::with_capacity(readings.len());
        for r in readings.iter() {
            let owner = (r.process.pid, r.process.start);
            // Read known clients every second. Stagger discovery of newly opened
            // handles so we don't walk every process's fd table on every tick.
            let files = self
                .paths
                .remove(&owner)
                .filter(|_| owner.0 % 5 != self.phase)
                .unwrap_or_else(|| descriptors(owner.0));
            for path in &files {
                if let Ok(text) = fs::read_to_string(path) {
                    record(&text, owner, &mut current);
                }
            }
            paths.insert(owner, files);
        }
        self.phase = (self.phase + 1) % 5;
        self.paths = paths;
        if let Some(last) = self.last.replace(now) {
            let (owners, busiest) = rates(
                &self.counters,
                &mut current,
                now.duration_since(last).as_nanos().max(1) as f64,
            );
            for r in readings {
                r.usage.gpu = owners.get(&(r.process.pid, r.process.start)).copied();
            }
            if system.usage.gpu.is_none() && busiest.is_some() {
                system.usage.gpu = busiest;
                system.details.gpu_source = Some("DRM estimate");
            }
        }
        self.counters = current;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysfs_reports_vram_and_distinguishes_idle_from_missing() {
        let dir = std::env::temp_dir().join(format!("wimr-gpu-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("gpu_busy_percent"), "0\n").unwrap();
        fs::write(dir.join("mem_info_vram_used"), "1572864\n").unwrap();
        fs::write(dir.join("mem_info_vram_total"), "8589934592\n").unwrap();
        let mut gpu = Gpu {
            device: Some(dir.clone()),
            nvidia: None,
            drm: false,
            phase: 0,
            paths: HashMap::new(),
            counters: Counters::new(),
            last: None,
        };
        let mut system = System::default();
        gpu.sample(&mut system, &mut [], Instant::now());
        assert_eq!(system.usage.gpu, Some(0.));
        assert_eq!(system.details.vram_used, Some(1.5));
        assert_eq!(system.details.vram_total, Some(8192.));
        fs::remove_dir_all(dir).unwrap();
        gpu.sample(&mut system, &mut [], Instant::now());
        assert_eq!(system.usage.gpu, None);
        assert_eq!(system.details.vram_total, None);
    }

    #[test]
    fn drm_counts_clients_once_and_separates_devices() {
        let sample = |owner, busy| {
            let mut counters = Counters::new();
            for device in ["01", "02"] {
                let text = format!(
                    "drm-pdev: {device}\ndrm-client-id: 4\ndrm-engine-render: {busy} ns\ndrm-engine-capacity-render: 2\ndrm-total-memory: 4096"
                );
                record(&text, owner, &mut counters);
                record(&text, (99, 1), &mut counters);
            }
            counters
        };
        let owner = (7, 1);
        let prev = sample(owner, 10);
        let mut next = sample(owner, 510);
        let (rows, device) = rates(&prev, &mut next, 1000.);
        assert_eq!(rows, HashMap::from([(owner, 100.)]));
        assert_eq!(device, Some(25.));
        assert!(rates(&next, &mut sample((7, 2), 600), 1000.).0.is_empty());
        let mut reset = sample(owner, 400);
        rates(&next, &mut reset, 1000.);
        assert_eq!(rates(&reset, &mut sample(owner, 610), 1000.).0[&owner], 20.);
    }
}
