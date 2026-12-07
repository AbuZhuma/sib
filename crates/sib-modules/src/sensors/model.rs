#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SensorKind {
    Cpu,
    Gpu,
    Memory,
    Disk,
    Psu,
    Chipset,
    Network,
    Board,
    Battery,
    Other,
}

impl SensorKind {
    pub const ALL: [SensorKind; 10] = [
        Self::Cpu,
        Self::Gpu,
        Self::Memory,
        Self::Disk,
        Self::Psu,
        Self::Chipset,
        Self::Network,
        Self::Board,
        Self::Battery,
        Self::Other,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Memory => "memory",
            Self::Disk => "disk",
            Self::Psu => "psu",
            Self::Chipset => "chipset",
            Self::Network => "network",
            Self::Board => "board",
            Self::Battery => "battery",
            Self::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Memory => "Memory",
            Self::Disk => "Disk",
            Self::Psu => "Power supply",
            Self::Chipset => "Chipset",
            Self::Network => "Network",
            Self::Board => "Board",
            Self::Battery => "Battery",
            Self::Other => "Other",
        }
    }

    /// Default (warm, hot) limits in °C when the sensor reports none of its own.
    fn default_limits(self) -> (f64, f64) {
        match self {
            Self::Cpu | Self::Gpu => (80.0, 90.0),
            Self::Memory => (75.0, 85.0),
            Self::Disk => (60.0, 70.0),
            Self::Psu | Self::Board => (60.0, 75.0),
            Self::Chipset | Self::Other => (75.0, 90.0),
            Self::Network => (85.0, 100.0),
            Self::Battery => (45.0, 55.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HeatLevel {
    Normal,
    Warm,
    Hot,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TemperatureReading {
    pub kind: SensorKind,
    /// The driver or source: `k10temp`, `nvme`, `ipmi`, `smart`, a thermal zone type.
    pub chip: String,
    /// What the reading belongs to: a socket, a disk, a chip. Readings with the same
    /// kind and group are one line in the summary.
    pub group: String,
    pub label: String,
    pub celsius: f64,
    pub high: Option<f64>,
    pub critical: Option<f64>,
}

impl TemperatureReading {
    pub fn limits(&self) -> (f64, f64) {
        let (warm, hot) = self.kind.default_limits();
        let hot = sane(self.critical).map_or(hot, |c| c.min(hot));
        let warm = sane(self.high).map_or(warm, |h| h.min(warm)).min(hot);
        (warm, hot)
    }

    pub fn level(&self) -> HeatLevel {
        let (warm, hot) = self.limits();
        if self.celsius >= hot {
            HeatLevel::Hot
        } else if self.celsius >= warm {
            HeatLevel::Warm
        } else {
            HeatLevel::Normal
        }
    }

    /// Share of the hot limit, 0..=100, for a bar.
    pub fn heat_pct(&self) -> f64 {
        let (_, hot) = self.limits();
        (self.celsius * 100.0 / hot).clamp(0.0, 100.0)
    }
}

fn sane(limit: Option<f64>) -> Option<f64> {
    limit.filter(|l| (30.0..150.0).contains(l))
}

#[derive(Debug, Clone, PartialEq)]
pub struct FanReading {
    pub chip: String,
    pub label: String,
    pub rpm: f64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SensorsSnapshot {
    pub temperatures: Vec<TemperatureReading>,
    pub fans: Vec<FanReading>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SensorGroup<'a> {
    pub kind: SensorKind,
    pub name: String,
    pub readings: Vec<&'a TemperatureReading>,
}

impl SensorGroup<'_> {
    /// The hottest reading relative to its own limits.
    pub fn hottest(&self) -> Option<&TemperatureReading> {
        self.readings.iter().copied().max_by(|a, b| {
            (a.level(), a.heat_pct())
                .partial_cmp(&(b.level(), b.heat_pct()))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    }

    pub fn max_celsius(&self) -> f64 {
        self.readings
            .iter()
            .map(|r| r.celsius)
            .fold(f64::MIN, f64::max)
    }

    pub fn level(&self) -> HeatLevel {
        self.hottest().map_or(HeatLevel::Normal, |r| r.level())
    }

    pub fn title(&self) -> String {
        if self.name.is_empty() {
            self.kind.label().to_owned()
        } else {
            format!("{} {}", self.kind.label(), self.name)
        }
    }
}

impl SensorsSnapshot {
    pub fn is_empty(&self) -> bool {
        self.temperatures.is_empty() && self.fans.is_empty()
    }

    /// Readings grouped by kind and group, in kind order, then by name.
    pub fn groups(&self) -> Vec<SensorGroup<'_>> {
        let mut groups: Vec<SensorGroup<'_>> = Vec::new();
        for reading in &self.temperatures {
            match groups
                .iter_mut()
                .find(|g| g.kind == reading.kind && g.name == reading.group)
            {
                Some(group) => group.readings.push(reading),
                None => groups.push(SensorGroup {
                    kind: reading.kind,
                    name: reading.group.clone(),
                    readings: vec![reading],
                }),
            }
        }
        groups.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| natural(&a.name, &b.name)));
        groups
    }

    pub fn max_for(&self, kind: SensorKind) -> Option<f64> {
        self.temperatures
            .iter()
            .filter(|r| r.kind == kind)
            .map(|r| r.celsius)
            .reduce(f64::max)
    }

    pub fn max(&self) -> Option<f64> {
        self.temperatures.iter().map(|r| r.celsius).reduce(f64::max)
    }
}

/// `sda` < `sdb` < `sdaa`, `nvme2` < `nvme10`.
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(
        kind: SensorKind,
        celsius: f64,
        high: Option<f64>,
        critical: Option<f64>,
    ) -> TemperatureReading {
        TemperatureReading {
            kind,
            chip: "test".to_owned(),
            group: String::new(),
            label: String::new(),
            celsius,
            high,
            critical,
        }
    }

    #[test]
    fn level_uses_defaults_without_limits() {
        assert_eq!(
            reading(SensorKind::Cpu, 50.0, None, None).level(),
            HeatLevel::Normal
        );
        assert_eq!(
            reading(SensorKind::Cpu, 85.0, None, None).level(),
            HeatLevel::Warm
        );
        assert_eq!(
            reading(SensorKind::Cpu, 95.0, None, None).level(),
            HeatLevel::Hot
        );
    }

    #[test]
    fn level_takes_lower_sensor_limits() {
        let nvme = reading(SensorKind::Disk, 66.0, Some(65.0), Some(68.0));
        assert_eq!(nvme.limits(), (60.0, 68.0));
        assert_eq!(nvme.level(), HeatLevel::Warm);
    }

    #[test]
    fn bogus_limits_are_ignored() {
        let r = reading(SensorKind::Board, 50.0, Some(0.0), Some(255.0));
        assert_eq!(r.limits(), (60.0, 75.0));
    }
}
