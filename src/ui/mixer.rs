use std::sync::atomic::Ordering;

use eframe::egui::{self, Color32, Rounding, Sense, Stroke, Vec2};

use crate::config::*;
use crate::midi_engine::AudioCmd;
use crate::RophSynthApp;

impl RophSynthApp {
    // ========================================================================
    // MIXER TAB (MASTER + 16 CHANNELS + BOTTOM TELEMETRY STATUS BAR)
    // ========================================================================
    pub(crate) fn render_mixer_tab(&mut self, ctx: &egui::Context) {
        self.render_bottom_status_bar(ctx);
        let pal = self.active_palette();

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(pal.console_bg)
                    .inner_margin(egui::Margin::same(6.0)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 2.0);
                ui.spacing_mut().button_padding = Vec2::new(4.0, 1.5);
                ui.spacing_mut().interact_size.y = 18.0;

                let post_fader = self.shared.meter_post_fader.load(Ordering::Relaxed);
                let preset_names = self
                    .shared
                    .preset_names
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_else(|_| vec![String::new(); NUM_CHANNELS]);

                let master_w = 106.0;
                let ch_w = 94.0;
                let row_h = 282.0;
                let mut master_top_rect: Option<egui::Rect> = None;

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    let master_top_resp = egui::Frame::none()
                        .fill(pal.strip_bg)
                        .stroke(Stroke::new(1.0_f32, pal.strip_border))
                        .rounding(Rounding::same(5.0))
                        .inner_margin(egui::Margin::same(4.0))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(master_w, row_h),
                                egui::Layout::top_down(egui::Align::Center),
                                |ui| {
                                    ui.set_min_size(Vec2::new(master_w, row_h));
                                    ui.set_max_size(Vec2::new(master_w, row_h));
                                    ui.label(
                                        egui::RichText::new("Master")
                                            .size(11.5)
                                            .strong()
                                            .color(pal.strip_text),
                                    );
                                    let _ = Self::draw_fader_and_meter(
                                        ui,
                                        "master",
                                        &self.shared.master,
                                        post_fader,
                                        true,
                                    );

                                    let m = &self.shared.master;
                                    Self::draw_db_and_link_row(ui, "master", master_w, m);

                                    ui.add_space(3.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 3.0;
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 3.0;
                                                let mute = m.mute.load(Ordering::Relaxed);
                                                if ui
                                                    .add_sized(
                                                        [24.0, 18.0],
                                                        egui::Button::new(
                                                            egui::RichText::new("M")
                                                                .size(10.0)
                                                                .strong()
                                                                .color(Color32::WHITE),
                                                        )
                                                        .fill(if mute {
                                                            Color32::from_rgb(195, 155, 30)
                                                        } else {
                                                            Color32::from_rgb(66, 70, 78)
                                                        }),
                                                    )
                                                    .clicked()
                                                {
                                                    m.mute.store(!mute, Ordering::Relaxed);
                                                }

                                                let lim = m.limiter.load(Ordering::Relaxed);
                                                if ui
                                                    .add_sized(
                                                        [24.0, 18.0],
                                                        egui::Button::new(
                                                            egui::RichText::new("L")
                                                                .size(10.0)
                                                                .strong()
                                                                .color(Color32::WHITE),
                                                        )
                                                        .fill(if lim {
                                                            Color32::from_rgb(40, 105, 195)
                                                        } else {
                                                            Color32::from_rgb(66, 70, 78)
                                                        }),
                                                    )
                                                    .clicked()
                                                {
                                                    m.limiter.store(!lim, Ordering::Relaxed);
                                                }
                                            });

                                            let is_rec =
                                                self.shared.is_recording.load(Ordering::Relaxed);
                                            let rec_resp = ui
                                                .add_sized(
                                                    [51.0, 18.0],
                                                    egui::Button::new(
                                                        egui::RichText::new("Rec")
                                                            .size(10.0)
                                                            .strong()
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(if is_rec {
                                                        Color32::from_rgb(215, 35, 35)
                                                    } else {
                                                        Color32::from_rgb(66, 70, 78)
                                                    }),
                                                )
                                                .on_hover_text(
                                                    "Left-click: Start / Stop 24-bit WAV recording\nRight-click: Open default recordings folder",
                                                );

                                            if rec_resp.clicked() {
                                                if is_rec {
                                                    self.pending_file_dialog =
                                                        Some(PendingFileDialog::StopRecordingSaveAs);
                                                } else {
                                                    let tmp_path = AppConfig::temp_recording_path();
                                                    self.active_temp_rec_path =
                                                        Some(tmp_path.clone());
                                                    let _ = self
                                                        .audio_tx
                                                        .send(AudioCmd::StartRecording {
                                                            path: tmp_path,
                                                        });
                                                }
                                            }

                                            if rec_resp.secondary_clicked() {
                                                if let Some(dir) = &self.config.last_rec_dir {
                                                    let trimmed = dir.trim();
                                                    if !trimmed.is_empty() {
                                                        open_directory_in_file_manager(trimmed);
                                                    }
                                                }
                                            }
                                        });

                                        ui.vertical_centered(|ui| {
                                            let mut pan =
                                                bits_to_f32(m.pan.load(Ordering::Relaxed));
                                            let (pan_changed, _) =
                                                Self::draw_rotary_knob(ui, &mut pan, 0.0);
                                            if pan_changed {
                                                m.pan.store(f32_to_bits(pan), Ordering::Relaxed);
                                            }
                                            let pan_txt = Self::format_pan(pan);
                                            egui::Frame::none()
                                                .fill(Color32::from_rgb(16, 46, 56))
                                                .rounding(Rounding::same(2.0))
                                                .inner_margin(egui::Margin::symmetric(6.0, 1.0))
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        egui::RichText::new(pan_txt)
                                                            .size(9.5)
                                                            .monospace()
                                                            .color(Color32::from_rgb(
                                                                120, 235, 245,
                                                            )),
                                                    );
                                                });
                                        });
                                    });
                                },
                            );
                        });
                    master_top_rect = Some(master_top_resp.response.rect);

                    for ch in 0..8 {
                        self.render_channel_strip(ui, ch, ch_w, row_h, &preset_names[ch], post_fader);
                    }
                });

                ui.add_space(4.0);

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    let master_bot_resp = egui::Frame::none()
                        .fill(pal.strip_bg)
                        .stroke(Stroke::new(1.0_f32, pal.strip_border))
                        .rounding(Rounding::same(5.0))
                        .inner_margin(egui::Margin::same(4.0))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(master_w, row_h),
                                egui::Layout::top_down(egui::Align::Center),
                                |ui| {
                                    ui.set_min_size(Vec2::new(master_w, row_h));
                                    ui.set_max_size(Vec2::new(master_w, row_h));
                                    ui.add_space(6.0);
                                    if ui
                                        .add_sized(
                                            [96.0, 24.0],
                                            egui::Button::new(
                                                egui::RichText::new("Clear Peaks")
                                                    .size(11.0)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(Color32::from_rgb(44, 82, 130)),
                                        )
                                        .clicked()
                                    {
                                        self.shared.clear_all_peaks();
                                    }

                                    ui.add_space(4.0);
                                    let soft = self
                                        .shared
                                        .soft_limiter_mode
                                        .load(Ordering::Relaxed);
                                    if ui
                                        .add_sized(
                                            [96.0, 24.0],
                                            egui::Button::new(
                                                egui::RichText::new("Soft Limiter")
                                                    .size(11.0)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(if soft {
                                                Color32::from_rgb(38, 108, 196)
                                            } else {
                                                Color32::from_rgb(66, 70, 78)
                                            }),
                                        )
                                        .clicked()
                                    {
                                        self.shared
                                            .soft_limiter_mode
                                            .store(!soft, Ordering::Relaxed);
                                    }

                                    ui.add_space(4.0);
                                    let m_vst_cnt = self.master_vst_ui.len();
                                    let m_fx_lbl = if m_vst_cnt > 0 {
                                        format!("Master FX ({})", m_vst_cnt)
                                    } else {
                                        "Master FX".to_string()
                                    };
                                    if ui
                                        .add_sized(
                                            [96.0, 24.0],
                                            egui::Button::new(
                                                egui::RichText::new(m_fx_lbl)
                                                    .size(11.0)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(if m_vst_cnt > 0 {
                                                Color32::from_rgb(175, 52, 74)
                                            } else {
                                                Color32::from_rgb(66, 70, 78)
                                            }),
                                        )
                                        .clicked()
                                    {
                                        self.show_master_fx_drawer = !self.show_master_fx_drawer;
                                        if self.show_master_fx_drawer
                                            && self.config.detach_tool_windows
                                        {
                                            ui.ctx().send_viewport_cmd_to(
                                                Self::master_fx_viewport_id(),
                                                egui::ViewportCommand::Focus,
                                            );
                                        }
                                    }

                                    ui.add_space(6.0);
                                    if ui
                                        .add_sized(
                                            [96.0, 22.0],
                                            egui::Button::new(
                                                egui::RichText::new("Instrument")
                                                    .size(11.0)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(if !post_fader {
                                                Color32::from_rgb(24, 92, 114)
                                            } else {
                                                Color32::from_rgb(56, 60, 68)
                                            }),
                                        )
                                        .clicked()
                                    {
                                        self.shared
                                            .meter_post_fader
                                            .store(false, Ordering::Relaxed);
                                    }

                                    ui.add_space(3.0);
                                    if ui
                                        .add_sized(
                                            [96.0, 22.0],
                                            egui::Button::new(
                                                egui::RichText::new("Output")
                                                    .size(11.0)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(if post_fader {
                                                Color32::from_rgb(24, 92, 114)
                                            } else {
                                                Color32::from_rgb(56, 60, 68)
                                            }),
                                        )
                                        .clicked()
                                    {
                                        self.shared
                                            .meter_post_fader
                                            .store(true, Ordering::Relaxed);
                                    }

                                    ui.add_space(8.0);
                                    if ui
                                        .add_sized(
                                            [96.0, 22.0],
                                            egui::Button::new(
                                                egui::RichText::new("Reset")
                                                    .size(11.0)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(Color32::from_rgb(112, 28, 36)),
                                        )
                                        .on_hover_text(
                                            "Reset all channels, Master, FX, VSTs, MIDI playback, and SoundFont to defaults (asks for confirmation)",
                                        )
                                        .clicked()
                                    {
                                        self.prompt_reset_all = true;
                                    }

                                    if self.shared.is_recording.load(Ordering::Relaxed) {
                                        ui.add_space(10.0);
                                        ui.label(
                                            egui::RichText::new("● RECORDING WAV")
                                                .size(9.5)
                                                .strong()
                                                .color(Color32::from_rgb(225, 30, 30)),
                                        );
                                    }
                                },
                            );
                        });
                    self.drop_zones.master_strip_rect =
                        master_top_rect.map(|r| r.union(master_bot_resp.response.rect));

                    for ch in 8..16 {
                        self.render_channel_strip(ui, ch, ch_w, row_h, &preset_names[ch], post_fader);
                    }
                });
            });
    }

    pub(crate) fn render_channel_strip(
        &mut self,
        ui: &mut egui::Ui,
        ch: usize,
        ch_w: f32,
        row_h: f32,
        preset_name: &str,
        post_fader: bool,
    ) {
        let pal = self.active_palette();
        let frame_resp = egui::Frame::none()
            .fill(pal.strip_bg)
            .stroke(Stroke::new(1.0_f32, pal.strip_border))
            .rounding(Rounding::same(5.0))
            .inner_margin(egui::Margin::same(4.0))
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(ch_w, row_h),
                    egui::Layout::top_down(egui::Align::Center),
                    |ui| {
                        ui.set_min_size(Vec2::new(ch_w, row_h));
                        ui.set_max_size(Vec2::new(ch_w, row_h));
                        let has_custom_sf2 = self.channel_custom_sf2[ch].is_some();
                        let vsti_name = self.channel_vsti_ui[ch]
                            .as_ref()
                            .map(|v| v.name.clone());
                        let has_vsti = vsti_name.is_some();
                        let display_name = vsti_name.as_deref().unwrap_or(preset_name);
                        let is_locked = self.channel_locked_preset[ch].is_some();
                        let has_notes = !self.channel_scratchpads[ch].trim().is_empty();
                        let note_preview: String = if has_notes {
                            self.channel_scratchpads[ch]
                                .trim()
                                .chars()
                                .take(120)
                                .collect()
                        } else {
                            String::new()
                        };

                        let mut hover_tip = format!("Ch {:02}: {}", ch + 1, display_name);
                        if let Some(info) = &self.channel_vsti_ui[ch] {
                            hover_tip.push_str(&format!("\nVST2i Instrument: {}", info.name));
                        } else if let Some(p) = &self.channel_custom_sf2_path[ch] {
                            hover_tip.push_str(&format!(
                                "\nCustom SoundFont: {}",
                                format_sf2_display_name(p)
                            ));
                        }
                        if let Some((lb, lp)) = self.channel_locked_preset[ch] {
                            hover_tip
                                .push_str(&format!("\nLocked Preset: Bank {} / Patch {}", lb, lp));
                        }
                        hover_tip.push_str(
                            "\n(Right-click header for SoundFont / VST2i / Scratch Pad options)",
                        );

                        // Allocate and register header background hit-testing FIRST so child
                        // buttons (e.g. "VSTi") stay strictly above it and receive clicks.
                        let hdr_h = 18.0;
                        let (hdr_rect, hdr_bg_resp) =
                            ui.allocate_exact_size(Vec2::new(ch_w, hdr_h), Sense::click());
                        ui.painter().rect_filled(
                            hdr_rect,
                            Rounding::same(3.0),
                            if has_vsti {
                                pal.vsti_header_bg
                            } else {
                                pal.ch_header_bg
                            },
                        );

                        let hdr_click = hdr_bg_resp.on_hover_text(hover_tip);
                        hdr_click.context_menu(|ui| {
                            if !has_vsti
                                && (self.channel_custom_sf2[ch].is_some()
                                    || self.global_sf2.is_some())
                            {
                                if ui.button("Locate Instrument in SF Tab").clicked() {
                                    self.locate_channel_instrument_in_explorer(ch);
                                    ui.close_menu();
                                }
                                ui.separator();
                            }

                            if ui
                                .button(format!("Load Custom .SF2/3 for Channel {}...", ch + 1))
                                .clicked()
                            {
                                self.pending_file_dialog =
                                    Some(PendingFileDialog::LoadChannelSf2 { ch });
                                ui.close_menu();
                            }

                            if has_custom_sf2 {
                                if ui.button("Revert to Global .SF2/3").clicked() {
                                    self.revert_channel_custom_sf2(ch);
                                    ui.close_menu();
                                }
                            }

                            ui.separator();

                            if ui
                                .button(format!("Load VST2i for Channel {}...", ch + 1))
                                .clicked()
                            {
                                self.pending_file_dialog =
                                    Some(PendingFileDialog::LoadChannelVsti { ch });
                                ui.close_menu();
                            }

                            if let Some(info) = self.channel_vsti_ui[ch].clone() {
                                if ui.button("Open VST2i Editor").clicked() {
                                    self.vst_gui_manager.open_editor(info.id);
                                    ui.close_menu();
                                }
                                if ui.button("Save VST2i Preset...").clicked() {
                                    self.pending_file_dialog =
                                        Some(PendingFileDialog::SaveChannelVstiPreset { ch });
                                    ui.close_menu();
                                }
                                if ui.button("Load VST2i Preset...").clicked() {
                                    self.pending_file_dialog =
                                        Some(PendingFileDialog::LoadChannelVstiPreset { ch });
                                    ui.close_menu();
                                }
                                if ui.button("Unload VST2i (Revert to .SF2/3)").clicked() {
                                    self.unload_channel_vsti(ch);
                                    ui.close_menu();
                                }
                            }

                            if is_locked {
                                ui.separator();
                                if ui.button("Unlock Instrument (Follow MIDI)").clicked() {
                                    self.release_channel_lock(ch);
                                    ui.close_menu();
                                }
                            }

                            ui.separator();
                            let pad_label = if !has_notes {
                                "Open Scratch Pad"
                            } else {
                                "Open Scratch Pad *"
                            };
                            if ui.button(pad_label).clicked() {
                                self.open_scratchpad_ch[ch] = true;
                                if self.config.detach_tool_windows {
                                    ui.ctx().send_viewport_cmd_to(
                                        Self::scratchpad_viewport_id(ch),
                                        egui::ViewportCommand::Focus,
                                    );
                                }
                                ui.close_menu();
                            }
                        });

                        ui.allocate_new_ui(
                            egui::UiBuilder::new()
                                .max_rect(hdr_rect.shrink2(Vec2::new(4.0, 1.0)))
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;

                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!("{:02}:", ch + 1))
                                            .size(9.5)
                                            .strong()
                                            .color(pal.lcd_text),
                                    )
                                    .selectable(false),
                                );

                                if let Some(info) = self.channel_vsti_ui[ch].clone() {
                                    let clicked = ui
                                        .scope(|ui| {
                                            ui.spacing_mut().button_padding =
                                                Vec2::new(3.0, 0.5);
                                            ui.add(
                                                egui::Button::new(
                                                    egui::RichText::new("VSTi")
                                                        .size(8.0)
                                                        .strong()
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(Color32::from_rgb(145, 100, 245))
                                                .stroke(Stroke::NONE)
                                                .rounding(Rounding::same(2.0))
                                                .min_size(Vec2::new(0.0, 12.0)),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(format!(
                                                "Click to open {} editor",
                                                info.name
                                            ))
                                            .clicked()
                                        })
                                        .inner;
                                    if clicked {
                                        self.vst_gui_manager.open_editor(info.id);
                                    }
                                } else if has_custom_sf2 {
                                    egui::Frame::none()
                                        .fill(Color32::from_rgb(225, 155, 35))
                                        .rounding(Rounding::same(2.0))
                                        .inner_margin(egui::Margin::symmetric(2.0, 0.0))
                                        .show(ui, |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new("SF")
                                                        .size(8.0)
                                                        .strong()
                                                        .color(Color32::from_rgb(20, 20, 24)),
                                                )
                                                .selectable(false),
                                            );
                                        });
                                }

                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(display_name)
                                            .size(9.5)
                                            .color(Color32::from_rgb(165, 238, 248)),
                                    )
                                    .truncate()
                                    .selectable(false),
                                );
                            },
                        );

                        let strip_inner_left = hdr_rect.left();
                        let strip_inner_right = hdr_rect.right();

                        let ch_salt = format!("ch_{}", ch);
                        let fader_resp = {
                            let c = &self.shared.channels[ch];
                            Self::draw_fader_and_meter(ui, &ch_salt, c, post_fader, false)
                        };
                        let cur_l_bits = self.shared.channels[ch]
                            .fader_l_db
                            .load(Ordering::Relaxed);
                        let cur_r_bits = self.shared.channels[ch]
                            .fader_r_db
                            .load(Ordering::Relaxed);
                        let cur_linked = self.shared.channels[ch].linked.load(Ordering::Relaxed);
                        fader_resp.context_menu(|ui| {
                            ui.label(
                                egui::RichText::new("Copy Volume Level To:")
                                    .strong()
                                    .size(11.5),
                            );
                            ui.add_space(4.0);
                            egui::Grid::new(format!("copy_vol_grid_{}", ch))
                                .spacing([4.0, 4.0])
                                .show(ui, |ui| {
                                    for row in 0..4 {
                                        for col in 0..4 {
                                            let target_idx = row * 4 + col;
                                            let is_self = target_idx == ch;
                                            if ui
                                                .add_enabled(
                                                    !is_self,
                                                    egui::Button::new(
                                                        egui::RichText::new(format!(
                                                            "{}",
                                                            target_idx + 1
                                                        ))
                                                        .strong(),
                                                    )
                                                    .min_size(Vec2::new(36.0, 24.0)),
                                                )
                                                .clicked()
                                            {
                                                let target = &self.shared.channels[target_idx];
                                                target
                                                    .fader_l_db
                                                    .store(cur_l_bits, Ordering::Relaxed);
                                                target
                                                    .fader_r_db
                                                    .store(cur_r_bits, Ordering::Relaxed);
                                                target.linked.store(cur_linked, Ordering::Relaxed);
                                                ui.close_menu();
                                            }
                                        }
                                        ui.end_row();
                                    }
                                });
                            ui.add_space(4.0);
                            if ui
                                .add_sized(
                                    [156.0, 24.0],
                                    egui::Button::new(
                                        egui::RichText::new("All 16 Tracks").strong(),
                                    ),
                                )
                                .clicked()
                            {
                                for other in &self.shared.channels {
                                    other.fader_l_db.store(cur_l_bits, Ordering::Relaxed);
                                    other.fader_r_db.store(cur_r_bits, Ordering::Relaxed);
                                    other.linked.store(cur_linked, Ordering::Relaxed);
                                }
                                ui.close_menu();
                            }
                        });

                        // Bare clickable padlock (left of faders) and "T" note icon (right of faders)
                        let icon_top = fader_resp.rect.top() + 3.0;
                        if let Some((lb, lp)) = self.channel_locked_preset[ch] {
                            let lock_rect = egui::Rect::from_min_size(
                                egui::pos2(strip_inner_left + 1.0, icon_top),
                                Vec2::new(13.0, 14.0),
                            );
                            let lock_resp = ui
                                .interact(
                                    lock_rect,
                                    ui.id().with(("ch_lock_icon", ch)),
                                    Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(format!(
                                    "Locked Preset: Bank {} / Patch {}\nClick to locate in SoundFont Explorer",
                                    lb, lp
                                ));
                            let col = if lock_resp.hovered() {
                                Color32::WHITE
                            } else {
                                pal.strip_text
                            };
                            let cx = lock_rect.center().x;
                            let body = egui::Rect::from_min_max(
                                egui::pos2(cx - 4.0, lock_rect.top() + 6.0),
                                egui::pos2(cx + 4.0, lock_rect.bottom() - 1.5),
                            );
                            let p = ui.painter();
                            let arch_r = 2.6_f32;
                            let arch_c = egui::pos2(cx, lock_rect.top() + 4.2);
                            let mut arch_pts = Vec::with_capacity(9);
                            for s in 0..=8 {
                                let a =
                                    std::f32::consts::PI + (s as f32 / 8.0) * std::f32::consts::PI;
                                arch_pts.push(arch_c + Vec2::new(a.cos(), a.sin()) * arch_r);
                            }
                            p.line_segment(
                                [egui::pos2(cx - arch_r, lock_rect.top() + 6.3), arch_pts[0]],
                                Stroke::new(1.3_f32, col),
                            );
                            p.line_segment(
                                [egui::pos2(cx + arch_r, lock_rect.top() + 6.3), arch_pts[8]],
                                Stroke::new(1.3_f32, col),
                            );
                            p.add(egui::Shape::line(arch_pts, Stroke::new(1.3_f32, col)));
                            p.rect_filled(body, Rounding::same(1.5), col);
                            p.circle_filled(
                                egui::pos2(cx, body.center().y - 0.3),
                                1.0,
                                pal.strip_bg,
                            );
                            if lock_resp.clicked() {
                                self.locate_channel_instrument_in_explorer(ch);
                            }
                        }

                        if has_notes {
                            let note_rect = egui::Rect::from_min_size(
                                egui::pos2(strip_inner_right - 14.0, icon_top),
                                Vec2::new(13.0, 14.0),
                            );
                            let note_resp = ui
                                .interact(
                                    note_rect,
                                    ui.id().with(("ch_note_icon", ch)),
                                    Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(format!(
                                    "Scratch Pad (click to open):\n{}",
                                    note_preview
                                ));
                            let col = if note_resp.hovered() {
                                Color32::WHITE
                            } else {
                                pal.strip_text
                            };
                            ui.painter().text(
                                note_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "T",
                                egui::FontId::proportional(11.5),
                                col,
                            );
                            if note_resp.clicked() {
                                self.open_scratchpad_ch[ch] = true;
                                if self.config.detach_tool_windows {
                                    ui.ctx().send_viewport_cmd_to(
                                        Self::scratchpad_viewport_id(ch),
                                        egui::ViewportCommand::Focus,
                                    );
                                }
                            }
                        }

                        let c = &self.shared.channels[ch];
                        Self::draw_db_and_link_row(ui, &ch_salt, ch_w, c);

                        ui.add_space(3.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    let mute = c.mute.load(Ordering::Relaxed);
                                    if ui
                                        .add_sized(
                                            [24.0, 18.0],
                                            egui::Button::new(
                                                egui::RichText::new("M")
                                                    .size(10.0)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(if mute {
                                                Color32::from_rgb(195, 155, 30)
                                            } else {
                                                Color32::from_rgb(66, 70, 78)
                                            }),
                                        )
                                        .clicked()
                                    {
                                        c.mute.store(!mute, Ordering::Relaxed);
                                    }

                                    let lim = c.limiter.load(Ordering::Relaxed);
                                    if ui
                                        .add_sized(
                                            [24.0, 18.0],
                                            egui::Button::new(
                                                egui::RichText::new("L")
                                                    .size(10.0)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(if lim {
                                                Color32::from_rgb(40, 105, 195)
                                            } else {
                                                Color32::from_rgb(66, 70, 78)
                                            }),
                                        )
                                        .clicked()
                                    {
                                        c.limiter.store(!lim, Ordering::Relaxed);
                                    }
                                });

                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    let solo = c.solo.load(Ordering::Relaxed);
                                    if ui
                                        .add_sized(
                                            [24.0, 18.0],
                                            egui::Button::new(
                                                egui::RichText::new("S")
                                                    .size(10.0)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(if solo {
                                                Color32::from_rgb(45, 165, 65)
                                            } else {
                                                Color32::from_rgb(66, 70, 78)
                                            }),
                                        )
                                        .clicked()
                                    {
                                        c.solo.store(!solo, Ordering::Relaxed);
                                    }

                                    let fx_on = c.fx_enabled.load(Ordering::Relaxed);
                                    let vst_count = self.channel_vst_ui[ch].len();
                                    let fx_txt = if vst_count > 0 {
                                        format!("FX{}", vst_count)
                                    } else {
                                        "FX".to_string()
                                    };
                                    let fx_btn = ui
                                        .add_sized(
                                            [24.0, 18.0],
                                            egui::Button::new(
                                                egui::RichText::new(fx_txt)
                                                    .size(9.5)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(if fx_on {
                                                Color32::from_rgb(185, 55, 75)
                                            } else {
                                                Color32::from_rgb(66, 70, 78)
                                            }),
                                        )
                                        .on_hover_text(
                                            "Left-click: Toggle FX Bypass\nRight-click: Open Track Effects Window",
                                        );
                                    if fx_btn.clicked() {
                                        c.fx_enabled.store(!fx_on, Ordering::Relaxed);
                                    }
                                    if fx_btn.secondary_clicked() {
                                        self.open_fx_drawer_ch = Some(ch);
                                        if self.config.detach_tool_windows {
                                            ui.ctx().send_viewport_cmd_to(
                                                Self::channel_fx_viewport_id(ch),
                                                egui::ViewportCommand::Focus,
                                            );
                                        }
                                    }
                                });
                            });

                            ui.vertical_centered(|ui| {
                                let mut pan = bits_to_f32(c.pan.load(Ordering::Relaxed));
                                let (pan_changed, pan_resp) =
                                    Self::draw_rotary_knob(ui, &mut pan, 0.0);
                                if pan_changed {
                                    c.pan.store(f32_to_bits(pan), Ordering::Relaxed);
                                }
                                let cur_pan_bits = f32_to_bits(pan);
                                pan_resp.context_menu(|ui| {
                                    ui.label(
                                        egui::RichText::new("Copy Pan Position To:")
                                            .strong()
                                            .size(11.5),
                                    );
                                    ui.add_space(4.0);
                                    egui::Grid::new(format!("copy_pan_grid_{}", ch))
                                        .spacing([4.0, 4.0])
                                        .show(ui, |ui| {
                                            for row in 0..4 {
                                                for col in 0..4 {
                                                    let target_idx = row * 4 + col;
                                                    let is_self = target_idx == ch;
                                                    if ui
                                                        .add_enabled(
                                                            !is_self,
                                                            egui::Button::new(
                                                                egui::RichText::new(format!(
                                                                    "{}",
                                                                    target_idx + 1
                                                                ))
                                                                .strong(),
                                                            )
                                                            .min_size(Vec2::new(36.0, 24.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        self.shared.channels[target_idx]
                                                            .pan
                                                            .store(cur_pan_bits, Ordering::Relaxed);
                                                        ui.close_menu();
                                                    }
                                                }
                                                ui.end_row();
                                            }
                                        });
                                    ui.add_space(4.0);
                                    if ui
                                        .add_sized(
                                            [156.0, 24.0],
                                            egui::Button::new(
                                                egui::RichText::new("All 16 Tracks").strong(),
                                            ),
                                        )
                                        .clicked()
                                    {
                                        for other in &self.shared.channels {
                                            other.pan.store(cur_pan_bits, Ordering::Relaxed);
                                        }
                                        ui.close_menu();
                                    }
                                });
                                let pan_txt = Self::format_pan(pan);
                                egui::Frame::none()
                                    .fill(Color32::from_rgb(16, 46, 56))
                                    .rounding(Rounding::same(2.0))
                                    .inner_margin(egui::Margin::symmetric(6.0, 1.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(pan_txt)
                                                .size(9.5)
                                                .monospace()
                                                .color(Color32::from_rgb(120, 235, 245)),
                                        );
                                    });
                            });
                        });
                    },
                );
            });
        let r = frame_resp.response.rect;
        let now_ms = self.shared.elapsed_ms();
        let last_ms = self.shared.channels[ch]
            .midi_activity_ms
            .load(Ordering::Relaxed);
        let midi_active = last_ms > 0 && now_ms.saturating_sub(last_ms) < 130;
        let pip_col = if midi_active {
            pal.led_active
        } else {
            Color32::from_rgba_unmultiplied(pal.led_idle.r(), pal.led_idle.g(), pal.led_idle.b(), 110)
        };
        let pip_sz = 9.0_f32;
        let pip_pts = vec![
            egui::pos2(r.left() + 1.0, r.top() + 1.0 + pip_sz),
            egui::pos2(r.left() + 1.0, r.top() + 3.5),
            egui::pos2(r.left() + 3.5, r.top() + 1.0),
            egui::pos2(r.left() + 1.0 + pip_sz, r.top() + 1.0),
        ];
        ui.painter()
            .add(egui::Shape::convex_polygon(pip_pts, pip_col, Stroke::NONE));

        self.drop_zones.channel_strip_rects[ch] = Some(r);
    }

    pub(crate) fn format_pan(pan: f32) -> String {
        let v = (pan * 64.0).round() as i32;
        if v == 0 {
            "C".to_string()
        } else if v < 0 {
            format!("L{}", -v)
        } else {
            format!("R{}", v.min(63))
        }
    }
}
