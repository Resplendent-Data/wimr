use std::{collections::VecDeque, sync::Arc};

#[derive(Debug, Default, Copy, Clone, PartialEq)]
pub struct Usage {
    pub mb: f32,
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
    pub cpu_watts: Option<f32>,
}

#[derive(Debug)]
pub struct Process {
    pub pid: i32,
    pub start: u64,
    pub name: String,
    pub group: String,
    pub bundle: Option<String>,
    pub rss: bool,
}

impl Process {
    pub fn new(pid: i32, start: u64, name: String, path: &str) -> Self {
        // Use the outer bundle, including for nested renderer and GPU helpers.
        let bundle = path.find(".app/").map(|end| path[..end + 4].to_string());
        let group = bundle
            .as_deref()
            .and_then(|b| b.strip_suffix(".app")?.rsplit('/').next())
            .unwrap_or(&name)
            .to_owned();
        Self {
            pid,
            start,
            name,
            group,
            bundle,
            rss: false,
        }
    }

    pub fn group_key(&self) -> &str {
        self.bundle.as_deref().unwrap_or(&self.group)
    }
}

#[derive(Debug, Clone)]
pub struct Reading {
    pub process: Arc<Process>,
    pub usage: Usage,
}

impl Reading {
    // Most processes are idle across ticks. Keep one immutable reading for an
    // unchanged run, without rounding counters or retaining a chain of samples.
    pub fn shared(self, previous: Option<&Arc<Self>>) -> Arc<Self> {
        if let Some(old) = previous
            && Arc::ptr_eq(&old.process, &self.process)
            && old.usage == self.usage
        {
            old.clone()
        } else {
            Arc::new(self)
        }
    }
}

pub fn aggregate(readings: &[Arc<Reading>]) -> Usage {
    fn sum(a: Option<f32>, b: Option<f32>) -> Option<f32> {
        match (a, b) {
            (Some(a), Some(b)) => Some(a + b),
            _ => a.or(b),
        }
    }
    readings.iter().fold(Usage::default(), |total, r| Usage {
        mb: total.mb + r.usage.mb,
        cpu: sum(total.cpu, r.usage.cpu),
        gpu: sum(total.gpu, r.usage.gpu),
        cpu_watts: sum(total.cpu_watts, r.usage.cpu_watts),
    })
}

#[derive(Debug, Default)]
pub struct System {
    pub usage: Usage,
    // Machine-wide power belongs to each snapshot, never to a process row.
    pub watts: Option<f32>,
    pub app_power: bool,
    pub battery: Option<Battery>,
    pub user: Option<f32>,
    pub system: Option<f32>,
    pub swap: Option<f32>,
    pub details: PlatformStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryState {
    Charging,
    Discharging,
    Full,
    Idle,
}

#[derive(Debug, Clone, Copy)]
pub struct Battery {
    pub percent: u8,
    pub state: BatteryState,
    pub watts: Option<f32>,
    pub minutes: Option<u32>,
    pub remaining_wh: Option<f32>,
}

impl Battery {
    pub fn duration(wh: f32, watts: f32) -> Option<u32> {
        let minutes = 60. * wh / watts;
        (wh > 0. && watts > 0. && minutes.is_finite() && minutes < 65535.)
            .then(|| minutes.round().max(1.) as u32)
    }

    pub fn new(
        percent: f32,
        state: BatteryState,
        watts: Option<f32>,
        energy: Option<(f32, f32)>, // remaining and full Wh
    ) -> Option<Self> {
        if !(0.0..=100.).contains(&percent) {
            return None;
        }
        let watts = watts.filter(|w| w.is_finite() && *w > 0.);
        let energy =
            energy.filter(|&(now, full)| now >= 0. && full > 0. && full.is_finite() && now <= full);
        let minutes = energy.zip(watts).and_then(|((now, full), w)| match state {
            BatteryState::Charging => Self::duration(full - now, w),
            BatteryState::Discharging => Self::duration(now, w),
            _ => None,
        });
        Some(Self {
            percent: percent.round() as u8,
            state,
            watts,
            minutes,
            remaining_wh: energy.map(|(now, _)| now),
        })
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug, Default)]
pub struct PlatformStats {
    pub gpu_cores: Option<i32>,
    pub renderer: Option<f32>,
    pub tiler: Option<f32>,
    pub wired: f32,
    pub compressed: f32,
    pub pressure: Option<i32>,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Default)]
pub struct PlatformStats {
    pub available: f32,
    pub battery_draw: bool,
    pub cached: f32,
    pub stall: Option<f32>,
    pub gpu_source: Option<&'static str>,
    pub vram_used: Option<f32>,
    pub vram_total: Option<f32>,
}

#[derive(Debug, Default)]
pub struct Sample {
    pub time: u64, // unix milliseconds
    pub system: System,
    // Ordered by (group, pid). Binary search keeps per-row history inexpensive.
    pub readings: Vec<Arc<Reading>>,
    pub inaccessible: usize,
}

impl Sample {
    pub fn group(&self, key: &str) -> &[Arc<Reading>] {
        let first = self
            .readings
            .partition_point(|r| r.process.group_key() < key);
        let tail = &self.readings[first..];
        let len = tail.partition_point(|r| r.process.group_key() == key);
        &tail[..len]
    }

    pub fn lookup(&self, p: &Process, grouped: bool) -> Option<Usage> {
        let entries = self.group(p.group_key());
        if grouped {
            return (!entries.is_empty()).then(|| aggregate(entries));
        }
        let index = entries
            .binary_search_by_key(&p.pid, |r| r.process.pid)
            .ok()?;
        let r = &entries[index];
        (r.process.start == p.start).then_some(r.usage)
    }
}

// Retain every sample for five minutes and one snapshot per ten seconds
// thereafter. Time and count limits also bound storage across sleep/clock changes.
#[derive(Default, Clone)]
pub struct History {
    recent: VecDeque<Arc<Sample>>,
    older: VecDeque<Arc<Sample>>,
}

impl History {
    pub fn push(&mut self, sample: Sample) {
        let now = sample.time;
        if self.recent.back().is_some_and(|last| now <= last.time) {
            *self = Self::default();
        }
        self.recent.push_back(Arc::new(sample));
        while self.recent.len() > 305 || self.recent.front().is_some_and(|s| now - s.time > 300_000)
        {
            let old = self.recent.pop_front().unwrap();
            if self
                .older
                .back()
                .is_none_or(|prev| old.time / 10_000 != prev.time / 10_000)
            {
                self.older.push_back(old);
            }
        }
        while self.older.front().is_some_and(|s| now - s.time > 3_600_000) {
            self.older.pop_front();
        }
    }

    pub fn window(&self, seconds: u64) -> Vec<Arc<Sample>> {
        let Some(last) = self.recent.back() else {
            return vec![];
        };
        self.older
            .iter()
            .chain(&self.recent)
            .filter(|s| last.time - s.time <= seconds * 1000)
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_at(seconds: u64) -> Sample {
        Sample {
            time: seconds * 1000,
            ..Default::default()
        }
    }

    #[test]
    fn battery_estimates_use_net_flow_and_current_capacity() {
        use BatteryState::*;
        let estimate = |state, rate| {
            Battery::new(25., state, rate, Some((15., 60.)))
                .unwrap()
                .minutes
        };
        assert_eq!(estimate(Charging, Some(30.)), Some(90));
        assert_eq!(estimate(Discharging, Some(10.)), Some(90));
        assert_eq!(estimate(Charging, Some(0.)), None);
        assert_eq!(estimate(Discharging, None), None);
        assert_eq!(estimate(Idle, Some(12.)), None);
        assert_eq!(estimate(Full, Some(12.)), None);
        assert_eq!(Battery::duration(1., 150.), Some(1));
    }

    #[test]
    fn share_only_identical_readings_of_the_same_process() {
        let process = || Arc::new(Process::new(7, 12, "Editor".into(), ""));
        let old = Arc::new(Reading {
            process: process(),
            usage: Usage::default(),
        });
        let mut next = (*old).clone();
        assert!(Arc::ptr_eq(&old, &next.clone().shared(Some(&old))));
        next.usage.gpu = Some(0.);
        assert!(!Arc::ptr_eq(&old, &next.clone().shared(Some(&old))));
        next.usage = old.usage;
        next.process = process();
        assert!(!Arc::ptr_eq(&old, &next.shared(Some(&old))));
    }

    #[test]
    fn rolling_history_has_two_resolutions_and_expires_on_sleep() {
        let mut history = History::default();
        for t in 0..=7200 {
            history.push(sample_at(t));
        }
        assert_eq!(history.window(60).len(), 61);
        assert_eq!(history.window(300).len(), 301);
        let hour = history.window(3600);
        assert_eq!(hour.len(), 631);
        assert_eq!(hour[0].time, 3_600_000);
        assert_eq!(hour[1].time, 3_610_000);
        assert_eq!(hour[629].time, 7_199_000);
        history.push(sample_at(12_000));
        assert_eq!(history.window(3600).len(), 1);
        history.push(sample_at(30));
        assert_eq!(history.window(3600)[0].time, 30_000);
    }

    #[test]
    fn nested_helpers_and_reused_pids() {
        let process = Arc::new(Process::new(
            20,
            7,
            "Helper".into(),
            "/Applications/Browser.app/Contents/Renderer.app/Contents/MacOS/Helper",
        ));
        assert_eq!(process.group, "Browser");
        let usage = Usage {
            cpu: Some(0.),
            cpu_watts: None,
            gpu: None,
            mb: 42.,
        };
        let mut sample = sample_at(10);
        sample.readings.push(Arc::new(Reading {
            process: process.clone(),
            usage,
        }));
        let later = Process::new(
            20,
            8,
            "Helper".into(),
            "/Applications/Browser.app/Contents/Helper",
        );
        assert!(sample.lookup(&later, false).is_none());
        assert_eq!(sample.lookup(&later, true).unwrap().mb, 42.);
        assert_eq!(sample.lookup(&later, true).unwrap().gpu, None);
        assert_eq!(sample.lookup(&process, false).unwrap().cpu, Some(0.));
    }
}
