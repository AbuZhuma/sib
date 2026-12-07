mod model;
mod parse;

use async_trait::async_trait;
use sib_core::{
    Availability, CollectContext, Event, Module, ModuleError, ModuleId, ModuleSettings, Sample,
    Schedule, Severity, Snapshot, Transport,
};

pub use model::{
    FanReading, HeatLevel, SensorGroup, SensorKind, SensorsSnapshot, TemperatureReading,
};

use crate::common::root::exec_prefer_root;
use crate::common::{detect, sections};

pub const ID: ModuleId = ModuleId("sensors");
pub const KEY_MAX: &str = "sensors.max";

const SCRIPT_PARTS: [(&str, &str); 5] = [
    (
        "hwmon",
        "for h in /sys/class/hwmon/hwmon*; do n=$(cat $h/name); d=$(readlink -f $h/device); d=${d##*/}; b=$(ls $h/device/block | head -1); [ -n \"$b\" ] && d=$b; for f in $h/temp*_input $h/fan*_input; do [ -r \"$f\" ] || continue; v=$(cat $f) || continue; s=${f%_input}; printf '%s\\t%s\\t%s\\t%s\\t%s\\t%s\\t%s\\n' \"$n\" \"$d\" \"${s##*/}\" \"$(cat ${s}_label)\" \"$v\" \"$(cat ${s}_max)\" \"$(cat ${s}_crit)\"; done; done",
    ),
    (
        "thermal",
        "for t in /sys/class/thermal/thermal_zone*; do printf '%s\\t%s\\n' \"$(cat $t/type)\" \"$(cat $t/temp)\"; done",
    ),
    (
        "nvidia",
        "command -v nvidia-smi >/dev/null && nvidia-smi --query-gpu=index,name,temperature.gpu --format=csv,noheader,nounits",
    ),
    ("blocks", "ls /sys/block"),
    (
        "tools",
        "{ command -v ipmitool; command -v smartctl; ls -d /dev/ipmi0 /dev/ipmi/0 /dev/ipmidev/0; }",
    ),
];

const IPMI_SCRIPT: &str =
    "{ timeout 20 ipmitool sdr type Temperature; timeout 20 ipmitool sdr type Fan; }";
const SMART_AWK: &str = "/Temperature_Celsius|Airflow_Temperature_Cel/ {print $10; exit} /Current Drive Temperature:/ {print $4; exit} /^Temperature:/ {print $2; exit}";

pub struct SensorsModule;

#[async_trait]
impl Module for SensorsModule {
    fn id(&self) -> ModuleId {
        ID
    }

    fn title(&self) -> &'static str {
        "Sensors"
    }

    fn schedule(&self) -> Schedule {
        Schedule::Normal
    }

    async fn detect(
        &self,
        transport: &dyn Transport,
        _settings: &ModuleSettings,
    ) -> Result<Availability, ModuleError> {
        detect::require(
            transport,
            "ls /sys/class/hwmon/hwmon*/temp*_input /sys/class/thermal/thermal_zone*/temp /dev/ipmi0 /dev/ipmi/0 /dev/ipmidev/0 2>/dev/null | grep -q . || command -v nvidia-smi",
            "no hardware sensors: no hwmon, thermal zones, IPMI or nvidia-smi",
        )
        .await
    }

    async fn collect(
        &self,
        transport: &dyn Transport,
        context: &CollectContext,
    ) -> Result<Snapshot, ModuleError> {
        let output = transport.exec(&sections::script(&SCRIPT_PARTS)).await?;
        let raw = sections::Sections::parse(&output.stdout);
        let mut snapshot = parse::sensors_snapshot(&output.stdout);
        let disks = parse::disks_without_temperature(raw.get_or_empty("blocks"), &snapshot);
        if let Some(script) = privileged_script(raw.get_or_empty("tools"), &disks) {
            let privileged = exec_prefer_root(transport, &script).await?;
            parse::add_privileged(&privileged.stdout, &mut snapshot);
        }
        parse::number_groups(&mut snapshot);
        let events = context
            .previous::<SensorsSnapshot>()
            .map(|(previous, _)| events_between(previous, &snapshot))
            .unwrap_or_default();
        let samples = samples(&snapshot);
        Ok(Snapshot::new(snapshot)
            .with_samples(samples)
            .with_events(events))
    }
}

/// IPMI (power supplies, inlet, DIMMs on servers) and SMART (SATA disks without
/// drivetemp) need root; they run only when the tools and devices are there.
fn privileged_script(tools: &str, disks: &[String]) -> Option<String> {
    let has = |name: &str| tools.lines().any(|l| l.trim().ends_with(name));
    let has_ipmi_device = tools.lines().any(|l| l.trim().starts_with("/dev/ipmi"));
    let mut parts: Vec<(&str, String)> = Vec::new();
    if has("/ipmitool") && has_ipmi_device {
        parts.push(("ipmi", IPMI_SCRIPT.to_owned()));
    }
    if has("/smartctl") && !disks.is_empty() {
        parts.push((
            "smart",
            format!(
                "for d in {}; do t=$(timeout 10 smartctl -n standby -A /dev/$d | awk '{SMART_AWK}'); [ -n \"$t\" ] && printf '%s\\t%s\\n' $d $t; done",
                disks.join(" ")
            ),
        ));
    }
    if parts.is_empty() {
        return None;
    }
    let parts: Vec<(&str, &str)> = parts.iter().map(|(n, c)| (*n, c.as_str())).collect();
    Some(sections::script(&parts))
}

pub fn kind_key(kind: SensorKind) -> String {
    format!("sensors.{}", kind.key())
}

fn samples(snapshot: &SensorsSnapshot) -> Vec<Sample> {
    let mut samples = Vec::new();
    if let Some(max) = snapshot.max() {
        samples.push(Sample::new(KEY_MAX, max));
    }
    for kind in SensorKind::ALL {
        if let Some(max) = snapshot.max_for(kind) {
            samples.push(Sample::new(kind_key(kind), max));
        }
    }
    samples
}

fn events_between(previous: &SensorsSnapshot, current: &SensorsSnapshot) -> Vec<Event> {
    let before = previous.groups();
    current
        .groups()
        .iter()
        .filter(|g| g.level() == HeatLevel::Hot)
        .filter(|g| {
            !before
                .iter()
                .any(|b| b.kind == g.kind && b.name == g.name && b.level() == HeatLevel::Hot)
        })
        .map(|g| {
            let detail = g
                .hottest()
                .map(|r| format!("{} {:.0}C", r.label, r.celsius))
                .unwrap_or_default();
            Event::new(
                ID,
                Severity::Warning,
                format!("{} is overheating: {detail}", g.title()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privileged_script_needs_tool_and_device() {
        assert_eq!(privileged_script("", &[]), None);
        assert_eq!(privileged_script("/usr/bin/ipmitool\n", &[]), None);
        let script = privileged_script("/usr/bin/ipmitool\n/dev/ipmi0\n", &[]).expect("ipmi");
        assert!(script.contains("ipmitool sdr type Temperature"));
        assert!(!script.contains("smartctl"));
        let script = privileged_script("/usr/sbin/smartctl\n", &["sda".to_owned()]).expect("smart");
        assert!(script.contains("for d in sda;"));
    }
}
