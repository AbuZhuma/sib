use egui::{CollapsingHeader, Color32, Grid, RichText, Sense, Stroke, Ui, Vec2};
use sib_core::{ModuleId, ServerState};
use sib_modules::sensors::{self, HeatLevel, SensorGroup, SensorKind, SensorsSnapshot};

use super::{ModuleView, Tab, ViewAction, ViewShared};
use crate::components::{TimeSeriesPlot, Unit};
use crate::text;
use crate::theme::{GAP, GAP_SMALL, Palette};

const BAR_HEIGHT: f32 = 6.0;
const SUMMARY_FANS: usize = 6;

pub struct SensorsView;

impl ModuleView for SensorsView {
    fn id(&self) -> ModuleId {
        sensors::ID
    }

    fn title(&self) -> &'static str {
        text::MODULE_SENSORS
    }

    fn tab(&self) -> Tab {
        Tab::Resources
    }

    fn has_content(&self, server: &ServerState) -> bool {
        server
            .data::<SensorsSnapshot>(sensors::ID)
            .is_some_and(|s| !s.temperatures.is_empty())
    }

    fn summary(&self, ui: &mut Ui, server: &ServerState, _shared: &ViewShared) {
        let Some(snapshot) = server.data::<SensorsSnapshot>(sensors::ID) else {
            return;
        };
        groups(ui, snapshot);
        fans(ui, snapshot, Some(SUMMARY_FANS));
        ui.add_space(GAP_SMALL);
        CollapsingHeader::new(
            RichText::new(format!(
                "{} ({})",
                text::SENSORS_ALL,
                snapshot.temperatures.len()
            ))
            .small(),
        )
        .id_salt("sensors-all-summary")
        .default_open(false)
        .show(ui, |ui| all_sensors(ui, snapshot, "sensors-grid-summary"));
    }

    fn page(&self, ui: &mut Ui, server: &ServerState, _shared: &ViewShared) -> Option<ViewAction> {
        let p = Palette::current(ui.ctx());
        let snapshot = server.data::<SensorsSnapshot>(sensors::ID)?;
        groups(ui, snapshot);
        ui.add_space(GAP);
        let keys: Vec<(SensorKind, String)> = SensorKind::ALL
            .into_iter()
            .map(|kind| (kind, sensors::kind_key(kind)))
            .collect();
        let mut plot = TimeSeriesPlot::new("sensors-plot", Unit::Celsius).title(text::PLOT_SENSORS);
        let mut has_series = false;
        for (index, (kind, key)) in keys.iter().enumerate() {
            if let Some(series) = server.series.get(key) {
                plot = plot.series(kind.label(), series, p.chart[index % p.chart.len()]);
                has_series = true;
            }
        }
        if has_series {
            plot.show(ui);
            ui.add_space(GAP);
        }
        fans(ui, snapshot, None);
        ui.add_space(GAP);
        all_sensors(ui, snapshot, "sensors-grid-page");
        None
    }
}

fn level_color(p: &Palette, level: HeatLevel) -> Color32 {
    match level {
        HeatLevel::Normal => p.ok,
        HeatLevel::Warm => p.warning,
        HeatLevel::Hot => p.critical,
    }
}

/// One line and a bar per part: CPU socket, disk, power supply, memory, board.
fn groups(ui: &mut Ui, snapshot: &SensorsSnapshot) {
    let p = Palette::current(ui.ctx());
    for group in snapshot.groups() {
        group_line(ui, &group, &p);
    }
}

fn group_line(ui: &mut Ui, group: &SensorGroup<'_>, p: &Palette) {
    let Some(hottest) = group.hottest() else {
        return;
    };
    let level = group.level();
    let color = level_color(p, level);
    ui.horizontal(|ui| {
        ui.label(RichText::new(group.title()).color(p.text_secondary));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.monospace(RichText::new(format!("{:.0}°C", hottest.celsius)).color(color));
            let detail = if group.readings.len() > 1 {
                format!(
                    "{} · {} {}",
                    hottest.label,
                    group.readings.len(),
                    text::SENSORS_COUNT
                )
            } else {
                hottest.label.clone()
            };
            ui.label(RichText::new(detail).small().color(p.text_muted));
        });
    });
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, BAR_HEIGHT), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, p.bg_window);
    let mut filled = rect;
    filled.set_width(width * (hottest.heat_pct() / 100.0) as f32);
    painter.rect_filled(filled, 0.0, color);
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
    ui.add_space(GAP_SMALL);
}

fn fans(ui: &mut Ui, snapshot: &SensorsSnapshot, limit: Option<usize>) {
    if snapshot.fans.is_empty() {
        return;
    }
    let p = Palette::current(ui.ctx());
    let shown = limit.unwrap_or(snapshot.fans.len());
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(text::SENSORS_FANS).color(p.text_secondary));
        for fan in snapshot.fans.iter().take(shown) {
            ui.monospace(format!("{} {:.0} rpm", fan.label, fan.rpm));
        }
        let hidden = snapshot.fans.len().saturating_sub(shown);
        if hidden > 0 {
            ui.label(RichText::new(format!("+{hidden}")).color(p.text_muted));
        }
    });
}

fn all_sensors(ui: &mut Ui, snapshot: &SensorsSnapshot, id: &str) {
    let p = Palette::current(ui.ctx());
    Grid::new(id)
        .num_columns(4)
        .striped(true)
        .spacing([16.0, 2.0])
        .show(ui, |ui| {
            for group in snapshot.groups() {
                for reading in &group.readings {
                    ui.label(RichText::new(group.title()).color(p.text_secondary));
                    ui.label(format!("{} ({})", reading.label, reading.chip));
                    ui.monospace(
                        RichText::new(format!("{:.1}°C", reading.celsius))
                            .color(level_color(&p, reading.level())),
                    );
                    let (warm, hot) = reading.limits();
                    ui.label(
                        RichText::new(format!("{warm:.0} / {hot:.0}°C"))
                            .small()
                            .color(p.text_muted),
                    );
                    ui.end_row();
                }
            }
        });
}
