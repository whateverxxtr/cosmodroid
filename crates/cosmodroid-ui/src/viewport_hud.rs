//! Transparent in-game `F2` Keymapper HUD renderer, dynamic FPS crosshair, live gaming
//! telemetry pill, and hit-testing for live drag-and-drop button positioning.

use cosmic::iced::advanced::text::{
    self, Alignment as TextAlignment, Ellipsize, LineHeight, Renderer as TextRenderer, Shaping,
    Wrapping,
};
use cosmic::iced::advanced::{Renderer as _, renderer};
use cosmic::iced::alignment::Vertical;
use cosmic::iced::{Background, Border, Color, Pixels, Point, Rectangle, Size, border};
use cosmodroid_input::{ControlBinding, HudControlKind, NormalizedPoint};

/// Configuration passed into [`crate::viewport_widget::AndroidViewportWidget`] for rendering
/// the live translucent in-game HUD directly over the Android display surface.
#[derive(Debug, Clone, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct ViewportHudConfig {
    pub bindings: Vec<ControlBinding>,
    pub show_overlay: bool,
    pub edit_mode: bool,
    pub opacity: f32,
    pub show_crosshair: bool,
    pub fps_locked: bool,
    pub moba_right_click_move: bool,
    pub macro_recording: bool,
    pub keymap_runtime_active: bool,
    pub selected_binding: Option<usize>,
    pub telemetry_pill: Option<String>,
}

/// Hit-tests `point` against visible HUD controls inside `draw_rect`, returning the matched
/// binding index (searching top-most / reverse order first).
#[must_use]
pub fn hit_test_hud_binding(
    bindings: &[ControlBinding],
    point: Point,
    draw_rect: Rectangle,
) -> Option<usize> {
    if draw_rect.width <= 1.0 || draw_rect.height <= 1.0 {
        return None;
    }
    for (idx, binding) in bindings.iter().enumerate().rev() {
        let Some(pos) = binding.primary_position() else {
            continue;
        };
        let cx = draw_rect.x + pos.x * draw_rect.width;
        let cy = draw_rect.y + pos.y * draw_rect.height;
        let radius = match binding {
            ControlBinding::DPad { radius, .. } => (radius * draw_rect.height).clamp(36.0, 96.0),
            ControlBinding::MobaSkillShot { range_radius, .. } => {
                (range_radius * draw_rect.height * 0.55).clamp(24.0, 56.0)
            }
            _ => 24.0,
        };
        let dx = point.x - cx;
        let dy = point.y - cy;
        if dx * dx + dy * dy <= radius * radius {
            return Some(idx);
        }
    }
    None
}

/// Converts a host pointer coordinate into normalized `[0.0, 1.0]` coordinates inside `draw_rect`.
#[must_use]
pub fn point_to_normalized(point: Point, draw_rect: Rectangle) -> NormalizedPoint {
    if draw_rect.width <= 1.0 || draw_rect.height <= 1.0 {
        return NormalizedPoint::new(0.5, 0.5);
    }
    NormalizedPoint::new(
        (point.x - draw_rect.x) / draw_rect.width,
        (point.y - draw_rect.y) / draw_rect.height,
    )
}

/// Renders the transparent Keymapper HUD, dynamic FPS crosshair, and live telemetry pill
/// directly on top of the Android canvas.
pub fn draw_viewport_hud(
    renderer: &mut cosmic::Renderer,
    draw_rect: Rectangle,
    clip_bounds: Rectangle,
    hud: &ViewportHudConfig,
    dragging_index: Option<usize>,
) {
    if draw_rect.width < 16.0 || draw_rect.height < 16.0 {
        return;
    }

    if hud.edit_mode {
        draw_edit_mode_frame(renderer, draw_rect, clip_bounds);
    }

    if hud.show_overlay || hud.edit_mode {
        let alpha = hud.opacity.clamp(0.15, 1.0);
        for (idx, binding) in hud.bindings.iter().enumerate() {
            let highlighted =
                dragging_index == Some(idx) || (hud.edit_mode && hud.selected_binding == Some(idx));
            draw_binding_glyph(
                renderer,
                draw_rect,
                clip_bounds,
                binding,
                alpha,
                highlighted,
                hud.edit_mode,
            );
        }
    }

    if hud.show_crosshair {
        draw_dynamic_crosshair(renderer, draw_rect, hud.fps_locked);
    }

    if hud.macro_recording {
        draw_status_pill(
            renderer,
            Point::new(draw_rect.x + 12.0, draw_rect.y + 12.0),
            "● MAKRO KAYDEDİLİYOR — Ekrana tıkla / kaydır",
            Color::from_rgba(0.82, 0.14, 0.20, 0.88),
            Color::from_rgba(1.0, 0.45, 0.48, 0.95),
            clip_bounds,
        );
    } else if let Some(pill) = &hud.telemetry_pill {
        draw_status_pill(
            renderer,
            Point::new(draw_rect.x + 12.0, draw_rect.y + 12.0),
            pill,
            Color::from_rgba(0.06, 0.08, 0.12, 0.78),
            Color::from_rgba(0.35, 0.78, 0.98, 0.65),
            clip_bounds,
        );
    }
}

fn draw_edit_mode_frame(
    renderer: &mut cosmic::Renderer,
    draw_rect: Rectangle,
    clip_bounds: Rectangle,
) {
    renderer.fill_quad(
        renderer::Quad {
            bounds: draw_rect,
            border: Border {
                color: Color::from_rgba(0.28, 0.82, 1.0, 0.90),
                width: 2.5,
                radius: border::Radius::from(6.0),
            },
            ..renderer::Quad::default()
        },
        Background::Color(Color::from_rgba(0.05, 0.16, 0.24, 0.14)),
    );
    draw_status_pill(
        renderer,
        Point::new(
            draw_rect.x + draw_rect.width * 0.5 - 165.0,
            draw_rect.y + 12.0,
        ),
        "F2 HUD DÜZENLEME • Tuşları sürükle-bırak konumlandır",
        Color::from_rgba(0.07, 0.34, 0.52, 0.90),
        Color::from_rgba(0.45, 0.88, 1.0, 0.95),
        clip_bounds,
    );
}

fn draw_binding_glyph(
    renderer: &mut cosmic::Renderer,
    draw_rect: Rectangle,
    clip_bounds: Rectangle,
    binding: &ControlBinding,
    alpha: f32,
    highlighted: bool,
    edit_mode: bool,
) {
    let Some(pos) = binding.primary_position() else {
        return;
    };
    let cx = draw_rect.x + pos.x * draw_rect.width;
    let cy = draw_rect.y + pos.y * draw_rect.height;

    match binding {
        ControlBinding::DPad { radius, .. } => {
            draw_dpad_glyph(
                renderer,
                draw_rect,
                clip_bounds,
                cx,
                cy,
                *radius,
                pos,
                alpha,
                highlighted,
                edit_mode,
            );
        }
        ControlBinding::MobaSkillShot { range_radius, .. } => {
            let halo_r = (range_radius * draw_rect.height * 0.55).clamp(24.0, 56.0);
            let accent = if highlighted {
                Color::from_rgba(1.0, 0.84, 0.28, 1.0)
            } else {
                Color::from_rgba(0.84, 0.52, 1.0, alpha)
            };
            draw_circle(
                renderer,
                cx,
                cy,
                halo_r,
                Color::from_rgba(0.24, 0.10, 0.36, alpha * 0.35),
                accent,
                if highlighted { 2.5 } else { 1.5 },
            );
            draw_keycap_badge(
                renderer,
                cx,
                cy,
                19.0,
                &binding.short_key_label(),
                accent,
                alpha,
                highlighted,
                clip_bounds,
            );
        }
        ControlBinding::Swipe { to, .. } => {
            let tx = draw_rect.x + to.x * draw_rect.width;
            let ty = draw_rect.y + to.y * draw_rect.height;
            let accent = if highlighted {
                Color::from_rgba(1.0, 0.84, 0.28, 1.0)
            } else {
                Color::from_rgba(0.35, 0.94, 0.68, alpha)
            };
            draw_circle(
                renderer,
                tx,
                ty,
                8.0,
                Color::from_rgba(0.35, 0.94, 0.68, alpha * 0.65),
                accent,
                1.5,
            );
            draw_keycap_badge(
                renderer,
                cx,
                cy,
                18.0,
                &binding.short_key_label(),
                accent,
                alpha,
                highlighted,
                clip_bounds,
            );
        }
        _ => draw_default_binding_glyph(
            renderer,
            clip_bounds,
            binding,
            cx,
            cy,
            pos,
            alpha,
            highlighted,
            edit_mode,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_default_binding_glyph(
    renderer: &mut cosmic::Renderer,
    clip_bounds: Rectangle,
    binding: &ControlBinding,
    cx: f32,
    cy: f32,
    pos: NormalizedPoint,
    alpha: f32,
    highlighted: bool,
    edit_mode: bool,
) {
    let accent = match binding.hud_kind() {
        HudControlKind::FpsAim => Color::from_rgba(0.24, 0.92, 0.98, alpha),
        HudControlKind::Macro => Color::from_rgba(0.98, 0.68, 0.24, alpha),
        _ => Color::from_rgba(0.45, 0.78, 1.0, alpha),
    };
    let border_col = if highlighted {
        Color::from_rgba(1.0, 0.84, 0.28, 1.0)
    } else {
        accent
    };
    draw_keycap_badge(
        renderer,
        cx,
        cy,
        19.0,
        &binding.short_key_label(),
        border_col,
        alpha,
        highlighted,
        clip_bounds,
    );
    if edit_mode {
        let coords = format!("({:.2},{:.2})", pos.x, pos.y);
        draw_centered_label(
            renderer,
            cx,
            cy + 27.0,
            84.0,
            &coords,
            10.0,
            0.95,
            clip_bounds,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_dpad_glyph(
    renderer: &mut cosmic::Renderer,
    draw_rect: Rectangle,
    clip_bounds: Rectangle,
    cx: f32,
    cy: f32,
    radius: f32,
    pos: NormalizedPoint,
    alpha: f32,
    highlighted: bool,
    edit_mode: bool,
) {
    let r = (radius * draw_rect.height).clamp(38.0, 96.0);
    let ring_color = if highlighted {
        Color::from_rgba(0.98, 0.78, 0.24, (alpha + 0.15).min(1.0))
    } else {
        Color::from_rgba(0.32, 0.80, 1.0, alpha)
    };
    draw_circle(
        renderer,
        cx,
        cy,
        r,
        Color::from_rgba(0.06, 0.10, 0.16, alpha * 0.45),
        ring_color,
        if highlighted { 2.5 } else { 1.8 },
    );
    let offset = r * 0.64;
    for (lbl, ox, oy) in [
        ("W", 0.0, -offset),
        ("S", 0.0, offset),
        ("A", -offset, 0.0),
        ("D", offset, 0.0),
    ] {
        draw_circle(
            renderer,
            cx + ox,
            cy + oy,
            12.0,
            Color::from_rgba(0.09, 0.13, 0.20, (alpha * 0.9).min(0.95)),
            ring_color,
            1.2,
        );
        draw_centered_label(
            renderer,
            cx + ox,
            cy + oy,
            24.0,
            lbl,
            11.0,
            alpha,
            clip_bounds,
        );
    }
    if edit_mode {
        let coords = format!("({:.2},{:.2})", pos.x, pos.y);
        draw_centered_label(
            renderer,
            cx,
            cy + r + 10.0,
            92.0,
            &coords,
            10.0,
            0.95,
            clip_bounds,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_keycap_badge(
    renderer: &mut cosmic::Renderer,
    cx: f32,
    cy: f32,
    radius: f32,
    label: &str,
    border_color: Color,
    alpha: f32,
    highlighted: bool,
    clip_bounds: Rectangle,
) {
    draw_circle(
        renderer,
        cx,
        cy,
        radius,
        Color::from_rgba(0.07, 0.10, 0.15, (alpha * 0.82).min(0.92)),
        border_color,
        if highlighted { 2.6 } else { 1.6 },
    );
    draw_centered_label(
        renderer,
        cx,
        cy,
        radius * 2.1,
        label,
        12.0,
        alpha,
        clip_bounds,
    );
}

fn draw_circle(
    renderer: &mut cosmic::Renderer,
    cx: f32,
    cy: f32,
    radius: f32,
    fill: Color,
    stroke: Color,
    stroke_width: f32,
) {
    renderer.fill_quad(
        renderer::Quad {
            bounds: Rectangle {
                x: cx - radius,
                y: cy - radius,
                width: radius * 2.0,
                height: radius * 2.0,
            },
            border: Border {
                color: stroke,
                width: stroke_width,
                radius: border::Radius::from(radius),
            },
            ..renderer::Quad::default()
        },
        Background::Color(fill),
    );
}

fn draw_dynamic_crosshair(renderer: &mut cosmic::Renderer, draw_rect: Rectangle, locked: bool) {
    let cx = draw_rect.x + draw_rect.width * 0.5;
    let cy = draw_rect.y + draw_rect.height * 0.5;
    let color = if locked {
        Color::from_rgba(0.20, 1.0, 0.62, 0.92)
    } else {
        Color::from_rgba(0.95, 0.98, 1.0, 0.55)
    };
    let arm = 8.0;
    let gap = 4.0;
    let thick = 2.0;

    for bounds in [
        Rectangle {
            x: cx - gap - arm,
            y: cy - thick * 0.5,
            width: arm,
            height: thick,
        },
        Rectangle {
            x: cx + gap,
            y: cy - thick * 0.5,
            width: arm,
            height: thick,
        },
        Rectangle {
            x: cx - thick * 0.5,
            y: cy - gap - arm,
            width: thick,
            height: arm,
        },
        Rectangle {
            x: cx - thick * 0.5,
            y: cy + gap,
            width: thick,
            height: arm,
        },
    ] {
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                ..renderer::Quad::default()
            },
            Background::Color(color),
        );
    }
}

fn draw_status_pill(
    renderer: &mut cosmic::Renderer,
    origin: Point,
    label: &str,
    bg: Color,
    border_col: Color,
    clip_bounds: Rectangle,
) {
    #[allow(clippy::cast_precision_loss)]
    let est_width = ((label.chars().count() as f32) * 7.2 + 22.0).clamp(120.0, 420.0);
    let height = 24.0;
    renderer.fill_quad(
        renderer::Quad {
            bounds: Rectangle {
                x: origin.x,
                y: origin.y,
                width: est_width,
                height,
            },
            border: Border {
                color: border_col,
                width: 1.2,
                radius: border::Radius::from(12.0),
            },
            ..renderer::Quad::default()
        },
        Background::Color(bg),
    );
    draw_centered_label(
        renderer,
        origin.x + est_width * 0.5,
        origin.y + height * 0.5,
        est_width - 8.0,
        label,
        11.5,
        0.96,
        clip_bounds,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_centered_label(
    renderer: &mut cosmic::Renderer,
    cx: f32,
    cy: f32,
    max_width: f32,
    content: &str,
    size_px: f32,
    alpha: f32,
    clip_bounds: Rectangle,
) {
    renderer.fill_text(
        text::Text {
            content: content.to_string(),
            bounds: Size::new(max_width.max(16.0), size_px * 1.6),
            size: Pixels(size_px),
            line_height: LineHeight::default(),
            font: renderer.default_font(),
            align_x: TextAlignment::Center,
            align_y: Vertical::Center,
            shaping: Shaping::Basic,
            wrapping: Wrapping::None,
            ellipsize: Ellipsize::None,
        },
        Point::new(cx, cy),
        Color::from_rgba(0.96, 0.98, 1.0, alpha.clamp(0.35, 1.0)),
        clip_bounds,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmodroid_input::KeymapProfile;

    #[test]
    fn hit_tests_and_normalizes_hud_bindings_accurately() {
        let prof = KeymapProfile::fps_template("com.tencent.ig");
        let rect = Rectangle {
            x: 100.0,
            y: 50.0,
            width: 1000.0,
            height: 500.0,
        };
        // D-Pad is at (0.16, 0.75) -> (260, 425)
        assert_eq!(
            hit_test_hud_binding(&prof.bindings, Point::new(260.0, 425.0), rect),
            Some(0)
        );
        // Jump Tap is at (0.90, 0.72) -> (1000, 410)
        assert_eq!(
            hit_test_hud_binding(&prof.bindings, Point::new(1000.0, 410.0), rect),
            Some(2)
        );
        assert_eq!(
            hit_test_hud_binding(&prof.bindings, Point::new(105.0, 55.0), rect),
            None
        );
        let norm = point_to_normalized(Point::new(600.0, 300.0), rect);
        assert!((norm.x - 0.5).abs() < 0.001);
        assert!((norm.y - 0.5).abs() < 0.001);
    }
}
