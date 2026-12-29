//! Visual COSMIC Keymapper Editor drawer (`ContextPage::KeymapperEditor`) supporting
//! `FPS` / `MOBA` / `RPG` presets, normalized coordinate editing, Wayland `FPS` pointer lock,
//! and dual-mode Linux Gamepad configuration.

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget;
use cosmodroid_input::{ControlBinding, GamepadMode, KeymapPresetKind};

use crate::app::Message;
use crate::state::UiState;
use crate::views::{cosmic_card, h_spacer};

pub fn drawer_view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let km = &state.keymapper;

    let mut col = widget::column::with_capacity(8).spacing(sp.space_s);
    col = col.push(profile_header_card(state));
    col = col.push(fps_and_gamepad_card(state));
    col = col.push(add_binding_card(state));
    col = col.push(bindings_list_card(state));

    let save_row = widget::row::with_capacity(2)
        .push(
            widget::button::suggested("Profili Kaydet (.ron)").on_press(Message::SaveKeymapProfile),
        )
        .push(
            widget::button::destructive("Profili Sil").on_press(Message::DeleteKeymapProfile(
                km.active_profile.package_name.clone(),
            )),
        )
        .spacing(sp.space_s)
        .align_y(Alignment::Center);
    col = col.push(save_row);

    col.into()
}

fn profile_header_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let km = &state.keymapper;

    let presets = widget::row::with_capacity(3)
        .push(
            widget::button::standard("FPS Şablonu")
                .on_press(Message::ApplyKeymapPreset(KeymapPresetKind::Fps)),
        )
        .push(
            widget::button::standard("MOBA Şablonu")
                .on_press(Message::ApplyKeymapPreset(KeymapPresetKind::Moba)),
        )
        .push(
            widget::button::standard("RPG Şablonu")
                .on_press(Message::ApplyKeymapPreset(KeymapPresetKind::Rpg)),
        )
        .spacing(sp.space_xs);

    let mut card = widget::column::with_capacity(km.saved_profiles.len() + 4)
        .push(widget::text::title4("Oyun Profili (.ron)"))
        .push(
            widget::text_input(
                "Android paket ID (örn. com.supercell.brawlstars)",
                &km.package_input,
            )
            .on_input(Message::KeymapPackageChanged)
            .width(Length::Fill),
        )
        .push(presets)
        .spacing(sp.space_xs);

    if !km.saved_profiles.is_empty() {
        let mut saved_row = widget::row::with_capacity(km.saved_profiles.len())
            .spacing(sp.space_xxs)
            .align_y(Alignment::Center);
        for prof in km.saved_profiles.iter().take(4) {
            let is_active = prof.package_name == km.active_profile.package_name;
            let btn = if is_active {
                widget::button::suggested(&prof.package_name)
            } else {
                widget::button::standard(&prof.package_name)
            }
            .on_press(Message::SelectSavedKeymap(prof.package_name.clone()));
            saved_row = saved_row.push(btn);
        }
        card = card
            .push(widget::text::caption("Kayıtlı Profiller"))
            .push(saved_row);
    }

    cosmic_card(card)
}

fn fps_and_gamepad_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let km = &state.keymapper;

    let lock_label = if km.fps_pointer_locked {
        "FPS Fare Kilidi: AÇIK (F1 / Esc ile Çöz)"
    } else {
        "FPS Fare Kilidi: KAPALI (F1 ile Kilitle)"
    };
    let lock_btn = if km.fps_pointer_locked {
        widget::button::suggested(lock_label)
    } else {
        widget::button::standard(lock_label)
    }
    .on_press(Message::ToggleFpsPointerLock);

    let mode = km.active_profile.gamepad_mode;
    let gp_mode_row = widget::row::with_capacity(3)
        .push(gamepad_mode_btn(
            "Dokunmatik Eşleme",
            mode == GamepadMode::TouchMapped,
            GamepadMode::TouchMapped,
        ))
        .push(gamepad_mode_btn(
            "Doğal Passthrough",
            mode == GamepadMode::NativePassthrough,
            GamepadMode::NativePassthrough,
        ))
        .push(widget::button::standard("Gamepad Tara").on_press(Message::RefreshGamepads))
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    let pads_summary = if km.gamepads.is_empty() {
        "Bağlı Linux gamepad algılanmadı (/dev/input/js*).".into()
    } else {
        km.gamepads
            .iter()
            .map(|g| format!("{} [{}]", g.name, g.layout.label()))
            .collect::<Vec<_>>()
            .join(" • ")
    };

    cosmic_card(
        widget::column::with_capacity(5)
            .push(widget::text::title4("Wayland FPS Kilidi & Gamepad"))
            .push(widget::text::caption(&km.wayland_fps_summary))
            .push(lock_btn)
            .push(gp_mode_row)
            .push(widget::text::caption(pads_summary))
            .spacing(sp.space_xs),
    )
}

fn gamepad_mode_btn(label: &str, active: bool, mode: GamepadMode) -> Element<'_, Message> {
    if active {
        widget::button::suggested(label)
            .on_press(Message::SetGamepadMode(mode))
            .into()
    } else {
        widget::button::standard(label)
            .on_press(Message::SetGamepadMode(mode))
            .into()
    }
}

fn add_binding_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let km = &state.keymapper;

    let kinds = widget::row::with_capacity(5)
        .push(kind_chip("Tap", km.new_binding_kind == 0, 0))
        .push(kind_chip("D-Pad", km.new_binding_kind == 1, 1))
        .push(kind_chip("FPS Aim", km.new_binding_kind == 2, 2))
        .push(kind_chip("MOBA", km.new_binding_kind == 3, 3))
        .push(kind_chip("Swipe", km.new_binding_kind == 4, 4))
        .spacing(sp.space_xxs);

    let key_label_row = widget::row::with_capacity(2)
        .push(
            widget::text_input("Tuş (örn. KeyE / Space)", &km.new_key_input)
                .on_input(Message::KeymapNewKeyChanged)
                .width(Length::FillPortion(1)),
        )
        .push(
            widget::text_input("Etiket (örn. Ateş / Zıpla)", &km.new_label_input)
                .on_input(Message::KeymapNewLabelChanged)
                .width(Length::FillPortion(1)),
        )
        .spacing(sp.space_xs);

    let coord_row = widget::row::with_capacity(3)
        .push(
            widget::text_input("X (0.0..1.0)", &km.new_x_input)
                .on_input(Message::KeymapNewXChanged)
                .width(Length::FillPortion(1)),
        )
        .push(
            widget::text_input("Y (0.0..1.0)", &km.new_y_input)
                .on_input(Message::KeymapNewYChanged)
                .width(Length::FillPortion(1)),
        )
        .push(widget::button::suggested("+ Ekle").on_press(Message::AddKeymapBinding))
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    cosmic_card(
        widget::column::with_capacity(4)
            .push(widget::text::title4("Yeni Dokunmatik Kontrol Ekle"))
            .push(kinds)
            .push(key_label_row)
            .push(coord_row)
            .spacing(sp.space_xs),
    )
}

fn kind_chip(label: &str, selected: bool, idx: usize) -> Element<'_, Message> {
    if selected {
        widget::button::suggested(label)
            .on_press(Message::KeymapNewKindSelected(idx))
            .into()
    } else {
        widget::button::standard(label)
            .on_press(Message::KeymapNewKindSelected(idx))
            .into()
    }
}

fn bindings_list_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let prof = &state.keymapper.active_profile;

    let mut col = widget::column::with_capacity(prof.bindings.len() + 3)
        .push(widget::text::title4(format!(
            "Aktif Atamalar ({})",
            prof.bindings.len()
        )))
        .spacing(sp.space_xs);

    if prof
        .bindings
        .iter()
        .any(|b| matches!(b, ControlBinding::FpsAim { .. }))
    {
        let sens_row = widget::row::with_capacity(3)
            .push(widget::text::caption("FPS Fare Hassasiyeti:"))
            .push(widget::button::standard("−0.2").on_press(Message::AdjustFpsSensitivity(-0.2)))
            .push(widget::button::standard("+0.2").on_press(Message::AdjustFpsSensitivity(0.2)))
            .spacing(sp.space_xs)
            .align_y(Alignment::Center);
        col = col.push(sens_row);
    }

    if prof.bindings.is_empty() {
        col = col.push(widget::text::caption(
            "Bu profilde henüz kontrol yok. Yukarıdan şablon seçin veya yeni tuş ekleyin.",
        ));
    } else {
        for (idx, binding) in prof.bindings.iter().enumerate() {
            col = col.push(
                widget::row::with_capacity(3)
                    .push(widget::text::caption(binding.summary()))
                    .push(h_spacer())
                    .push(
                        widget::button::destructive("Sil")
                            .on_press(Message::RemoveKeymapBinding(idx)),
                    )
                    .spacing(sp.space_xs)
                    .align_y(Alignment::Center),
            );
        }
    }

    cosmic_card(col)
}
