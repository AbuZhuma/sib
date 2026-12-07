use sib_modules::sensors::{self, SensorsSnapshot};

use crate::section::{DocContext, Section, SectionId};
use crate::write::{blank, field, heading, list, table};

pub struct SensorsSection;

fn snapshot<'a>(ctx: &'a DocContext<'_>) -> Option<&'a SensorsSnapshot> {
    ctx.server.data::<SensorsSnapshot>(sensors::ID)
}

fn rows(snapshot: &SensorsSnapshot) -> Vec<Vec<String>> {
    snapshot
        .groups()
        .iter()
        .filter_map(|group| {
            let hottest = group.hottest()?;
            let (warm, hot) = hottest.limits();
            Some(vec![
                group.title(),
                format!("{:.0}°C", hottest.celsius),
                hottest.label.clone(),
                group.readings.len().to_string(),
                format!("{warm:.0} / {hot:.0}°C"),
            ])
        })
        .collect()
}

fn fans(snapshot: &SensorsSnapshot) -> String {
    snapshot
        .fans
        .iter()
        .map(|f| format!("{} {:.0} rpm", f.label, f.rpm))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Section for SensorsSection {
    fn id(&self) -> SectionId {
        SectionId::Sensors
    }

    fn is_available(&self, ctx: &DocContext<'_>) -> bool {
        snapshot(ctx).is_some_and(|s| !s.temperatures.is_empty())
    }

    fn human(&self, out: &mut String, ctx: &DocContext<'_>) {
        let Some(snapshot) = snapshot(ctx) else {
            return;
        };
        heading(out, "Temperatures");
        table(
            out,
            &["Part", "Hottest", "Sensor", "Sensors", "Warm / hot"],
            &rows(snapshot),
        );
        if !snapshot.fans.is_empty() {
            field(out, "Fans", fans(snapshot));
            blank(out);
        }
    }

    fn llm(&self, out: &mut String, ctx: &DocContext<'_>) {
        let Some(snapshot) = snapshot(ctx) else {
            return;
        };
        heading(out, "Temperatures");
        field(
            out,
            "parts",
            "part | hottest | sensor | sensors | warm / hot limit",
        );
        list(out, "", &rows(snapshot));
        if !snapshot.fans.is_empty() {
            field(out, "fans", fans(snapshot));
        }
        blank(out);
    }
}
