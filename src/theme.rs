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
pub fn logo(ui: &mut egui::Ui, size: f32) {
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
}
