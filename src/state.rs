use crate::{
    model::{History, Process, Reading, Sample, Usage, aggregate},
    sampler::{Machine, Sampler},
};
use rune::{Key, KeyEvent, TextEdit, Tx, Waker};
#[cfg(target_os = "macos")]
use std::{cell::RefCell, collections::HashMap};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[cfg(feature = "tooling")]
pub mod previews;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Metric {
    Memory,
    Cpu,
    Gpu,
    Power,
}

impl Metric {
    pub const ALL: [Self; 4] = [Self::Memory, Self::Cpu, Self::Gpu, Self::Power];

    pub fn name(self) -> &'static str {
        match self {
            Self::Memory => "Memory",
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Power => "Power",
        }
    }

    pub fn value(self, v: Usage) -> Option<f32> {
        match self {
            Self::Memory => Some(v.mb),
            Self::Cpu => v.cpu,
            Self::Gpu => v.gpu,
            Self::Power => v.cpu_watts,
        }
    }

    pub fn reading(self, sample: &Sample, scope: Option<&Scope>) -> Option<f32> {
        match (self, scope) {
            (Self::Power, None) => sample.system.watts,
            (_, Some(scope)) => self.value(scope.lookup(sample)?),
            (_, None) => self.value(sample.system.usage),
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Sort {
    Name,
    Id,
    Growth,
    Usage(Metric),
}

#[derive(Clone)]
pub struct Scope {
    pub process: Arc<Process>,
    pub grouped: bool,
}

impl Scope {
    pub fn name(&self) -> &str {
        if self.grouped {
            &self.process.group
        } else {
            &self.process.name
        }
    }

    pub fn lookup(&self, s: &Sample) -> Option<Usage> {
        s.lookup(&self.process, self.grouped)
    }
}

pub struct Row {
    pub scope: Scope,
    pub id: i32,
    pub usage: Usage,
    pub rss: bool,
    pub growth: Option<f32>,
}

impl Row {
    fn from_entries(entries: &[Arc<Reading>], grouped: bool) -> Self {
        let process = entries[0].process.clone();
        let id = if grouped {
            entries.len() as i32
        } else {
            process.pid
        };
        Self {
            scope: Scope { process, grouped },
            id,
            usage: aggregate(entries),
            rss: entries.iter().any(|r| r.process.rss),
            growth: None,
        }
    }
}

#[derive(Default)]
struct Feed {
    history: History,
    changed: bool,
    hidden: bool,
    unfocused: bool,
    skipped: u8,
    error: Option<&'static str>,
}

impl Feed {
    fn record(&mut self, sample: Result<Sample, &'static str>) -> bool {
        self.error = sample.as_ref().err().copied();
        if let Ok(sample) = sample {
            self.history.push(sample);
        }
        // One outstanding wake is enough, including while paused. A visible
        // background window presents every third tick but keeps all samples.
        if self.hidden || self.changed {
            return false;
        }
        if self.unfocused && self.skipped < 2 {
            self.skipped += 1;
            return false;
        }
        self.skipped = 0;
        self.changed = true;
        true
    }
}

pub struct State {
    pub machine: Machine,
    feed: Arc<Mutex<Feed>>,
    pub samples: Vec<Arc<Sample>>,
    pub selected: Option<usize>,
    pub seconds: u64,
    pub error: Option<&'static str>,
    pub search: TextEdit,
    pub grouped: bool,
    pub sort: Sort,
    pub descending: bool,
    pub trend: Metric,
    pub stack: Vec<Scope>,
    pub rows: Vec<Row>,
    pub max_mb: f32,
    #[cfg(target_os = "macos")]
    pub icons: RefCell<HashMap<String, Option<rune::Pixels>>>,
}

impl State {
    pub fn new() -> Self {
        Self {
            machine: Machine::current(),
            feed: Arc::default(),
            samples: vec![],
            selected: None,
            seconds: 60,
            error: None,
            search: TextEdit::new(""),
            grouped: true,
            sort: Sort::Usage(Metric::Memory),
            descending: true,
            trend: Metric::Memory,
            stack: vec![],
            rows: vec![],
            max_mb: 0.,
            #[cfg(target_os = "macos")]
            icons: RefCell::default(),
        }
    }

    pub fn setup(&mut self, wake: Waker) {
        // Screenshot scenes already have a complete history. Never mix in real PIDs.
        #[cfg(feature = "tooling")]
        if !self.samples.is_empty() {
            return;
        }
        let feed = Arc::downgrade(&self.feed);
        thread::spawn(move || {
            let mut sampler = Sampler::new();
            loop {
                let start = Instant::now();
                let Some(feed) = feed.upgrade() else { break };
                let sample = sampler.sample();
                let notify = feed.lock().unwrap().record(sample);
                drop(feed);
                if notify {
                    wake();
                }
                thread::sleep(Duration::from_secs(1).saturating_sub(start.elapsed()));
            }
        });
    }

    pub fn focus(&mut self, focused: bool, tx: &mut Tx) {
        self.feed.lock().unwrap().unfocused = !focused;
        if focused && tx.window_visible() && self.selected.is_none() {
            self.refresh(None);
            tx.instant();
        }
    }

    pub fn visibility(&mut self, visible: bool, tx: &mut Tx) {
        self.feed.lock().unwrap().hidden = !visible;
        if self.selected.is_some() {
            return;
        }
        if visible {
            self.refresh(None);
            tx.instant();
        } else {
            // The feed owns the rolling window. Avoid pinning a second hour
            // of expired samples while minimized.
            self.samples.clear();
            self.rows.clear();
        }
    }

    pub fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        if !tx.window_visible() || self.selected.is_some() || !self.feed.lock().unwrap().changed {
            return false;
        }
        self.refresh(None);
        tx.instant();
        true
    }

    pub fn refresh(&mut self, time: Option<u64>) {
        let mut feed = self.feed.lock().unwrap();
        self.samples = feed.history.window(self.seconds);
        self.error = feed.error;
        feed.changed = false;
        feed.skipped = 0;
        drop(feed);
        self.selected = time.and_then(|t| self.nearest(t));
        self.rebuild();
    }

    pub fn current(&self) -> Option<&Sample> {
        let s = match self.selected {
            Some(i) => self.samples.get(i),
            None => self.samples.last(),
        };
        s.map(AsRef::as_ref)
    }

    pub fn range(&self) -> (u64, u64) {
        let end = self.samples.last().map_or(0, |s| s.time);
        let start = self.samples.first().map_or(0, |s| s.time);
        (start, end)
    }

    fn nearest(&self, time: u64) -> Option<usize> {
        self.samples
            .iter()
            .enumerate()
            .min_by_key(|(_, s)| s.time.abs_diff(time))
            .map(|(i, _)| i)
    }

    pub fn scrub(&mut self, x: f32) {
        let (start, end) = self.range();
        let time = start + ((end - start) as f32 * x.clamp(0., 1.)) as u64;
        if let Some(index) = self.nearest(time) {
            self.select_sample(index);
        }
    }

    pub fn select_sample(&mut self, index: usize) {
        let Some(last) = self.samples.len().checked_sub(1) else {
            return;
        };
        let index = index.min(last);
        if Some(index) != self.selected {
            self.selected = Some(index);
            self.rebuild();
        }
    }

    pub fn step(&mut self, offset: isize) {
        let current = self
            .selected
            .unwrap_or_else(|| self.samples.len().saturating_sub(1));
        self.select_sample(current.saturating_add_signed(offset));
    }

    pub fn toggle_live(&mut self) {
        if self.selected.is_some() {
            self.refresh(None);
        } else {
            self.selected = self.samples.len().checked_sub(1);
        }
    }

    pub fn groups(&self) -> bool {
        self.grouped && self.stack.is_empty()
    }

    pub fn rebuild(&mut self) {
        let Some(sample) = self.current() else {
            self.rows.clear();
            return;
        };
        let mut entries = sample.readings.as_slice();
        if let Some(scope) = self.stack.last() {
            entries = sample.group(scope.process.group_key());
            if !scope.grouped {
                entries = entries
                    .iter()
                    .find(|r| {
                        r.process.pid == scope.process.pid && r.process.start == scope.process.start
                    })
                    .map_or(&[], std::slice::from_ref);
            }
        }
        let query = self.search.text.trim().to_lowercase();
        let matches = |r: &Arc<Reading>| {
            query.is_empty()
                || r.process.group.to_lowercase().contains(&query)
                || r.process.name.to_lowercase().contains(&query)
                || r.process.pid.to_string().contains(&query)
        };
        let mut rows = Vec::with_capacity(entries.len());
        if self.groups() {
            for group in entries.chunk_by(|a, b| a.process.group_key() == b.process.group_key()) {
                if group.iter().any(matches) {
                    rows.push(Row::from_entries(group, true));
                }
            }
        } else {
            for entry in entries.iter().filter(|r| matches(r)) {
                rows.push(Row::from_entries(std::slice::from_ref(entry), false));
            }
        }
        let baseline = &self.samples[0];
        for row in &mut rows {
            row.growth = row.scope.lookup(baseline).map(|old| row.usage.mb - old.mb);
        }
        rows.sort_unstable_by(|a, b| {
            let value = |r: &Row| match self.sort {
                Sort::Growth => r.growth,
                Sort::Usage(metric) => metric.value(r.usage),
                _ => None,
            };
            let order = match self.sort {
                Sort::Name => a.scope.name().cmp(b.scope.name()),
                Sort::Id => a.id.cmp(&b.id),
                Sort::Growth | Sort::Usage(_) => match (value(a), value(b)) {
                    (Some(x), Some(y)) => x.total_cmp(&y),
                    (Some(_), None) => return std::cmp::Ordering::Less,
                    (None, Some(_)) => return std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                },
            };
            let order = if self.descending {
                order.reverse()
            } else {
                order
            };
            order
                .then_with(|| a.scope.name().cmp(b.scope.name()))
                .then(a.scope.process.pid.cmp(&b.scope.process.pid))
        });
        self.max_mb = rows.iter().map(|r| r.usage.mb).fold(0., f32::max);
        self.rows = rows;
    }

    pub fn reset_list(&mut self, tx: &mut Tx) {
        self.rebuild();
        tx.scroll_to("processes", 0., 0.);
        tx.instant();
    }

    pub fn sort_by(&mut self, sort: Sort, tx: &mut Tx) {
        self.descending = if self.sort == sort {
            !self.descending
        } else {
            sort != Sort::Name
        };
        self.sort = sort;
        self.trend = match sort {
            Sort::Growth => Metric::Memory,
            Sort::Usage(m) => m,
            _ => self.trend,
        };
        self.reset_list(tx);
    }

    pub fn inspect(&mut self, scope: Scope, tx: &mut Tx) {
        self.stack.push(scope);
        self.search.clear();
        tx.blur();
        self.reset_list(tx);
    }

    pub fn back(&mut self, tx: &mut Tx) {
        self.stack.pop();
        self.search.clear();
        self.reset_list(tx);
    }

    pub fn key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        match &event.key {
            Key::Command('f') => tx.focus("search", false),
            Key::Escape if tx.text_focused() || !self.search.text.is_empty() => {
                tx.blur();
                self.search.clear();
                self.reset_list(tx);
            }
            Key::Escape if self.selected.is_some() => self.toggle_live(),
            Key::Escape if !self.stack.is_empty() => self.back(tx),
            Key::Left | Key::Right if !tx.text_focused() && !self.samples.is_empty() => {
                self.step(if event.key == Key::Left { -1 } else { 1 });
            }
            Key::Text(t) if t == " " && !tx.text_focused() && tx.focused().is_none() => {
                self.toggle_live()
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn returning_to_a_live_window_catches_up_without_moving_a_paused_cursor() {
        let mut state = fixture();
        let mut tx = Tx::default();
        state.visibility(false, &mut tx);
        {
            let mut feed = state.feed.lock().unwrap();
            assert!(feed.hidden);
            assert!(!feed.record(Ok(Sample {
                time: 6000,
                ..Default::default()
            })));
        }
        assert!(state.samples.is_empty());
        state.visibility(true, &mut tx);
        assert_eq!(state.current().unwrap().time, 6000);
        state.select_sample(1);
        state.visibility(false, &mut tx);
        state.visibility(true, &mut tx);
        assert_eq!(state.current().unwrap().time, 2000);
        assert!(!state.feed.lock().unwrap().hidden);
    }

    #[test]
    fn background_updates_coalesce_without_skipping_history() {
        let mut state = fixture();
        let mut tx = Tx::default();
        state.focus(false, &mut tx);
        for time in 6..=9 {
            let notify = state.feed.lock().unwrap().record(Ok(Sample {
                time: time * 1000,
                ..Default::default()
            }));
            assert_eq!(notify, time == 8);
        }
        state.focus(true, &mut tx);
        assert_eq!(state.samples.len(), 9);
        assert!(state.feed.lock().unwrap().record(Err("unavailable")));
        assert!(state.poll(0., &mut tx));
        assert_eq!(state.error, Some("unavailable"));
    }

    fn fixture() -> State {
        let mut state = State::new();
        for second in 0..=4 {
            let mut sample = Sample {
                time: (second + 1) * 1_000,
                ..Default::default()
            };
            sample.system.watts = (second != 0).then_some(10. * second as f32);
            sample.system.app_power = true;
            sample.system.battery = crate::model::Battery::new(
                50.,
                crate::model::BatteryState::Discharging,
                Some(20.),
                Some((30., 60.)),
            );
            for (pid, name, mb, gpu) in [
                (1, "App", 50., None),
                (2, "App", 10., Some(0.)),
                (3, "Tool", 45., Some(12.)),
            ] {
                if second < 2 && pid == 3 {
                    continue;
                }
                sample.readings.push(Arc::new(Reading {
                    process: Arc::new(Process::new(pid, 1, name.to_string(), "")),
                    usage: Usage {
                        mb,
                        cpu: Some(5.),
                        cpu_watts: (second != 0).then_some(second as f32 * pid as f32),
                        gpu,
                    },
                }));
            }
            state.feed.lock().unwrap().history.push(sample);
        }
        state.refresh(None);
        state
    }

    #[test]
    fn power_chart_tracks_app_energy_separately_from_system_history() {
        let mut state = fixture();
        assert_eq!(
            Metric::Power.reading(state.current().unwrap(), None),
            Some(40.)
        );
        state.stack.push(state.rows[0].scope.clone());
        state.rebuild();
        let series = crate::charts::Series::new(&state, Metric::Power, state.stack.last());
        assert_eq!(series.peak, Some(12.));
        assert_eq!(series.mean, Some(7.5));
        let mut rt = Runtime::new(state, crate::ui::view, (800., 530.), Env::new(true, 1.));
        rt.frame(0.);
        let [left, _, width, _] = rt.presented("card-Power").unwrap().0;
        assert!(left + width <= 800. && width > 175.);
        let (x, y) = rt.find("chart-Power").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        let watts = |s: &State| Metric::Power.reading(s.current().unwrap(), s.stack.last());
        assert_eq!(watts(&rt.state), Some(6.));
        rt.state.select_sample(0);
        assert_eq!(watts(&rt.state), None);
        rt.state.toggle_live();
        assert_eq!(watts(&rt.state), Some(12.));
    }

    #[test]
    fn scrub_changes_the_entire_table_and_live_restores_it() {
        let mut s = fixture();
        assert_eq!(s.rows.len(), 2);
        assert_eq!(s.rows[0].usage.mb, 60.);
        assert_eq!(s.rows[0].usage.cpu, Some(10.));
        assert_eq!(s.rows[0].usage.gpu, Some(0.));
        s.scrub(0.2);
        assert_eq!(s.current().unwrap().time, 2_000);
        assert_eq!(s.rows.len(), 1);
        s.toggle_live();
        assert_eq!(s.rows.len(), 2);
        s.search = TextEdit::new("2");
        s.rebuild();
        assert_eq!(s.rows[0].usage.mb, 60.);
        s.grouped = false;
        s.rebuild();
        assert_eq!(s.rows.len(), 1);
        assert_eq!(s.rows[0].usage.mb, 10.);
    }

    #[test]
    fn full_hour_scrubs_across_both_resolutions_and_tracks_growth() {
        let mut state = State::new();
        state.seconds = 3600;
        state.sort = Sort::Growth;
        let processes: Vec<_> = (1..=20)
            .map(|i| Arc::new(Process::new(i, 1, format!("Task {i:02}"), "")))
            .collect();
        let mut feed = state.feed.lock().unwrap();
        for second in 0..=3600 {
            let mut sample = Sample {
                time: second * 1000,
                ..Default::default()
            };
            let t = second as f32;
            sample.system.watts = Some(24. + 12. * (t / 41.).sin());
            sample.system.usage = Usage {
                mb: 8192. + t + 200. * (t / 35.).sin(),
                cpu: Some(30. + 19. * (t / 22.).cos()),
                cpu_watts: None,
                gpu: Some((t / 50.).sin().abs() * 90.),
            };
            for p in &processes {
                if p.pid == 20 && second < 2000 {
                    continue;
                }
                sample.readings.push(Arc::new(Reading {
                    process: p.clone(),
                    usage: Usage {
                        mb: 100. + t * (p.pid - 5) as f32 / 200.,
                        cpu: sample.system.usage.cpu,
                        cpu_watts: None,
                        gpu: sample.system.usage.gpu,
                    },
                }));
            }
            feed.history.push(sample);
        }
        drop(feed);
        state.refresh(None);
        assert_eq!(state.rows[0].growth, Some(252.));
        assert_eq!(state.rows.last().unwrap().growth, None);
        state.scrub(0.5);
        assert_eq!(state.rows.len(), 19);
        assert_eq!(state.rows[0].growth, Some(126.));
        let mut rt = Runtime::new(state, crate::ui::view, (800., 530.), Env::new(true, 1.));
        rt.frame(0.);
        let (x, y) = rt.find("chart-Memory").unwrap();
        rt.pointer_down(x, y);
        let width = rt.presented("chart-Memory").unwrap().0[2];
        rt.pointer_move(x + (width - 10.) * 0.48, y);
        rt.pointer_up(x + (width - 10.) * 0.48, y);
        rt.frame(0.016);
        assert!(rt.state.current().unwrap().time.abs_diff(3_528_000) < 2_000);
        assert_eq!(rt.state.rows.len(), 20);
        #[cfg(feature = "tooling")]
        if let Some(path) = std::env::var_os("WIMR_TEST_SNAPSHOT") {
            use rune::render::cpu_boot::{self, Scene, Target};
            let core = rt.core();
            let mut pixels = vec![0; 800 * 530 * 4];
            let scene = Scene::new(
                &core.instances,
                &core.text.atlas,
                &core.images,
                (800, 530),
                [0.; 4],
            )
            .srgb_blend(core.srgb_blend())
            .spatial_nodes(core.spatial_nodes())
            .fade_stops(core.fade_stops());
            cpu_boot::paint(&scene, &mut Target::new(&mut pixels, 800, 530), 1).unwrap();
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            rune::render::write_png(path.as_ref(), 800, 530, &pixels).unwrap();
        }
    }

    #[test]
    fn titlebar_leaves_space_after_native_window_controls() {
        let mut rt = Runtime::new(
            fixture(),
            crate::ui::view,
            (800., 530.),
            Env::new(false, 2.),
        );
        let mut insets = rt.chrome_insets();
        rt.frame(0.);
        assert_eq!(rt.presented("logo").unwrap().0, [16., 14., 30., 30.]);
        insets.leading = 80.;
        rt.set_chrome_insets(insets);
        rt.frame(0.016);
        assert_eq!(rt.presented("logo").unwrap().0, [96., 14., 30., 30.]);
        let top = rt.presented("processes").unwrap().0[1];
        rt.pointer_down(100., top + 20.);
        rt.pointer_up(100., top + 20.);
        rt.frame(0.016);
        assert_eq!(rt.presented("back").unwrap().0[0], 96.);
        insets.leading = 0.;
        rt.set_chrome_insets(insets);
        rt.frame(0.016);
        assert_eq!(rt.presented("back").unwrap().0[0], 16.);
    }

    #[test]
    fn timeline_thumb_drags_and_steps_in_both_appearances() {
        for dark in [true, false] {
            let mut rt = Runtime::new(fixture(), crate::ui::view, (800., 530.), Env::new(dark, 2.));
            rt.frame(0.);
            let [x, y, w, h] = rt.presented("timeline").unwrap().0;
            rt.pointer_down(x + w - 8., y + h / 2.);
            rt.pointer_move(x + w / 2., y + h / 2.);
            rt.pointer_up(x + w / 2., y + h / 2.);
            rt.frame(0.016);
            assert_eq!(rt.state.selected, Some(2));
            rt.state.step(-1);
            assert_eq!(rt.state.selected, Some(1));
            rt.state.step(12);
            assert_eq!(rt.state.selected, Some(4));
            rt.state.toggle_live();
            assert!(rt.state.selected.is_none());
        }
    }

    #[test]
    fn rune_controls_drive_history_sort_search_and_drill_down() {
        let mut rt = Runtime::new(
            fixture(),
            crate::ui::view,
            (1080., 760.),
            Env::new(true, 2.),
        );
        rt.frame(0.);
        fn tap(rt: &mut Runtime<State>, key: &str) {
            let (x, y) = rt
                .find(key)
                .unwrap_or_else(|| panic!("missing control: {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
        }
        tap(&mut rt, "range-1h");
        assert_eq!(rt.state.seconds, 3600);
        tap(&mut rt, "chart-CPU");
        assert_eq!(rt.state.selected, Some(2));
        tap(&mut rt, "live");
        assert!(rt.state.selected.is_none());
        tap(&mut rt, "sort-GPU");
        assert_eq!(rt.state.rows[0].scope.name(), "Tool");
        tap(&mut rt, "By PID");
        assert_eq!(rt.state.rows.len(), 3);
        tap(&mut rt, "sort-CPU W");
        assert_eq!(rt.state.trend, Metric::Power);
        assert_eq!(rt.state.rows[0].usage.cpu_watts, Some(12.));
        tap(&mut rt, "sort-GPU");
        tap(&mut rt, "search");
        rt.key(KeyEvent {
            key: Key::Text("app".into()),
            mods: Default::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.rows.len(), 2);
        tap(&mut rt, "clear");
        tap(&mut rt, "Grouped");
        let (x, y) = rt.find("processes").unwrap();
        let top = rt.presented("processes").unwrap().0[1];
        assert!(y > top);
        rt.pointer_down(x, top + 20.);
        rt.pointer_up(x, top + 20.);
        rt.frame(0.016);
        assert_eq!(rt.state.stack.last().unwrap().name(), "Tool");
        assert_eq!(rt.state.rows.len(), 1);
        tap(&mut rt, "back");
        assert!(rt.state.stack.is_empty());
    }
}
