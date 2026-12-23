use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Shadow, Stroke, TextStyle, vec2};

const PLEX: &[u8] = include_bytes!("../../app/fonts/IBMPlexSans-Variable.ttf");

pub const PAGE: Color32 = Color32::from_rgb(0x0e, 0x0e, 0x0e);
pub const SHEET: Color32 = Color32::from_rgb(0x1b, 0x1b, 0x1a);
pub const LINE: Color32 = Color32::from_rgb(0x34, 0x34, 0x32);
pub const INK: Color32 = Color32::from_rgb(0xef, 0xee, 0xe9);
pub const INK2: Color32 = Color32::from_rgb(0xc9, 0xc8, 0xc2);
pub const RED: Color32 = Color32::from_rgb(0xff, 0x56, 0x46);
pub const GREEN: Color32 = Color32::from_rgb(0x52, 0xd9, 0x8a);
pub const AMBER: Color32 = Color32::from_rgb(0xff, 0xb5, 0x41);
pub const FIELD: Color32 = Color32::from_rgb(0x11, 0x11, 0x11);
pub const HOVER: Color32 = Color32::from_rgb(0x26, 0x26, 0x24);

pub const CONTROL_H: f32 = 40.0;
pub const BIG_H: f32 = 48.0;

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn b(text: impl Into<String>) -> RichText {
    RichText::new(text).family(bold())
}

fn face(weight: f32) -> egui::FontData {
    egui::FontData::from_static(PLEX).tweak(egui::FontTweak { coords: egui::epaint::text::VariationCoords::new([("wght", weight)]), ..Default::default() })
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let fallbacks: Vec<String> = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    fonts.font_data.insert("plex-400".into(), std::sync::Arc::new(face(400.0)));
    fonts.font_data.insert("plex-700".into(), std::sync::Arc::new(face(700.0)));
    let family = |first: &str| -> Vec<String> { std::iter::once(first.to_string()).chain(fallbacks.iter().cloned()).collect() };
    fonts.families.insert(FontFamily::Proportional, family("plex-400"));
    fonts.families.insert(bold(), family("plex-700"));
    fonts.families.insert(FontFamily::Monospace, family("plex-400"));
    ctx.set_fonts(fonts);

    let mut s = egui::Style {
        text_styles: [
            (TextStyle::Small, FontId::new(15.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(17.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(17.0, bold())),
            (TextStyle::Monospace, FontId::new(15.0, FontFamily::Monospace)),
            (TextStyle::Heading, FontId::new(24.0, bold())),
        ]
        .into(),
        ..Default::default()
    };
    s.interaction.selectable_labels = true;
    let sp = &mut s.spacing;
    sp.item_spacing = vec2(10.0, 8.0);
    sp.button_padding = vec2(16.0, 8.0);
    sp.interact_size = vec2(40.0, CONTROL_H);
    sp.icon_width = 24.0;
    sp.icon_width_inner = 14.0;
    sp.icon_spacing = 10.0;
    sp.window_margin = Margin::same(16);
    sp.scroll = egui::style::ScrollStyle::solid();
    sp.scroll.bar_width = 16.0;
    sp.scroll.handle_min_length = 40.0;
    sp.scroll.foreground_color = true;
    let v = &mut s.visuals;
    *v = egui::Visuals::dark();
    v.weak_text_color = Some(INK2);
    let square = CornerRadius::ZERO;
    let w = &mut v.widgets;
    w.noninteractive = egui::style::WidgetVisuals { bg_fill: SHEET, weak_bg_fill: SHEET, bg_stroke: Stroke::new(1.0, LINE), corner_radius: square, fg_stroke: Stroke::new(1.0, INK), expansion: 0.0 };
    w.inactive = egui::style::WidgetVisuals { bg_fill: FIELD, weak_bg_fill: SHEET, bg_stroke: Stroke::new(1.0, INK), corner_radius: square, fg_stroke: Stroke::new(1.5, INK), expansion: 0.0 };
    w.hovered = egui::style::WidgetVisuals { bg_fill: HOVER, weak_bg_fill: HOVER, bg_stroke: Stroke::new(1.5, INK), corner_radius: square, fg_stroke: Stroke::new(1.5, INK), expansion: 0.0 };
    w.active = egui::style::WidgetVisuals { bg_fill: PAGE, weak_bg_fill: PAGE, bg_stroke: Stroke::new(2.0, INK), corner_radius: square, fg_stroke: Stroke::new(2.0, INK), expansion: 0.0 };
    w.open = w.hovered;
    v.selection.bg_fill = Color32::from_rgb(0x2e, 0x4a, 0x7a);
    v.selection.stroke = Stroke::new(1.0, INK);
    v.extreme_bg_color = FIELD;
    v.text_edit_bg_color = Some(FIELD);
    v.window_corner_radius = square;
    v.window_shadow = Shadow::NONE;
    v.window_fill = SHEET;
    v.window_stroke = Stroke::new(1.0, INK);
    v.panel_fill = PAGE;
    v.popup_shadow = Shadow::NONE;
    v.text_cursor.stroke = Stroke::new(2.0, INK);
    v.disabled_alpha = 0.6;
    ctx.set_style_of(egui::Theme::Dark, s);
    ctx.set_theme(egui::Theme::Dark);
}

pub fn primary(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let fill = if enabled { INK } else { SHEET };
    let ink = if enabled { PAGE } else { INK2 };
    let button = egui::Button::new(b(text).color(ink).size(19.0)).fill(fill).stroke(Stroke::new(2.0, INK)).min_size(vec2(220.0, BIG_H));
    ui.add_enabled(enabled, button)
}

pub fn plain(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(b(text)).min_size(vec2(0.0, CONTROL_H)))
}

pub fn state_color(word: &str) -> Color32 {
    match word {
        "done" => GREEN,
        "failed" => RED,
        "partly" | "running" => AMBER,
        "skipped" | "waiting" => INK2,
        _ => INK,
    }
}
