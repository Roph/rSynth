use std::sync::atomic::Ordering;
use std::sync::Arc;

use eframe::egui::{self, Color32, Rounding, Stroke, Vec2};

use crate::config::*;
use crate::dsp::*;
use crate::midi_engine::AudioCmd;
use crate::session::ReverbPresetData;
use crate::RophSynthApp;

impl RophSynthApp {
    // ========================================================================
    // CHANNEL & MASTER FX POPUP WINDOWS
    // ========================================================================
    pub(crate) fn render_fx_popups(&mut self, ctx: &egui::Context) {
        if let Some(ch) = self.open_fx_drawer_ch {
            let mut open = true;
            let ch_fx_win_resp = egui::Window::new(format!("Channel {:02} — Reverb, 12-Band EQ & VST2 Rack", ch + 1))
                .id(egui::Id::new(("channel_fx_window", ch)))
                .open(&mut open)
                .default_width(485.0)
                .default_height(500.0)
                .min_width(475.0)
                .resizable(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(format!("fx_win_scroll_{}", ch))
                        .show(ui, |ui| {
                            let c = &self.shared.channels[ch];
                            let mut algo =
                                ReverbAlgorithm::from_u32(c.reverb_algo.load(Ordering::Relaxed));
                            let mut wet_db = bits_to_f32(c.reverb_mix.load(Ordering::Relaxed));
                            let mut dry_db = bits_to_f32(c.reverb_dry_db.load(Ordering::Relaxed));
                            let mut size = bits_to_f32(c.reverb_size.load(Ordering::Relaxed));
                            let mut width = bits_to_f32(c.reverb_width.load(Ordering::Relaxed));
                            let mut damp = bits_to_f32(c.reverb_damp.load(Ordering::Relaxed));
                            let mut feedback =
                                bits_to_f32(c.reverb_feedback.load(Ordering::Relaxed));

                            // 1. INDEPENDENT STEREO REVERB
                            ui.horizontal(|ui| {
                                let mut rev_on = c.reverb_enabled.load(Ordering::Relaxed);
                                if ui
                                    .checkbox(&mut rev_on, "")
                                    .on_hover_text("Enable / Bypass Independent Stereo Reverb")
                                    .changed()
                                {
                                    c.reverb_enabled.store(rev_on, Ordering::Relaxed);
                                }
                                ui.heading("Independent Stereo Reverb");
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        egui::ComboBox::from_id_salt(format!(
                                            "rev_algo_combo_{}",
                                            ch
                                        ))
                                        .selected_text(algo.name())
                                        .width(205.0)
                                        .show_ui(ui, |ui| {
                                            for candidate in ReverbAlgorithm::ALL {
                                                let sel = candidate == algo;
                                                if ui
                                                    .selectable_label(sel, candidate.name())
                                                    .on_hover_text(candidate.description())
                                                    .clicked()
                                                {
                                                    algo = candidate;
                                                    c.reverb_algo
                                                        .store(algo.as_u32(), Ordering::Relaxed);
                                                }
                                            }
                                        });
                                    },
                                );
                            });

                            let format_db = |db: f32| -> String {
                                if db <= -59.9 {
                                    "-inf dB".to_string()
                                } else if db > 0.0 {
                                    format!("+{:.2} dB", db)
                                } else {
                                    format!("{:.2} dB", db)
                                }
                            };

                            egui::Frame::none()
                                .fill(Color32::from_rgb(28, 32, 39))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(56, 62, 74)))
                                .rounding(Rounding::same(4.0))
                                .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                                .show(ui, |ui| {
                                    egui::Grid::new(format!("reverb_dials_grid_{}", ch))
                                        .spacing([16.0, 10.0])
                                        .show(ui, |ui| {
                                            let mut size_n = size.clamp(0.0, 1.0);
                                            let size_txt = format!("{:.0} %", size_n * 100.0);
                                            if Self::draw_fx_module_dial(
                                                ui,
                                                "Room Size",
                                                &mut size_n,
                                                0.60,
                                                &size_txt,
                                            ) {
                                                size = size_n;
                                                c.reverb_size
                                                    .store(f32_to_bits(size), Ordering::Relaxed);
                                            }

                                            let mut width_n = width.clamp(0.0, 1.0);
                                            let width_txt = format!("{:.0} %", width_n * 100.0);
                                            if Self::draw_fx_module_dial(
                                                ui,
                                                "Width",
                                                &mut width_n,
                                                1.0,
                                                &width_txt,
                                            ) {
                                                width = width_n;
                                                c.reverb_width
                                                    .store(f32_to_bits(width), Ordering::Relaxed);
                                            }

                                            let mut wet_n = reverb_db_to_dial_norm(wet_db);
                                            let wet_txt = format_db(wet_db);
                                            if Self::draw_fx_module_dial(
                                                ui,
                                                "Wet Mix",
                                                &mut wet_n,
                                                reverb_db_to_dial_norm(-12.0),
                                                &wet_txt,
                                            ) {
                                                wet_db = reverb_dial_norm_to_db(wet_n);
                                                c.reverb_mix
                                                    .store(f32_to_bits(wet_db), Ordering::Relaxed);
                                            }
                                            ui.end_row();

                                            let mut damp_n = damp.clamp(0.0, 1.0);
                                            let damp_txt = format!("{:.0} %", damp_n * 100.0);
                                            if Self::draw_fx_module_dial(
                                                ui,
                                                "Damping",
                                                &mut damp_n,
                                                0.50,
                                                &damp_txt,
                                            ) {
                                                damp = damp_n;
                                                c.reverb_damp
                                                    .store(f32_to_bits(damp), Ordering::Relaxed);
                                            }

                                            let mut fb_n = feedback.clamp(0.0, 1.0);
                                            let fb_txt = format!("{:.0} %", fb_n * 100.0);
                                            if Self::draw_fx_module_dial(
                                                ui,
                                                "Feedback",
                                                &mut fb_n,
                                                0.75,
                                                &fb_txt,
                                            ) {
                                                feedback = fb_n;
                                                c.reverb_feedback.store(
                                                    f32_to_bits(feedback),
                                                    Ordering::Relaxed,
                                                );
                                            }

                                            let mut dry_n = reverb_db_to_dial_norm(dry_db);
                                            let dry_txt = format_db(dry_db);
                                            if Self::draw_fx_module_dial(
                                                ui,
                                                "Dry Mix",
                                                &mut dry_n,
                                                reverb_db_to_dial_norm(0.0),
                                                &dry_txt,
                                            ) {
                                                dry_db = reverb_dial_norm_to_db(dry_n);
                                                c.reverb_dry_db
                                                    .store(f32_to_bits(dry_db), Ordering::Relaxed);
                                            }
                                            ui.end_row();
                                        });
                                });

                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if ui.button("Save Reverb...").clicked() {
                                    self.pending_file_dialog =
                                        Some(PendingFileDialog::SaveReverb { ch });
                                }
                                if ui.button("Load Reverb...").clicked() {
                                    self.pending_file_dialog =
                                        Some(PendingFileDialog::LoadReverb { ch });
                                }
                                if ui
                                    .button("Import .vfxb...")
                                    .on_hover_text(
                                        "Import a preset from a VSampler Reverb (.vfxb) bank file",
                                    )
                                    .clicked()
                                {
                                    self.pending_file_dialog =
                                        Some(PendingFileDialog::LoadReverbVfxb { ch });
                                }

                                let copy_rev_btn = ui.button("Copy Reverb To...");
                                let rev_popup_id =
                                    ui.make_persistent_id(format!("copy_rev_popup_{}", ch));
                                if copy_rev_btn.clicked() {
                                    ui.memory_mut(|mem| mem.toggle_popup(rev_popup_id));
                                }
                                egui::popup_below_widget(
                                    ui,
                                    rev_popup_id,
                                    &copy_rev_btn,
                                    egui::PopupCloseBehavior::CloseOnClick,
                                    |ui| {
                                        let copy_to_target = |target: &ChannelAtomics| {
                                            target
                                                .reverb_algo
                                                .store(algo.as_u32(), Ordering::Relaxed);
                                            target
                                                .reverb_mix
                                                .store(f32_to_bits(wet_db), Ordering::Relaxed);
                                            target
                                                .reverb_dry_db
                                                .store(f32_to_bits(dry_db), Ordering::Relaxed);
                                            target
                                                .reverb_size
                                                .store(f32_to_bits(size), Ordering::Relaxed);
                                            target
                                                .reverb_width
                                                .store(f32_to_bits(width), Ordering::Relaxed);
                                            target
                                                .reverb_damp
                                                .store(f32_to_bits(damp), Ordering::Relaxed);
                                            target
                                                .reverb_feedback
                                                .store(f32_to_bits(feedback), Ordering::Relaxed);
                                        };

                                        ui.label(
                                            egui::RichText::new("Copy Reverb Settings To:")
                                                .strong()
                                                .size(11.5),
                                        );
                                        ui.add_space(4.0);
                                        egui::Grid::new(format!("copy_rev_grid_{}", ch))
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
                                                            copy_to_target(
                                                                &self.shared.channels[target_idx],
                                                            );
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
                                                copy_to_target(other);
                                            }
                                        }
                                    },
                                );
                            });

                            ui.separator();

                            // 2. 12-BAND GRAPHIC EQUALIZER MODULE
                            ui.horizontal(|ui| {
                                let mut eq_on = c.eq_enabled.load(Ordering::Relaxed);
                                if ui
                                    .checkbox(&mut eq_on, "")
                                    .on_hover_text("Enable / Bypass 12-Band Graphic Equalizer")
                                    .changed()
                                {
                                    c.eq_enabled.store(eq_on, Ordering::Relaxed);
                                }
                                ui.heading("12-Band Graphic Equalizer");
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.button("Reset Flat").clicked() {
                                            c.eq_preamp_db
                                                .store(f32_to_bits(0.0), Ordering::Relaxed);
                                            for b in 0..12 {
                                                c.eq_bands_db[b]
                                                    .store(f32_to_bits(0.0), Ordering::Relaxed);
                                            }
                                        }
                                    },
                                );
                            });

                            egui::Frame::none()
                                .fill(Color32::from_rgb(28, 32, 39))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(56, 62, 74)))
                                .rounding(Rounding::same(4.0))
                                .inner_margin(egui::Margin::symmetric(10.0, 5.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;

                                        let mut pre_db =
                                            bits_to_f32(c.eq_preamp_db.load(Ordering::Relaxed));
                                        if Self::draw_eq_vertical_slider(
                                            ui,
                                            &format!("eq_pre_{}", ch),
                                            "PRE",
                                            &mut pre_db,
                                            true,
                                        ) {
                                            c.eq_preamp_db
                                                .store(f32_to_bits(pre_db), Ordering::Relaxed);
                                        }

                                        ui.separator();

                                        for b in 0..12 {
                                            let mut band_db = bits_to_f32(
                                                c.eq_bands_db[b].load(Ordering::Relaxed),
                                            );
                                            if Self::draw_eq_vertical_slider(
                                                ui,
                                                &format!("eq_b{}_{}", b, ch),
                                                EQ_BAND_LABELS[b],
                                                &mut band_db,
                                                false,
                                            ) {
                                                c.eq_bands_db[b]
                                                    .store(f32_to_bits(band_db), Ordering::Relaxed);
                                            }
                                        }
                                    });
                                });

                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if ui.button("Save EQ...").clicked() {
                                    self.pending_file_dialog =
                                        Some(PendingFileDialog::SaveEq { ch });
                                }
                                if ui.button("Load EQ...").clicked() {
                                    self.pending_file_dialog =
                                        Some(PendingFileDialog::LoadEq { ch });
                                }

                                let copy_eq_btn = ui.button("Copy EQ To...");
                                let eq_popup_id =
                                    ui.make_persistent_id(format!("copy_eq_popup_{}", ch));
                                if copy_eq_btn.clicked() {
                                    ui.memory_mut(|mem| mem.toggle_popup(eq_popup_id));
                                }
                                egui::popup_below_widget(
                                    ui,
                                    eq_popup_id,
                                    &copy_eq_btn,
                                    egui::PopupCloseBehavior::CloseOnClick,
                                    |ui| {
                                        let pre_db =
                                            bits_to_f32(c.eq_preamp_db.load(Ordering::Relaxed));
                                        let bands: [f32; 12] = std::array::from_fn(|b| {
                                            bits_to_f32(c.eq_bands_db[b].load(Ordering::Relaxed))
                                        });
                                        let copy_eq_to_target = |target: &ChannelAtomics| {
                                            target
                                                .eq_preamp_db
                                                .store(f32_to_bits(pre_db), Ordering::Relaxed);
                                            for b in 0..12 {
                                                target.eq_bands_db[b].store(
                                                    f32_to_bits(bands[b]),
                                                    Ordering::Relaxed,
                                                );
                                            }
                                        };

                                        ui.label(
                                            egui::RichText::new("Copy EQ Settings To:")
                                                .strong()
                                                .size(11.5),
                                        );
                                        ui.add_space(4.0);
                                        egui::Grid::new(format!("copy_eq_grid_{}", ch))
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
                                                            copy_eq_to_target(
                                                                &self.shared.channels[target_idx],
                                                            );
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
                                                copy_eq_to_target(other);
                                            }
                                        }
                                    },
                                );
                            });

                            ui.separator();

                            // 3. TRACK 64-BIT VST2 EFFECT CHAIN
                            ui.heading("Track 64-Bit VST2 Effect Chain");
                            if ui.button("+ Add 64-bit VST2 (.dll)...").clicked() {
                                self.pending_file_dialog =
                                    Some(PendingFileDialog::AddChannelVst { ch });
                            }

                            let mut action_remove: Option<usize> = None;
                            let mut action_move: Option<(usize, isize)> = None;
                            let mut action_open_gui: Option<u64> = None;
                            let mut action_copy_vst: Option<(usize, Option<usize>)> = None;
                            let len = self.channel_vst_ui[ch].len();

                            for idx in 0..len {
                                let slot_id = self.channel_vst_ui[ch][idx].id;
                                let slot_name = self.channel_vst_ui[ch][idx].name.clone();
                                let byp_arc = Arc::clone(&self.channel_vst_ui[ch][idx].bypassed);

                                let row_resp = ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    let mut active = !byp_arc.load(Ordering::Relaxed);
                                    if ui.checkbox(&mut active, "").changed() {
                                        byp_arc.store(!active, Ordering::Relaxed);
                                    }

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.spacing_mut().item_spacing.x = 3.0;
                                            if ui.button("X").clicked() {
                                                action_remove = Some(idx);
                                            }
                                            if idx + 1 < len {
                                                if ui.button("Dn").clicked() {
                                                    action_move = Some((idx, 1));
                                                }
                                            } else {
                                                ui.add_enabled(false, egui::Button::new("Dn"));
                                            }
                                            if idx > 0 {
                                                if ui.button("Up").clicked() {
                                                    action_move = Some((idx, -1));
                                                }
                                            } else {
                                                ui.add_enabled(false, egui::Button::new("Up"));
                                            }

                                            let copy_vst_btn = ui.button("Copy");
                                            let copy_vst_popup = ui.make_persistent_id(format!(
                                                "copy_vst_pop_{}_{}",
                                                ch, slot_id
                                            ));
                                            if copy_vst_btn.clicked() {
                                                ui.memory_mut(|mem| {
                                                    mem.toggle_popup(copy_vst_popup)
                                                });
                                            }
                                            egui::popup_below_widget(
                                                ui,
                                                copy_vst_popup,
                                                &copy_vst_btn,
                                                egui::PopupCloseBehavior::CloseOnClick,
                                                |ui| {
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "Copy '{}' To Channel:",
                                                            slot_name
                                                        ))
                                                        .strong()
                                                        .size(11.5),
                                                    );
                                                    ui.add_space(4.0);
                                                    egui::Grid::new(format!(
                                                        "copy_vst_grid_{}_{}",
                                                        ch, slot_id
                                                    ))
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
                                                                            egui::RichText::new(
                                                                                format!(
                                                                                    "{}",
                                                                                    target_idx + 1
                                                                                ),
                                                                            )
                                                                            .strong(),
                                                                        )
                                                                        .min_size(Vec2::new(
                                                                            36.0, 24.0,
                                                                        )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    action_copy_vst = Some((
                                                                        idx,
                                                                        Some(target_idx),
                                                                    ));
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
                                                                egui::RichText::new(
                                                                    "All 16 Tracks",
                                                                )
                                                                .strong(),
                                                            ),
                                                        )
                                                        .clicked()
                                                    {
                                                        action_copy_vst = Some((idx, None));
                                                    }
                                                },
                                            );

                                            if ui
                                                .button("Load")
                                                .on_hover_text("Load VST2 preset (.vst.json)")
                                                .clicked()
                                            {
                                                self.pending_file_dialog =
                                                    Some(PendingFileDialog::LoadChannelVstPreset {
                                                        ch,
                                                        slot_idx: idx,
                                                    });
                                            }

                                            if ui
                                                .button("Save")
                                                .on_hover_text("Save VST2 preset (.vst.json)")
                                                .clicked()
                                            {
                                                self.pending_file_dialog =
                                                    Some(PendingFileDialog::SaveChannelVstPreset {
                                                        ch,
                                                        slot_idx: idx,
                                                    });
                                            }

                                            let btn = ui.add_sized(
                                                [ui.available_width().max(85.0), 22.0],
                                                egui::Button::new(format!(
                                                    "{}. {}",
                                                    idx + 1,
                                                    slot_name
                                                )),
                                            );
                                            if btn
                                                .on_hover_text("Click to open plugin GUI")
                                                .clicked()
                                            {
                                                action_open_gui = Some(slot_id);
                                            }
                                        },
                                    );
                                });
                                self.drop_zones
                                    .channel_vst_row_rects
                                    .push((idx, row_resp.response.rect));
                            }

                            if let Some(slot_id) = action_open_gui {
                                self.vst_gui_manager.open_editor(slot_id);
                            }
                            if let Some((idx, target_opt)) = action_copy_vst {
                                let src_info = self.channel_vst_ui[ch][idx].clone();
                                let captured = self.request_channel_vst_state(ch, src_info.id);
                                match target_opt {
                                    Some(t_ch) => {
                                        self.copy_vst_to_channel(&src_info, captured, t_ch);
                                    }
                                    None => {
                                        for t_ch in 0..NUM_CHANNELS {
                                            if t_ch != ch {
                                                self.copy_vst_to_channel(
                                                    &src_info,
                                                    captured.clone(),
                                                    t_ch,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some((idx, delta)) = action_move {
                                let new_idx = (idx as isize + delta) as usize;
                                self.channel_vst_ui[ch].swap(idx, new_idx);
                                let _ = self.audio_tx.send(AudioCmd::MoveChannelVst {
                                    ch,
                                    index: idx,
                                    delta,
                                });
                            }
                            if let Some(idx) = action_remove {
                                let removed = self.channel_vst_ui[ch].remove(idx);
                                self.unload_channel_vst(ch, removed.id);
                            }
                        });
                });
            if let Some(ir) = ch_fx_win_resp {
                self.drop_zones.channel_fx_window_rect = Some(ir.response.rect);
            }
            if !open {
                self.open_fx_drawer_ch = None;
            }
        }

        // MASTER EFFECTS WINDOW (64-BIT VST2 CHAIN)
        if self.show_master_fx_drawer {
            let mut open = true;
            let master_fx_win_resp = egui::Window::new("Master Output — 64-Bit VST2 Effect Chain")
                .id(egui::Id::new("master_fx_window"))
                .open(&mut open)
                .default_width(440.0)
                .default_height(240.0)
                .min_width(400.0)
                .resizable(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("master_fx_win_scroll")
                        .show(ui, |ui| {
                            if ui.button("+ Add Master VST2 (.dll)...").clicked() {
                                self.pending_file_dialog = Some(PendingFileDialog::AddMasterVst);
                            }

                            let mut action_remove: Option<usize> = None;
                            let mut action_move: Option<(usize, isize)> = None;
                            let mut action_open_gui: Option<u64> = None;
                            let mut action_copy_vst: Option<(usize, Option<usize>)> = None;
                            let len = self.master_vst_ui.len();

                            for idx in 0..len {
                                let slot_id = self.master_vst_ui[idx].id;
                                let slot_name = self.master_vst_ui[idx].name.clone();
                                let byp_arc = Arc::clone(&self.master_vst_ui[idx].bypassed);

                                let row_resp = ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    let mut active = !byp_arc.load(Ordering::Relaxed);
                                    if ui.checkbox(&mut active, "").changed() {
                                        byp_arc.store(!active, Ordering::Relaxed);
                                    }

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.spacing_mut().item_spacing.x = 3.0;
                                            if ui.button("X").clicked() {
                                                action_remove = Some(idx);
                                            }
                                            if idx + 1 < len {
                                                if ui.button("Dn").clicked() {
                                                    action_move = Some((idx, 1));
                                                }
                                            } else {
                                                ui.add_enabled(false, egui::Button::new("Dn"));
                                            }
                                            if idx > 0 {
                                                if ui.button("Up").clicked() {
                                                    action_move = Some((idx, -1));
                                                }
                                            } else {
                                                ui.add_enabled(false, egui::Button::new("Up"));
                                            }

                                            let copy_vst_btn = ui.button("Copy");
                                            let copy_vst_popup = ui.make_persistent_id(format!(
                                                "copy_master_vst_pop_{}",
                                                slot_id
                                            ));
                                            if copy_vst_btn.clicked() {
                                                ui.memory_mut(|mem| {
                                                    mem.toggle_popup(copy_vst_popup)
                                                });
                                            }
                                            egui::popup_below_widget(
                                                ui,
                                                copy_vst_popup,
                                                &copy_vst_btn,
                                                egui::PopupCloseBehavior::CloseOnClick,
                                                |ui| {
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "Copy '{}' To Channel:",
                                                            slot_name
                                                        ))
                                                        .strong()
                                                        .size(11.5),
                                                    );
                                                    ui.add_space(4.0);
                                                    egui::Grid::new(format!(
                                                        "copy_master_vst_grid_{}",
                                                        slot_id
                                                    ))
                                                    .spacing([4.0, 4.0])
                                                    .show(ui, |ui| {
                                                        for row in 0..4 {
                                                            for col in 0..4 {
                                                                let target_idx = row * 4 + col;
                                                                if ui
                                                                    .add(
                                                                        egui::Button::new(
                                                                            egui::RichText::new(
                                                                                format!(
                                                                                    "{}",
                                                                                    target_idx + 1
                                                                                ),
                                                                            )
                                                                            .strong(),
                                                                        )
                                                                        .min_size(Vec2::new(
                                                                            36.0, 24.0,
                                                                        )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    action_copy_vst = Some((
                                                                        idx,
                                                                        Some(target_idx),
                                                                    ));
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
                                                                egui::RichText::new(
                                                                    "All 16 Tracks",
                                                                )
                                                                .strong(),
                                                            ),
                                                        )
                                                        .clicked()
                                                    {
                                                        action_copy_vst = Some((idx, None));
                                                    }
                                                },
                                            );

                                            if ui
                                                .button("Load")
                                                .on_hover_text("Load VST2 preset (.vst.json)")
                                                .clicked()
                                            {
                                                self.pending_file_dialog =
                                                    Some(PendingFileDialog::LoadMasterVstPreset {
                                                        slot_idx: idx,
                                                    });
                                            }

                                            if ui
                                                .button("Save")
                                                .on_hover_text("Save VST2 preset (.vst.json)")
                                                .clicked()
                                            {
                                                self.pending_file_dialog =
                                                    Some(PendingFileDialog::SaveMasterVstPreset {
                                                        slot_idx: idx,
                                                    });
                                            }

                                            let btn = ui.add_sized(
                                                [ui.available_width().max(85.0), 22.0],
                                                egui::Button::new(format!(
                                                    "{}. {}",
                                                    idx + 1,
                                                    slot_name
                                                )),
                                            );
                                            if btn
                                                .on_hover_text("Click to open plugin GUI")
                                                .clicked()
                                            {
                                                action_open_gui = Some(slot_id);
                                            }
                                        },
                                    );
                                });
                                self.drop_zones
                                    .master_vst_row_rects
                                    .push((idx, row_resp.response.rect));
                            }

                            if let Some(slot_id) = action_open_gui {
                                self.vst_gui_manager.open_editor(slot_id);
                            }
                            if let Some((idx, target_opt)) = action_copy_vst {
                                let src_info = self.master_vst_ui[idx].clone();
                                let captured = self.request_master_vst_state(src_info.id);
                                match target_opt {
                                    Some(t_ch) => {
                                        self.copy_vst_to_channel(&src_info, captured, t_ch);
                                    }
                                    None => {
                                        for t_ch in 0..NUM_CHANNELS {
                                            self.copy_vst_to_channel(
                                                &src_info,
                                                captured.clone(),
                                                t_ch,
                                            );
                                        }
                                    }
                                }
                            }
                            if let Some((idx, delta)) = action_move {
                                let new_idx = (idx as isize + delta) as usize;
                                self.master_vst_ui.swap(idx, new_idx);
                                let _ = self
                                    .audio_tx
                                    .send(AudioCmd::MoveMasterVst { index: idx, delta });
                            }
                            if let Some(idx) = action_remove {
                                let removed = self.master_vst_ui.remove(idx);
                                self.unload_master_vst(removed.id);
                            }
                        });
                });
            if let Some(ir) = master_fx_win_resp {
                self.drop_zones.master_fx_window_rect = Some(ir.response.rect);
            }
            if !open {
                self.show_master_fx_drawer = false;
            }
        }

        if let Some((ch, fname, presets)) = self.pending_vfxb_import.clone() {
            let mut open = true;
            let mut cancelled = false;
            let mut selected_preset: Option<ReverbPresetData> = None;
            egui::Window::new(format!("Import VSampler Reverb Preset — Ch {:02}", ch + 1))
                .id(egui::Id::new("vfxb_import_modal"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.set_min_width(360.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "Choose a Freeverb ('vRps') preset from \"{}\":",
                            fname
                        ))
                        .size(11.5),
                    );
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for (idx, (name, pr)) in presets.iter().enumerate() {
                                let label = format!(
                                    "{:02}. {}  (Room {:.0}% | Damp {:.0}% | Wet {:+.1} dB | Dry {:+.1} dB)",
                                    idx + 1,
                                    name,
                                    pr.reverb_size * 100.0,
                                    pr.reverb_damp * 100.0,
                                    pr.reverb_mix,
                                    pr.reverb_dry_db
                                );
                                if ui
                                    .selectable_label(false, label)
                                    .clicked()
                                {
                                    selected_preset = Some(pr.clone());
                                }
                            }
                        });
                    ui.add_space(6.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cancel").clicked() {
                            cancelled = true;
                        }
                    });
                });
            if let Some(pr) = selected_preset {
                self.apply_reverb_preset(ch, &pr);
                self.pending_vfxb_import = None;
            } else if !open || cancelled {
                self.pending_vfxb_import = None;
            }
        }
    }
}
