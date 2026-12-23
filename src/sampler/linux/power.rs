//! Cache sysfs paths once. A CPU package or discrete GPU is only part of the load.
use crate::model::{Battery, BatteryState, System};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub struct Sensor {
    meter: Option<PathBuf>,
    batteries: Vec<PathBuf>,
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

fn number(path: &Path) -> Option<f64> {
    read(path)?.parse::<i64>().ok().map(|n| n as f64)
}

fn entries(path: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
}

impl Sensor {
    fn meter(root: &Path) -> Option<PathBuf> {
        for device in entries(&root.join("hwmon")) {
            for label in entries(&device) {
                let Some(channel) = label
                    .file_name()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.strip_suffix("_label"))
                    .filter(|s| s.starts_with("power"))
                else {
                    continue;
                };
                if !read(&label).is_some_and(|s| {
                    matches!(
                        s.to_ascii_lowercase().as_str(),
                        "psys" | "system" | "system power" | "total system power"
                    )
                }) {
                    continue;
                }
                for kind in ["input", "average"] {
                    let path = device.join(format!("{channel}_{kind}"));
                    if number(&path).is_some() {
                        return Some(path);
                    }
                }
            }
        }
        None
    }

    pub fn discover(root: &Path) -> Self {
        let batteries = entries(&root.join("power_supply"))
            .filter(|p| {
                read(&p.join("type")).as_deref() == Some("Battery")
                    && read(&p.join("scope")).as_deref() != Some("Device")
            })
            .collect();
        Self {
            meter: Self::meter(root),
            batteries,
        }
    }

    pub fn sample(&self, system: &mut System) {
        system.watts = self
            .meter
            .as_deref()
            .and_then(number)
            .filter(|w| *w > 0.)
            .map(|w| (w / 1e6) as f32);
        system.details.battery_draw = self.meter.is_none() && !self.batteries.is_empty();
        if !self.batteries.is_empty() {
            self.battery(system);
        }
    }

    fn battery(&self, system: &mut System) {
        use BatteryState::*;
        let mut state = Full;
        let mut rate = Some(0.);
        let mut energy = Some((0., 0.));
        for path in &self.batteries {
            let direction = match read(&path.join("status")).as_deref() {
                Some("Discharging") => Discharging,
                Some("Charging") => Charging,
                Some("Full") => Full,
                Some("Not charging") => Idle,
                _ => return,
            };
            if matches!(direction, Charging | Discharging) {
                if matches!(state, Charging | Discharging) && state != direction {
                    return;
                }
                state = direction;
                let watts = number(&path.join("power_now"))
                    .map(|p| p.abs() / 1e6)
                    .or_else(|| {
                        Some(
                            number(&path.join("current_now"))?.abs()
                                * number(&path.join("voltage_now"))?
                                / 1e12,
                        )
                    });
                rate = rate.zip(watts).map(|(sum, w)| sum + w as f32);
            } else if state == Full {
                state = direction;
            }
            energy = energy
                .zip(capacity(path))
                .map(|((a, b), (now, full))| (a + now, b + full));
        }
        let mut watts = rate.filter(|w| *w > 0.);
        if state == Discharging {
            if system.details.battery_draw {
                system.watts = watts;
            }
            watts = watts.or(system.watts);
        }
        let percent = energy.map(|(now, full)| now * 100. / full).or_else(|| {
            if self.batteries.len() == 1 {
                number(&self.batteries[0].join("capacity")).map(|v| v as f32)
            } else {
                None
            }
        });
        system.battery = percent.and_then(|p| Battery::new(p, state, watts, energy));
    }
}

fn capacity(path: &Path) -> Option<(f32, f32)> {
    // Prefer µWh. Charge-only batteries expose µAh and µV instead.
    let (now, full, scale) = if let Some(full) = number(&path.join("energy_full")) {
        (number(&path.join("energy_now")), full, 1e-6)
    } else {
        (
            number(&path.join("charge_now")),
            number(&path.join("charge_full"))?,
            number(&path.join("voltage_now"))? * 1e-12,
        )
    };
    let now = now.or_else(|| Some(number(&path.join("capacity"))? * full / 100.))?;
    (now >= 0. && full > 0. && scale > 0.)
        .then_some(((now.min(full) * scale) as f32, (full * scale) as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(sensor: &Sensor) -> System {
        let mut s = System::default();
        sensor.sample(&mut s);
        s
    }

    #[test]
    fn prefer_system_watts_and_only_measure_discharging_system_batteries() {
        let root = std::env::temp_dir().join(format!("wimr-power-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let meter = root.join("hwmon/hwmon0");
        let battery = root.join("power_supply/BAT0");
        fs::create_dir_all(&meter).unwrap();
        fs::create_dir_all(&battery).unwrap();
        fs::write(meter.join("power1_label"), "Package\n").unwrap();
        fs::write(meter.join("power1_input"), "31500000\n").unwrap();
        fs::write(battery.join("type"), "Battery\n").unwrap();
        fs::write(battery.join("scope"), "Device\n").unwrap();
        fs::write(battery.join("status"), "Discharging\n").unwrap();
        fs::write(battery.join("power_now"), "14750000\n").unwrap();
        assert_eq!(sample(&Sensor::discover(&root)).watts, None);
        fs::write(battery.join("scope"), "System\n").unwrap();
        let sensor = Sensor::discover(&root);
        assert_eq!(sample(&sensor).watts, Some(14.75));
        fs::remove_file(battery.join("power_now")).unwrap();
        fs::write(battery.join("current_now"), "-1500000").unwrap();
        fs::write(battery.join("voltage_now"), "12000000").unwrap();
        fs::write(battery.join("charge_now"), "1500000").unwrap();
        fs::write(battery.join("charge_full"), "5000000").unwrap();
        let s = sample(&sensor);
        assert_eq!(s.watts, Some(18.));
        assert_eq!(s.battery.unwrap().minutes, Some(60));
        fs::write(battery.join("status"), "Charging\n").unwrap();
        assert_eq!(sample(&sensor).watts, None);
        assert_eq!(sample(&sensor).battery.unwrap().minutes, Some(140));
        fs::write(meter.join("power1_label"), "System Power\n").unwrap();
        fs::write(battery.join("energy_now"), "27000000").unwrap();
        fs::write(battery.join("energy_full"), "54000000").unwrap();
        let s = sample(&Sensor::discover(&root));
        assert_eq!(s.watts, Some(31.5));
        assert_eq!(s.battery.unwrap().minutes, Some(90));
        fs::remove_dir_all(root).unwrap();
    }
}
