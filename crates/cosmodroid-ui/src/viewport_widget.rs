//! Interactive embedded Android display widget rendering live RGBA8888 frames inside
//! `libcosmic` with aspect-ratio-preserving mouse, touch-drag, scroll, and keyboard forwarding.

use std::time::Instant;

use cosmic::Element;
use cosmic::iced::advanced::image::Renderer as ImageRenderer;
use cosmic::iced::advanced::widget::{Tree, tree};
use cosmic::iced::advanced::{
    Clipboard, Renderer as _, Shell, Widget, image, layout, mouse, renderer,
};
use cosmic::iced::keyboard::key::Named;
use cosmic::iced::{
    Background, Border, Color, Event, Length, Point, Radians, Rectangle, Size, border, keyboard,
};
use cosmodroid_input::NormalizedPoint;

use crate::display_bridge::fit_aspect_ratio;
use crate::viewport_hud::{
    ViewportHudConfig, draw_viewport_hud, hit_test_hud_binding, point_to_normalized,
};
use crate::vnc_client::VncInputCommand;

/// Unified input event emitted by [`AndroidViewportWidget`]:
/// fast RFB pointer/ASCII key events, Turkish/Unicode IME text, host `Ctrl+V` paste,
/// `F2` live HUD drag-drop positioning, visual macro capture, and live keymapper execution.
#[derive(Debug, Clone, PartialEq)]
pub enum ViewportInputEvent {
    /// Standard RFB pointer or ASCII/Named key sent straight to QEMU VNC / D-Bus.
    Vnc(VncInputCommand),
    /// Non-ASCII printable Unicode text (e.g. Turkish `ğ, ü, ş, ı, İ, ö, ç`) routed over ADB IME.
    UnicodeText(String),
    /// Host `Ctrl+V` paste request inside the focused Android viewport.
    PasteFromHost,
    /// Repositioned a keymapper control via `F2` live HUD drag-and-drop.
    MoveHudBinding {
        index: usize,
        position: NormalizedPoint,
    },
    /// Selected a keymapper control in `F2` HUD edit mode.
    SelectHudBinding(usize),
    /// Captured a tap gesture while Visual Macro Recording is active.
    MacroTap {
        position: NormalizedPoint,
        hold_ms: u32,
    },
    /// Captured a swipe gesture while Visual Macro Recording is active.
    MacroSwipe {
        from: NormalizedPoint,
        to: NormalizedPoint,
        duration_ms: u32,
    },
    /// Live mapped key press/release routed to the active Keymapper profile (`WASD`/Skill/Macro).
    KeymapKey { code: String, pressed: bool },
    /// MOBA right-click movement steer around the D-Pad anchor.
    MobaRightClick {
        position: NormalizedPoint,
        pressed: bool,
    },
}

#[derive(Debug, Default)]
struct ViewportInteractionState {
    focused: bool,
    button_mask: u8,
    last_guest_pos: (u16, u16),
    dragging_hud_binding: Option<usize>,
    macro_press_origin: Option<(NormalizedPoint, Instant)>,
    moba_rmb_active: bool,
}

/// Live interactive Android viewport widget with optional backing `image::Handle` (omitted when
/// backed by the `wgpu` CAS GPU Shader layer in a `Stack`) plus transparent `F2` Keymapper HUD.
pub struct AndroidViewportWidget<Message> {
    backing_image: Option<image::Handle>,
    guest_width: u32,
    guest_height: u32,
    hud: ViewportHudConfig,
    on_input: Box<dyn Fn(ViewportInputEvent) -> Message>,
}

impl<Message> AndroidViewportWidget<Message> {
    /// Creates an interactive Android viewport presenting `backing_image` (or transparent overlay
    /// when `None` over the `wgpu` CAS shader) with the given [`ViewportHudConfig`].
    pub fn new(
        backing_image: Option<image::Handle>,
        guest_width: u32,
        guest_height: u32,
        hud: ViewportHudConfig,
        on_input: impl Fn(ViewportInputEvent) -> Message + 'static,
    ) -> Self {
        Self {
            backing_image,
            guest_width: guest_width.max(1),
            guest_height: guest_height.max(1),
            hud,
            on_input: Box::new(on_input),
        }
    }

    fn compute_draw_rect(&self, bounds: Rectangle) -> Rectangle {
        let (fit_w, fit_h) = fit_aspect_ratio(
            self.guest_width,
            self.guest_height,
            bounds.width,
            bounds.height,
        );
        Rectangle {
            x: bounds.x + (bounds.width - fit_w) * 0.5,
            y: bounds.y + (bounds.height - fit_h) * 0.5,
            width: fit_w,
            height: fit_h,
        }
    }
}

impl<Message: 'static> From<AndroidViewportWidget<Message>> for Element<'_, Message> {
    fn from(widget: AndroidViewportWidget<Message>) -> Self {
        Element::new(widget)
    }
}

impl<Message> Widget<Message, cosmic::Theme, cosmic::Renderer> for AndroidViewportWidget<Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ViewportInteractionState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ViewportInteractionState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &cosmic::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut cosmic::Renderer,
        _theme: &cosmic::Theme,
        _style: &renderer::Style,
        layout: layout::Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<ViewportInteractionState>();
        let draw_rect = self.compute_draw_rect(bounds);

        if let Some(handle) = &self.backing_image {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: Border {
                        color: if state.focused {
                            Color::from_rgba(0.35, 0.72, 0.98, 0.65)
                        } else {
                            Color::from_rgba(1.0, 1.0, 1.0, 0.08)
                        },
                        width: if state.focused { 1.5 } else { 1.0 },
                        radius: border::Radius::from(8.0),
                    },
                    ..renderer::Quad::default()
                },
                Background::Color(Color::from_rgb(0.04, 0.05, 0.07)),
            );
            if draw_rect.width >= 1.0 && draw_rect.height >= 1.0 {
                renderer.draw_image(
                    image::Image {
                        handle: handle.clone(),
                        filter_method: image::FilterMethod::Linear,
                        rotation: Radians(0.0),
                        border_radius: border::Radius::from(6.0),
                        opacity: 1.0,
                        snap: true,
                    },
                    draw_rect,
                    bounds,
                );
            }
        } else if state.focused {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: Border {
                        color: Color::from_rgba(0.35, 0.78, 0.98, 0.55),
                        width: 1.5,
                        radius: border::Radius::from(6.0),
                    },
                    ..renderer::Quad::default()
                },
                Background::Color(Color::TRANSPARENT),
            );
        }

        draw_viewport_hud(
            renderer,
            draw_rect,
            bounds,
            &self.hud,
            state.dragging_hud_binding,
        );
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: layout::Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &cosmic::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<ViewportInteractionState>();
        let draw_rect = self.compute_draw_rect(layout.bounds());

        match event {
            Event::Mouse(mouse_evt) => {
                self.handle_mouse_event(state, *mouse_evt, draw_rect, cursor, shell);
            }
            Event::Keyboard(kbd_evt) if state.focused && !self.hud.edit_mode => {
                self.handle_keyboard_event(kbd_evt, shell);
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: layout::Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &cosmic::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<ViewportInteractionState>();
        let draw_rect = self.compute_draw_rect(layout.bounds());
        if self.hud.edit_mode {
            if state.dragging_hud_binding.is_some() {
                return mouse::Interaction::Grabbing;
            }
            if let Some(pos) = cursor.position()
                && hit_test_hud_binding(&self.hud.bindings, pos, draw_rect).is_some()
            {
                return mouse::Interaction::Grab;
            }
            return mouse::Interaction::Crosshair;
        }
        if cursor.position().is_some_and(|p| draw_rect.contains(p)) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::Idle
        }
    }
}

impl<Message> AndroidViewportWidget<Message> {
    fn publish_pointer(&self, shell: &mut Shell<'_, Message>, x: u16, y: u16, button_mask: u8) {
        shell.publish((self.on_input)(ViewportInputEvent::Vnc(
            VncInputCommand::Pointer { x, y, button_mask },
        )));
    }

    fn handle_hud_edit_mouse(
        &self,
        state: &mut ViewportInteractionState,
        mouse_evt: mouse::Event,
        draw_rect: Rectangle,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, Message>,
    ) {
        match mouse_evt {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                if let Some(pos) = cursor.position()
                    && let Some(idx) = hit_test_hud_binding(&self.hud.bindings, pos, draw_rect)
                {
                    state.dragging_hud_binding = Some(idx);
                    shell.publish((self.on_input)(ViewportInputEvent::SelectHudBinding(idx)));
                    shell.capture_event();
                }
            }
            mouse::Event::CursorMoved { position } => {
                if let Some(idx) = state.dragging_hud_binding {
                    let norm = point_to_normalized(position, draw_rect);
                    shell.publish((self.on_input)(ViewportInputEvent::MoveHudBinding {
                        index: idx,
                        position: norm,
                    }));
                    shell.capture_event();
                }
            }
            mouse::Event::ButtonReleased(mouse::Button::Left)
                if state.dragging_hud_binding.take().is_some() =>
            {
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn handle_mouse_event(
        &self,
        state: &mut ViewportInteractionState,
        mouse_evt: mouse::Event,
        draw_rect: Rectangle,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, Message>,
    ) {
        if self.hud.edit_mode {
            self.handle_hud_edit_mouse(state, mouse_evt, draw_rect, cursor, shell);
            return;
        }
        match mouse_evt {
            mouse::Event::CursorMoved { position } => {
                if state.moba_rmb_active {
                    let norm = point_to_normalized(position, draw_rect);
                    shell.publish((self.on_input)(ViewportInputEvent::MobaRightClick {
                        position: norm,
                        pressed: true,
                    }));
                    return;
                }
                if let Some((gx, gy)) =
                    map_point_to_guest(position, draw_rect, self.guest_width, self.guest_height)
                {
                    state.last_guest_pos = (gx, gy);
                    self.publish_pointer(shell, gx, gy, state.button_mask);
                } else if state.button_mask != 0 {
                    let (gx, gy) = clamp_point_to_guest(
                        position,
                        draw_rect,
                        self.guest_width,
                        self.guest_height,
                    );
                    state.last_guest_pos = (gx, gy);
                    self.publish_pointer(shell, gx, gy, state.button_mask);
                }
            }
            mouse::Event::ButtonPressed(btn) => {
                let inside = cursor.position().and_then(|pos| {
                    map_point_to_guest(pos, draw_rect, self.guest_width, self.guest_height)
                        .map(|g| (pos, g))
                });
                if let Some((pos, (gx, gy))) = inside {
                    state.focused = true;
                    if btn == mouse::Button::Right
                        && self.hud.keymap_runtime_active
                        && self.hud.moba_right_click_move
                    {
                        state.moba_rmb_active = true;
                        shell.publish((self.on_input)(ViewportInputEvent::MobaRightClick {
                            position: point_to_normalized(pos, draw_rect),
                            pressed: true,
                        }));
                        shell.capture_event();
                        return;
                    }
                    if btn == mouse::Button::Left && self.hud.macro_recording {
                        state.macro_press_origin =
                            Some((point_to_normalized(pos, draw_rect), Instant::now()));
                    }
                    state.last_guest_pos = (gx, gy);
                    state.button_mask |= mouse_button_bit(btn);
                    self.publish_pointer(shell, gx, gy, state.button_mask);
                    shell.capture_event();
                } else {
                    state.focused = false;
                }
            }
            mouse::Event::ButtonReleased(btn) => {
                self.handle_mouse_button_released(state, btn, draw_rect, cursor, shell);
            }
            mouse::Event::WheelScrolled { delta } => {
                let Some(pos) = cursor.position() else {
                    return;
                };
                let Some((gx, gy)) =
                    map_point_to_guest(pos, draw_rect, self.guest_width, self.guest_height)
                else {
                    return;
                };
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } | mouse::ScrollDelta::Pixels { y, .. } => y,
                };
                let scroll_bit = if dy > 0.0 {
                    1u8 << 3
                } else if dy < 0.0 {
                    1u8 << 4
                } else {
                    return;
                };
                self.publish_pointer(shell, gx, gy, state.button_mask | scroll_bit);
                self.publish_pointer(shell, gx, gy, state.button_mask);
                shell.capture_event();
            }
            mouse::Event::CursorEntered | mouse::Event::CursorLeft => {}
        }
    }

    fn handle_mouse_button_released(
        &self,
        state: &mut ViewportInteractionState,
        btn: mouse::Button,
        draw_rect: Rectangle,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, Message>,
    ) {
        if btn == mouse::Button::Right && state.moba_rmb_active {
            state.moba_rmb_active = false;
            let norm = cursor
                .position()
                .map_or(NormalizedPoint::new(0.5, 0.5), |p| {
                    point_to_normalized(p, draw_rect)
                });
            shell.publish((self.on_input)(ViewportInputEvent::MobaRightClick {
                position: norm,
                pressed: false,
            }));
            shell.capture_event();
            return;
        }
        if btn == mouse::Button::Left
            && self.hud.macro_recording
            && let Some((from, started)) = state.macro_press_origin.take()
        {
            let to = cursor
                .position()
                .map_or(from, |p| point_to_normalized(p, draw_rect));
            let elapsed_ms = u32::try_from(started.elapsed().as_millis())
                .unwrap_or(60)
                .max(25);
            let dist = (to.x - from.x).hypot(to.y - from.y);
            if dist >= 0.035 {
                shell.publish((self.on_input)(ViewportInputEvent::MacroSwipe {
                    from,
                    to,
                    duration_ms: elapsed_ms.clamp(60, 2_000),
                }));
            } else {
                shell.publish((self.on_input)(ViewportInputEvent::MacroTap {
                    position: from,
                    hold_ms: elapsed_ms.clamp(30, 1_500),
                }));
            }
        }
        let bit = mouse_button_bit(btn);
        if (state.button_mask & bit) != 0 {
            state.button_mask &= !bit;
            let (gx, gy) = cursor.position().map_or(state.last_guest_pos, |pos| {
                clamp_point_to_guest(pos, draw_rect, self.guest_width, self.guest_height)
            });
            state.last_guest_pos = (gx, gy);
            self.publish_pointer(shell, gx, gy, state.button_mask);
            shell.capture_event();
        }
    }

    fn handle_keyboard_event(&self, kbd_evt: &keyboard::Event, shell: &mut Shell<'_, Message>) {
        match kbd_evt {
            keyboard::Event::KeyPressed {
                key,
                modified_key,
                modifiers,
                text,
                ..
            } => self.handle_key_pressed(key, modified_key, *modifiers, text.as_deref(), shell),
            keyboard::Event::KeyReleased {
                key,
                modified_key,
                modifiers,
                ..
            } => {
                if matches!(
                    key,
                    keyboard::Key::Named(Named::F1 | Named::F2 | Named::F9 | Named::F10)
                ) {
                    return;
                }
                if self.hud.keymap_runtime_active
                    && let Some(code) = iced_key_to_keymap_code(key)
                    && self.binding_uses_key(&code)
                {
                    shell.publish((self.on_input)(ViewportInputEvent::KeymapKey {
                        code,
                        pressed: false,
                    }));
                    shell.capture_event();
                    return;
                }
                if !modifiers.control()
                    && !modifiers.alt()
                    && matches!(modified_key, keyboard::Key::Character(s) if should_route_as_unicode_text(s))
                {
                    shell.capture_event();
                    return;
                }
                if let Some(keysym) =
                    iced_key_to_x11_keysym(modified_key).or_else(|| iced_key_to_x11_keysym(key))
                {
                    shell.publish((self.on_input)(ViewportInputEvent::Vnc(
                        VncInputCommand::Key {
                            down: false,
                            keysym,
                        },
                    )));
                    shell.capture_event();
                }
            }
            keyboard::Event::ModifiersChanged(_) => {}
        }
    }

    fn handle_key_pressed(
        &self,
        key: &keyboard::Key,
        modified_key: &keyboard::Key,
        modifiers: keyboard::Modifiers,
        text: Option<&str>,
        shell: &mut Shell<'_, Message>,
    ) {
        if matches!(
            key,
            keyboard::Key::Named(Named::F1 | Named::F2 | Named::F9 | Named::F10)
        ) {
            return;
        }
        if modifiers.control()
            && !modifiers.alt()
            && !modifiers.logo()
            && matches!(key, keyboard::Key::Character(c) if c.eq_ignore_ascii_case("v"))
        {
            shell.publish((self.on_input)(ViewportInputEvent::PasteFromHost));
            shell.capture_event();
            return;
        }
        if self.hud.keymap_runtime_active
            && !modifiers.control()
            && !modifiers.alt()
            && !modifiers.logo()
            && let Some(code) = iced_key_to_keymap_code(key)
            && self.binding_uses_key(&code)
        {
            shell.publish((self.on_input)(ViewportInputEvent::KeymapKey {
                code,
                pressed: true,
            }));
            shell.capture_event();
            return;
        }
        if !modifiers.control() && !modifiers.alt() && !modifiers.logo() {
            let unicode_candidate = text.or_else(|| match modified_key {
                keyboard::Key::Character(s) => Some(s.as_str()),
                _ => None,
            });
            if let Some(txt) = unicode_candidate
                && should_route_as_unicode_text(txt)
            {
                shell.publish((self.on_input)(ViewportInputEvent::UnicodeText(
                    txt.to_string(),
                )));
                shell.capture_event();
                return;
            }
        }
        if let Some(keysym) =
            iced_key_to_x11_keysym(modified_key).or_else(|| iced_key_to_x11_keysym(key))
        {
            shell.publish((self.on_input)(ViewportInputEvent::Vnc(
                VncInputCommand::Key { down: true, keysym },
            )));
            shell.capture_event();
        }
    }

    fn binding_uses_key(&self, code: &str) -> bool {
        self.hud.bindings.iter().any(|b| match b {
            cosmodroid_input::ControlBinding::DPad {
                up,
                down,
                left,
                right,
                ..
            } => {
                up.eq_ignore_ascii_case(code)
                    || down.eq_ignore_ascii_case(code)
                    || left.eq_ignore_ascii_case(code)
                    || right.eq_ignore_ascii_case(code)
            }
            cosmodroid_input::ControlBinding::Tap { key, .. }
            | cosmodroid_input::ControlBinding::Swipe { key, .. }
            | cosmodroid_input::ControlBinding::MobaSkillShot { key, .. }
            | cosmodroid_input::ControlBinding::RepeatTap { key, .. }
            | cosmodroid_input::ControlBinding::Macro { key, .. } => key.eq_ignore_ascii_case(code),
            cosmodroid_input::ControlBinding::FpsAim {
                toggle_lock_key, ..
            } => toggle_lock_key.eq_ignore_ascii_case(code),
        })
    }
}

/// Maps an `iced` [`keyboard::Key`] into `CosmoDroid`'s canonical keymapper code (`KeyW`, `Space`, etc.).
#[must_use]
pub fn iced_key_to_keymap_code(key: &keyboard::Key) -> Option<String> {
    match key {
        keyboard::Key::Named(named) => match named {
            Named::Tab => Some("Tab".into()),
            Named::Shift => Some("ShiftLeft".into()),
            Named::Control => Some("ControlLeft".into()),
            Named::F1 => Some("F1".into()),
            Named::F2 => Some("F2".into()),
            _ => None,
        },
        keyboard::Key::Character(ch) => {
            let mut chars = ch.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            if c == ' ' {
                Some("Space".into())
            } else if c.is_ascii_alphabetic() {
                Some(format!("Key{}", c.to_ascii_uppercase()))
            } else if c.is_ascii_digit() {
                Some(format!("Digit{c}"))
            } else {
                None
            }
        }
        keyboard::Key::Unidentified => None,
    }
}

/// Returns `true` when `text` contains printable non-ASCII Unicode characters (such as Turkish
/// `ğ, Ğ, ü, Ü, ş, Ş, ı, İ, ö, Ö, ç, Ç`) that QEMU's US-QWERTY VNC scancode table drops and
/// must be routed through `CosmoDroid`'s ADB Unicode IME bridge instead.
#[must_use]
pub fn should_route_as_unicode_text(text: &str) -> bool {
    !text.is_empty() && text.chars().any(|c| !c.is_ascii() && !c.is_control())
}

fn mouse_button_bit(button: mouse::Button) -> u8 {
    match button {
        mouse::Button::Left => 1 << 0,
        mouse::Button::Middle => 1 << 1,
        mouse::Button::Right => 1 << 2,
        _ => 0,
    }
}

/// Maps a host pointer point strictly inside `draw_rect` to guest pixel coordinates `(x, y)`.
#[must_use]
pub fn map_point_to_guest(
    point: Point,
    draw_rect: Rectangle,
    guest_w: u32,
    guest_h: u32,
) -> Option<(u16, u16)> {
    if !draw_rect.contains(point) || draw_rect.width <= 0.0 || draw_rect.height <= 0.0 {
        return None;
    }
    Some(clamp_point_to_guest(point, draw_rect, guest_w, guest_h))
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn clamp_point_to_guest(
    point: Point,
    draw_rect: Rectangle,
    guest_w: u32,
    guest_h: u32,
) -> (u16, u16) {
    let nx = ((point.x - draw_rect.x) / draw_rect.width).clamp(0.0, 1.0);
    let ny = ((point.y - draw_rect.y) / draw_rect.height).clamp(0.0, 1.0);
    let max_x = guest_w.saturating_sub(1).min(u32::from(u16::MAX)) as f32;
    let max_y = guest_h.saturating_sub(1).min(u32::from(u16::MAX)) as f32;
    ((nx * max_x).round() as u16, (ny * max_y).round() as u16)
}

/// Translates an `iced` logical keyboard [`keyboard::Key`] into an RFB / X11 keysym.
#[must_use]
pub fn iced_key_to_x11_keysym(key: &keyboard::Key) -> Option<u32> {
    match key {
        keyboard::Key::Named(named) => match named {
            Named::Backspace => Some(0xFF08),
            Named::Tab => Some(0xFF09),
            Named::Enter => Some(0xFF0D),
            Named::Escape => Some(0xFF1B),
            Named::Insert => Some(0xFF63),
            Named::Delete => Some(0xFFFF),
            Named::Home => Some(0xFF50),
            Named::End => Some(0xFF57),
            Named::PageUp => Some(0xFF55),
            Named::PageDown => Some(0xFF56),
            Named::ArrowLeft => Some(0xFF51),
            Named::ArrowUp => Some(0xFF52),
            Named::ArrowRight => Some(0xFF53),
            Named::ArrowDown => Some(0xFF54),
            Named::Shift => Some(0xFFE1),
            Named::Control => Some(0xFFE3),
            Named::Alt => Some(0xFFE9),
            Named::Super => Some(0xFFEB),
            Named::CapsLock => Some(0xFFE5),
            Named::F1 => Some(0xFFBE),
            Named::F2 => Some(0xFFBF),
            Named::F3 => Some(0xFFC0),
            Named::F4 => Some(0xFFC1),
            Named::F5 => Some(0xFFC2),
            Named::F6 => Some(0xFFC3),
            Named::F7 => Some(0xFFC4),
            Named::F8 => Some(0xFFC5),
            Named::F9 => Some(0xFFC6),
            Named::F10 => Some(0xFFC7),
            Named::F11 => Some(0xFFC8),
            Named::F12 => Some(0xFFC9),
            _ => None,
        },
        keyboard::Key::Character(s) => {
            let mut chars = s.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            let code = ch as u32;
            if (0x20..=0x7E).contains(&code) || (0xA0..=0xFF).contains(&code) {
                Some(code)
            } else if code >= 0x100 {
                Some(0x0100_0000 | code)
            } else {
                None
            }
        }
        keyboard::Key::Unidentified => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_letterboxed_pointer_coordinates_accurately() {
        let draw_rect = Rectangle {
            x: 100.0,
            y: 50.0,
            width: 800.0,
            height: 450.0,
        };
        assert_eq!(
            map_point_to_guest(Point::new(50.0, 50.0), draw_rect, 1920, 1080),
            None
        );
        assert_eq!(
            map_point_to_guest(Point::new(100.0, 50.0), draw_rect, 1920, 1080),
            Some((0, 0))
        );
        assert_eq!(
            map_point_to_guest(Point::new(500.0, 275.0), draw_rect, 1920, 1080),
            Some((960, 540))
        );
    }

    #[test]
    fn maps_ascii_unicode_and_named_keys_to_x11_keysyms() {
        assert_eq!(
            iced_key_to_x11_keysym(&keyboard::Key::Named(Named::Enter)),
            Some(0xFF0D)
        );
        assert_eq!(
            iced_key_to_x11_keysym(&keyboard::Key::Named(Named::Escape)),
            Some(0xFF1B)
        );
        assert_eq!(
            iced_key_to_x11_keysym(&keyboard::Key::Character("a".into())),
            Some(u32::from(b'a'))
        );
        assert_eq!(
            iced_key_to_x11_keysym(&keyboard::Key::Character("ğ".into())),
            Some(0x0100_0000 | ('ğ' as u32))
        );
    }

    #[test]
    fn routes_turkish_and_unicode_characters_via_ime_bridge() {
        for ch in [
            "ğ", "Ğ", "ü", "Ü", "ş", "Ş", "ı", "İ", "ö", "Ö", "ç", "Ç", "€",
        ] {
            assert!(
                should_route_as_unicode_text(ch),
                "expected '{ch}' to route via Unicode IME bridge"
            );
        }
        assert!(!should_route_as_unicode_text(""));
        assert!(!should_route_as_unicode_text("a"));
        assert!(!should_route_as_unicode_text("Hello 123!"));
        assert!(!should_route_as_unicode_text("\n"));
        assert!(!should_route_as_unicode_text("\x08"));
    }
}
