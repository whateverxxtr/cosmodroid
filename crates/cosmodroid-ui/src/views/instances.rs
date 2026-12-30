//! Active App & Embedded Android Viewport view:
//! masks GRUB / raw Android boot frames behind a native COSMIC Launch Splash until
//! `sys.boot_completed=1`, then renders the immersive full-bleed app canvas with a slim side bar.

use cosmic::Element;
use cosmic::iced::alignment::{Horizontal, Vertical};
use cosmic::iced::{Alignment, Length};
use cosmic::widget;
use cosmodroid_core::Orientation;

use crate::app::Message;
use crate::state::{ContextPage, UiState};
use crate::views::{app_icon_widget, cosmic_card, v_spacer};

pub fn view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();

    let viewport_canvas = build_viewport_canvas(state);
    let side_bar = build_side_toolbar(state);

    let main_row = widget::row::with_capacity(2)
        .push(viewport_canvas)
        .push(side_bar)
        .spacing(sp.space_xs)
        .height(Length::Fill);

    widget::column::with_capacity(1)
        .push(main_row)
        .spacing(sp.space_xxs)
        .padding([sp.space_xxs, sp.space_xs])
        .height(Length::Fill)
        .into()
}

fn build_viewport_canvas(state: &UiState) -> Element<'_, Message> {
    let active = state
        .viewport
        .active_instance_id
        .and_then(|id| state.instances.iter().find(|i| i.id == id));

    // Stage 1: Mask GRUB and raw Android boot frames behind a native COSMIC launch splash
    if state.should_mask_boot_screen() {
        return build_boot_splash_canvas(state, active);
    }

    if let Some((w, h, handle)) = &state.viewport.vnc_frame {
        return build_live_vnc_viewport(state, *w, *h, handle);
    }

    build_idle_engine_canvas(state, active)
}

fn build_boot_splash_canvas<'a>(
    state: &'a UiState,
    active: Option<&'a cosmodroid_core::InstanceConfig>,
) -> Element<'a, Message> {
    let sp = cosmic::theme::spacing();
    let target_pkg = state
        .viewport
        .pending_launch_package
        .as_deref()
        .or(state.viewport.active_app_package.as_deref());
    let app_title = target_pkg.map(|pkg| state.app_label_for(pkg));
    let elapsed = state
        .viewport
        .boot_started_at
        .map_or(0, |t| t.elapsed().as_secs());

    let icon_widget: Element<'a, Message> = if let Some(pkg) = target_pkg {
        let label = app_title.as_deref().unwrap_or(pkg);
        let cached = state.store_icon_paths.get(pkg).map(AsRef::as_ref);
        app_icon_widget(label, pkg, state.app_icon_png_for(pkg), cached, 76.0)
    } else {
        app_icon_widget("CosmoDroid", "io.github.cosmodroid", None, None, 76.0)
    };

    let heading = match &app_title {
        Some(title) => format!("{title} başlatılıyor..."),
        None => "Android Motoru Hazırlanıyor...".to_string(),
    };

    let stage_step = if state.viewport.vnc_connected {
        "1. Sanallaştırma motoru ✓   •   2. Android sistemi uyandırılıyor...   •   3. Tam ekran hazırlanıyor"
    } else {
        "1. Sanallaştırma motoru başlatılıyor...   •   2. Android sistemi bekleniyor"
    };
    let progress_pct: f32 = if state.viewport.vnc_connected {
        let secs = f32::from(u8::try_from(elapsed.min(35)).unwrap_or(35));
        (35.0 + secs * 1.7).min(92.0)
    } else {
        22.0
    };

    let mut content = widget::column::with_capacity(7)
        .push(icon_widget)
        .push(widget::text::title2(heading))
        .push(widget::text::caption(stage_step))
        .push(
            widget::container(cosmic::iced::widget::progress_bar(
                0.0..=100.0,
                progress_pct,
            ))
            .width(Length::Fixed(380.0)),
        )
        .push(widget::text::caption(if elapsed > 0 {
            format!("Arka planda hazırlanıyor ({elapsed} sn) — Android açılış ekranı gizleniyor.")
        } else {
            "Arka planda hazırlanıyor — Android açılış ekranı gizleniyor.".to_string()
        }))
        .spacing(sp.space_s)
        .align_x(Alignment::Center);

    if elapsed >= 35 {
        content = content.push(widget::text::caption(
            "İlk kurulumda Android sihirbazı veya ADB hata ayıklama onayı bekliyor olabilir; gerekirse 'Ekranı Şimdi Göster'e tıklayın.",
        ));
    }

    let mut actions = widget::row::with_capacity(3)
        .push(widget::button::standard("Uygulamalarım'a Dön").on_press(Message::JumpToLibrary))
        .push(widget::button::text("Ekranı Şimdi Göster").on_press(Message::RevealEngineViewport))
        .spacing(sp.space_s)
        .align_y(Alignment::Center);

    if let Some(inst) = active {
        actions = actions.push(
            widget::button::destructive("Motoru Durdur").on_press(Message::StopInstance(inst.id)),
        );
    }
    content = content.push(actions);

    widget::container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .padding(sp.space_l)
        .class(cosmic::style::Container::Card)
        .into()
}

fn build_idle_engine_canvas<'a>(
    state: &'a UiState,
    active: Option<&'a cosmodroid_core::InstanceConfig>,
) -> Element<'a, Message> {
    let sp = cosmic::theme::spacing();
    let mut content = widget::column::with_capacity(6)
        .spacing(sp.space_s)
        .align_x(Alignment::Center);

    content = content
        .push(widget::text::title3("Açık Uygulama Yok"))
        .push(widget::text::body(
            "Uygulamalarım rafından veya Mağaza'dan bir oyun ya da uygulama seçtiğinde doğrudan burada tam ekran açılır.",
        ));

    if let Some(inst) = active {
        let status = state.runtime_state_for(inst.id);
        content = content.push(widget::text::caption(format!(
            "Arka plan motoru: {} • Durum: {status}",
            inst.name
        )));
    }

    let mut controls = widget::row::with_capacity(4)
        .push(widget::button::suggested("Uygulamalarım").on_press(Message::JumpToLibrary))
        .push(widget::button::standard("Mağaza'yı Aç").on_press(Message::JumpToStore))
        .spacing(sp.space_xs);

    if let Some(inst) = active
        && state.runtime_state_for(inst.id) == "stopped"
    {
        controls = controls
            .push(widget::button::standard("Motoru Başlat").on_press(Message::WarmDefaultEngine));
    }

    content = content.push(controls);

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

fn build_live_vnc_viewport<'a>(
    state: &'a UiState,
    width: u32,
    height: u32,
    handle: &cosmic::widget::image::Handle,
) -> Element<'a, Message> {
    let sp = cosmic::theme::spacing();
    let hud_cfg = state.build_viewport_hud_config();

    let canvas: Element<'a, Message> = if state.global_config.use_wgpu_gpu_viewport
        && let Some(gpu_frame) = &state.viewport.gpu_frame
    {
        let sharpness = f32::from(state.global_config.cas_sharpness.min(100)) / 100.0;
        let gpu_layer = cosmic::iced::widget::Shader::new(crate::cas_shader::CasViewportProgram {
            frame: gpu_frame.clone(),
            sharpness,
        })
        .width(Length::Fill)
        .height(Length::Fill);
        let overlay = crate::viewport_widget::AndroidViewportWidget::new(
            None,
            width,
            height,
            hud_cfg,
            Message::ViewportInput,
        );
        cosmic::iced::widget::Stack::with_capacity(2)
            .push(gpu_layer)
            .push(overlay)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        crate::viewport_widget::AndroidViewportWidget::new(
            Some(handle.clone()),
            width,
            height,
            hud_cfg,
            Message::ViewportInput,
        )
        .into()
    };

    let mut live_col = widget::column::with_capacity(3)
        .spacing(sp.space_xxs)
        .height(Length::Fill)
        .width(Length::Fill);

    if state.keymapper.hud_edit_mode {
        live_col = live_col.push(build_hud_edit_toolbar(state));
    }
    live_col = live_col.push(canvas);

    widget::container(live_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn build_hud_edit_toolbar(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let op = state.global_config.keymap_hud_opacity;
    let bar = widget::row::with_capacity(10)
        .push(widget::text::caption("F2 HUD:"))
        .push(widget::button::standard("+ Tuş").on_press(Message::QuickAddHudBinding(0)))
        .push(widget::button::standard("+ WASD").on_press(Message::QuickAddHudBinding(1)))
        .push(widget::button::standard("+ FPS").on_press(Message::QuickAddHudBinding(2)))
        .push(widget::button::standard("+ MOBA").on_press(Message::QuickAddHudBinding(3)))
        .push(opacity_chip("%35", op <= 45, 35))
        .push(opacity_chip("%72", (46..=85).contains(&op), 72))
        .push(opacity_chip("%100", op > 85, 100))
        .push(widget::button::suggested("Kaydet").on_press(Message::SaveKeymapProfile))
        .push(widget::button::standard("Bitir (F2)").on_press(Message::ToggleKeymapHudEdit))
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center);

    cosmic_card(bar)
}

fn opacity_chip(label: &str, active: bool, value: u8) -> Element<'_, Message> {
    if active {
        widget::button::suggested(label)
            .on_press(Message::SetKeymapHudOpacity(value))
            .into()
    } else {
        widget::button::standard(label)
            .on_press(Message::SetKeymapHudOpacity(value))
            .into()
    }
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
    if state.viewport.toolbar_collapsed {
        build_collapsed_side_rail(state)
    } else {
        build_expanded_side_toolbar(state)
    }
}

fn build_collapsed_side_rail(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let hud_btn = if state.keymapper.hud_edit_mode {
        widget::button::suggested("F2")
    } else {
        widget::button::standard("F2")
    }
    .on_press(Message::ToggleKeymapHudEdit);

    let rail = widget::column::with_capacity(11)
        .push(widget::button::standard("«").on_press(Message::ToggleViewportToolbar))
        .push(widget::button::standard("⊞").on_press(Message::FitGuestDisplay))
        .push(widget::button::standard("↻").on_press(Message::ToggleOrientation))
        .push(hud_btn)
        .push(widget::button::standard("📷").on_press(Message::CaptureScreenshot))
        .push(widget::button::standard("🎬").on_press(Message::SaveReplayClip))
        .push(widget::button::standard("P").on_press(Message::PasteHostClipboard))
        .push(widget::button::standard("☾").on_press(Message::HibernateActiveEngine))
        .push(v_spacer())
        .push(widget::button::standard("←").on_press(Message::AndroidNavBack))
        .push(widget::button::standard("⌂").on_press(Message::JumpToLibrary))
        .spacing(sp.space_xxs)
        .align_x(Alignment::Center);

    widget::container(rail)
        .padding(sp.space_xxs)
        .width(Length::Fixed(46.0))
        .height(Length::Fill)
        .class(cosmic::style::Container::Card)
        .into()
}

fn build_gaming_toolbar_buttons(
    state: &UiState,
) -> (
    Element<'_, Message>,
    Element<'_, Message>,
    Element<'_, Message>,
    Element<'_, Message>,
) {
    let next_cas = match state.global_config.cas_sharpness {
        0 => 35,
        1..=50 => 65,
        51..=80 => 95,
        _ => 0,
    };
    let cas_label = if state.global_config.cas_sharpness == 0 {
        "CAS: Kapalı".to_string()
    } else {
        format!("CAS: %{}", state.global_config.cas_sharpness)
    };
    let cas_btn = if state.global_config.cas_sharpness > 0 {
        widget::button::suggested(cas_label)
    } else {
        widget::button::standard(cas_label)
    }
    .on_press(Message::SetCasSharpness(next_cas))
    .into();

    let hud_edit_btn = if state.keymapper.hud_edit_mode {
        widget::button::suggested("F2: Düzenle")
    } else {
        widget::button::standard("F2 HUD")
    }
    .on_press(Message::ToggleKeymapHudEdit)
    .into();

    let macro_btn = if state.keymapper.macro_recorder.is_recording() {
        widget::button::destructive("● Durdur")
    } else {
        widget::button::standard("Makro Kayıt")
    }
    .on_press(Message::ToggleMacroRecording)
    .into();

    let clip_btn = if state.viewport.saving_clip {
        widget::button::suggested("Kaydediliyor...")
    } else {
        widget::button::standard("Klip (F10)")
    }
    .on_press(Message::SaveReplayClip)
    .into();

    (cas_btn, hud_edit_btn, macro_btn, clip_btn)
}

fn build_expanded_side_toolbar(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let (cas_btn, hud_edit_btn, macro_btn, clip_btn) = build_gaming_toolbar_buttons(state);

    let col = widget::column::with_capacity(18)
        .push(widget::button::text("Daralt »").on_press(Message::ToggleViewportToolbar))
        .push(widget::button::suggested("Ekrana Sığdır").on_press(Message::FitGuestDisplay))
        .push(
            widget::button::standard(if state.viewport.orientation == Orientation::Landscape {
                "Dikey"
            } else {
                "Yatay"
            })
            .on_press(Message::ToggleOrientation),
        )
        .push(cas_btn)
        .push(hud_edit_btn)
        .push(
            widget::button::standard(if state.viewport.show_keymap_overlay {
                "Tuşlar: Açık"
            } else {
                "Tuşlar"
            })
            .on_press(Message::ToggleKeymapOverlay),
        )
        .push(macro_btn)
        .push(widget::button::standard("Foto (F9)").on_press(Message::CaptureScreenshot))
        .push(clip_btn)
        .push(widget::button::standard("Yapıştır").on_press(Message::PasteHostClipboard))
        .push(
            widget::button::standard(if state.viewport.muted {
                "Sesi Aç"
            } else {
                "Sessiz"
            })
            .on_press(Message::ToggleMute),
        )
        .push(
            widget::button::standard(if state.hibernating_engine {
                "Uyutuluyor..."
            } else {
                "Uyku (2 sn)"
            })
            .on_press(Message::HibernateActiveEngine),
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
            widget::button::suggested("Keymapper")
                .on_press(Message::ToggleContextPage(ContextPage::KeymapperEditor)),
        )
        .push(v_spacer())
        .push(widget::button::standard("Geri").on_press(Message::AndroidNavBack))
        .push(widget::button::standard("Uygulamalar").on_press(Message::JumpToLibrary))
        .spacing(sp.space_xxs)
        .align_x(Alignment::Center);

    widget::container(
        widget::container(col)
            .padding(sp.space_xs)
            .width(Length::Fill)
            .height(Length::Fill)
            .class(cosmic::style::Container::Card),
    )
    .width(Length::Fixed(118.0))
    .height(Length::Fill)
    .into()
}
