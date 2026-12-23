//! Fixed, synthetic readings for Rune's screenshot scenes. No live sampling.
use super::{Machine, Process, Reading, Sort, State, Usage};
use crate::model::{Battery, BatteryState, PlatformStats, Sample, System};
use std::sync::Arc;

pub fn overview(s: &mut State) {
    s.machine = Machine {
        #[cfg(target_os = "macos")]
        chip: "Apple M4 Pro".into(),
        #[cfg(target_os = "linux")]
        chip: "AMD Ryzen 9 7900X".into(),
        cores: if cfg!(target_os = "linux") { 24 } else { 14 },
        memory_mb: 48. * 1024.,
    };
    // AppKit resolves the icons from the same bundle paths as in the live view.
    #[cfg(target_os = "macos")]
    let apps = [
        ("/Applications/Google Chrome", 9, 5100., 63., 15.),
        ("/Applications/Xcode", 5, 3600., 175., 2.),
        ("/System/Applications/Photos", 1, 2180., 22., 11.),
        ("/System/Applications/Maps", 1, 1560., 8., 7.),
        ("/System/Applications/Mail", 1, 980., 3., 0.),
        ("/System/Applications/Music", 1, 730., 5., 1.),
        ("/System/Applications/Messages", 1, 560., 1., 0.),
        ("/System/Library/CoreServices/Finder", 1, 430., 2., 0.),
        ("/System/Applications/Notes", 1, 350., 1., 0.),
        ("/System/Applications/Utilities/Terminal", 1, 240., 3., 0.),
    ];
    #[cfg(target_os = "linux")]
    let apps = [
        ("firefox", 9, 5100., 63., 15.),
        ("rustc", 5, 3600., 175., 2.),
        ("blender", 1, 2180., 22., 11.),
        ("code", 1, 1560., 8., 7.),
        ("thunderbird", 1, 980., 3., 0.),
        ("vlc", 1, 730., 5., 1.),
        ("gnome-shell", 1, 560., 1., 0.),
        ("nautilus", 1, 430., 2., 0.),
        ("obs", 1, 350., 1., 0.),
        ("kitty", 1, 240., 3., 0.),
    ];
    let mut processes = Vec::new();
    for (i, (bundle, count, mb, cpu, gpu)) in apps.into_iter().enumerate() {
        let app = bundle.rsplit('/').next().unwrap();
        for j in 0..count {
            #[cfg(target_os = "macos")]
            let name = match (app, j) {
                (_, 0) => app.to_owned(),
                ("Google Chrome", 1) => "Google Chrome Helper (GPU)".into(),
                ("Google Chrome", 2) => "Google Chrome Helper".into(),
                ("Google Chrome", _) => "Google Chrome Helper (Renderer)".into(),
                _ => "SourceKitService".into(),
            };
            let pid = 2130 + i as i32 * 127 + j * 13;
            #[cfg(target_os = "macos")]
            let p = Process::new(pid, 1, name, &format!("{bundle}.app/Contents/MacOS/{app}"));
            #[cfg(target_os = "linux")]
            let p = Process::new(pid, 1, app.into(), "");
            let weight = (count - j) as f32 * 2. / (count * (count + 1)) as f32;
            let growing = i == 0 && j == 3;
            processes.push((Arc::new(p), weight, mb, cpu, gpu, growing));
        }
    }
    processes.sort_by(|(a, ..), (b, ..)| (a.group_key(), a.pid).cmp(&(b.group_key(), b.pid)));
    let mut feed = s.feed.lock().unwrap();
    for second in 0..=60 {
        let t = second as f32;
        let pulse = |at: f32, width: f32| (-((t - at) / width).powi(2)).exp();
        let burst = pulse(39., 3.5);
        let build = pulse(14., 4.) + 0.7 * pulse(51., 3.);
        let mut readings = Vec::new();
        for (p, weight, mb, cpu, gpu, growing) in &processes {
            let phase = p.pid as f32 * 0.37;
            let wave = (t / 4. + phase).sin() + 0.4 * (t * 1.13 + phase).cos();
            let load = 1. + 0.35 * wave;
            let growth = if *growing {
                870. * (t / 38.).min(1.)
            } else {
                0.
            };
            let usage = Usage {
                cpu_watts: cfg!(target_os = "macos").then_some(
                    0.034 * cpu * weight * load + if *growing { 4.2 * burst } else { 0. },
                ),
                mb: mb * weight * (1. + 0.035 * wave) + growth,
                cpu: Some(cpu * weight * load + if *growing { 95. * burst } else { 0. }),
                gpu: Some(gpu * weight * load + if *growing { 39. * burst } else { 0. }),
            };
            readings.push(Arc::new(Reading {
                process: p.clone(),
                usage,
            }));
        }
        let jitter = 2. * (t * 1.8).sin() + 1.1 * (t * 3.2).cos();
        let cpu = 25. + 24. * build + 18. * burst + 4. * (t / 3.).sin() + jitter;
        let gpu = 32. + 46. * burst + 19. * pulse(23., 5.) + 8. * (t / 2.5).sin() + jitter;
        let mb = 25700. + 22. * t + 540. * build + 380. * burst + 43. * jitter;
        feed.history.push(Sample {
            time: (10 * 3600 + 40 * 60 + second) * 1000,
            system: System {
                usage: Usage {
                    cpu_watts: None,
                    mb,
                    cpu: Some(cpu),
                    gpu: Some(gpu),
                },
                user: Some(cpu * 0.8),
                app_power: cfg!(target_os = "macos"),
                battery: Battery::new(
                    72.,
                    BatteryState::Discharging,
                    Some(29. + 8. * burst),
                    Some((54., 75.)),
                ),
                watts: Some(7.5 + 0.53 * cpu + 0.29 * gpu + 1.6 * (t / 4.).cos()),
                system: Some(cpu * 0.2),
                swap: Some(0.),
                #[cfg(target_os = "macos")]
                details: PlatformStats {
                    gpu_cores: Some(20),
                    renderer: Some(gpu * 0.92),
                    tiler: Some(gpu * 0.21),
                    wired: 4750.,
                    compressed: 2130.,
                    pressure: Some(1),
                },
                #[cfg(target_os = "linux")]
                details: PlatformStats {
                    available: s.machine.memory_mb - mb,
                    battery_draw: false,
                    cached: 8150.,
                    stall: Some(0.),
                    gpu_source: Some("DRM"),
                    vram_used: Some(4300.),
                    vram_total: Some(8192.),
                },
            },
            readings,
            inaccessible: 0,
        });
    }
    drop(feed);
    s.refresh(None);
}

pub fn history(s: &mut State) {
    overview(s);
    s.stack.push(s.rows[0].scope.clone());
    s.sort = Sort::Growth;
    s.select_sample(39);
}
