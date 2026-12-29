//! Native `libcosmic` Multi-Instance Manager, Eco-Mode, Sync, Snapshot, Telemetry,
//! Virtual Sensor, and Single-App `VirtualDisplay` context drawer.

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget;
use cosmodroid_core::{EcoModePolicy, HypervisorKind};

use crate::app::Message;
use crate::state::UiState;
use crate::views::{cosmic_card, h_spacer};

/// Renders the Phase 7 Multi-Instance & Power-User drawer inside COSMIC `ContextDrawer`.
pub fn drawer_view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let content = widget::column::with_capacity(6)
        .push(build_telemetry_card(state))
        .push(build_active_instance_card(state))
        .push(build_sync_card(state))
        .push(build_snapshots_card(state))
        .push(build_sensors_and_single_app_card(state))
        .push(build_layout_card(state))
        .spacing(sp.space_s)
        .width(Length::Fill);

    widget::scrollable(content).into()
}

fn build_telemetry_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let multi = &state.multi;

    let mut col = widget::column::with_capacity(multi.telemetry.len() + 4)
        .push(widget::text::title4("Canlı Kaynak & OOM Koruması"))
        .spacing(sp.space_xs);

    if let Some(budget) = &multi.budget {
        let guard = if budget.over_budget {
            "UYARI: RAM Eşiği Aşıldı — Eco-Mode Önerilir"
        } else if budget.recommend_eco_mode {
            "Çoklu örnek aktif — Eco-Mode önerilir"
        } else {
            "RAM bütçesi sağlıklı"
        };
        col = col
            .push(widget::text::body(format!(
                "Tahsis: {} / {} MiB (%{} • Çalışan: {})",
                budget.allocated_ram_mib,
                budget.host_total_ram_mib,
                budget.utilization_percent,
                budget.running_instances
            )))
            .push(widget::text::caption(guard));
    } else {
        col = col.push(widget::text::caption(format!(
            "Ana Bellek: {} MiB • crosvm: {}",
            state.host_report.total_host_ram_mib,
            if state.host_report.crosvm_available {
                "Hazır"
            } else {
                "Kurulu değil"
            }
        )));
    }

    for sample in multi.telemetry.iter().take(6) {
        col = col.push(widget::text::caption(format!(
            "• {} [{} • {}]: RSS {} / {} MiB • CPU %{} • {} FPS{}",
            sample.name,
            sample.hypervisor,
            sample.state,
            sample.rss_mib,
            sample.allocated_ram_mib,
            sample.cpu_percent,
            sample.effective_fps_cap,
            if sample.eco_mode_enabled {
                " [ECO]"
            } else {
                ""
            }
        )));
    }

    let actions = widget::row::with_capacity(3)
        .push(widget::button::standard("Telemetri Yenile").on_press(Message::RefreshTelemetry))
        .push(
            widget::button::suggested("Tümünü Eco-Mode'a Al")
                .on_press(Message::SetAllInstancesEcoMode(true)),
        )
        .push(
            widget::button::standard("Eco Kapat").on_press(Message::SetAllInstancesEcoMode(false)),
        )
        .spacing(sp.space_xs);

    cosmic_card(col.push(actions))
}

fn build_active_instance_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let active = state
        .viewport
        .active_instance_id
        .and_then(|id| state.instances.iter().find(|i| i.id == id));

    let Some(inst) = active else {
        return cosmic_card(
            widget::column::with_capacity(2)
                .push(widget::text::title4("Aktif Örnek Profili"))
                .push(widget::text::caption(
                    "Düzenlemek için üst şeritten bir Android örneği seçin.",
                ))
                .spacing(sp.space_xs),
        );
    };

    let qemu_btn = if inst.hypervisor == HypervisorKind::Qemu {
        widget::button::suggested("QEMU/KVM")
    } else {
        widget::button::standard("QEMU/KVM")
    }
    .on_press(Message::SwitchInstanceHypervisor(
        inst.id,
        HypervisorKind::Qemu,
    ));

    let crosvm_btn = if inst.hypervisor == HypervisorKind::Crosvm {
        widget::button::suggested("crosvm + gfxstream")
    } else {
        widget::button::standard("crosvm + gfxstream")
    }
    .on_press(Message::SwitchInstanceHypervisor(
        inst.id,
        HypervisorKind::Crosvm,
    ));

    let res_row = widget::row::with_capacity(5)
        .push(widget::text::caption(format!(
            "{} vCPU • {} MiB • {} FPS",
            inst.resources.vcpus,
            inst.resources.memory_mib,
            inst.effective_fps_cap()
        )))
        .push(h_spacer())
        .push(
            widget::button::standard("+2 vCPU")
                .on_press(Message::AdjustInstanceResources(inst.id, 2, 0, None)),
        )
        .push(
            widget::button::standard("+1 GiB")
                .on_press(Message::AdjustInstanceResources(inst.id, 0, 1024, None)),
        )
        .push(
            widget::button::standard("120 FPS").on_press(Message::AdjustInstanceResources(
                inst.id,
                0,
                0,
                Some(120),
            )),
        )
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center);

    let (eco_row, group_row) = build_eco_and_group_rows(inst);

    let col = widget::column::with_capacity(5)
        .push(widget::text::title4(format!("Örnek: {}", inst.name)))
        .push(
            widget::row::with_capacity(2)
                .push(qemu_btn)
                .push(crosvm_btn)
                .spacing(sp.space_xs),
        )
        .push(res_row)
        .push(eco_row)
        .push(group_row)
        .spacing(sp.space_xs);

    cosmic_card(col)
}

fn build_eco_and_group_rows(
    inst: &cosmodroid_core::InstanceConfig,
) -> (Element<'_, Message>, Element<'_, Message>) {
    let sp = cosmic::theme::spacing();
    let eco_row =
        widget::row::with_capacity(2)
            .push(
                widget::button::standard(if inst.eco_mode.enabled {
                    "Eco-Mode: AÇIK (Kapat)"
                } else {
                    "Eco-Mode (10 FPS)"
                })
                .on_press(Message::ToggleInstanceEcoMode(
                    inst.id,
                    !inst.eco_mode.enabled,
                    EcoModePolicy::ThrottleFps,
                )),
            )
            .push(widget::button::standard("Eco (VM Dondur)").on_press(
                Message::ToggleInstanceEcoMode(inst.id, true, EcoModePolicy::PauseVm),
            ))
            .spacing(sp.space_xs)
            .into();

    let group_row = widget::row::with_capacity(4)
        .push(widget::text::caption(format!(
            "Grup: {}",
            inst.group.as_deref().unwrap_or("Yok")
        )))
        .push(h_spacer())
        .push(
            widget::button::standard("Main")
                .on_press(Message::AssignInstanceGroup(inst.id, Some("Main".into()))),
        )
        .push(
            widget::button::standard("Farm")
                .on_press(Message::AssignInstanceGroup(inst.id, Some("Farm".into()))),
        )
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center)
        .into();

    (eco_row, group_row)
}

fn build_sync_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let multi = &state.multi;
    let leader_id = state.viewport.active_instance_id;

    let mut col = widget::column::with_capacity(state.instances.len() + 4)
        .push(widget::text::title4(
            "Multi-Instance Sync (Oransal Aynalama)",
        ))
        .push(widget::text::caption(if multi.sync_status.active {
            format!(
                "AKTİF • {} takipçi örnek • Jitter: {} ms",
                multi.sync_status.follower_ids.len(),
                multi.sync_status.jitter_ms
            )
        } else {
            "Pasif — Ana örnek girdilerini seçili diğer örneklere aynalayın.".into()
        }))
        .spacing(sp.space_xs);

    for inst in &state.instances {
        if Some(inst.id) == leader_id {
            continue;
        }
        let selected = multi.sync_selected_followers.contains(&inst.id);
        let btn = if selected {
            widget::button::suggested(format!("✓ {}", inst.name))
        } else {
            widget::button::standard(format!("+ {}", inst.name))
        }
        .on_press(Message::ToggleSyncFollower(inst.id));
        col = col.push(btn);
    }

    let jitter_row = widget::row::with_capacity(4)
        .push(widget::text::caption(format!(
            "Jitter: {} ms",
            multi.sync_jitter_ms
        )))
        .push(h_spacer())
        .push(widget::button::standard("0 ms").on_press(Message::SetSyncJitter(0)))
        .push(widget::button::standard("25 ms").on_press(Message::SetSyncJitter(25)))
        .push(widget::button::standard("60 ms").on_press(Message::SetSyncJitter(60)))
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center);

    let action_row = widget::row::with_capacity(2)
        .push(widget::button::suggested("Sync Başlat").on_press(Message::StartMultiSync))
        .push(widget::button::destructive("Sync Durdur").on_press(Message::StopMultiSync))
        .spacing(sp.space_xs);

    cosmic_card(col.push(jitter_row).push(action_row))
}

fn build_snapshots_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let multi = &state.multi;

    let mut col = widget::column::with_capacity(multi.snapshots.len() + 3)
        .push(widget::text::title4("Disk Anlık Görüntüleri (Snapshot)"))
        .push(
            widget::row::with_capacity(3)
                .push(
                    widget::text_input("before-patch", &multi.snapshot_name_draft)
                        .on_input(Message::SnapshotNameChanged)
                        .width(Length::Fill),
                )
                .push(widget::button::suggested("Kaydet").on_press(Message::CreateInstanceSnapshot))
                .push(widget::button::standard("Yenile").on_press(Message::RefreshSnapshots))
                .spacing(sp.space_xxs)
                .align_y(Alignment::Center),
        )
        .spacing(sp.space_xs);

    if multi.snapshots.is_empty() {
        col = col.push(widget::text::caption("Henüz kayıtlı snapshot yok."));
    } else {
        for snap in multi.snapshots.iter().take(5) {
            let row = widget::row::with_capacity(4)
                .push(widget::text::caption(format!(
                    "{} ({} KiB)",
                    snap.name,
                    snap.size_bytes / 1024
                )))
                .push(h_spacer())
                .push(
                    widget::button::standard("Geri Yükle")
                        .on_press(Message::RestoreInstanceSnapshot(snap.name.clone())),
                )
                .push(
                    widget::button::destructive("Sil")
                        .on_press(Message::DeleteInstanceSnapshot(snap.name.clone())),
                )
                .spacing(sp.space_xxs)
                .align_y(Alignment::Center);
            col = col.push(row);
        }
    }

    cosmic_card(col)
}

fn build_sensors_and_single_app_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let gps_row = widget::row::with_capacity(3)
        .push(widget::button::standard("İstanbul").on_press(Message::ApplyGpsPreset("istanbul")))
        .push(widget::button::standard("Tokyo").on_press(Message::ApplyGpsPreset("tokyo")))
        .push(widget::button::standard("New York").on_press(Message::ApplyGpsPreset("new_york")))
        .spacing(sp.space_xxs);

    let env_row = widget::row::with_capacity(3)
        .push(
            widget::button::standard("Pil %100 Şarj")
                .on_press(Message::SetSimulatedBattery(100, true)),
        )
        .push(widget::button::standard("Pil %25").on_press(Message::SetSimulatedBattery(25, false)))
        .push(widget::button::standard("Uçak Modu").on_press(Message::ToggleAirplaneMode))
        .spacing(sp.space_xxs);

    let single_row = widget::row::with_capacity(2)
        .push(
            widget::text_input("org.fdroid.fdroid", &state.multi.single_app_pkg_draft)
                .on_input(Message::SingleAppPkgChanged)
                .width(Length::Fill),
        )
        .push(widget::button::suggested("Tek Pencere").on_press(Message::LaunchSingleAppWindow))
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center);

    let col = widget::column::with_capacity(5)
        .push(widget::text::title4("Sensörler & Tek Uygulama Penceresi"))
        .push(gps_row)
        .push(env_row)
        .push(widget::text::caption(
            "Android VirtualDisplay + COSMIC Dock kısayolu:",
        ))
        .push(single_row)
        .spacing(sp.space_xs);

    cosmic_card(col)
}

fn build_layout_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let row = widget::row::with_capacity(3)
        .push(widget::button::standard("2x2 Izgara").on_press(Message::PreviewLayoutPreset("2x2")))
        .push(widget::button::standard("3x2 Izgara").on_press(Message::PreviewLayoutPreset("3x2")))
        .push(
            widget::button::standard("Ana + Yan")
                .on_press(Message::PreviewLayoutPreset("main_and_side")),
        )
        .spacing(sp.space_xxs);

    let mut col = widget::column::with_capacity(3)
        .push(widget::text::title4("Otomatik Pencere Dizilimi"))
        .push(row)
        .spacing(sp.space_xs);

    if let Some(preview) = &state.multi.layout_preview_text {
        col = col.push(widget::text::caption(preview));
    }

    cosmic_card(col)
}
