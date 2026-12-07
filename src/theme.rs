//! Design tokens and the widgets every screen is built from: black panels, one red accent,
//! white text and slanted slabs. Body text stays horizontal; angles go to shapes and labels.
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Galley, Layout, Painter, Pos2, Rect, Response, RichText, Sense, Shape, Stroke,
    TextStyle, TextWrapMode, Ui, UiBuilder, Widget, WidgetText, emath::Rot2, epaint::Shadow,
    epaint::TextShape, pos2, vec2,
};
use std::sync::Arc;

pub const XS: f32 = 4.;
pub const S: f32 = 8.;
pub const M: f32 = 12.;
pub const L: f32 = 16.;
pub const XL: f32 = 24.;
pub const XXL: f32 = 32.;

pub const CAPTION: f32 = 13.;
pub const BODY: f32 = 15.;
pub const TITLE: f32 = 18.;
pub const DISPLAY: f32 = 38.;

pub const BG: Color32 = Color32::from_rgb(17, 17, 19);
pub const PANEL: Color32 = Color32::from_rgb(5, 5, 6);
pub const RAISED: Color32 = Color32::from_rgb(33, 33, 36);
pub const LINE: Color32 = Color32::from_rgb(64, 64, 69);
pub const TEXT: Color32 = Color32::from_rgb(246, 246, 246);
pub const MUTED: Color32 = Color32::from_rgb(150, 150, 156);
pub const RED: Color32 = Color32::from_rgb(229, 25, 28);
/// Background bands only; never behind text that is not on its own panel.
pub const RED_DEEP: Color32 = Color32::from_rgb(40, 8, 10);

pub const SIDEBAR_WIDTH: f32 = 208.;
pub const PAGE_MARGIN: f32 = 28.;
pub const MAX_WIDTH: f32 = 1280.;
pub const NARROW_WIDTH: f32 = 700.;
pub const MODAL_WIDTH: f32 = 440.;
pub const FIELD_WIDTH: f32 = 520.;
/// Content at least this wide gets two columns.
pub const COLUMNS_WIDTH: f32 = 820.;
pub const WINDOW: [f32; 2] = [1120., 780.];
pub const MIN_WINDOW: [f32; 2] = [860., 600.];

const DISPLAY_FONT: &str = "display";

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "russo-one".into(),
        Arc::new(FontData::from_static(include_bytes!(
            "../assets/fonts/RussoOne-Regular.ttf"
        ))),
    );
    // Glyphs Russo One lacks fall back to egui's body fonts.
    let mut display = vec!["russo-one".to_string()];
    display.extend(fonts.families[&FontFamily::Proportional].iter().cloned());
    fonts
        .families
        .insert(FontFamily::Name(DISPLAY_FONT.into()), display);
    ctx.set_fonts(fonts);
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
        style.spacing.button_padding = vec2(M, S);
        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1., LINE);
        v.window_corner_radius = CornerRadius::ZERO;
        v.menu_corner_radius = CornerRadius::ZERO;
        v.popup_shadow = Shadow::NONE;
        v.extreme_bg_color = PANEL;
        v.faint_bg_color = RAISED;
        v.code_bg_color = PANEL;
        v.weak_text_color = Some(MUTED);
        v.hyperlink_color = RED;
        v.warn_fg_color = RED;
        v.error_fg_color = RED;
        v.selection.bg_fill = RED;
        v.selection.stroke = Stroke::new(1., TEXT);
        v.text_cursor.stroke = Stroke::new(2., RED);
        v.interact_cursor = Some(egui::CursorIcon::PointingHand);
        let w = &mut v.widgets;
        w.noninteractive.fg_stroke.color = TEXT;
        w.noninteractive.bg_stroke.color = LINE;
        w.noninteractive.corner_radius = CornerRadius::ZERO;
        for (state, stroke) in [
            (&mut w.inactive, Stroke::new(1., LINE)),
            (&mut w.hovered, Stroke::new(1.5, RED)),
            (&mut w.active, Stroke::new(2., RED)),
            (&mut w.open, Stroke::new(1., RED)),
        ] {
            state.bg_fill = RAISED;
            state.weak_bg_fill = RAISED;
            state.bg_stroke = stroke;
            state.fg_stroke.color = TEXT;
            state.corner_radius = CornerRadius::ZERO;
            state.expansion = 0.;
        }
    });
}

/// Whether content this wide is laid out in two columns.
pub fn wide(width: f32) -> bool {
    width >= COLUMNS_WIDTH
}
/// Two columns when the content is wide, otherwise column 0 above column 1.
pub fn columns(ui: &mut Ui, mut add: impl FnMut(&mut Ui, usize)) {
    let width = ui.available_width();
    if !wide(width) {
        add(ui, 0);
        add(ui, 1);
        return;
    }
    let left = ((width - XXL) * 0.55).floor();
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(left);
            add(ui, 0);
        });
        ui.add_space(XXL - S);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            add(ui, 1);
        });
    });
}

pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(DISPLAY_FONT.into()))
}
fn galley(ui: &Ui, text: impl Into<String>, font: FontId) -> Arc<Galley> {
    ui.painter()
        .layout_no_wrap(text.into(), font, Color32::PLACEHOLDER)
}
/// One line cut with «…» to `width`.
fn line(ui: &Ui, text: &str, size: f32, width: f32) -> Arc<Galley> {
    WidgetText::from(text).into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        width.max(0.),
        FontId::proportional(size),
    )
}
/// Corners of a parallelogram whose top edge is shifted right by `skew`.
fn slab_points(rect: Rect, skew: f32) -> Vec<Pos2> {
    vec![
        pos2(rect.left() + skew, rect.top()),
        rect.right_top(),
        pos2(rect.right() - skew, rect.bottom()),
        rect.left_bottom(),
    ]
}
pub fn slab(rect: Rect, skew: f32, fill: Color32, stroke: Stroke) -> Shape {
    Shape::convex_polygon(slab_points(rect, skew), fill, stroke)
}
fn triangle(painter: &Painter, rect: Rect, left: bool, color: Color32) {
    let points = if left {
        vec![rect.right_top(), rect.right_bottom(), rect.left_center()]
    } else {
        vec![rect.left_top(), rect.right_center(), rect.left_bottom()]
    };
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
}
/// Text on a slab, both turned by `angle` around the slab's centre, with an optional offset backing.
fn tilted(
    painter: &Painter,
    rect: Rect,
    text: Arc<Galley>,
    angle: f32,
    (fill, color): (Color32, Color32),
    backing: Option<Color32>,
) {
    let (rot, center) = (Rot2::from_angle(angle), rect.center());
    let turn = |rect: Rect| -> Vec<Pos2> {
        let skew = rect.height() * 0.3;
        let points = slab_points(rect, skew).into_iter();
        points.map(|p| center + rot * (p - center)).collect()
    };
    if let Some(backing) = backing {
        let shape = turn(rect.translate(vec2(6., 5.)));
        painter.add(Shape::convex_polygon(shape, backing, Stroke::NONE));
    }
    painter.add(Shape::convex_polygon(turn(rect), fill, Stroke::NONE));
    let text = TextShape::new(center - text.size() / 2., text, color)
        .with_angle_and_anchor(angle, Align2::CENTER_CENTER);
    painter.add(text);
}

pub fn logo(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 92.), Sense::hover());
    let supa = galley(ui, "SUPA", display(44.));
    ui.painter().galley(rect.min + vec2(XL, 0.), supa, TEXT);
    let dev = galley(ui, "DEV", display(28.));
    let slab = Rect::from_min_size(rect.min + vec2(XL + 58., 50.), dev.size() + vec2(34., 4.));
    tilted(ui.painter(), slab, dev, -0.07, (RED, TEXT), None);
}
/// A sidebar entry; the active one is a red slab running off the panel's left edge.
pub fn nav(ui: &mut Ui, text: &str, active: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 46.), Sense::click());
    let hot = response.hovered();
    let painter = ui.painter();
    if active {
        let slab_rect = Rect::from_min_max(rect.min - vec2(20., 0.), rect.max - vec2(XS, 0.));
        painter.add(slab(slab_rect, 14., RED, Stroke::NONE));
    } else if hot {
        let tick = Rect::from_min_size(rect.min + vec2(S, 10.), vec2(10., rect.height() - 20.));
        painter.add(slab(tick, 4., RED, Stroke::NONE));
    }
    let text = galley(ui, text.to_uppercase(), display(17.));
    let color = if active || hot { TEXT } else { MUTED };
    let pos = pos2(rect.left() + XL + 4., rect.center().y - text.size().y / 2.);
    ui.painter().galley(pos, text, color);
    response
}
/// Page title: white type on a black slab over a red one, tilted a little.
pub fn header(ui: &mut Ui, title: &str) {
    let text = galley(ui, title.to_uppercase(), display(DISPLAY));
    let size = text.size() + vec2(56., 14.);
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), size.y + 22.), Sense::hover());
    let slab = Rect::from_min_size(rect.min + vec2(S, 8.), size);
    tilted(ui.painter(), slab, text, -0.03, (PANEL, TEXT), Some(RED));
    ui.add_space(S);
}
pub fn section(ui: &mut Ui, number: Option<&str>, title: &str) {
    section_with(ui, number, title, |_| {});
}
/// Section label (a red tick or a numbered red slab, then the title) with controls on the right.
pub fn section_with(ui: &mut Ui, number: Option<&str>, title: &str, right: impl FnOnce(&mut Ui)) {
    ui.add_space(L);
    let row = ui.horizontal(|ui| {
        let height = 30.;
        let number = number.map(|number| galley(ui, number, display(15.)));
        let title = galley(ui, title.to_uppercase(), display(TITLE));
        let tick = number.as_ref().map_or(14., |number| number.size().x + 24.);
        let size = vec2(tick + M + title.size().x, height);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let painter = ui.painter();
        let tick = Rect::from_min_size(rect.min, vec2(tick, height));
        painter.add(slab(tick, 7., RED, Stroke::NONE));
        if let Some(number) = number {
            painter.galley(tick.center() - number.size() / 2., number, TEXT);
        }
        let pos = pos2(tick.right() + M, rect.center().y - title.size().y / 2.);
        painter.galley(pos, title, TEXT);
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
    let rect = row.response.rect;
    ui.painter()
        .hline(rect.x_range(), rect.bottom() + XS, Stroke::new(1., LINE));
    ui.add_space(M);
}
/// Small uppercase field label.
pub fn label(ui: &mut Ui, text: &str) {
    ui.add_space(XS);
    ui.label(
        RichText::new(text.to_uppercase())
            .font(display(12.))
            .color(MUTED)
            .extra_letter_spacing(1.),
    );
}
/// A labelled big number, like a game stat.
pub fn stat(ui: &mut Ui, name: &str, value: &str, color: Color32) {
    ui.vertical(|ui| {
        label(ui, name);
        ui.label(RichText::new(value).font(display(44.)).color(color));
    });
}
pub fn caption(text: impl Into<String>) -> RichText {
    RichText::new(text).size(CAPTION).color(MUTED)
}
pub fn problem(text: impl Into<String>) -> RichText {
    RichText::new(text).size(CAPTION).color(RED)
}

/// A slanted button: red for the main action, black with a thin outline otherwise.
pub struct Slab<'a> {
    text: &'a str,
    size: f32,
    red: bool,
    play: bool,
}
/// The one main call to action of a screen, with a drawn «play» triangle.
pub fn hero(text: &str) -> Slab<'_> {
    Slab {
        text,
        size: 28.,
        red: true,
        play: true,
    }
}
pub fn primary(text: &str) -> Slab<'_> {
    Slab {
        text,
        size: 17.,
        red: true,
        play: false,
    }
}
pub fn ghost(text: &str) -> Slab<'_> {
    Slab {
        text,
        size: 15.,
        red: false,
        play: false,
    }
}
/// Small control; `on` fills it red (a selected chip or an alert).
pub fn small(text: &str, on: bool) -> Slab<'_> {
    Slab {
        text,
        size: 13.,
        red: on,
        play: false,
    }
}
impl Widget for Slab<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let text = galley(ui, self.text.to_uppercase(), display(self.size));
        let skew = (self.size * 0.55).round();
        let icon = if self.play { self.size * 0.85 } else { 0. };
        let pad = vec2(self.size * 0.75 + skew * 0.5, (self.size * 0.42).round());
        let size = vec2(text.size().x + icon, text.size().y) + pad * 2.;
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let enabled = ui.is_enabled();
        let hot = enabled && response.hovered();
        let down = hot && response.is_pointer_button_down_on();
        let painter = ui.painter();
        let (fill, color, stroke) = match (enabled, self.red) {
            (false, _) => (RAISED, MUTED, Stroke::NONE),
            (true, true) => (RED, TEXT, Stroke::NONE),
            (true, false) if hot => (PANEL, TEXT, Stroke::new(2., RED)),
            (true, false) => (PANEL, TEXT, Stroke::new(1., LINE)),
        };
        if hot && self.red && !down {
            painter.add(slab(rect.translate(vec2(4., 4.)), skew, TEXT, Stroke::NONE));
        }
        let rect = rect.translate(if down { vec2(2., 2.) } else { vec2(0., 0.) });
        painter.add(slab(rect, skew, fill, stroke));
        let mut x = rect.center().x - (text.size().x + icon) / 2.;
        if self.play {
            let mark = Rect::from_min_size(
                pos2(x, rect.center().y - self.size * 0.32),
                vec2(self.size * 0.5, self.size * 0.64),
            );
            triangle(painter, mark, false, color);
            x += icon;
        }
        painter.galley(pos2(x, rect.center().y - text.size().y / 2.), text, color);
        response
    }
}
/// Pager arrow drawn as a triangle.
pub fn arrow(ui: &mut Ui, left: bool, enabled: bool) -> Response {
    ui.add_enabled(enabled, |ui: &mut Ui| {
        let (rect, response) = ui.allocate_exact_size(vec2(26., 26.), Sense::click());
        let color = match (ui.is_enabled(), response.hovered()) {
            (false, _) => LINE,
            (true, true) => RED,
            _ => TEXT,
        };
        let mark = Rect::from_center_size(rect.center(), vec2(10., 14.));
        triangle(ui.painter(), mark, left, color);
        response
    })
}
/// Single-line input `width` wide in total, margins included, so it lines up with combo boxes.
pub fn input(text: &mut String, width: f32) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text)
        .margin(vec2(M, S))
        .desired_width(width - 2. * M)
}
pub fn field_width(ui: &Ui) -> f32 {
    ui.available_width().min(FIELD_WIDTH)
}
/// A slanted black panel behind arbitrary content.
pub fn panel<R>(ui: &mut Ui, fill: Color32, stroke: Stroke, add: impl FnOnce(&mut Ui) -> R) -> R {
    let skew = 14.;
    let background = ui.painter().add(Shape::Noop);
    let inner = Frame::new().inner_margin(vec2(L + skew, L)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui)
    });
    let shape = slab(inner.response.rect, skew, fill, stroke);
    ui.painter().set(background, shape);
    inner.inner
}
/// A warning that must not be missed: white text on red.
pub fn callout(ui: &mut Ui, text: &str) {
    panel(ui, RED, Stroke::NONE, |ui| {
        ui.label(RichText::new(text).size(CAPTION).color(TEXT));
    });
}
pub fn loading(ui: &mut Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().color(RED));
        ui.label(RichText::new(text).color(MUTED));
    });
}
/// Thin progress line.
pub fn bar(ui: &mut Ui, fraction: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.), Sense::hover());
    ui.painter().rect_filled(rect, 0., RAISED);
    let done = rect.left() + rect.width() * fraction.clamp(0., 1.);
    let filled = Rect::from_min_max(rect.min, pos2(done, rect.bottom()));
    ui.painter().rect_filled(filled, 0., RED);
}
/// Returns the index of the clicked action.
pub fn error_card(ui: &mut Ui, title: &str, text: &str, actions: &[&str]) -> Option<usize> {
    let mut clicked = None;
    panel(ui, PANEL, Stroke::new(2., RED), |ui| {
        ui.label(
            RichText::new(title.to_uppercase())
                .font(display(16.))
                .color(RED),
        );
        ui.label(text);
        ui.horizontal(|ui| {
            for (index, action) in actions.iter().enumerate() {
                if ui.add(small(action, false)).clicked() {
                    clicked = Some(index);
                }
            }
        });
    });
    ui.add_space(M);
    clicked
}
/// Placeholder for a screen with nothing to show yet; returns whether the action was clicked.
pub fn empty_state(ui: &mut Ui, title: &str, text: &str, action: Option<&str>) -> bool {
    panel(ui, PANEL, Stroke::NONE, |ui| {
        egui::Sides::new()
            .shrink_left()
            .show(
                ui,
                |ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(title.to_uppercase()).font(display(24.)));
                        ui.label(RichText::new(text).color(MUTED));
                    });
                },
                |ui| action.is_some_and(|action| ui.add(hero(action)).clicked()),
            )
            .1
    })
}
/// One option of a vertical menu: a slab with a title and a short note.
pub fn option(ui: &mut Ui, selected: bool, title: &str, note: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 46.), Sense::click());
    let hot = response.hovered() && ui.is_enabled();
    let (fill, stroke) = match (selected, hot) {
        (true, _) => (RED, Stroke::NONE),
        (false, true) => (PANEL, Stroke::new(2., RED)),
        _ => (PANEL, Stroke::new(1., LINE)),
    };
    let skew = 12.;
    let painter = ui.painter();
    painter.add(slab(rect, skew, fill, stroke));
    let y = rect.center().y;
    if selected {
        let mark = Rect::from_center_size(pos2(rect.left() + skew + 12., y), vec2(9., 14.));
        triangle(painter, mark, false, TEXT);
    }
    let title = galley(ui, title.to_uppercase(), display(17.));
    let left = rect.left() + skew + 28.;
    let note_width = rect.right() - skew - L - (left + title.size().x + L);
    let note = line(ui, note, CAPTION, note_width);
    let painter = ui.painter();
    painter.galley(pos2(left, y - title.size().y / 2.), title, TEXT);
    let pos = pos2(
        rect.right() - skew - L - note.size().x,
        y - note.size().y / 2.,
    );
    painter.galley(pos, note, if selected { TEXT } else { MUTED });
    response
}
/// A save-slot row: big index, title and date; the whole row is the button.
pub fn slot(ui: &mut Ui, index: usize, title: &str, when: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::click());
    let enabled = ui.is_enabled();
    let hot = enabled && response.hovered();
    let skew = 12.;
    ui.painter().add(slab(
        rect,
        skew,
        if hot { RED } else { PANEL },
        Stroke::NONE,
    ));
    let number = galley(ui, format!("{index:02}"), display(28.));
    let number_color = match (enabled, hot) {
        (false, _) => LINE,
        (true, true) => PANEL,
        _ => RED,
    };
    let y = rect.center().y;
    let x = rect.left() + skew + M;
    let painter = ui.painter();
    painter.galley(pos2(x, y - number.size().y / 2.), number, number_color);
    let left = x + 56.;
    let mut right = rect.right() - skew - L;
    if hot {
        let go = galley(ui, "ПРОДОЛЖИТЬ", display(13.));
        let mark = Rect::from_min_size(pos2(right - 8., y - 6.), vec2(8., 12.));
        triangle(ui.painter(), mark, false, TEXT);
        right = mark.left() - S - go.size().x;
        let pos = pos2(right, y - go.size().y / 2.);
        ui.painter().galley(pos, go, TEXT);
        right -= L;
    }
    let title_line = line(ui, title, BODY, right - left);
    let when = line(ui, when, CAPTION, right - left);
    let elided = title_line.elided;
    let painter = ui.painter();
    let top = y - (title_line.size().y + when.size().y + 2.) / 2.;
    let when_top = top + title_line.size().y + 2.;
    painter.galley(
        pos2(left, top),
        title_line,
        if enabled { TEXT } else { MUTED },
    );
    painter.galley(pos2(left, when_top), when, if hot { TEXT } else { MUTED });
    if elided {
        response.on_hover_text(title)
    } else {
        response
    }
}
/// A status line: name, a muted detail and a slanted chip; `color` is TEXT (ok), RED or MUTED.
pub fn status_row(ui: &mut Ui, name: &str, detail: &str, state: &str, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.bottom(), Stroke::new(1., LINE));
    let y = rect.center().y;
    let name = galley(ui, name.to_uppercase(), display(14.));
    let chip = galley(ui, state.to_uppercase(), display(12.));
    let (fill, text, stroke) = match color {
        TEXT => (TEXT, PANEL, Stroke::NONE),
        RED => (RED, TEXT, Stroke::NONE),
        _ => (PANEL, MUTED, Stroke::new(1., LINE)),
    };
    let chip_rect = Rect::from_min_max(
        pos2(rect.right() - chip.size().x - 26., y - 11.),
        pos2(rect.right(), y + 11.),
    );
    let left = rect.left() + 112.;
    let detail_line = line(ui, detail, CAPTION, chip_rect.left() - M - left);
    let elided = detail_line.elided;
    let painter = ui.painter();
    painter.galley(pos2(rect.left(), y - name.size().y / 2.), name, TEXT);
    painter.galley(
        pos2(left, y - detail_line.size().y / 2.),
        detail_line,
        MUTED,
    );
    painter.add(slab(chip_rect, 6., fill, stroke));
    painter.galley(chip_rect.center() - chip.size() / 2., chip, text);
    if elided {
        response.on_hover_text(detail)
    } else {
        response
    }
}
/// Wizard progress: numbered slanted chips joined by short lines.
pub fn steps(ui: &mut Ui, labels: &[&str], current: usize) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.;
        for (index, label) in labels.iter().enumerate() {
            if index > 0 {
                let (rect, _) = ui.allocate_exact_size(vec2(22., 30.), Sense::hover());
                let color = if index <= current { RED } else { LINE };
                let x = rect.x_range().shrink(4.);
                ui.painter()
                    .hline(x, rect.center().y, Stroke::new(2., color));
            }
            let text = galley(
                ui,
                format!("{} {}", index + 1, label.to_uppercase()),
                display(14.),
            );
            let (fill, color, stroke) = match index.cmp(&current) {
                std::cmp::Ordering::Equal => (RED, TEXT, Stroke::NONE),
                std::cmp::Ordering::Less => (TEXT, PANEL, Stroke::NONE),
                std::cmp::Ordering::Greater => (PANEL, MUTED, Stroke::new(1., LINE)),
            };
            let (rect, _) = ui.allocate_exact_size(text.size() + vec2(36., 14.), Sense::hover());
            ui.painter().add(slab(rect, 8., fill, stroke));
            ui.painter()
                .galley(rect.center() - text.size() / 2., text, color);
        }
    });
}
/// Large diagonal bands in the lower right corner of a page.
pub fn backdrop(painter: &Painter, rect: Rect) {
    let (w, h) = (rect.width(), rect.height());
    let band = |from: f32, to: f32, thickness: f32, color: Color32| {
        let points = vec![
            pos2(rect.right() - w * from, rect.bottom()),
            pos2(rect.right(), rect.bottom() - h * to),
            pos2(rect.right(), rect.bottom() - h * to + thickness),
            pos2(rect.right() - w * from + thickness * 1.6, rect.bottom()),
        ];
        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    };
    band(0.42, 0.62, 120., RED_DEEP);
    band(0.24, 0.36, 10., RED_DEEP);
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_columns_only_from_the_default_window_up() {
        let content = |window: f32| (window - SIDEBAR_WIDTH - 2. * PAGE_MARGIN).min(MAX_WIDTH);
        assert!(!wide(content(MIN_WINDOW[0])));
        assert!(wide(content(WINDOW[0])));
        assert!(wide(content(1600.)));
    }
    #[test]
    fn slabs_lean_right_inside_their_rect() {
        let rect = Rect::from_min_size(pos2(10., 20.), vec2(100., 40.));
        let points = slab_points(rect, 12.);
        assert!(points.iter().all(|p| rect.expand(0.01).contains(*p)));
        assert_eq!(points[0].x - points[3].x, 12.);
    }
}
