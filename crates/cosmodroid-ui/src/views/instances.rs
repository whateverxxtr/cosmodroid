//! Instances & Embedded Android Viewport view with BlueStacks-style side toolbar and FPS HUD.

use cosmic::Element;
use cosmic::iced::alignment::{Horizontal, Vertical};
use cosmic::iced::{Alignment, Length};
use cosmic::widget;
use cosmodroid_core::Orientation;

use crate::app::Message;
use crate::state::{ContextPage, UiState};
use crate::views::{cosmic_card, h_spacer, v_spacer};

pub fn view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();

    // Top multi-instance switcher strip
    let mut strip = widget::row::with_capacity(state.instances.len() + 3)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    for inst in &state.instances {
        let is_selected = state.viewport.active_instance_id == Some(inst.id);
        let eco_tag = if inst.eco_mode.enabled {
            " • ECO"
        } else {
            ""
        };
        let label = format!(
            "{} [{}{eco_tag}] ({})",
            inst.name,
            inst.hypervisor.as_str(),
            state.runtime_state_for(inst.id)
        );
        let btn = if is_selected {
            widget::button::suggested(label)
        } else {
            widget::button::standard(label)
        }
        .on_press(Message::OpenInstanceViewport(inst.id));
        strip = strip.push(btn);
    }

    strip =
        strip
            .push(h_spacer())
            .push(widget::button::standard("Çoklu Örnek / Sync").on_press(
                Message::ToggleContextPage(ContextPage::MultiInstanceManager),
            ))
            .push(
                widget::button::standard("+ Yeni Örnek")
                    .on_press(Message::ToggleContextPage(ContextPage::CreateInstance)),
            );

    // Embedded Android viewport canvas (zero-copy DMA-BUF / RGBA target)
    let viewport_canvas = build_viewport_canvas(state);

    // BlueStacks-style vertical side control bar
    let side_bar = build_side_toolbar(state);

    let main_row = widget::row::with_capacity(2)
        .push(viewport_canvas)
        .push(side_bar)
        .spacing(sp.space_s)
        .height(Length::Fill);

    widget::column::with_capacity(2)
        .push(strip)
        .push(main_row)
        .spacing(sp.space_s)
        .padding(sp.space_m)
        .height(Length::Fill)
        .into()
}

fn build_viewport_canvas(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let active = state
        .viewport
        .active_instance_id
        .and_then(|id| state.instances.iter().find(|i| i.id == id));

    let mut content = widget::column::with_capacity(6)
        .spacing(sp.space_s)
        .align_x(Alignment::Center);

    if state.viewport.show_fps_hud {
        content = content.push(build_viewport_hud(state));
    }

    if let Some(inst) = active {
        let status = state.runtime_state_for(inst.id);
        let grp = inst.group.as_deref().unwrap_or("Genel");
        content = content
            .push(widget::text::title3(&inst.name))
            .push(widget::text::caption(format!(
                "{} • Motor: {} • Grup: {grp} • {}x{} @ {} FPS • Durum: {status}",
                inst.device_profile.display_name,
                inst.hypervisor.as_str(),
                inst.display.width,
                inst.display.height,
                inst.effective_fps_cap()
            )))
            .push(widget::text::body(&state.viewport.status_banner));

        if let Some(sock) = &state.viewport.display_socket {
            let label = if sock == "native-window" {
                "Ekran Modu: Yerel QEMU/Wayland Penceresi (donanım hızlandırmalı)".to_string()
            } else {
                format!("D-Bus GL Soketi: {sock}")
            };
            content = content.push(widget::text::caption(label));
        }

        let controls = widget::row::with_capacity(6)
            .push(widget::button::suggested("Başlat").on_press(Message::StartInstance(inst.id)))
            .push(widget::button::standard("Duraklat").on_press(Message::PauseInstance(inst.id)))
            .push(widget::button::standard("Devam Et").on_press(Message::ResumeInstance(inst.id)))
            .push(
                widget::button::standard("Klonla (CoW)").on_press(Message::CloneInstance(inst.id)),
            )
            .push(
                widget::button::standard("Fabrika Sıfırla")
                    .on_press(Message::ResetInstance(inst.id)),
            )
            .push(widget::button::destructive("Durdur").on_press(Message::StopInstance(inst.id)))
            .spacing(sp.space_xs);
        content = content.push(controls);
    } else {
        content = content
            .push(widget::text::title3("Android Ekranı Hazır"))
            .push(widget::text::body(&state.viewport.status_banner))
            .push(
                widget::button::suggested("Yeni Örnek Oluştur")
                    .on_press(Message::ToggleContextPage(ContextPage::CreateInstance)),
            );
    }

    if state.viewport.show_keymap_overlay {
        content = content.push(build_keymap_overlay_card(state));
    }

    widget::container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .padding(sp.space_l)
        .class(cosmic::style::Container::Card)
        .into()
}

fn build_viewport_hud(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let sync_tag = if state.multi.sync_status.active {
        format!(
            "Sync: {} takipçi",
            state.multi.sync_status.follower_ids.len()
        )
    } else {
        "Sync: Kapalı".into()
    };
    widget::row::with_capacity(5)
        .push(widget::text::caption(format!(
            "Aktarım: {}",
            state.viewport.transport.label()
        )))
        .push(widget::text::caption(format!(
            "FPS: {:.1} ({:.1} ms)",
            state.viewport.fps, state.viewport.frame_time_ms
        )))
        .push(widget::text::caption(format!(
            "Yön: {}",
            match state.viewport.orientation {
                Orientation::Landscape => "Yatay",
                Orientation::Portrait => "Dikey",
            }
        )))
        .push(widget::text::caption(sync_tag))
        .push(widget::text::caption(format!(
            "Keymapper: {}",
            if state.viewport.show_keymap_overlay {
                "Açık"
            } else {
                "Kapalı"
            }
        )))
        .spacing(sp.space_m)
        .into()
}

fn build_keymap_overlay_card(state: &UiState) -> Element<'_, Message> {
    let km = &state.keymapper;
    let lock_badge = if km.fps_pointer_locked {
        "FPS Kilidi: AÇIK"
    } else {
        "FPS Kilidi: Kapalı (F1)"
    };
    let mut overlay_col = widget::column::with_capacity(km.active_profile.bindings.len() + 2)
        .push(widget::text::caption(format!(
            "Keymapper Katmanı: {} ({}) • {lock_badge} • Gamepad: {:?}",
            km.active_profile.profile_name,
            km.active_profile.package_name,
            km.active_profile.gamepad_mode
        )))
        .spacing(2);
    for binding in km.active_profile.bindings.iter().take(6) {
        overlay_col = overlay_col.push(widget::text::caption(format!("  • {}", binding.summary())));
    }
    cosmic_card(overlay_col)
}

fn build_side_toolbar(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let fps_btn = if state.keymapper.fps_pointer_locked {
        widget::button::suggested("FPS Kilidi: Açık")
    } else {
        widget::button::standard("FPS Kilidi (F1)")
    }
    .on_press(Message::ToggleFpsPointerLock);

    let eco_btn = if let Some(inst) = state
        .viewport
        .active_instance_id
        .and_then(|id| state.instances.iter().find(|i| i.id == id))
    {
        let label = if inst.eco_mode.enabled {
            "Eco-Mode: Açık"
        } else {
            "Eco-Mode"
        };
        let b = if inst.eco_mode.enabled {
            widget::button::suggested(label)
        } else {
            widget::button::standard(label)
        };
        b.on_press(Message::ToggleInstanceEcoMode(
            inst.id,
            !inst.eco_mode.enabled,
            cosmodroid_core::EcoModePolicy::ThrottleFps,
        ))
    } else {
        widget::button::standard("Eco-Mode").on_press(Message::ToggleContextPage(
            ContextPage::MultiInstanceManager,
        ))
    };

    let col = widget::column::with_capacity(13)
        .push(widget::text::caption("Kontrol"))
        .push(
            widget::button::standard(if state.viewport.orientation == Orientation::Landscape {
                "Dikey"
            } else {
                "Yatay"
            })
            .on_press(Message::ToggleOrientation),
        )
        .push(
            widget::button::standard(if state.viewport.muted {
                "Sesi Aç"
            } else {
                "Sessiz"
            })
            .on_press(Message::ToggleMute),
        )
        .push(
            widget::button::standard(if state.viewport.show_fps_hud {
                "FPS Gizle"
            } else {
                "FPS Göster"
            })
            .on_press(Message::ToggleFpsHud),
        )
        .push(
            widget::button::standard(if state.viewport.show_keymap_overlay {
                "Katman: Açık"
            } else {
                "Katman: Kapalı"
            })
            .on_press(Message::ToggleKeymapOverlay),
        )
        .push(fps_btn)
        .push(eco_btn)
        .push(
            widget::button::suggested("Keymapper Editörü")
                .on_press(Message::ToggleContextPage(ContextPage::KeymapperEditor)),
        )
        .push(
            widget::button::standard("Çoklu Örnek").on_press(Message::ToggleContextPage(
                ContextPage::MultiInstanceManager,
            )),
        )
        .push(v_spacer())
        .push(widget::button::standard("Geri").on_press(Message::AndroidNavBack))
        .push(widget::button::standard("Ana Sayfa").on_press(Message::AndroidNavHome))
        .push(
            widget::button::standard("Hızlı Ayarlar")
                .on_press(Message::ToggleContextPage(ContextPage::QuickControls)),
        )
        .spacing(sp.space_xs)
        .align_x(Alignment::Center);

    widget::container(cosmic_card(col))
        .width(Length::Fixed(148.0))
        .height(Length::Fill)
        .into()
}
