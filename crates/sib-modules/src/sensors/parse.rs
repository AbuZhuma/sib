use std::collections::BTreeSet;

use super::model::{FanReading, SensorKind, SensorsSnapshot, TemperatureReading};
use crate::common::sections::Sections;

const MILLIDEGREES: f64 = 1000.0;
const MIN_CELSIUS: f64 = 0.0;
const MAX_CELSIUS: f64 = 150.0;
const BMC_GROUP: &str = "BMC";

const CPU_CHIPS: [&str; 11] = [
    "coretemp",
    "k10temp",
    "k8temp",
    "zenpower",
    "via_cputemp",
    "cpu_thermal",
    "x86_pkg_temp",
    "tcpu",
    "soc_thermal",
    "cpu",
    "fam15h_power",
];
const GPU_CHIPS: [&str; 7] = ["amdgpu", "radeon", "nouveau", "i915", "xe", "gpu", "nvidia"];
const MEMORY_CHIPS: [&str; 3] = ["jc42", "spd5118", "ee1004"];
const DISK_CHIPS: [&str; 2] = ["nvme", "drivetemp"];
const PSU_CHIPS: [&str; 3] = ["corsairpsu", "psu", "pmbus"];
const CHIPSET_CHIPS: [&str; 1] = ["pch"];
const NETWORK_CHIPS: [&str; 16] = [
    "iwlwifi", "wifi", "mt79", "mt76", "ath1", "ath9", "r8169", "igb", "igc", "ixgbe", "i40e",
    "ice", "bnxt", "mlx", "atlantic", "tg3",
];
const BATTERY_CHIPS: [&str; 2] = ["bat", "battery"];
const BOARD_CHIPS: [&str; 15] = [
    "nct", "it87", "it86", "w83", "f71", "asus", "thinkpad", "dell", "hp", "acpitz", "sen",
    "gigabyte", "lm75", "lm78", "emc",
];
/// Thermal zones that are policy controls, not sensors.
const SKIP_ZONES: [&str; 1] = ["int3400"];

pub fn sensors_snapshot(raw: &str) -> SensorsSnapshot {
    let sections = Sections::parse(raw);
    let mut snapshot = SensorsSnapshot::default();
    hwmon(sections.get_or_empty("hwmon"), &mut snapshot);
    thermal(sections.get_or_empty("thermal"), &mut snapshot);
    nvidia(sections.get_or_empty("nvidia"), &mut snapshot);
    snapshot
}

/// Adds the output of the root part (IPMI and SMART) to a snapshot.
pub fn add_privileged(raw: &str, snapshot: &mut SensorsSnapshot) {
    let sections = Sections::parse(raw);
    ipmi(sections.get_or_empty("ipmi"), snapshot);
    smart(sections.get_or_empty("smart"), snapshot);
}

/// Renames groups of several sockets or cards to 1, 2, …; one socket has no number.
/// Readings a board or a BMC reports for the CPU keep the name of their source.
pub fn number_groups(snapshot: &mut SensorsSnapshot) {
    for kind in [SensorKind::Cpu, SensorKind::Gpu] {
        let own = |r: &TemperatureReading| r.kind == kind && classify_chip(&r.chip) == kind;
        let names: Vec<String> = snapshot
            .temperatures
            .iter()
            .filter(|r| own(r))
            .map(|r| r.group.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for reading in snapshot.temperatures.iter_mut().filter(|r| own(r)) {
            reading.group = match names.len() {
                1 => String::new(),
                _ => names
                    .iter()
                    .position(|n| *n == reading.group)
                    .map(|i| (i + 1).to_string())
                    .unwrap_or_default(),
            };
        }
    }
}

/// Disks that have no temperature from hwmon: `sda`, `nvme0n1`.
pub fn disks_without_temperature(raw_blocks: &str, snapshot: &SensorsSnapshot) -> Vec<String> {
    let known: BTreeSet<&str> = snapshot
        .temperatures
        .iter()
        .filter(|r| r.kind == SensorKind::Disk)
        .map(|r| r.group.as_str())
        .collect();
    raw_blocks
        .split_whitespace()
        .filter(|name| is_physical_disk(name))
        .filter(|name| !known.contains(disk_group(name).as_str()))
        .map(str::to_owned)
        .collect()
}

fn is_physical_disk(name: &str) -> bool {
    let sata = name
        .strip_prefix("sd")
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_lowercase()));
    let nvme = name.starts_with("nvme")
        && name.ends_with("n1")
        && name.chars().all(|c| c.is_ascii_alphanumeric());
    sata || nvme
}

/// `nvme0n1` and the hwmon device `nvme0` are the same disk.
fn disk_group(name: &str) -> String {
    match name
        .strip_prefix("nvme")
        .and_then(|rest| rest.split_once('n'))
    {
        Some((controller, _)) => format!("nvme{controller}"),
        None => name.to_owned(),
    }
}

fn hwmon(raw: &str, snapshot: &mut SensorsSnapshot) {
    for line in raw.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [chip, device, sensor, label, value, high, critical] = fields[..] else {
            continue;
        };
        let Ok(value) = value.trim().parse::<f64>() else {
            continue;
        };
        let label = if label.trim().is_empty() {
            sensor.trim()
        } else {
            label.trim()
        };
        if sensor.starts_with("fan") {
            if value > 0.0 {
                snapshot.fans.push(FanReading {
                    chip: chip.to_owned(),
                    label: label.to_owned(),
                    rpm: value,
                });
            }
            continue;
        }
        let celsius = value / MILLIDEGREES;
        if !plausible(celsius) {
            continue;
        }
        let kind = classify(chip, label);
        snapshot.temperatures.push(TemperatureReading {
            kind,
            chip: chip.to_owned(),
            group: hwmon_group(kind, chip, device),
            label: label.to_owned(),
            celsius,
            high: millidegrees(high),
            critical: millidegrees(critical),
        });
    }
}

fn hwmon_group(kind: SensorKind, chip: &str, device: &str) -> String {
    if classify_chip(chip) != kind {
        return chip.to_owned();
    }
    match kind {
        SensorKind::Cpu | SensorKind::Gpu => device.to_owned(),
        SensorKind::Disk => disk_group(device),
        SensorKind::Memory | SensorKind::Board | SensorKind::Other => String::new(),
        _ => chip.to_owned(),
    }
}

fn millidegrees(raw: &str) -> Option<f64> {
    raw.trim()
        .parse::<f64>()
        .ok()
        .map(|v| v / MILLIDEGREES)
        .filter(|c| plausible(*c))
}

fn plausible(celsius: f64) -> bool {
    celsius > MIN_CELSIUS && celsius < MAX_CELSIUS
}

fn thermal(raw: &str, snapshot: &mut SensorsSnapshot) {
    let hwmon_chips: BTreeSet<String> = snapshot
        .temperatures
        .iter()
        .map(|r| normalize(&r.chip))
        .collect();
    let has_cpu = snapshot
        .temperatures
        .iter()
        .any(|r| r.kind == SensorKind::Cpu);
    for line in raw.lines() {
        let Some((zone, value)) = line.split_once('\t') else {
            continue;
        };
        let zone = zone.trim();
        let name = normalize(zone);
        if hwmon_chips.contains(&name) || SKIP_ZONES.iter().any(|s| name.starts_with(s)) {
            continue;
        }
        let Ok(value) = value.trim().parse::<f64>() else {
            continue;
        };
        let celsius = value / MILLIDEGREES;
        if !plausible(celsius) {
            continue;
        }
        let kind = classify(zone, zone);
        if kind == SensorKind::Cpu && has_cpu {
            continue;
        }
        snapshot.temperatures.push(TemperatureReading {
            kind,
            chip: zone.to_owned(),
            group: match kind {
                SensorKind::Chipset | SensorKind::Network | SensorKind::Battery => zone.to_owned(),
                _ => String::new(),
            },
            label: zone.to_owned(),
            celsius,
            high: None,
            critical: None,
        });
    }
}

fn nvidia(raw: &str, snapshot: &mut SensorsSnapshot) {
    for line in raw.lines() {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        let [index, name, temperature] = fields[..] else {
            continue;
        };
        let Ok(celsius) = temperature.parse::<f64>() else {
            continue;
        };
        if !plausible(celsius) {
            continue;
        }
        snapshot.temperatures.push(TemperatureReading {
            kind: SensorKind::Gpu,
            chip: "nvidia".to_owned(),
            group: format!("nvidia{index}"),
            label: name.to_owned(),
            celsius,
            high: None,
            critical: None,
        });
    }
}

/// Lines of `ipmitool sdr type Temperature` and `sdr type Fan`:
/// `CPU1 Temp | 01h | ok | 3.1 | 45 degrees C`, `FAN1 | 30h | ok | 29.1 | 4200 RPM`.
fn ipmi(raw: &str, snapshot: &mut SensorsSnapshot) {
    for line in raw.lines() {
        let fields: Vec<&str> = line.split(['|', ',']).map(str::trim).collect();
        let Some(name) = fields.first().filter(|n| !n.is_empty()) else {
            continue;
        };
        if let Some(celsius) = reading_with_unit(&fields, "degrees C") {
            if !plausible(celsius) {
                continue;
            }
            let kind = match classify_label(name) {
                Some(kind) => kind,
                None => SensorKind::Board,
            };
            let group = match kind {
                SensorKind::Psu | SensorKind::Disk | SensorKind::Gpu => strip_temp_suffix(name),
                SensorKind::Board | SensorKind::Other => String::new(),
                _ => BMC_GROUP.to_owned(),
            };
            snapshot.temperatures.push(TemperatureReading {
                kind,
                chip: "ipmi".to_owned(),
                group,
                label: (*name).to_owned(),
                celsius,
                high: None,
                critical: None,
            });
        } else if let Some(rpm) = reading_with_unit(&fields, "RPM")
            && rpm > 0.0
        {
            snapshot.fans.push(FanReading {
                chip: "ipmi".to_owned(),
                label: (*name).to_owned(),
                rpm,
            });
        }
    }
}

fn reading_with_unit(fields: &[&str], unit: &str) -> Option<f64> {
    fields
        .iter()
        .skip(1)
        .find_map(|f| f.strip_suffix(unit))
        .and_then(|v| v.trim().parse().ok())
}

fn strip_temp_suffix(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    for suffix in [" temperature", " temp"] {
        if lower.ends_with(suffix) {
            return name[..name.len() - suffix.len()].trim().to_owned();
        }
    }
    name.to_owned()
}

/// Lines `sda\t36` from smartctl.
fn smart(raw: &str, snapshot: &mut SensorsSnapshot) {
    for line in raw.lines() {
        let Some((disk, value)) = line.split_once('\t') else {
            continue;
        };
        let Ok(celsius) = value.trim().parse::<f64>() else {
            continue;
        };
        if !plausible(celsius) {
            continue;
        }
        let disk = disk.trim();
        snapshot.temperatures.push(TemperatureReading {
            kind: SensorKind::Disk,
            chip: "smart".to_owned(),
            group: disk_group(disk),
            label: disk.to_owned(),
            celsius,
            high: None,
            critical: None,
        });
    }
}

fn normalize(name: &str) -> String {
    name.trim().to_ascii_lowercase().replace('-', "_")
}

fn classify(chip: &str, label: &str) -> SensorKind {
    let kind = classify_chip(chip);
    if matches!(kind, SensorKind::Board | SensorKind::Other) {
        return classify_label(label).unwrap_or(kind);
    }
    kind
}

fn classify_chip(chip: &str) -> SensorKind {
    let chip = normalize(chip);
    let starts = |list: &[&str]| list.iter().any(|p| chip.starts_with(p));
    if starts(&CPU_CHIPS) {
        SensorKind::Cpu
    } else if starts(&GPU_CHIPS) {
        SensorKind::Gpu
    } else if starts(&MEMORY_CHIPS) {
        SensorKind::Memory
    } else if starts(&DISK_CHIPS) {
        SensorKind::Disk
    } else if starts(&PSU_CHIPS) || chip.contains("psu") {
        SensorKind::Psu
    } else if starts(&CHIPSET_CHIPS) {
        SensorKind::Chipset
    } else if starts(&NETWORK_CHIPS) || chip.contains("wifi") {
        SensorKind::Network
    } else if starts(&BATTERY_CHIPS) {
        SensorKind::Battery
    } else if starts(&BOARD_CHIPS) {
        SensorKind::Board
    } else {
        SensorKind::Other
    }
}

/// Reads the kind from a label: `CPUTIN`, `PECI Agent 0`, `DIMM A1 Temp`, `PS1 Temp`.
fn classify_label(label: &str) -> Option<SensorKind> {
    let lower = label.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
        .filter(|w| !w.is_empty())
        .collect();
    let any = |test: &dyn Fn(&str) -> bool| words.iter().any(|w| test(w));
    let is_ps = |w: &str| {
        w.strip_prefix("psu")
            .or_else(|| w.strip_prefix("ps"))
            .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
    };
    if any(&|w| {
        w.starts_with("cpu")
            || w.starts_with("peci")
            || w.starts_with("tctl")
            || w.starts_with("tccd")
            || w.starts_with("tdie")
            || w.starts_with("soc")
    }) {
        Some(SensorKind::Cpu)
    } else if any(&|w| {
        w.starts_with("dimm") || w == "mem" || w.starts_with("memory") || w.starts_with("ddr")
    }) {
        Some(SensorKind::Memory)
    } else if any(&is_ps) || lower.contains("power supply") || lower.contains("pwr supply") {
        Some(SensorKind::Psu)
    } else if any(&|w| w.starts_with("pch") || w.starts_with("chipset")) {
        Some(SensorKind::Chipset)
    } else if any(&|w| {
        w.starts_with("nvme")
            || w.starts_with("hdd")
            || w.starts_with("ssd")
            || w.starts_with("drive")
            || w.starts_with("disk")
            || w == "m.2"
    }) {
        Some(SensorKind::Disk)
    } else if any(&|w| w.starts_with("gpu")) {
        Some(SensorKind::Gpu)
    } else if any(&|w| w.starts_with("nic") || w == "lan" || w.starts_with("ocp")) {
        Some(SensorKind::Network)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: &str = include_str!("../../fixtures/sensors/laptop.txt");
    const SERVER: &str = include_str!("../../fixtures/sensors/server.txt");
    const SERVER_ROOT: &str = include_str!("../../fixtures/sensors/server_root.txt");

    fn group_titles(snapshot: &SensorsSnapshot) -> Vec<String> {
        snapshot.groups().iter().map(|g| g.title()).collect()
    }

    #[test]
    fn laptop_has_cpu_disk_board_and_network() {
        let mut snapshot = sensors_snapshot(LAPTOP);
        number_groups(&mut snapshot);
        assert_eq!(
            group_titles(&snapshot),
            [
                "CPU",
                "CPU thinkpad",
                "Disk nvme0",
                "Network iwlwifi_1",
                "Board"
            ]
        );
        assert_eq!(snapshot.max_for(SensorKind::Cpu), Some(56.0));
        assert_eq!(snapshot.fans.len(), 1);
        let nvme = snapshot
            .temperatures
            .iter()
            .find(|r| r.label == "Composite")
            .expect("nvme");
        assert_eq!(nvme.critical, Some(87.85));
    }

    #[test]
    fn thermal_cpu_zones_are_dropped_when_hwmon_has_cpu() {
        let snapshot = sensors_snapshot(LAPTOP);
        assert!(
            !snapshot
                .temperatures
                .iter()
                .any(|r| r.chip == "x86_pkg_temp")
        );
        assert!(
            !snapshot
                .temperatures
                .iter()
                .any(|r| r.chip.starts_with("INT3400"))
        );
    }

    #[test]
    fn server_has_two_sockets_dimms_and_psus() {
        let mut snapshot = sensors_snapshot(SERVER);
        add_privileged(SERVER_ROOT, &mut snapshot);
        number_groups(&mut snapshot);
        assert_eq!(
            group_titles(&snapshot),
            [
                "CPU 1",
                "CPU 2",
                "CPU BMC",
                "Memory",
                "Memory BMC",
                "Disk sda",
                "Disk nvme0",
                "Power supply PS1",
                "Power supply PS2",
                "Network BMC",
                "Network mlx5",
                "Board",
            ]
        );
        assert_eq!(snapshot.max_for(SensorKind::Psu), Some(41.0));
        assert_eq!(snapshot.fans.len(), 3);
    }

    #[test]
    fn disks_without_temperature_skip_known_and_virtual() {
        let snapshot = sensors_snapshot(SERVER);
        assert_eq!(
            disks_without_temperature("loop0 nvme0n1 sda sdb dm-0 zram0", &snapshot),
            ["sda", "sdb"]
        );
    }

    #[test]
    fn label_classification() {
        assert_eq!(classify("nct6798", "CPUTIN"), SensorKind::Cpu);
        assert_eq!(classify("nct6798", "SYSTIN"), SensorKind::Board);
        assert_eq!(classify_label("PSU2 Temp"), Some(SensorKind::Psu));
        assert_eq!(classify_label("Planar Temp"), None);
        assert_eq!(classify_label("DIMM A1"), Some(SensorKind::Memory));
    }
}
