//! Cache sysfs paths once. A CPU package or discrete GPU is only part of the load.
use std::{
    fs,
    path::{Path, PathBuf},
};

pub enum Sensor {
    System(PathBuf),
    Batteries(Vec<PathBuf>),
    Unavailable,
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
    pub fn discover(root: &Path) -> Self {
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
                        return Self::System(path);
                    }
                }
            }
        }
        let batteries: Vec<_> = entries(&root.join("power_supply"))
            .filter(|p| {
                read(&p.join("type")).as_deref() == Some("Battery")
                    && read(&p.join("scope")).as_deref() != Some("Device")
            })
            .collect();
        if batteries.is_empty() {
            Self::Unavailable
        } else {
            Self::Batteries(batteries)
        }
    }

    pub fn watts(&self) -> Option<f32> {
        let watts = match self {
            Self::Unavailable => return None,
            Self::System(path) => number(path)? / 1e6,
            Self::Batteries(paths) => {
                let mut total = 0.;
                for path in paths {
                    match read(&path.join("status"))?.as_str() {
                        "Discharging" => (),
                        "Full" | "Not charging" => continue,
                        _ => return None,
                    }
                    total += match number(&path.join("power_now")) {
                        Some(uw) => uw.abs() / 1e6,
                        None => {
                            number(&path.join("current_now"))?.abs()
                                * number(&path.join("voltage_now"))?
                                / 1e12
                        }
                    };
                }
                total
            }
        };
        (watts > 0.).then_some(watts as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(Sensor::discover(&root).watts(), None);
        fs::write(battery.join("scope"), "System\n").unwrap();
        let sensor = Sensor::discover(&root);
        assert_eq!(sensor.watts(), Some(14.75));
        fs::remove_file(battery.join("power_now")).unwrap();
        fs::write(battery.join("current_now"), "-1500000").unwrap();
        fs::write(battery.join("voltage_now"), "12000000").unwrap();
        assert_eq!(sensor.watts(), Some(18.));
        fs::write(battery.join("status"), "Charging\n").unwrap();
        assert_eq!(sensor.watts(), None);
        fs::write(meter.join("power1_label"), "System Power\n").unwrap();
        assert_eq!(Sensor::discover(&root).watts(), Some(31.5));
        fs::remove_dir_all(root).unwrap();
    }
}
