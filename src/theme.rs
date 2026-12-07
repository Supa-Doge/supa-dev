//! Design tokens and the few widgets every screen is built from.
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Frame, Rect, Response, RichText, Sense,
    Stroke, TextStyle, Ui, UiBuilder, vec2,
};

pub const XS: f32 = 4.;
pub const S: f32 = 8.;
pub const M: f32 = 12.;
pub const L: f32 = 16.;
pub const XL: f32 = 24.;
pub const XXL: f32 = 32.;

pub const CAPTION: f32 = 13.;
pub const BODY: f32 = 15.;
pub const TITLE: f32 = 20.;
pub const DISPLAY: f32 = 28.;

pub const BG: Color32 = Color32::from_rgb(18, 22, 27);
pub const SURFACE: Color32 = Color32::from_rgb(25, 31, 38);
pub const SURFACE_RAISED: Color32 = Color32::from_rgb(34, 41, 50);
pub const BORDER: Color32 = Color32::from_rgb(46, 55, 66);
pub const TEXT: Color32 = Color32::from_rgb(230, 235, 240);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(150, 159, 169);
pub const ACCENT: Color32 = Color32::from_rgb(174, 237, 125);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(40, 57, 34);
pub const WARNING: Color32 = Color32::from_rgb(229, 181, 105);
pub const WARNING_DIM: Color32 = Color32::from_rgb(57, 45, 26);
pub const DANGER: Color32 = Color32::from_rgb(255, 146, 138);
pub const DANGER_DIM: Color32 = Color32::from_rgb(64, 31, 33);
/// Text on an accent fill.
pub const ON_ACCENT: Color32 = Color32::from_rgb(17, 26, 11);

pub const RADIUS: u8 = 10;
pub const CONTROL_RADIUS: u8 = 6;
pub const SIDEBAR_WIDTH: f32 = 184.;
pub const MAX_WIDTH: f32 = 1040.;
pub const NARROW_WIDTH: f32 = 680.;
pub const MODAL_WIDTH: f32 = 440.;
pub const FIELD_WIDTH: f32 = 520.;
/// Narrower content puts the four status tiles in two rows.
pub const TILE_ROW_WIDTH: f32 = 760.;
pub const TILE_HEIGHT: f32 = 90.;
pub const SEGMENT_HEIGHT: f32 = 56.;
pub const WINDOW: [f32; 2] = [1120., 780.];
pub const MIN_WINDOW: [f32; 2] = [860., 600.];

pub fn apply(ctx: &egui::Context) {
    // A light system theme would otherwise swap in egui's unstyled light palette.
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.text_styles = [
            (TextStyle::Small, CAPTION, FontFamily::Proportional),
            (TextStyle::Body, BODY, FontFamily::Proportional),
            (TextStyle::Button, BODY, FontFamily::Proportional),
            (TextStyle::Heading, TITLE, FontFamily::Proportional),
            (TextStyle::Monospace, CAPTION, FontFamily::Monospace),
        ]
        .map(|(style, size, family)| (style, FontId::new(size, family)))
        .into();
        style.spacing.item_spacing = vec2(S, S);
        style.spacing.button_padding = vec2(L, S);
        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = SURFACE_RAISED;
        v.window_stroke = Stroke::new(1., BORDER);
        v.window_corner_radius = CornerRadius::same(RADIUS);
        v.menu_corner_radius = CornerRadius::same(CONTROL_RADIUS);
        v.extreme_bg_color = BG;
        v.faint_bg_color = SURFACE;
        v.weak_text_color = Some(TEXT_MUTED);
        v.hyperlink_color = ACCENT;
        v.warn_fg_color = WARNING;
        v.error_fg_color = DANGER;
        v.selection.bg_fill = ACCENT_DIM;
        v.selection.stroke = Stroke::new(1., ACCENT);
        v.interact_cursor = Some(egui::CursorIcon::PointingHand);
        let w = &mut v.widgets;
        w.noninteractive.fg_stroke.color = TEXT;
        w.noninteractive.bg_stroke.color = BORDER;
        w.inactive.fg_stroke.color = TEXT;
        for (state, fill, stroke) in [
            (&mut w.inactive, SURFACE_RAISED, BORDER),
            (&mut w.hovered, BORDER, TEXT_MUTED),
            (&mut w.active, BORDER, ACCENT),
            (&mut w.open, SURFACE_RAISED, BORDER),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::new(1., stroke);
            state.corner_radius = CornerRadius::same(CONTROL_RADIUS);
        }
    });
}

pub fn caption(text: impl Into<String>) -> RichText {
    RichText::new(text).size(CAPTION).color(TEXT_MUTED)
}
pub fn header(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).size(DISPLAY).strong());
    if !subtitle.is_empty() {
        ui.label(RichText::new(subtitle).color(TEXT_MUTED));
    }
    ui.add_space(M);
}
pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(L);
    ui.label(RichText::new(title).size(TITLE).strong());
}
pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).color(ON_ACCENT).strong()).fill(ACCENT)
}
/// Single-line input as tall as a button, so both line up in one row.
pub fn input(text: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text).margin(vec2(S, S))
}
pub fn field_width(ui: &Ui) -> f32 {
    ui.available_width().min(FIELD_WIDTH)
}
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1., BORDER))
        .corner_radius(RADIUS)
        .inner_margin(L)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}
pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(S, S), Sense::hover());
    ui.painter().circle_filled(rect.center(), XS, color);
}
pub fn pill(ui: &mut Ui, text: &str, color: Color32, fill: Color32) -> Response {
    Frame::new()
        .fill(fill)
        .corner_radius(u8::MAX)
        .inner_margin(vec2(M, XS))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(CAPTION).color(color))
        })
        .response
}
/// A full-width note on a tinted fill, for warnings that must not be missed.
pub fn callout(ui: &mut Ui, text: &str, color: Color32, fill: Color32) {
    Frame::new()
        .fill(fill)
        .corner_radius(CONTROL_RADIUS)
        .inner_margin(vec2(M, S))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).size(CAPTION).color(color));
        });
}
pub fn loading(ui: &mut Ui, text: &str) {
    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(text).color(TEXT_MUTED));
        })
    });
}
/// Returns the index of the clicked action.
pub fn error_card(ui: &mut Ui, title: &str, text: &str, actions: &[&str]) -> Option<usize> {
    let mut clicked = None;
    Frame::new()
        .fill(DANGER_DIM)
        .corner_radius(RADIUS)
        .inner_margin(L)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).strong().color(DANGER));
            ui.label(text);
            ui.horizontal(|ui| {
                for (index, action) in actions.iter().enumerate() {
                    if ui.button(*action).clicked() {
                        clicked = Some(index);
                    }
                }
            });
        });
    ui.add_space(S);
    clicked
}
/// Centered placeholder for a screen with nothing to show yet; returns whether the action was clicked.
pub fn empty_state(ui: &mut Ui, title: &str, text: &str, action: Option<&str>) -> bool {
    card(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(XXL);
            ui.label(RichText::new(title).size(TITLE).strong());
            ui.label(RichText::new(text).color(TEXT_MUTED));
            ui.add_space(S);
            let clicked = action.is_some_and(|action| ui.add(primary(action)).clicked());
            ui.add_space(XXL);
            clicked
        })
        .inner
    })
}
/// One option of a large segmented switch: a title and a one-line description.
pub fn segment(ui: &mut Ui, selected: bool, title: &str, text: &str) -> Response {
    ui.scope_builder(UiBuilder::new().sense(Sense::click()), |ui| {
        let (fill, stroke) = match (selected, ui.response().hovered()) {
            (true, _) => (ACCENT_DIM, ACCENT),
            (false, true) => (SURFACE_RAISED, TEXT_MUTED),
            _ => (SURFACE, BORDER),
        };
        Frame::new()
            .fill(fill)
            .stroke(Stroke::new(1., stroke))
            .corner_radius(RADIUS)
            .inner_margin(M)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(SEGMENT_HEIGHT);
                // ui.columns() lays out justified, which would also justify wrapped text.
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.label(RichText::new(title).strong().color(if selected {
                        ACCENT
                    } else {
                        TEXT
                    }));
                    ui.label(caption(text));
                });
            });
    })
    .response
}
/// Lays content out in a centered column at most `max_width` wide.
pub fn centered(ui: &mut Ui, max_width: f32, add: impl FnOnce(&mut Ui)) {
    let rect = ui.available_rect_before_wrap();
    let width = rect.width().min(max_width);
    let column = Rect::from_min_size(
        egui::pos2(rect.center().x - width / 2., rect.top()),
        vec2(width, rect.height()),
    );
    ui.scope_builder(UiBuilder::new().max_rect(column), add);
}
