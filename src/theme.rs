//! Colours and the few custom-drawn pieces. A colour always means something:
//! accent for actions, focus and success; amber and red for time running out and problems.
use eframe::egui::{self, Color32, CornerRadius, Painter, Pos2, Stroke, Theme, Vec2};
use std::f32::consts::{FRAC_PI_2, TAU};

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub warning: Color32,
    pub danger: Color32,
}

const DARK: Palette = Palette {
    background: Color32::from_rgb(0x12, 0x16, 0x20),
    card: Color32::from_rgb(0x1c, 0x22, 0x30),
    card_hover: Color32::from_rgb(0x24, 0x2c, 0x3e),
    border: Color32::from_rgb(0x2e, 0x37, 0x4b),
    text: Color32::from_rgb(0xec, 0xef, 0xf5),
    muted: Color32::from_rgb(0x93, 0x9d, 0xb3),
    accent: Color32::from_rgb(0x5e, 0xea, 0xd4),
    on_accent: Color32::from_rgb(0x08, 0x2b, 0x27),
    warning: Color32::from_rgb(0xfb, 0xbf, 0x24),
    danger: Color32::from_rgb(0xf8, 0x71, 0x71),
};

const LIGHT: Palette = Palette {
    background: Color32::from_rgb(0xf4, 0xf5, 0xf8),
    card: Color32::WHITE,
    card_hover: Color32::from_rgb(0xf0, 0xfa, 0xf8),
    border: Color32::from_rgb(0xdd, 0xe1, 0xe9),
    text: Color32::from_rgb(0x17, 0x1c, 0x29),
    muted: Color32::from_rgb(0x5b, 0x65, 0x79),
    accent: Color32::from_rgb(0x0f, 0x76, 0x6e),
    on_accent: Color32::WHITE,
    warning: Color32::from_rgb(0xa1, 0x5c, 0x07),
    danger: Color32::from_rgb(0xc0, 0x26, 0x26),
};

pub fn palette(ui: &egui::Ui) -> Palette {
    if ui.visuals().dark_mode { DARK } else { LIGHT }
}

/// Styles both themes; which one shows follows the system setting.
pub fn install(ctx: &egui::Context) {
    for (theme, p) in [(Theme::Dark, DARK), (Theme::Light, LIGHT)] {
        ctx.style_mut_of(theme, |style| {
            style.spacing.button_padding = Vec2::new(14.0, 8.0);
            style.spacing.item_spacing = Vec2::new(8.0, 8.0);

            let v = &mut style.visuals;
            v.panel_fill = p.background;
            v.extreme_bg_color = p.card;
            v.hyperlink_color = p.accent;
            v.selection.bg_fill = p.accent.gamma_multiply(0.35);
            v.selection.stroke = Stroke::new(1.5, p.accent);
            let states = [
                (&mut v.widgets.noninteractive, p.card, p.border),
                (&mut v.widgets.inactive, p.card, p.border),
                (&mut v.widgets.hovered, p.card_hover, p.accent),
                (&mut v.widgets.active, p.card_hover, p.accent),
                (&mut v.widgets.open, p.card_hover, p.accent),
            ];
            for (widget, fill, border) in states {
                widget.bg_fill = fill;
                widget.weak_bg_fill = fill;
                widget.bg_stroke = Stroke::new(1.0, border);
                widget.fg_stroke.color = p.text;
                widget.corner_radius = CornerRadius::same(8);
                widget.expansion = 0.0;
            }
        });
    }
}

/// An arc starting at 12 o'clock that covers `fraction` of the circle.
pub fn arc(painter: &Painter, center: Pos2, radius: f32, fraction: f32, stroke: Stroke) {
    let steps = (64.0 * fraction).ceil().max(1.0) as usize;
    let points = (0..=steps)
        .map(|i| {
            let angle = TAU * fraction * i as f32 / steps as f32 - FRAC_PI_2;
            center + radius * Vec2::angled(angle)
        })
        .collect();
    painter.add(egui::Shape::line(points, stroke));
}

/// The app icon (packaging/authizi.svg), drawn at `size` points.
pub fn logo(ui: &mut egui::Ui, size: f32) -> egui::Rect {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let unit = size / 256.0;
    let center = rect.center();
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same((52.0 * unit) as u8), Color32::from_rgb(0x1d, 0x24, 0x33));
    painter.circle_stroke(center, 76.0 * unit, Stroke::new(18.0 * unit, Color32::from_rgb(0x3a, 0x45, 0x5e)));
    arc(painter, center, 76.0 * unit, 0.7, Stroke::new(18.0 * unit, DARK.accent));
    for x in [-28.0, 0.0, 28.0] {
        painter.circle_filled(center + Vec2::new(x * unit, 0.0), 10.0 * unit, Color32::WHITE);
    }
    rect
}

/// A small Google Authenticator mark, drawn so no artwork has to be shipped:
/// six rounded spokes in Google's colours. It says where an import comes from.
pub fn authenticator_mark(painter: &Painter, rect: egui::Rect) {
    const BLUE: Color32 = Color32::from_rgb(0x42, 0x85, 0xf4);
    const RED: Color32 = Color32::from_rgb(0xea, 0x43, 0x35);
    const YELLOW: Color32 = Color32::from_rgb(0xfb, 0xbc, 0x04);
    const GREEN: Color32 = Color32::from_rgb(0x34, 0xa8, 0x53);
    let (center, radius) = (rect.center(), rect.width().min(rect.height()) / 2.0);
    let width = radius * 0.42;
    for (i, color) in [BLUE, RED, RED, YELLOW, GREEN, BLUE].into_iter().enumerate() {
        let end = center + (radius - width / 2.0) * Vec2::angled(TAU * i as f32 / 6.0 - FRAC_PI_2);
        painter.line_segment([center, end], Stroke::new(width, color));
        painter.circle_filled(end, width / 2.0, color);
    }
    painter.circle_filled(center, width * 0.45, Color32::WHITE);
}

/// A padlock filling `rect`. `open` goes from 0 (locked) to 1 (shackle lifted).
pub fn padlock(painter: &Painter, rect: egui::Rect, open: f32, color: Color32) {
    let size = rect.width().min(rect.height());
    let at = |x: f32, y: f32| rect.center() + size * Vec2::new(x - 0.5, y - 0.5);
    let stroke = Stroke::new(size * 0.12, color);
    let lift = -0.17 * open;

    // The shackle: the left leg stays in the body, the right one comes out of it.
    let mut shackle = vec![at(0.3, 0.52)];
    shackle.extend((0..=16).map(|i| {
        let angle = std::f32::consts::PI * (1.0 + i as f32 / 16.0);
        at(0.5, 0.33 + lift) + size * 0.2 * Vec2::angled(angle)
    }));
    shackle.push(at(0.7, 0.52 + lift * 1.3));
    painter.add(egui::Shape::line(shackle, stroke));

    let body = egui::Rect::from_min_max(at(0.18, 0.46), at(0.82, 0.93));
    painter.rect_filled(body, CornerRadius::same((size * 0.1) as u8), color);
}

/// A button label with a drawn icon in front.
pub fn icon(size: f32, draw: impl Fn(&Painter, egui::Rect, Color32) + 'static) -> egui::Atom<'static> {
    egui::Atom::paint(Vec2::splat(size), move |ui, args| {
        let color = ui.visuals().widgets.inactive.fg_stroke.color;
        draw(ui.painter(), args.rect, color);
    })
}

/// Outline icons for the three ways to bring in a picture, filling `rect`.
fn outline(rect: egui::Rect, color: Color32) -> (impl Fn(f32, f32) -> Pos2, Stroke, f32) {
    let size = rect.width().min(rect.height());
    let at = move |x: f32, y: f32| rect.center() + size * Vec2::new(x - 0.5, y - 0.5);
    (at, Stroke::new(size * 0.09, color), size)
}

pub fn folder(painter: &Painter, rect: egui::Rect, color: Color32) {
    let (at, stroke, _) = outline(rect, color);
    let points = [(0.08, 0.2), (0.38, 0.2), (0.48, 0.32), (0.92, 0.32), (0.92, 0.82), (0.08, 0.82)];
    painter.add(egui::Shape::closed_line(points.map(|(x, y)| at(x, y)).to_vec(), stroke));
}

pub fn clipboard(painter: &Painter, rect: egui::Rect, color: Color32) {
    let (at, stroke, size) = outline(rect, color);
    let board = egui::Rect::from_min_max(at(0.18, 0.16), at(0.82, 0.93));
    painter.rect_stroke(board, size * 0.08, stroke, egui::StrokeKind::Middle);
    painter.rect_filled(egui::Rect::from_min_max(at(0.34, 0.06), at(0.66, 0.27)), size * 0.06, color);
    for y in [0.5, 0.69] {
        painter.line_segment([at(0.34, y), at(0.66, y)], stroke);
    }
}

pub fn camera(painter: &Painter, rect: egui::Rect, color: Color32) {
    let (at, stroke, size) = outline(rect, color);
    let points =
        [(0.07, 0.29), (0.3, 0.29), (0.39, 0.16), (0.61, 0.16), (0.7, 0.29), (0.93, 0.29), (0.93, 0.83), (0.07, 0.83)];
    painter.add(egui::Shape::closed_line(points.map(|(x, y)| at(x, y)).to_vec(), stroke));
    painter.circle_stroke(at(0.5, 0.55), size * 0.16, stroke);
}

/// Like [`icon`], in a colour of its own, for buttons with a filled background.
pub fn tinted_icon(size: f32, color: Color32, draw: fn(&Painter, egui::Rect, Color32)) -> egui::Atom<'static> {
    egui::Atom::paint(Vec2::splat(size), move |ui, args| draw(ui.painter(), args.rect, color))
}

/// A circle with a name's first letter. The same name always gets the same colour,
/// which makes a site quicker to spot in a long list.
pub fn initial(painter: &Painter, center: Pos2, name: &str) {
    const COLOURS: [Color32; 6] = [
        Color32::from_rgb(0x3b, 0x82, 0xf6),
        Color32::from_rgb(0x8b, 0x5c, 0xf6),
        Color32::from_rgb(0xdb, 0x27, 0x77),
        Color32::from_rgb(0xc2, 0x41, 0x0c),
        Color32::from_rgb(0x15, 0x80, 0x3d),
        Color32::from_rgb(0x0e, 0x74, 0x90),
    ];
    let sum = name.to_lowercase().bytes().fold(0usize, |sum, b| sum.wrapping_mul(31).wrapping_add(b.into()));
    let letter = name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?').to_uppercase().to_string();
    painter.circle_filled(center, 15.0, COLOURS[sum % COLOURS.len()]);
    painter.text(center, egui::Align2::CENTER_CENTER, letter, egui::FontId::proportional(15.0), Color32::WHITE);
}

/// Three quarters of a circle with an arrow head.
pub fn refresh(painter: &Painter, rect: egui::Rect, color: Color32) {
    let size = rect.width().min(rect.height());
    let (center, radius) = (rect.center(), size * 0.36);
    arc(painter, center, radius, 0.78, Stroke::new(size * 0.11, color));
    // The head sits where the arc ends, pointing on round the circle.
    let end = TAU * 0.78 - FRAC_PI_2;
    let at = center + radius * Vec2::angled(end);
    let (out, on) = (Vec2::angled(end), Vec2::angled(end + FRAC_PI_2));
    let head = vec![at + out * size * 0.17, at - out * size * 0.17, at + on * size * 0.22];
    painter.add(egui::Shape::convex_polygon(head, color, Stroke::NONE));
}

/// The ring that empties as time runs out, with the seconds left inside. It turns amber,
/// then red. `fraction` is how much of the time remains.
pub fn countdown(ui: &egui::Ui, painter: &Painter, center: Pos2, left: u64, fraction: f32) {
    let p = palette(ui);
    let color = urgency(&p, left).unwrap_or(p.accent);
    painter.circle_stroke(center, 13.0, Stroke::new(3.0, p.border));
    arc(painter, center, 13.0, fraction, Stroke::new(3.0, color));
    painter.text(center, egui::Align2::CENTER_CENTER, left, egui::FontId::proportional(11.0), p.muted);
}

/// The warning colour for so few seconds left, if they are few.
pub fn urgency(p: &Palette, left: u64) -> Option<Color32> {
    match left {
        0..=5 => Some(p.danger),
        6..=10 => Some(p.warning),
        _ => None,
    }
}
