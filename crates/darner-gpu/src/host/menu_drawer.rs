//! JustCity: the F1 menu as a drawer at the left of the picture, drawn with egui
//! (`menu_paint.rs` puts its meshes on the card).
//!
//! The layout and the widgets follow ReVIctory's in-game menu
//! (https://github.com/ReTerryDavis/ReVIctory, `crates/victory-gpu/src/overlay/ui.rs`,
//! GPL-3.0-or-later): a side drawer with an accent rule on top, a header, a strip of tabs, a
//! scrolling body of rows (name at the left, its control at the right: a switch, segments, a
//! slider, a list or a button), a card that says what the row picked does, and a footer. The
//! colours are JustCity's (`font::theme`), the rows are this menu's own (`menu.rs` builds a
//! [`Model`] of them and takes back [`Act`]s): nothing of ReVIctory's settings is here.
//!
//! The mouse is given to egui as events made from what the menu already reads (the cursor,
//! the left button, the wheel); the keyboard and the pad stay with `Menu::frame`, which moves
//! the row picked: the drawer shows it and scrolls to it.

use std::time::Instant;

use egui::epaint::{ClippedPrimitive, Shadow};
use egui::{Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2};

pub(super) use super::paint::Painter;

const BG: Color32 = Color32::from_rgb(20, 10, 38);
const WELL: Color32 = Color32::from_rgb(13, 7, 26);
const PANEL: Color32 = Color32::from_rgb(32, 16, 54);
const PANEL_HI: Color32 = Color32::from_rgb(52, 24, 78);
const BORDER: Color32 = Color32::from_rgb(110, 70, 130);
const DIVIDER: Color32 = Color32::from_rgb(48, 28, 74);
const PINK: Color32 = Color32::from_rgb(255, 72, 160);
const ORANGE: Color32 = Color32::from_rgb(255, 150, 70);
const MINT: Color32 = Color32::from_rgb(96, 230, 170);
const AMBER: Color32 = Color32::from_rgb(255, 196, 84);
const TEXT: Color32 = Color32::from_rgb(250, 244, 250);
const DIM: Color32 = Color32::from_rgb(200, 170, 205);
const FAINT: Color32 = Color32::from_rgb(150, 125, 160);
const INK: Color32 = Color32::from_rgb(20, 10, 38);

/// The drawer's width and its distance from the picture's edges, in points (the picture is
/// 1080 points high at 1080 lines and above, see [`pixels_per_point`]).
const WIDTH: f32 = 500.0;
const MARGIN: f32 = 14.0;

/// Pixels to a point for a picture `height` lines high: as ReVIctory scales its overlay, so
/// the drawer takes the same share of the picture at 1080, 1440 and 2160 lines.
pub(super) fn pixels_per_point(height: u32) -> f32 {
    (height as f32 / 1080.0).clamp(0.75, 3.0)
}

/// How a value that is only shown is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Dim,
    Warn,
}

/// What stands at the right of a row.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Control {
    /// Nothing: the whole row is pressed (an action, a save, the way back).
    None,
    /// On or off. `to`: the options to set for (on, off); none: a press turns it.
    Toggle { on: bool, to: Option<(usize, usize)> },
    /// A few options side by side.
    Segments { options: Vec<String>, at: Option<usize> },
    /// Options in a row of steps, with a button beside it if the pick has to be done.
    Slider { options: Vec<String>, at: usize, button: Option<String> },
    /// One of a list, with a button (and whether it can be pressed) if the pick has to be done.
    Combo { options: Vec<String>, shown: String, at: Option<usize>, button: Option<(String, bool)> },
    /// A value between two arrows.
    Stepper(String),
    Button(String),
    Text(String, Tone),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct RowModel {
    /// The menu's own number of the row: what an [`Act`] names.
    pub(super) id: usize,
    pub(super) label: String,
    pub(super) badge: Option<String>,
    /// Changed since the last save or start.
    pub(super) modified: bool,
    /// Cannot be used now.
    pub(super) dim: bool,
    pub(super) control: Control,
}

/// What the drawer shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Model {
    /// The list's name, for a list that is not the settings (it has no tabs).
    pub(super) title: String,
    pub(super) tabs: Vec<String>,
    pub(super) tab: Option<usize>,
    /// The keyboard is on the tabs.
    pub(super) tab_focus: bool,
    pub(super) lead: Option<String>,
    pub(super) rows: Vec<RowModel>,
    /// The row picked ([`RowModel::id`], or a footer button's).
    pub(super) at: Option<usize>,
    pub(super) about: String,
    pub(super) about_colour: (u8, u8, u8),
    pub(super) note: String,
    pub(super) hint: String,
    /// The buttons at the bottom: the row's number, its text, and whether it is the main one.
    pub(super) foot: Vec<(usize, String, bool)>,
    pub(super) fps: String,
    /// The words of a switch: (off, on).
    pub(super) words: (String, String),
}

/// What the mouse did on the drawer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    /// The pointer moved onto a row.
    Hover(usize),
    /// An option of a row was picked.
    Set(usize, usize),
    /// A row's arrow was pressed.
    Step(usize, isize),
    /// A row, or its button, was pressed.
    Press(usize),
    Tab(usize),
}

/// The mouse since the frame before.
pub(super) struct Input {
    /// Where the pointer is, in the picture's pixels; none: not on the game's window.
    pub(super) pointer: Option<(f32, f32)>,
    /// Presses of the left button.
    pub(super) clicks: u32,
    /// The left button is down now.
    pub(super) held: bool,
    /// Wheel notches, up positive.
    pub(super) wheel: i32,
}

pub(super) struct Output {
    pub(super) acts: Vec<Act>,
    pub(super) primitives: Vec<ClippedPrimitive>,
    pub(super) textures: egui::TexturesDelta,
    pub(super) pixels_per_point: f32,
}

/// What `Menu` keeps for the drawer.
#[derive(Default)]
pub(super) struct Front {
    pub(super) drawer: Option<Drawer>,
    pub(super) painter: Option<Painter>,
    /// The painter could not be made, or did not draw: the old box is shown for this run.
    pub(super) failed: bool,
    pub(super) model: Option<Model>,
    pub(super) clicks: u32,
    pub(super) wheel: i32,
    /// The row picked when the drawer was drawn last (which list, which row): a change the
    /// mouse did not make is scrolled to.
    pub(super) last_at: Option<(u8, usize)>,
}

pub(super) struct Drawer {
    ctx: egui::Context,
    began: Instant,
    ran: Instant,
    pointer: Option<Pos2>,
    down: bool,
}

impl Drawer {
    pub(super) fn new() -> Drawer {
        let ctx = egui::Context::default();
        apply_style(&ctx);
        // One pass a frame: what the rows report must not be reported twice.
        ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
        Drawer { ctx, began: Instant::now(), ran: Instant::now(), pointer: None, down: false }
    }

    /// Lays the drawer out for a picture of `size` pixels and says what the mouse did on it.
    pub(super) fn run(&mut self, model: &Model, size: (u32, u32), input: &Input, scroll_to: bool) -> Output {
        let pixels_per_point = pixels_per_point(size.1);
        let points = vec2(size.0 as f32 / pixels_per_point, size.1 as f32 / pixels_per_point);
        // Shown again after a while: no list left open, no button left held.
        if self.ran.elapsed().as_millis() > 400 {
            egui::Popup::close_all(&self.ctx);
            self.pointer = None;
            self.down = false;
        }
        self.ran = Instant::now();
        let modifiers = egui::Modifiers::default();
        let mut events = Vec::new();
        let pointer = input.pointer.map(|(x, y)| pos2(x / pixels_per_point, y / pixels_per_point));
        let moved = pointer != self.pointer;
        match pointer {
            Some(pos) if moved => events.push(egui::Event::PointerMoved(pos)),
            None if self.pointer.is_some() => events.push(egui::Event::PointerGone),
            _ => {}
        }
        self.pointer = pointer;
        if let Some(pos) = pointer {
            let button = |pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
            for _ in 0..input.clicks.min(4) {
                if std::mem::replace(&mut self.down, true) {
                    events.push(button(false));
                }
                events.push(button(true));
            }
            if self.down && !input.held {
                self.down = false;
                events.push(button(false));
            }
            if input.wheel != 0 {
                events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, input.wheel as f32), modifiers });
            }
        } else {
            self.down = false;
        }
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, points)),
            time: Some(self.began.elapsed().as_secs_f64()),
            modifiers,
            events,
            focused: true,
            max_texture_side: Some(8192),
            ..Default::default()
        };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(pixels_per_point);
        let mut acts = Vec::new();
        let output = self.ctx.run(raw, |ctx| {
            acts.clear();
            show(ctx, model, scroll_to, moved, &mut acts);
        });
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        Output { acts, primitives, textures: output.textures_delta, pixels_per_point: output.pixels_per_point }
    }
}

/// ReVIctory's "Tactical Slate" measures with JustCity's colours.
fn apply_style(ctx: &egui::Context) {
    use egui::TextStyle;
    ctx.set_visuals(egui::Visuals::dark());
    ctx.style_mut(|s| {
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(17.0));
        s.text_styles.insert(TextStyle::Body, FontId::proportional(12.5));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(12.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(10.5));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(11.0));
        let sp = &mut s.spacing;
        sp.item_spacing = vec2(8.0, 6.0);
        sp.button_padding = vec2(10.0, 5.0);
        sp.window_margin = Margin::same(0);
        sp.interact_size = vec2(32.0, 24.0);
        sp.slider_width = 148.0;
        sp.combo_width = 190.0;
        sp.icon_width = 14.0;
        sp.scroll.bar_width = 5.0;
        sp.scroll.floating = false;
        sp.scroll.foreground_color = false;

        let v = &mut s.visuals;
        v.window_fill = Color32::from_rgb(26, 13, 46);
        v.panel_fill = Color32::TRANSPARENT;
        v.window_stroke = Stroke::new(1.0f32, BORDER);
        v.window_corner_radius = CornerRadius::same(3);
        v.menu_corner_radius = CornerRadius::same(3);
        v.window_shadow = Shadow { offset: [0, 8], blur: 20, spread: 0, color: Color32::from_black_alpha(190) };
        v.popup_shadow = Shadow { offset: [0, 8], blur: 18, spread: 0, color: Color32::from_black_alpha(200) };
        v.extreme_bg_color = WELL;
        v.faint_bg_color = Color32::from_white_alpha(8);
        v.hyperlink_color = PINK;
        v.selection.bg_fill = PINK.gamma_multiply(0.55);
        v.selection.stroke = Stroke::new(1.0f32, TEXT);
        v.slider_trailing_fill = true;

        let radius = CornerRadius::same(3);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = PANEL;
        w.noninteractive.weak_bg_fill = PANEL;
        w.noninteractive.bg_stroke = Stroke::new(1.0f32, DIVIDER);
        w.noninteractive.fg_stroke = Stroke::new(1.0f32, TEXT);
        w.noninteractive.corner_radius = radius;

        w.inactive.bg_fill = WELL;
        w.inactive.weak_bg_fill = WELL;
        w.inactive.bg_stroke = Stroke::new(1.0f32, BORDER);
        w.inactive.fg_stroke = Stroke::new(1.0f32, TEXT);
        w.inactive.corner_radius = radius;

        w.hovered.bg_fill = PANEL_HI;
        w.hovered.weak_bg_fill = PANEL_HI;
        w.hovered.bg_stroke = Stroke::new(1.0f32, PINK);
        w.hovered.fg_stroke = Stroke::new(1.25f32, Color32::WHITE);
        w.hovered.corner_radius = radius;
        w.hovered.expansion = 0.0;

        w.active.bg_fill = PINK;
        w.active.weak_bg_fill = PINK;
        w.active.bg_stroke = Stroke::new(1.0f32, PINK);
        w.active.fg_stroke = Stroke::new(1.5f32, INK);
        w.active.corner_radius = radius;
        w.active.expansion = 0.0;

        w.open = w.hovered;
        w.open.bg_fill = WELL;
        w.open.weak_bg_fill = WELL;
        w.open.bg_stroke = Stroke::new(1.0f32, ORANGE);
    });
}

/// A bar from pink to orange, the theme's accent.
fn accent_bar(ui: &egui::Ui, rect: Rect) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), PINK);
    mesh.colored_vertex(rect.right_top(), ORANGE);
    mesh.colored_vertex(rect.right_bottom(), ORANGE);
    mesh.colored_vertex(rect.left_bottom(), PINK);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}

fn hairline(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, DIVIDER);
}

fn pill_badge(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::new().fill(bg).stroke(Stroke::new(1.0f32, fg.gamma_multiply(0.35))).corner_radius(2.0).inner_margin(Margin::symmetric(5, 1)).show(ui, |ui| {
        ui.label(RichText::new(text).size(9.5).strong().color(fg));
    });
}

fn chip_button(ui: &mut egui::Ui, text: &str, active: bool, enabled: bool) -> egui::Response {
    let (fill, stroke, fg) = if !enabled {
        (WELL, Stroke::new(1.0f32, DIVIDER), FAINT)
    } else if active {
        (PINK, Stroke::new(1.0f32, PINK), INK)
    } else {
        (PANEL, Stroke::new(1.0f32, BORDER), TEXT)
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).size(11.0).strong().color(fg)).fill(fill).stroke(stroke).corner_radius(3.0).min_size(vec2(0.0, 24.0)),
    )
}

/// A switch of two halves, the half it stands at filled.
fn toggle(ui: &mut egui::Ui, on: bool, words: &(String, String), enabled: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(104.0, 22.0), if enabled { Sense::click() } else { Sense::hover() });
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let border = if response.hovered() { PINK } else { BORDER };
        p.rect(rect, 3.0, WELL, Stroke::new(1.0f32, border), StrokeKind::Inside);
        let mid_x = rect.center().x;
        let off_rect = Rect::from_min_max(pos2(rect.left() + 1.0, rect.top() + 1.0), pos2(mid_x, rect.bottom() - 1.0));
        let on_rect = Rect::from_min_max(pos2(mid_x, rect.top() + 1.0), pos2(rect.right() - 1.0, rect.bottom() - 1.0));
        if on {
            p.rect_filled(on_rect, 2.0, PINK);
        } else {
            p.rect_filled(off_rect, 2.0, Color32::from_rgb(64, 40, 88));
        }
        p.line_segment([pos2(mid_x, rect.top() + 1.0), pos2(mid_x, rect.bottom() - 1.0)], Stroke::new(1.0f32, DIVIDER));
        let font = FontId::proportional(10.5);
        p.text(off_rect.center(), Align2::CENTER_CENTER, &words.0, font.clone(), if on { FAINT } else { TEXT });
        p.text(on_rect.center(), Align2::CENTER_CENTER, &words.1, font, if on { INK } else { FAINT });
    }
    response
}

/// A rail of `steps` places with a thumb at `at`: the place a press or a drag is on.
fn step_slider(ui: &mut egui::Ui, at: usize, steps: usize) -> Option<usize> {
    let (rect, response) = ui.allocate_exact_size(vec2(124.0, 20.0), Sense::click_and_drag());
    let last = steps.saturating_sub(1).max(1) as f32;
    let mut picked = None;
    if (response.dragged() || response.clicked())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let t = ((pos.x - (rect.left() + 5.0)) / (rect.width() - 10.0)).clamp(0.0, 1.0);
        let next = (t * last).round() as usize;
        if next != at {
            picked = Some(next);
        }
    }
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let t = (at as f32 / last).clamp(0.0, 1.0);
        let rail = Rect::from_min_max(pos2(rect.left() + 5.0, rect.center().y - 1.5), pos2(rect.right() - 5.0, rect.center().y + 1.5));
        p.rect_filled(rail, 1.0, BORDER);
        let fill_x = rail.left() + rail.width() * t;
        if fill_x > rail.left() + 1.0 {
            accent_bar(ui, Rect::from_min_max(rail.min, pos2(fill_x, rail.bottom())));
        }
        let lively = response.hovered() || response.dragged();
        let thumb = Rect::from_center_size(pos2(fill_x, rect.center().y), if lively { vec2(8.0, 16.0) } else { vec2(7.0, 14.0) });
        ui.painter().rect(thumb, 2.0, TEXT, Stroke::new(1.0f32, PINK), StrokeKind::Outside);
    }
    picked
}

/// An arrow of a stepper; whether it was pressed.
fn arrow(ui: &mut egui::Ui, glyph: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    let (bg, stroke) = if resp.hovered() { (PANEL_HI, PINK) } else { (WELL, BORDER) };
    ui.painter().rect(r, 3.0, bg, Stroke::new(1.0f32, stroke), StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(14.0), TEXT);
    resp.clicked()
}

/// The control of row `r`, laid out from the right.
fn control(ui: &mut egui::Ui, m: &Model, r: &RowModel, acts: &mut Vec<Act>) {
    ui.spacing_mut().item_spacing.x = 6.0;
    match &r.control {
        Control::None => {}
        Control::Toggle { on, to } => {
            if toggle(ui, *on, &m.words, !r.dim).clicked() {
                acts.push(match to {
                    Some((on_at, off_at)) => Act::Set(r.id, if *on { *off_at } else { *on_at }),
                    None => Act::Press(r.id),
                });
            }
        }
        Control::Segments { options, at } => {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (i, option) in options.iter().enumerate().rev() {
                if chip_button(ui, option, *at == Some(i), !r.dim).clicked() && *at != Some(i) {
                    acts.push(Act::Set(r.id, i));
                }
            }
        }
        Control::Slider { options, at, button } => {
            if let Some(text) = button
                && chip_button(ui, text, true, !r.dim).clicked()
            {
                acts.push(Act::Press(r.id));
            }
            let shown = options.get(*at).map_or("", String::as_str);
            ui.add_sized([72.0, 20.0], egui::Label::new(RichText::new(shown).size(11.5).strong().color(ORANGE)).truncate());
            if let Some(next) = step_slider(ui, *at, options.len()) {
                acts.push(Act::Set(r.id, next));
            }
        }
        Control::Combo { options, shown, at, button } => {
            if let Some((text, enabled)) = button
                && chip_button(ui, text, *enabled, *enabled && !r.dim).clicked()
            {
                acts.push(Act::Press(r.id));
            }
            egui::ComboBox::from_id_salt(("list", r.id))
                .selected_text(RichText::new(shown).size(11.5).strong().color(TEXT))
                .width(if button.is_some() { 176.0 } else { 200.0 })
                .height(320.0)
                .show_ui(ui, |ui| {
                    for (i, option) in options.iter().enumerate() {
                        if ui.selectable_label(*at == Some(i), RichText::new(option).size(12.0)).clicked() {
                            acts.push(Act::Set(r.id, i));
                        }
                    }
                });
        }
        Control::Stepper(value) => {
            if arrow(ui, "\u{203a}") {
                acts.push(Act::Step(r.id, 1));
            }
            ui.add_sized([64.0, 22.0], egui::Label::new(RichText::new(value).size(11.5).strong().color(ORANGE)));
            if arrow(ui, "\u{2039}") {
                acts.push(Act::Step(r.id, -1));
            }
        }
        Control::Button(text) => {
            if chip_button(ui, text, false, !r.dim).clicked() {
                acts.push(Act::Press(r.id));
            }
        }
        Control::Text(text, tone) => {
            let colour = match tone {
                Tone::Dim => FAINT,
                Tone::Warn => AMBER,
            };
            ui.label(RichText::new(text).size(11.5).strong().color(colour));
        }
    }
}

/// A row of the body: its name at the left, its control at the right.
fn row(ui: &mut egui::Ui, m: &Model, r: &RowModel, scroll_to: bool, moved: bool, acts: &mut Vec<Act>) {
    let selected = m.at == Some(r.id);
    let line = r.control == Control::None;
    let fill = if selected { PANEL_HI } else { PANEL };
    let border = if selected { PINK.gamma_multiply(0.7) } else { DIVIDER };
    let resp = egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0f32, border))
        .corner_radius(3.0)
        .inner_margin(Margin { left: 11, right: 8, top: 5, bottom: 5 })
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - 2.0).max(160.0));
            ui.set_min_height(22.0);
            egui::Sides::new().spacing(8.0).shrink_left().show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let colour = if r.dim {
                            FAINT
                        } else if line {
                            if selected { ORANGE } else { TEXT }
                        } else {
                            TEXT
                        };
                        ui.add(egui::Label::new(RichText::new(&r.label).size(12.5).strong().color(colour)).truncate());
                        if r.modified {
                            let (dot, _) = ui.allocate_exact_size(vec2(5.0, 5.0), Sense::hover());
                            ui.painter().rect_filled(dot, 2.5, ORANGE);
                        }
                        if let Some(badge) = &r.badge {
                            pill_badge(ui, badge, WELL, MINT);
                        }
                    });
                },
                |ui| control(ui, m, r, acts),
            );
        })
        .response;
    if selected {
        accent_bar(ui, Rect::from_min_size(resp.rect.min, vec2(3.0, resp.rect.height())));
        if scroll_to {
            resp.scroll_to_me(None);
        }
    }
    if line && ui.interact(resp.rect, ui.id().with("line"), Sense::click()).clicked() {
        acts.push(Act::Press(r.id));
    }
    if moved && !selected && ui.rect_contains_pointer(resp.rect) {
        acts.push(Act::Hover(r.id));
    }
}

/// The whole drawer.
fn show(ctx: &egui::Context, m: &Model, scroll_to: bool, moved: bool, acts: &mut Vec<Act>) {
    let screen = ctx.content_rect();
    let width = WIDTH.min((screen.width() - 2.0 * MARGIN).max(240.0));
    let rect = Rect::from_min_size(pos2(screen.left() + MARGIN, screen.top() + MARGIN), vec2(width, (screen.height() - 2.0 * MARGIN).max(200.0)));
    egui::Area::new(egui::Id::new("justcity menu")).fixed_pos(rect.min).order(egui::Order::Middle).fade_in(false).show(ctx, |ui| {
        ui.set_min_size(rect.size());
        ui.set_max_size(rect.size());
        ui.painter().rect(rect, 4.0, Color32::from_rgba_unmultiplied(BG.r(), BG.g(), BG.b(), 244), Stroke::new(1.0f32, BORDER), StrokeKind::Inside);
        accent_bar(ui, Rect::from_min_size(rect.left_top(), vec2(rect.width(), 3.0)));
        // (A press on the drawer's own ground is the drawer's: nothing under it takes it.)
        ui.interact(rect, egui::Id::new("justcity menu ground"), Sense::click());

        let inner = rect.shrink2(vec2(14.0, 12.0));
        let clip = rect.intersect(ui.clip_rect());
        let mut top = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)));
        top.set_clip_rect(clip);
        top.spacing_mut().item_spacing = vec2(6.0, 8.0);

        // 1. The header: the name, the key that opens it, the frame rate.
        top.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let (mark, _) = ui.allocate_exact_size(vec2(4.0, 16.0), Sense::hover());
            accent_bar(ui, mark);
            ui.add_space(8.0);
            ui.label(RichText::new("JUST").size(16.0).strong().color(TEXT));
            ui.label(RichText::new("CITY").size(16.0).strong().color(PINK));
            ui.add_space(8.0);
            pill_badge(ui, "F1", WELL, DIM);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !m.fps.is_empty() {
                    ui.label(RichText::new(&m.fps).size(11.5).monospace().color(MINT));
                }
            });
        });

        // 2. The tabs, or the name of a list that has none.
        if m.tabs.is_empty() {
            top.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (bar, _) = ui.allocate_exact_size(vec2(2.0, 12.0), Sense::hover());
                ui.painter().rect_filled(bar, 0.0, PINK);
                ui.label(RichText::new(&m.title).size(12.0).strong().color(DIM));
            });
        } else {
            let tabs = top
                .horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    for (i, name) in m.tabs.iter().enumerate() {
                        if chip_button(ui, name, m.tab == Some(i), true).clicked() && m.tab != Some(i) {
                            acts.push(Act::Tab(i));
                        }
                    }
                })
                .response;
            if m.tab_focus {
                top.painter().rect_stroke(tabs.rect.expand(3.0), 3.0, Stroke::new(1.0f32, ORANGE), StrokeKind::Outside);
            }
        }
        hairline(&mut top);
        let body_top = top.cursor().top();

        // 3. From the bottom up: the hint, the buttons, the note, what the row picked does.
        let rest = Rect::from_min_max(pos2(inner.left(), body_top), inner.max);
        let mut low = ui.new_child(egui::UiBuilder::new().max_rect(rest).layout(Layout::bottom_up(Align::Min)));
        low.set_clip_rect(clip);
        low.spacing_mut().item_spacing = vec2(6.0, 7.0);
        low.add(egui::Label::new(RichText::new(&m.hint).size(10.0).color(FAINT)).wrap());
        // (Two to a line, the last line first: a line that wraps would grow down over the hint.)
        for pair in m.foot.chunks(2).rev() {
            low.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                for (id, text, main) in pair {
                    let picked = m.at == Some(*id);
                    let resp = chip_button(ui, text, *main, true);
                    if picked {
                        ui.painter().rect_stroke(resp.rect.expand(2.0), 3.0, Stroke::new(1.5f32, ORANGE), StrokeKind::Outside);
                    }
                    if resp.clicked() {
                        acts.push(Act::Press(*id));
                    } else if moved && !picked && resp.hovered() {
                        acts.push(Act::Hover(*id));
                    }
                }
            });
        }
        hairline(&mut low);
        if !m.note.is_empty() {
            low.add(egui::Label::new(RichText::new(&m.note).size(11.0).strong().color(AMBER)).wrap());
        }
        let tone = Color32::from_rgb(m.about_colour.0, m.about_colour.1, m.about_colour.2);
        let card = egui::Frame::new()
            .fill(tone.gamma_multiply(0.10))
            .stroke(Stroke::new(1.0f32, tone.gamma_multiply(0.35)))
            .corner_radius(3.0)
            .inner_margin(Margin { left: 12, right: 10, top: 7, bottom: 7 })
            .show(&mut low, |ui| {
                ui.set_width((ui.available_width() - 2.0).max(160.0));
                // Always the height of three lines, the text from its top: the rows above keep
                // their room whatever is said. (A room of a set size: a layout that fills what
                // is left would take the rows'.)
                let room = vec2(ui.available_width(), 50.0);
                ui.allocate_ui_with_layout(room, Layout::top_down(Align::Min), |ui| {
                    ui.set_min_size(room);
                    ui.add(egui::Label::new(RichText::new(&m.about).size(11.5).color(TEXT)).wrap());
                });
            })
            .response;
        low.painter().rect_filled(Rect::from_min_size(card.rect.min, vec2(3.0, card.rect.height())), 0.0, tone);

        // 4. Between them: the rows.
        let body = Rect::from_min_max(pos2(inner.left(), body_top), pos2(inner.right(), (low.min_rect().top() - 8.0).max(body_top + 40.0)));
        let mut mid = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
        mid.set_clip_rect(body.intersect(clip));
        egui::ScrollArea::vertical().id_salt(("rows", &m.title, m.tab)).max_height(body.height()).auto_shrink([false, false]).show(&mut mid, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
            if let Some(lead) = &m.lead {
                ui.add(egui::Label::new(RichText::new(lead).size(12.0).color(AMBER)).wrap());
            }
            for r in &m.rows {
                ui.push_id(r.id, |ui| row(ui, m, r, scroll_to, moved, acts));
            }
        });
    });
}

/// A text of the menu (capitals only, as its own font had them) as the drawer says it: small
/// letters, the names that are capitals kept, the first letter of each sentence a capital
/// (as the launcher's window does, `apps/darner/src/launcher_ui.rs`).
pub(super) fn pretty(text: &str, turkish: bool) -> String {
    const KEEP: [&str; 36] = [
        "DLSS", "DLAA", "FSR", "FPS", "GPU", "CPU", "RAM", "VRAM", "NIS", "MFG", "RTX", "PC", "GB", "KB", "MB", "HDR", "NVIDIA", "AMD", "IME", "HUD",
        "X", "S", "K", "J", "M", "L", "TR", "EN", "OK", "ID", "ESC", "RT", "LT", "LB", "RB", "FG",
    ];
    let lower = |word: &str| -> String {
        word.chars()
            .flat_map(|c| match c {
                'I' if turkish => vec!['ı'],
                'İ' => vec!['i'],
                c => c.to_lowercase().collect(),
            })
            .collect()
    };
    let core = |word: &str| -> String { word.chars().filter(|c| c.is_alphanumeric()).collect() };
    let mut out = String::new();
    for (i, word) in text.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let (head, tail) = word.split_once('\'').map_or((word, None), |(h, t)| (h, Some(t)));
        let name = core(head);
        let digits = name.chars().any(|c| c.is_ascii_digit());
        let kept = KEEP.contains(&name.as_str()) || digits;
        // Names that are not Turkish words keep their own letters ("SERIES" is "Series", not
        // "Serıes" by the Turkish rule for I).
        const NAMES: [(&str, &str); 12] = [
            ("SERIES", "Series"),
            ("REFLEX", "Reflex"),
            ("XBOX", "Xbox"),
            ("DUALSENSE", "DualSense"),
            ("JUSTCITY", "JustCity"),
            ("DARNER", "Darner"),
            ("VICE", "Vice"),
            ("BINK", "Bink"),
            ("FIDELITYFX", "FidelityFX"),
            ("STREAMLINE", "Streamline"),
            ("WINDOWS", "Windows"),
            ("DIRECTX", "DirectX"),
        ];
        let named = NAMES.iter().find(|(n, _)| *n == name).map(|(n, nice)| head.replace(n, nice));
        out.push_str(&if kept { head.to_owned() } else { named.unwrap_or_else(|| lower(head)) });
        if let Some(tail) = tail {
            out.push('\'');
            out.push_str(&lower(tail));
        }
    }
    // A capital at the start, and after each full stop or colon.
    let mut said = String::with_capacity(out.len());
    let (mut capital, mut stop) = (true, false);
    for c in out.chars() {
        if stop && c == ' ' {
            capital = true;
        }
        stop = c == '.' || c == ':';
        if capital && c.is_alphabetic() {
            match c {
                'i' if turkish => said.push('İ'),
                'ı' => said.push('I'),
                c => said.extend(c.to_uppercase()),
            }
            capital = false;
        } else {
            said.push(c);
            if c.is_alphanumeric() {
                capital = false;
            }
        }
    }
    // Names inside a sentence.
    // (In Turkish the I of an English name was made a dotless one above.)
    for (small, name) in [
        ("series X", "Series X"),
        ("series S", "Series S"),
        ("ser\u{131}es X", "Series X"),
        ("Ser\u{131}es X", "Series X"),
        ("ser\u{131}es S", "Series S"),
        ("Ser\u{131}es S", "Series S"),
        ("rev\u{131}ctory", "ReVIctory"),
        ("revictory", "ReVIctory"),
        ("justc\u{131}ty", "JustCity"),
        ("justcity", "JustCity"),
        ("dualsense", "DualSense"),
        ("darner", "Darner"),
    ] {
        if said.contains(small) {
            said = said.replace(small, name);
        }
    }
    // The drawer marks a changed row with a dot, not with the old box's star.
    if let Some(rest) = said.strip_prefix("* =") {
        said = format!("\u{2022} ={rest}");
    }
    said
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn model() -> Model {
        let row = |id: usize, label: &str, control: Control| RowModel { id, label: label.to_owned(), badge: None, modified: id == 1, dim: false, control };
        Model {
            tabs: vec!["Görüntü".to_owned(), "Işık".to_owned(), "Hileler".to_owned()],
            tab: Some(0),
            rows: vec![
                row(0, "Çözünürlük", Control::Segments { options: vec!["2560X1440".to_owned(), "3840X2160".to_owned()], at: Some(0) }),
                row(1, "Üstte FPS", Control::Toggle { on: true, to: Some((0, 1)) }),
                row(2, "Gölge", Control::Slider { options: (0..11).map(|i| format!("{}%", i * 10)).collect(), at: 3, button: None }),
                row(3, "DLSS", Control::Combo { options: vec!["Kalite".to_owned(), "Dengeli".to_owned()], shown: "Kalite".to_owned(), at: Some(0), button: None }),
                row(4, "Fare hassasiyeti", Control::Stepper("5".to_owned())),
                row(5, "İyileş", Control::Button("Uygula".to_owned())),
                row(6, "Silah ver", Control::Text("Kullanılamıyor".to_owned(), Tone::Dim)),
                row(7, "Gölgelendiricileri ön yükle", Control::None),
            ],
            at: Some(1),
            about: "Ne yaptığını söyler.".to_owned(),
            about_colour: (255, 150, 70),
            note: "Kaydedildi. Şimdi açık".to_owned(),
            hint: "F1 veya ESC kapatır".to_owned(),
            foot: vec![(8, "Kapat".to_owned(), false), (9, "Kaydet ve yeniden başlat".to_owned(), true)],
            fps: "FPS 43.2".to_owned(),
            words: ("Kapalı".to_owned(), "Açık".to_owned()),
            ..Model::default()
        }
    }

    fn quiet() -> Input {
        Input { pointer: None, clicks: 0, held: false, wheel: 0 }
    }

    /// The drawer at both picture sizes: within the picture, at its left, with its font atlas
    /// handed over in the first frame.
    #[test]
    fn the_drawer_lies_within_the_picture_at_the_left() {
        for size in [(1920u32, 1080u32), (2560, 1440), (1280, 720)] {
            let mut drawer = Drawer::new();
            let first = drawer.run(&model(), size, &quiet(), true);
            assert!(!first.textures.set.is_empty(), "the font atlas comes with the first frame");
            let out = drawer.run(&model(), size, &quiet(), false);
            assert!(!out.primitives.is_empty(), "something is drawn at {size:?}");
            let (mut right, mut bottom) = (0f32, 0f32);
            for p in &out.primitives {
                if let egui::epaint::Primitive::Mesh(mesh) = &p.primitive {
                    for v in &mesh.vertices {
                        // What is drawn is what lies within its clip rectangle.
                        right = right.max(v.pos.x.min(p.clip_rect.max.x));
                        bottom = bottom.max(v.pos.y.min(p.clip_rect.max.y));
                    }
                }
            }
            let ppp = out.pixels_per_point;
            assert!(right * ppp <= size.0 as f32 * 0.5, "at the left at {size:?}: {right}");
            assert!(bottom * ppp <= size.1 as f32, "within the picture at {size:?}: {bottom}");
        }
    }

    /// The font the drawer writes with has the Turkish letters.
    #[test]
    fn the_font_has_the_turkish_letters() {
        let drawer = Drawer::new();
        let _ = drawer.ctx.run(egui::RawInput::default(), |_| {});
        let has = drawer.ctx.fonts_mut(|f| f.has_glyphs(&FontId::proportional(12.5), "ğĞşŞıİöÖüÜçÇ\u{2039}\u{203a}"));
        assert!(has);
    }

    /// A press on a row's switch is said once, with the option to set.
    #[test]
    fn a_click_on_a_switch_sets_the_other_option() {
        let size = (1920u32, 1080u32);
        let mut drawer = Drawer::new();
        let m = model();
        drawer.run(&m, size, &quiet(), false);
        drawer.run(&m, size, &quiet(), false);
        // Sweep down the right side of the drawer: the switch's row answers a press on it,
        // and every other row says the pointer came onto it (the rows have the room between
        // the tabs and the card at the bottom).
        let (mut said, mut hovered) = (Vec::new(), Vec::new());
        for y in (60..700).step_by(6) {
            let at = Input { pointer: Some((440.0, y as f32)), clicks: 0, held: false, wheel: 0 };
            for act in drawer.run(&m, size, &at, false).acts {
                if let Act::Hover(id) = act
                    && !hovered.contains(&id)
                {
                    hovered.push(id);
                }
            }
            if said.is_empty() {
                let click = Input { pointer: Some((440.0, y as f32)), clicks: 1, held: false, wheel: 0 };
                said.extend(drawer.run(&m, size, &click, false).acts.into_iter().filter(|a| matches!(a, Act::Set(1, _))));
            }
        }
        assert_eq!(said, vec![Act::Set(1, 1)]);
        assert_eq!(hovered, vec![0, 2, 3, 4, 5, 6, 7]);
        // The buttons at the bottom are within the picture and answer too.
        let mut foot = Vec::new();
        for y in (700..1080).step_by(4) {
            for x in [60.0, 200.0] {
                let at = Input { pointer: Some((x, y as f32)), clicks: 1, held: false, wheel: 0 };
                foot.extend(drawer.run(&m, size, &at, false).acts.into_iter().filter(|a| matches!(a, Act::Press(8 | 9))));
            }
        }
        assert!(foot.contains(&Act::Press(8)) && foot.contains(&Act::Press(9)), "{foot:?}");
    }

    /// The drawer drawn into a texture of ours on the card and read back: the picture is kept
    /// outside it, the drawer's ground is inside, text is drawn. Skipped without a device.
    /// `DARNER_DRAWER_SHOT=<path>` writes what was read back (`<path>drawer.<height>.rgba`: width
    /// and height as two little-endian u32, then RGBA rows) to look at.
    #[test]
    fn the_drawer_is_drawn_on_the_card() {
        on_card(&model(), "drawer");
    }

    /// [`the_drawer_is_drawn_on_the_card`] for model `m` (the menu's own tests draw its pages
    /// with it); `name` is the written file's.
    pub(in super::super) fn on_card(m: &Model, name: &str) {
        use super::super::super::transition;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let Some(host) = crate::host::host() else {
            eprintln!("skipping the drawer's read back: no D3D12 device");
            return;
        };
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let mut painter = Painter::new(&host.device).expect("painter");
        for (width, height) in [(1920u32, 1080u32), (2560, 1440)] {
            let mut drawer = Drawer::new();
            let pointer = Input { pointer: Some((300.0, height as f32 * 0.21)), clicks: 0, held: false, wheel: 0 };
            let first = drawer.run(m, (width, height), &quiet(), true);
            let mut out = drawer.run(m, (width, height), &pointer, false);
            let mut set = first.textures.set;
            set.append(&mut out.textures.set);
            let textures = egui::TexturesDelta { set, free: Vec::new() };
            let target = {
                let mut resource = None;
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(width),
                    Height: height,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    ..Default::default()
                };
                // SAFETY: a plain creation.
                unsafe {
                    host.device
                        .CreateCommittedResource(
                            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                            D3D12_HEAP_FLAG_NONE,
                            &desc,
                            D3D12_RESOURCE_STATE_RENDER_TARGET,
                            None,
                            &mut resource,
                        )
                        .unwrap();
                }
                resource.unwrap()
            };
            let list = host.new_list().unwrap();
            let pitch = (width * 4).next_multiple_of(256);
            let read = host.read_back_buffer(u64::from(pitch) * u64::from(height)).unwrap();
            // SAFETY: an open list, live resources.
            unsafe {
                list.list.ClearRenderTargetView(host.rtv(Some(&target), None), &[0.25, 0.45, 0.6, 1.0], None);
                painter.set_textures(host, &list, &textures);
                painter.paint(host, &list, &target, format, (width, height), out.pixels_per_point, &out.primitives).unwrap();
                list.list.ResourceBarrier(&[transition(&target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&read),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: width, Height: height, Depth: 1, RowPitch: pitch },
                        },
                    },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&target),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            }
            list.close();
            host.execute(&[&list]);
            // SAFETY: a plain query.
            unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
            let mut mapped = std::ptr::null_mut();
            // SAFETY: a read-back buffer the card has finished writing.
            let pixels: Vec<u8> = unsafe {
                read.Map(0, None, Some(&mut mapped)).unwrap();
                let all = std::slice::from_raw_parts(mapped.cast::<u8>(), (pitch * height) as usize).to_vec();
                read.Unmap(0, None);
                all
            };
            let at = |x: u32, y: u32| {
                let i = (y * pitch + x * 4) as usize;
                [pixels[i], pixels[i + 1], pixels[i + 2]]
            };
            if let Some(path) = std::env::var_os("DARNER_DRAWER_SHOT") {
                let mut file = Vec::with_capacity((width * height * 4 + 8) as usize);
                file.extend(width.to_le_bytes());
                file.extend(height.to_le_bytes());
                for y in 0..height {
                    let row = (y * pitch) as usize;
                    file.extend(&pixels[row..row + (width * 4) as usize]);
                }
                std::fs::write(format!("{}{name}.{height}.rgba", path.to_string_lossy()), file).unwrap();
            }
            let ground = [64u8, 115, 153];
            assert_eq!(at(width - 4, height / 2), ground, "the picture is left outside the drawer");
            assert_eq!(at(width / 2, 4), ground);
            // Inside the drawer: its dark ground, and light text somewhere on it.
            let ppp = out.pixels_per_point;
            let inside = at((24.0 * ppp) as u32, (height as f32 * 0.6) as u32);
            assert!(inside != ground, "the drawer is drawn: {inside:?}");
            let light = (0..(500.0 * ppp) as u32).flat_map(|x| (0..height).step_by(3).map(move |y| (x, y))).filter(|&(x, y)| at(x, y).iter().all(|c| *c > 200)).count();
            assert!(light > 200, "text is drawn: {light} light pixels");
        }
    }

    #[test]
    fn capitals_become_a_sentence() {
        assert_eq!(pretty("AÇIK", true), "Açık");
        assert_eq!(pretty("KAYDEDİLDİ. ŞİMDİ AÇIK", true), "Kaydedildi. Şimdi açık");
        assert_eq!(pretty("DLSS MODEL", false), "DLSS model");
        assert_eq!(pretty("2560X1440", false), "2560X1440");
        assert_eq!(pretty("IŞIK", true), "Işık");
        assert_eq!(pretty("THE SERIES X SIZES (REVICTORY).", false), "The Series X sizes (ReVIctory).");
        assert_eq!(pretty("* = CHANGED", false), "\u{2022} = Changed");
        assert_eq!(pretty("SERIES S (DAHA HIZLI)", true), "Series S (daha hızlı)");
    }
}
