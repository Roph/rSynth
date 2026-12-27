use std::sync::atomic::Ordering;
use std::sync::Arc;

use eframe::egui::{self, Color32, Rounding, Stroke, Vec2};

use crate::config::*;
use crate::dsp::*;
use crate::midi_engine::AudioCmd;
use crate::session::{
    ChorusPresetData, CompressorPresetData, DistortionPresetData, FlangerPresetData,
    FourTapDelayPresetData, PhaserPresetData, ReverbPresetData, SimpleDelayPresetData,
};
use crate::RophSynthApp;

const FX_RACK_W: f32 = 456.0;

impl RophSynthApp {
    fn copy_extra_fx_between_channels(
        channels: &[ChannelAtomics],
        src_ch: usize,
        kind: ExtraFxKind,
        target_opt: Option<usize>,
    ) {
        let src = &channels[src_ch].extra_fx;
        let apply_to = |dst: &ExtraFxAtomics| match kind {
            ExtraFxKind::SimpleDelay => {
                SimpleDelayPresetData::from_atomics(src).apply_to_atomics(dst)
            }
            ExtraFxKind::FourTapDelay => {
                FourTapDelayPresetData::from_atomics(src).apply_to_atomics(dst)
            }
            ExtraFxKind::Compressor => {
                CompressorPresetData::from_atomics(src).apply_to_atomics(dst)
            }
            ExtraFxKind::Chorus => ChorusPresetData::from_atomics(src).apply_to_atomics(dst),
            ExtraFxKind::Flanger => FlangerPresetData::from_atomics(src).apply_to_atomics(dst),
            ExtraFxKind::Phaser => PhaserPresetData::from_atomics(src).apply_to_atomics(dst),
            ExtraFxKind::Distortion => {
                DistortionPresetData::from_atomics(src).apply_to_atomics(dst)
            }
        };
        match target_opt {
            Some(t_ch) => {
                if t_ch < channels.len() && t_ch != src_ch {
                    apply_to(&channels[t_ch].extra_fx);
                }
            }
            None => {
                for (idx, ch_a) in channels.iter().enumerate() {
                    if idx != src_ch {
                        apply_to(&ch_a.extra_fx);
                    }
                }
            }
        }
    }

    fn draw_extra_fx_preset_row(
        ui: &mut egui::Ui,
        ch: usize,
        kind: ExtraFxKind,
        pending_dialog: &mut Option<PendingFileDialog>,
        pending_copy: &mut Option<(ExtraFxKind, Option<usize>)>,
    ) {
        let lbl = kind.label();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button(format!("Save {}...", lbl)).clicked() {
                *pending_dialog = Some(PendingFileDialog::SaveExtraFx { ch, kind });
            }
            if ui.button(format!("Load {}...", lbl)).clicked() {
                *pending_dialog = Some(PendingFileDialog::LoadExtraFx { ch, kind });
            }

            let copy_btn = ui.button(format!("Copy {} To...", lbl));
            let popup_id = ui.make_persistent_id(format!("copy_efx_{}_{}", kind.ext(), ch));
            if copy_btn.clicked() {
                ui.memory_mut(|mem| mem.toggle_popup(popup_id));
            }
            egui::popup_below_widget(
                ui,
                popup_id,
                &copy_btn,
                egui::PopupCloseBehavior::CloseOnClick,
                |ui| {
                    ui.label(
                        egui::RichText::new(format!("Copy {} Settings To:", lbl))
                            .strong()
                            .size(11.5),
                    );
                    ui.add_space(4.0);
                    egui::Grid::new(format!("copy_efx_grid_{}_{}", kind.ext(), ch))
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
                                                egui::RichText::new(format!("{}", target_idx + 1))
                                                    .strong(),
                                            )
                                            .min_size(Vec2::new(36.0, 24.0)),
                                        )
                                        .clicked()
                                    {
                                        *pending_copy = Some((kind, Some(target_idx)));
                                    }
                                }
                                ui.end_row();
                            }
                        });
                    ui.add_space(4.0);
                    if ui
                        .add_sized(
                            [156.0, 24.0],
                            egui::Button::new(egui::RichText::new("All 16 Tracks").strong()),
                        )
                        .clicked()
                    {
                        *pending_copy = Some((kind, None));
                    }
                },
            );
        });
    }
    // ========================================================================
    // DETACHED VIEWPORT IDS & SHARED WINDOW BODY HELPERS
    // ========================================================================
    pub(crate) fn channel_fx_viewport_id(ch: usize) -> egui::ViewportId {
        egui::ViewportId::from_hash_of(("channel_fx_viewport", ch))
    }

    pub(crate) fn master_fx_viewport_id() -> egui::ViewportId {
        egui::ViewportId::from_hash_of("master_fx_viewport")
    }

    pub(crate) fn scratchpad_viewport_id(ch: usize) -> egui::ViewportId {
        egui::ViewportId::from_hash_of(("channel_scratchpad_viewport", ch))
    }

    fn render_channel_fx_body(&mut self, ui: &mut egui::Ui, ch: usize, is_detached: bool) {
                    let pal = self.active_palette();
                    let fx_tabs = [
                        (0usize, "Main"),
                        (1usize, "Delay / Comp"),
                        (2usize, "Mod / Drive"),
                        (3usize, "FX Order"),
                    ];
                    crate::ui::widgets::modern_tab_strip(
                        ui,
                        &pal,
                        &mut self.fx_drawer_tab,
                        &fx_tabs,
                    );
                    ui.add_space(6.0);

                    let mut pending_extra_dlg: Option<PendingFileDialog> = None;
                    let mut pending_extra_copy: Option<(ExtraFxKind, Option<usize>)> = None;
                    let mut pending_order_copy: Option<Option<usize>> = None;

                    let mut scroll_style = egui::style::ScrollStyle::solid();
                    scroll_style.bar_width = 8.0;
                    scroll_style.bar_inner_margin = 4.0;
                    scroll_style.bar_outer_margin = 2.0;
                    ui.spacing_mut().scroll = scroll_style;

                    egui::ScrollArea::vertical()
                        .id_salt(format!("fx_win_scroll_{}_{}", ch, self.fx_drawer_tab))
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                        )
                        .show(ui, |ui| {
                            ui.set_min_width(FX_RACK_W);
                            ui.set_max_width(FX_RACK_W);
                            let c = &self.shared.channels[ch];
                            if self.fx_drawer_tab == 0 {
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
                                    ui.set_min_width(FX_RACK_W - 24.0);
                                    egui::Grid::new(format!("reverb_dials_grid_{}", ch))
                                        .spacing([12.0, 10.0])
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
                                    ui.set_min_width(FX_RACK_W - 20.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;
                                        ui.add_space(2.0);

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
                                if !is_detached {
                                    self.drop_zones
                                        .channel_vst_row_rects
                                        .push((idx, row_resp.response.rect));
                                }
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
                            } else if self.fx_drawer_tab == 1 {
                                let ef = &c.extra_fx;
                                let frame_fill = Color32::from_rgb(28, 32, 39);
                                let frame_stroke =
                                    Stroke::new(1.0_f32, Color32::from_rgb(56, 62, 74));

                                // 1. SIMPLE DELAY
                                ui.horizontal(|ui| {
                                    let mut on = ef.delay_enabled.load(Ordering::Relaxed);
                                    if ui
                                        .checkbox(&mut on, "")
                                        .on_hover_text("Enable / Bypass Simple Delay")
                                        .changed()
                                    {
                                        ef.delay_enabled.store(on, Ordering::Relaxed);
                                    }
                                    ui.heading("Simple Delay");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("Reset").clicked() {
                                                ef.delay_ms.store(
                                                    f32_to_bits(375.0),
                                                    Ordering::Relaxed,
                                                );
                                                ef.delay_feedback
                                                    .store(f32_to_bits(0.33), Ordering::Relaxed);
                                                ef.delay_wet
                                                    .store(f32_to_bits(0.33), Ordering::Relaxed);
                                            }
                                        },
                                    );
                                });
                                egui::Frame::none()
                                    .fill(frame_fill)
                                    .stroke(frame_stroke)
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                                    .show(ui, |ui| {
                                        ui.set_min_width(FX_RACK_W - 24.0);
                                        egui::Grid::new(format!("simple_delay_grid_{}", ch))
                                            .spacing([12.0, 8.0])
                                            .show(ui, |ui| {
                                                let ms = bits_to_f32(
                                                    ef.delay_ms.load(Ordering::Relaxed),
                                                );
                                                let mut ms_n =
                                                    ((ms - 1.0) / 1999.0).clamp(0.0, 1.0);
                                                let ms_txt = format!("{:.0} ms", ms);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Delay",
                                                    &mut ms_n,
                                                    (375.0 - 1.0) / 1999.0,
                                                    &ms_txt,
                                                ) {
                                                    ef.delay_ms.store(
                                                        f32_to_bits(1.0 + ms_n * 1999.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let fb = bits_to_f32(
                                                    ef.delay_feedback.load(Ordering::Relaxed),
                                                );
                                                let mut fb_n = (fb / 0.95).clamp(0.0, 1.0);
                                                let fb_txt = format!("{:.0} %", fb * 100.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Feedback",
                                                    &mut fb_n,
                                                    0.33 / 0.95,
                                                    &fb_txt,
                                                ) {
                                                    ef.delay_feedback.store(
                                                        f32_to_bits(fb_n * 0.95),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let wet = bits_to_f32(
                                                    ef.delay_wet.load(Ordering::Relaxed),
                                                );
                                                let mut wet_n = wet.clamp(0.0, 1.0);
                                                let wet_txt = format!("{:.0} %", wet * 100.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Wet Mix",
                                                    &mut wet_n,
                                                    0.33,
                                                    &wet_txt,
                                                ) {
                                                    ef.delay_wet.store(
                                                        f32_to_bits(wet_n),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ui.end_row();
                                            });
                                    });

                                Self::draw_extra_fx_preset_row(
                                    ui,
                                    ch,
                                    ExtraFxKind::SimpleDelay,
                                    &mut pending_extra_dlg,
                                    &mut pending_extra_copy,
                                );

                                ui.add_space(6.0);
                                ui.separator();

                                // 2. FOUR-TAP DELAY
                                ui.horizontal(|ui| {
                                    let mut on = ef.tap_enabled.load(Ordering::Relaxed);
                                    if ui
                                        .checkbox(&mut on, "")
                                        .on_hover_text("Enable / Bypass 4-Tap Delay")
                                        .changed()
                                    {
                                        ef.tap_enabled.store(on, Ordering::Relaxed);
                                    }
                                    ui.heading("Four-Tap Delay");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("Reset").clicked() {
                                                let d_defs = [0.0_f32, 333.0, 666.0, 999.0];
                                                let m_defs = [1.0_f32, 0.66, 0.33, 0.15];
                                                for t in 0..4 {
                                                    ef.tap_delay_ms[t].store(
                                                        f32_to_bits(d_defs[t]),
                                                        Ordering::Relaxed,
                                                    );
                                                    ef.tap_mix[t].store(
                                                        f32_to_bits(m_defs[t]),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ef.tap_feedback
                                                    .store(f32_to_bits(0.33), Ordering::Relaxed);
                                                ef.tap_wet
                                                    .store(f32_to_bits(1.0), Ordering::Relaxed);
                                            }
                                        },
                                    );
                                });
                                let tap_d_defs = [0.0_f32, 333.0, 666.0, 999.0];
                                let tap_m_defs = [1.0_f32, 0.66, 0.33, 0.15];
                                egui::Frame::none()
                                    .fill(frame_fill)
                                    .stroke(frame_stroke)
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(egui::Margin::symmetric(8.0, 8.0))
                                    .show(ui, |ui| {
                                        ui.set_min_width(FX_RACK_W - 16.0);
                                        egui::Grid::new(format!("four_tap_grid_{}", ch))
                                            .spacing([4.0, 4.0])
                                            .show(ui, |ui| {
                                                for row in 0..2 {
                                                    for col in 0..2 {
                                                        let t = row * 2 + col;
                                                        egui::Frame::none()
                                                            .fill(Color32::from_rgb(22, 25, 31))
                                                            .stroke(Stroke::new(
                                                                1.0_f32,
                                                                Color32::from_rgb(48, 54, 65),
                                                            ))
                                                            .rounding(Rounding::same(3.0))
                                                            .inner_margin(egui::Margin::symmetric(
                                                                4.0, 4.0,
                                                            ))
                                                            .show(ui, |ui| {
                                                                ui.vertical(|ui| {
                                                                    ui.label(
                                                                        egui::RichText::new(
                                                                            format!(
                                                                                "Tap {}",
                                                                                t + 1
                                                                            ),
                                                                        )
                                                                        .size(10.5)
                                                                        .strong()
                                                                        .color(Color32::from_rgb(
                                                                            170, 210, 232,
                                                                        )),
                                                                    );
                                                                    let d_ms = bits_to_f32(
                                                                        ef.tap_delay_ms[t]
                                                                            .load(Ordering::Relaxed),
                                                                    );
                                                                    let mut d_n = (d_ms / 2000.0)
                                                                        .clamp(0.0, 1.0);
                                                                    let d_txt =
                                                                        format!("{:.0} ms", d_ms);
                                                                    if Self::draw_fx_module_dial(
                                                                        ui,
                                                                        "Delay",
                                                                        &mut d_n,
                                                                        tap_d_defs[t] / 2000.0,
                                                                        &d_txt,
                                                                    ) {
                                                                        ef.tap_delay_ms[t].store(
                                                                            f32_to_bits(
                                                                                d_n * 2000.0,
                                                                            ),
                                                                            Ordering::Relaxed,
                                                                        );
                                                                    }
                                                                    let mix = bits_to_f32(
                                                                        ef.tap_mix[t]
                                                                            .load(Ordering::Relaxed),
                                                                    );
                                                                    let mut m_n =
                                                                        mix.clamp(0.0, 1.0);
                                                                    let m_txt = format!(
                                                                        "{:.0} %",
                                                                        mix * 100.0
                                                                    );
                                                                    if Self::draw_fx_module_dial(
                                                                        ui,
                                                                        "Mix",
                                                                        &mut m_n,
                                                                        tap_m_defs[t],
                                                                        &m_txt,
                                                                    ) {
                                                                        ef.tap_mix[t].store(
                                                                            f32_to_bits(m_n),
                                                                            Ordering::Relaxed,
                                                                        );
                                                                    }
                                                                });
                                                            });
                                                    }
                                                    if row == 0 {
                                                        egui::Frame::none()
                                                            .fill(Color32::from_rgb(22, 25, 31))
                                                            .stroke(Stroke::new(
                                                                1.0_f32,
                                                                Color32::from_rgb(48, 54, 65),
                                                            ))
                                                            .rounding(Rounding::same(3.0))
                                                            .inner_margin(egui::Margin::symmetric(
                                                                4.0, 4.0,
                                                            ))
                                                            .show(ui, |ui| {
                                                                ui.vertical(|ui| {
                                                                    ui.label(
                                                                        egui::RichText::new(
                                                                            "Output",
                                                                        )
                                                                        .size(10.5)
                                                                        .strong()
                                                                        .color(Color32::from_rgb(
                                                                            170, 210, 232,
                                                                        )),
                                                                    );
                                                                    let wet = bits_to_f32(
                                                                        ef.tap_wet
                                                                            .load(Ordering::Relaxed),
                                                                    );
                                                                    let mut wet_n =
                                                                        wet.clamp(0.0, 1.0);
                                                                    let wet_txt = format!(
                                                                        "{:.0} %",
                                                                        wet * 100.0
                                                                    );
                                                                    if Self::draw_fx_module_dial(
                                                                        ui,
                                                                        "Wet Mix",
                                                                        &mut wet_n,
                                                                        1.0,
                                                                        &wet_txt,
                                                                    ) {
                                                                        ef.tap_wet.store(
                                                                            f32_to_bits(wet_n),
                                                                            Ordering::Relaxed,
                                                                        );
                                                                    }
                                                                    let fb = bits_to_f32(
                                                                        ef.tap_feedback
                                                                            .load(Ordering::Relaxed),
                                                                    );
                                                                    let mut fb_n =
                                                                        (fb / 0.95).clamp(0.0, 1.0);
                                                                    let fb_txt = format!(
                                                                        "{:.0} %",
                                                                        fb * 100.0
                                                                    );
                                                                    if Self::draw_fx_module_dial(
                                                                        ui,
                                                                        "Feedback",
                                                                        &mut fb_n,
                                                                        0.33 / 0.95,
                                                                        &fb_txt,
                                                                    ) {
                                                                        ef.tap_feedback.store(
                                                                            f32_to_bits(
                                                                                fb_n * 0.95,
                                                                            ),
                                                                            Ordering::Relaxed,
                                                                        );
                                                                    }
                                                                });
                                                            });
                                                    } else {
                                                        ui.label("");
                                                    }
                                                    ui.end_row();
                                                }
                                            });
                                    });

                                Self::draw_extra_fx_preset_row(
                                    ui,
                                    ch,
                                    ExtraFxKind::FourTapDelay,
                                    &mut pending_extra_dlg,
                                    &mut pending_extra_copy,
                                );

                                ui.add_space(6.0);
                                ui.separator();

                                // 3. COMPRESSOR
                                ui.horizontal(|ui| {
                                    let mut on = ef.comp_enabled.load(Ordering::Relaxed);
                                    if ui
                                        .checkbox(&mut on, "")
                                        .on_hover_text("Enable / Bypass Stereo Compressor")
                                        .changed()
                                    {
                                        ef.comp_enabled.store(on, Ordering::Relaxed);
                                    }
                                    ui.heading("Compressor");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("Reset").clicked() {
                                                ef.comp_threshold_db
                                                    .store(f32_to_bits(-20.0), Ordering::Relaxed);
                                                ef.comp_ratio
                                                    .store(f32_to_bits(2.0), Ordering::Relaxed);
                                                ef.comp_release_ms
                                                    .store(f32_to_bits(100.0), Ordering::Relaxed);
                                                ef.comp_output_db
                                                    .store(f32_to_bits(0.0), Ordering::Relaxed);
                                            }
                                        },
                                    );
                                });
                                egui::Frame::none()
                                    .fill(frame_fill)
                                    .stroke(frame_stroke)
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                                    .show(ui, |ui| {
                                        ui.set_min_width(FX_RACK_W - 24.0);
                                        egui::Grid::new(format!("comp_grid_{}", ch))
                                            .spacing([12.0, 10.0])
                                            .show(ui, |ui| {
                                                let thresh = bits_to_f32(
                                                    ef.comp_threshold_db.load(Ordering::Relaxed),
                                                );
                                                let mut th_n =
                                                    ((thresh + 60.0) / 60.0).clamp(0.0, 1.0);
                                                let th_txt = format!("{:.1} dB", thresh);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Threshold",
                                                    &mut th_n,
                                                    40.0 / 60.0,
                                                    &th_txt,
                                                ) {
                                                    ef.comp_threshold_db.store(
                                                        f32_to_bits(-60.0 + th_n * 60.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let rel = bits_to_f32(
                                                    ef.comp_release_ms.load(Ordering::Relaxed),
                                                );
                                                let mut rel_n =
                                                    ((rel - 10.0) / 990.0).clamp(0.0, 1.0);
                                                let rel_txt = format!("{:.0} ms", rel);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Release",
                                                    &mut rel_n,
                                                    90.0 / 990.0,
                                                    &rel_txt,
                                                ) {
                                                    ef.comp_release_ms.store(
                                                        f32_to_bits(10.0 + rel_n * 990.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                // Gain Reduction bar
                                                let gr_db = bits_to_f32(
                                                    ef.comp_gr_db.load(Ordering::Relaxed),
                                                )
                                                .max(0.0);
                                                let (bar_rect, bar_resp) = ui.allocate_exact_size(
                                                    Vec2::new(136.0, 38.0),
                                                    egui::Sense::hover(),
                                                );
                                                bar_resp.on_hover_text(
                                                    "Gain Reduction (GR): shows how many dB the compressor is actively reducing loud peaks above the Threshold. Reads -0.0 dB when bypassed or when audio stays below Threshold.",
                                                );
                                                if ui.is_rect_visible(bar_rect) {
                                                    let painter = ui.painter();
                                                    painter.rect_filled(
                                                        bar_rect,
                                                        Rounding::same(3.0),
                                                        Color32::from_rgb(18, 20, 26),
                                                    );
                                                    painter.rect_stroke(
                                                        bar_rect,
                                                        Rounding::same(3.0),
                                                        Stroke::new(
                                                            1.0_f32,
                                                            Color32::from_rgb(56, 62, 74),
                                                        ),
                                                    );
                                                    let frac = (gr_db / 24.0).clamp(0.0, 1.0);
                                                    let inner = bar_rect.shrink2(Vec2::new(4.0, 4.0));
                                                    let meter_r = egui::Rect::from_min_max(
                                                        egui::pos2(
                                                            inner.left(),
                                                            inner.bottom() - 12.0,
                                                        ),
                                                        egui::pos2(inner.right(), inner.bottom()),
                                                    );
                                                    painter.rect_filled(
                                                        meter_r,
                                                        Rounding::same(2.0),
                                                        Color32::from_rgb(30, 34, 42),
                                                    );
                                                    if frac > 0.005 {
                                                        let fill_w = meter_r.width() * frac;
                                                        let fill_r = egui::Rect::from_min_size(
                                                            meter_r.min,
                                                            Vec2::new(fill_w, meter_r.height()),
                                                        );
                                                        let col = if gr_db > 12.0 {
                                                            Color32::from_rgb(235, 95, 75)
                                                        } else {
                                                            Color32::from_rgb(235, 185, 55)
                                                        };
                                                        painter.rect_filled(
                                                            fill_r,
                                                            Rounding::same(2.0),
                                                            col,
                                                        );
                                                    }
                                                    painter.text(
                                                        egui::pos2(inner.left(), inner.top() + 7.0),
                                                        egui::Align2::LEFT_CENTER,
                                                        "GR",
                                                        egui::FontId::proportional(10.0),
                                                        Color32::from_rgb(175, 182, 195),
                                                    );
                                                    painter.text(
                                                        egui::pos2(
                                                            inner.right(),
                                                            inner.top() + 7.0,
                                                        ),
                                                        egui::Align2::RIGHT_CENTER,
                                                        format!("-{:.1} dB", gr_db),
                                                        egui::FontId::proportional(10.0),
                                                        Color32::from_rgb(235, 200, 120),
                                                    );
                                                }
                                                ui.end_row();

                                                let ratio = bits_to_f32(
                                                    ef.comp_ratio.load(Ordering::Relaxed),
                                                );
                                                let mut rat_n =
                                                    ((ratio - 1.0) / 19.0).clamp(0.0, 1.0);
                                                let rat_txt = format!("{:.2}:1", ratio);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Ratio",
                                                    &mut rat_n,
                                                    1.0 / 19.0,
                                                    &rat_txt,
                                                ) {
                                                    ef.comp_ratio.store(
                                                        f32_to_bits(1.0 + rat_n * 19.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let out_db = bits_to_f32(
                                                    ef.comp_output_db.load(Ordering::Relaxed),
                                                );
                                                let mut out_n =
                                                    ((out_db + 12.0) / 36.0).clamp(0.0, 1.0);
                                                let out_txt = if out_db > 0.05 {
                                                    format!("+{:.1} dB", out_db)
                                                } else {
                                                    format!("{:.1} dB", out_db)
                                                };
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Output Gain",
                                                    &mut out_n,
                                                    12.0 / 36.0,
                                                    &out_txt,
                                                ) {
                                                    ef.comp_output_db.store(
                                                        f32_to_bits(-12.0 + out_n * 36.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ui.label("");
                                                ui.end_row();
                                            });
                                    });

                                Self::draw_extra_fx_preset_row(
                                    ui,
                                    ch,
                                    ExtraFxKind::Compressor,
                                    &mut pending_extra_dlg,
                                    &mut pending_extra_copy,
                                );
                            } else if self.fx_drawer_tab == 2 {
                                // TAB 2: MOD / DRIVE (Chorus, Flanger, Phaser, Distortion)
                                let ef = &c.extra_fx;
                                let frame_fill = Color32::from_rgb(28, 32, 39);
                                let frame_stroke =
                                    Stroke::new(1.0_f32, Color32::from_rgb(56, 62, 74));

                                let lfo_selector = |ui: &mut egui::Ui,
                                                    id_str: &str,
                                                    wave_atom: &std::sync::atomic::AtomicU32| {
                                    let cur = wave_atom.load(Ordering::Relaxed).min(1);
                                    let name = if cur == 1 { "Sine" } else { "Triangle" };
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.label(
                                            egui::RichText::new("LFO Waveform")
                                                .size(10.0)
                                                .color(Color32::from_rgb(190, 198, 212)),
                                        );
                                        egui::ComboBox::from_id_salt(id_str)
                                            .selected_text(name)
                                            .width(126.0)
                                            .show_ui(ui, |ui| {
                                                if ui.selectable_label(cur == 0, "Triangle").clicked()
                                                {
                                                    wave_atom.store(0, Ordering::Relaxed);
                                                }
                                                if ui.selectable_label(cur == 1, "Sine").clicked() {
                                                    wave_atom.store(1, Ordering::Relaxed);
                                                }
                                            });
                                    });
                                };

                                // 1. CHORUS
                                ui.horizontal(|ui| {
                                    let mut on = ef.chorus_enabled.load(Ordering::Relaxed);
                                    if ui
                                        .checkbox(&mut on, "")
                                        .on_hover_text("Enable / Bypass Stereo Chorus (1-7 Voices)")
                                        .changed()
                                    {
                                        ef.chorus_enabled.store(on, Ordering::Relaxed);
                                    }
                                    ui.heading("Chorus");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("Reset").clicked() {
                                                ef.chorus_delay_ms
                                                    .store(f32_to_bits(1.69), Ordering::Relaxed);
                                                ef.chorus_speed_hz
                                                    .store(f32_to_bits(0.10), Ordering::Relaxed);
                                                ef.chorus_width_ms
                                                    .store(f32_to_bits(7.00), Ordering::Relaxed);
                                                ef.chorus_depth
                                                    .store(f32_to_bits(0.70), Ordering::Relaxed);
                                                ef.chorus_wave.store(0, Ordering::Relaxed);
                                                ef.chorus_count.store(4, Ordering::Relaxed);
                                                ef.chorus_in_gain
                                                    .store(f32_to_bits(0.75), Ordering::Relaxed);
                                                ef.chorus_out_gain
                                                    .store(f32_to_bits(0.65), Ordering::Relaxed);
                                            }
                                        },
                                    );
                                });
                                egui::Frame::none()
                                    .fill(frame_fill)
                                    .stroke(frame_stroke)
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                                    .show(ui, |ui| {
                                        ui.set_min_width(FX_RACK_W - 24.0);
                                        egui::Grid::new(format!("chorus_grid_{}", ch))
                                            .spacing([12.0, 8.0])
                                            .show(ui, |ui| {
                                                let d = bits_to_f32(
                                                    ef.chorus_delay_ms.load(Ordering::Relaxed),
                                                );
                                                let mut d_n =
                                                    ((d - 0.5) / 19.5).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Delay",
                                                    &mut d_n,
                                                    (1.69 - 0.5) / 19.5,
                                                    &format!("{:.2} ms", d),
                                                ) {
                                                    ef.chorus_delay_ms.store(
                                                        f32_to_bits(0.5 + d_n * 19.5),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let dep = bits_to_f32(
                                                    ef.chorus_depth.load(Ordering::Relaxed),
                                                );
                                                let mut dep_n = dep.clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Depth",
                                                    &mut dep_n,
                                                    0.70,
                                                    &format!("{:.0} %", dep * 100.0),
                                                ) {
                                                    ef.chorus_depth.store(
                                                        f32_to_bits(dep_n),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let cnt = ef
                                                    .chorus_count
                                                    .load(Ordering::Relaxed)
                                                    .clamp(1, 7);
                                                let voices_drag_id =
                                                    egui::Id::new(("chorus_voices_smooth_norm", ch));
                                                let pointer_down =
                                                    ui.input(|i| i.pointer.primary_down());
                                                let mut cnt_n = if pointer_down {
                                                    ui.ctx()
                                                        .data(|d| d.get_temp::<f32>(voices_drag_id))
                                                        .unwrap_or((cnt - 1) as f32 / 6.0)
                                                } else {
                                                    ui.ctx()
                                                        .data_mut(|d| d.remove_temp::<f32>(voices_drag_id));
                                                    (cnt - 1) as f32 / 6.0
                                                };
                                                let disp_cnt = if pointer_down {
                                                    ((cnt_n * 6.0).round() as u32 + 1).clamp(1, 7)
                                                } else {
                                                    cnt
                                                };
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Voices",
                                                    &mut cnt_n,
                                                    3.0 / 6.0,
                                                    &format!("{}", disp_cnt),
                                                ) {
                                                    if pointer_down {
                                                        ui.ctx().data_mut(|d| {
                                                            d.insert_temp(voices_drag_id, cnt_n);
                                                        });
                                                    } else {
                                                        ui.ctx().data_mut(|d| {
                                                            d.remove_temp::<f32>(voices_drag_id);
                                                        });
                                                    }
                                                    let new_cnt =
                                                        ((cnt_n * 6.0).round() as u32 + 1)
                                                            .clamp(1, 7);
                                                    ef.chorus_count
                                                        .store(new_cnt, Ordering::Relaxed);
                                                }
                                                ui.end_row();

                                                let spd = bits_to_f32(
                                                    ef.chorus_speed_hz.load(Ordering::Relaxed),
                                                );
                                                let mut spd_n =
                                                    ((spd - 0.05) / 4.95).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Speed",
                                                    &mut spd_n,
                                                    (0.10 - 0.05) / 4.95,
                                                    &format!("{:.2} Hz", spd),
                                                ) {
                                                    ef.chorus_speed_hz.store(
                                                        f32_to_bits(0.05 + spd_n * 4.95),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                lfo_selector(
                                                    ui,
                                                    &format!("chorus_lfo_{}", ch),
                                                    &ef.chorus_wave,
                                                );

                                                let in_g = bits_to_f32(
                                                    ef.chorus_in_gain.load(Ordering::Relaxed),
                                                );
                                                let mut in_n = (in_g / 2.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Input Gain",
                                                    &mut in_n,
                                                    0.75 / 2.0,
                                                    &format!("{:.0} %", in_g * 100.0),
                                                ) {
                                                    ef.chorus_in_gain.store(
                                                        f32_to_bits(in_n * 2.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ui.end_row();

                                                let w = bits_to_f32(
                                                    ef.chorus_width_ms.load(Ordering::Relaxed),
                                                );
                                                let mut w_n = (w / 20.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Width",
                                                    &mut w_n,
                                                    7.0 / 20.0,
                                                    &format!("{:.2} ms", w),
                                                ) {
                                                    ef.chorus_width_ms.store(
                                                        f32_to_bits(w_n * 20.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                ui.label("");

                                                let out_g = bits_to_f32(
                                                    ef.chorus_out_gain.load(Ordering::Relaxed),
                                                );
                                                let mut out_n = (out_g / 2.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Output Gain",
                                                    &mut out_n,
                                                    0.65 / 2.0,
                                                    &format!("{:.0} %", out_g * 100.0),
                                                ) {
                                                    ef.chorus_out_gain.store(
                                                        f32_to_bits(out_n * 2.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ui.end_row();
                                            });
                                    });

                                Self::draw_extra_fx_preset_row(
                                    ui,
                                    ch,
                                    ExtraFxKind::Chorus,
                                    &mut pending_extra_dlg,
                                    &mut pending_extra_copy,
                                );

                                ui.add_space(4.0);
                                ui.separator();

                                // 2. FLANGER
                                ui.horizontal(|ui| {
                                    let mut on = ef.flanger_enabled.load(Ordering::Relaxed);
                                    if ui
                                        .checkbox(&mut on, "")
                                        .on_hover_text("Enable / Bypass Stereo Flanger")
                                        .changed()
                                    {
                                        ef.flanger_enabled.store(on, Ordering::Relaxed);
                                    }
                                    ui.heading("Flanger");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("Reset").clicked() {
                                                ef.flanger_delay_ms
                                                    .store(f32_to_bits(1.24), Ordering::Relaxed);
                                                ef.flanger_speed_hz
                                                    .store(f32_to_bits(0.10), Ordering::Relaxed);
                                                ef.flanger_width_ms
                                                    .store(f32_to_bits(6.98), Ordering::Relaxed);
                                                ef.flanger_depth
                                                    .store(f32_to_bits(0.70), Ordering::Relaxed);
                                                ef.flanger_feedback
                                                    .store(f32_to_bits(0.75), Ordering::Relaxed);
                                                ef.flanger_wave.store(0, Ordering::Relaxed);
                                                ef.flanger_in_gain
                                                    .store(f32_to_bits(1.0), Ordering::Relaxed);
                                                ef.flanger_out_gain
                                                    .store(f32_to_bits(0.50), Ordering::Relaxed);
                                            }
                                        },
                                    );
                                });
                                egui::Frame::none()
                                    .fill(frame_fill)
                                    .stroke(frame_stroke)
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                                    .show(ui, |ui| {
                                        ui.set_min_width(FX_RACK_W - 24.0);
                                        egui::Grid::new(format!("flanger_grid_{}", ch))
                                            .spacing([12.0, 8.0])
                                            .show(ui, |ui| {
                                                let d = bits_to_f32(
                                                    ef.flanger_delay_ms.load(Ordering::Relaxed),
                                                );
                                                let mut d_n =
                                                    ((d - 0.1) / 14.9).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Delay",
                                                    &mut d_n,
                                                    (1.24 - 0.1) / 14.9,
                                                    &format!("{:.2} ms", d),
                                                ) {
                                                    ef.flanger_delay_ms.store(
                                                        f32_to_bits(0.1 + d_n * 14.9),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let dep = bits_to_f32(
                                                    ef.flanger_depth.load(Ordering::Relaxed),
                                                );
                                                let mut dep_n = dep.clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Depth",
                                                    &mut dep_n,
                                                    0.70,
                                                    &format!("{:.0} %", dep * 100.0),
                                                ) {
                                                    ef.flanger_depth.store(
                                                        f32_to_bits(dep_n),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                ui.label("");
                                                ui.end_row();

                                                let spd = bits_to_f32(
                                                    ef.flanger_speed_hz.load(Ordering::Relaxed),
                                                );
                                                let mut spd_n =
                                                    ((spd - 0.05) / 4.95).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Speed",
                                                    &mut spd_n,
                                                    (0.10 - 0.05) / 4.95,
                                                    &format!("{:.2} Hz", spd),
                                                ) {
                                                    ef.flanger_speed_hz.store(
                                                        f32_to_bits(0.05 + spd_n * 4.95),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let fb = bits_to_f32(
                                                    ef.flanger_feedback.load(Ordering::Relaxed),
                                                );
                                                let mut fb_n =
                                                    ((fb + 0.95) / 1.90).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Feedback",
                                                    &mut fb_n,
                                                    (0.75 + 0.95) / 1.90,
                                                    &format!("{:.0}", fb * 100.0),
                                                ) {
                                                    ef.flanger_feedback.store(
                                                        f32_to_bits(-0.95 + fb_n * 1.90),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let in_g = bits_to_f32(
                                                    ef.flanger_in_gain.load(Ordering::Relaxed),
                                                );
                                                let mut in_n = (in_g / 2.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Input Gain",
                                                    &mut in_n,
                                                    0.50,
                                                    &format!("{:.0} %", in_g * 100.0),
                                                ) {
                                                    ef.flanger_in_gain.store(
                                                        f32_to_bits(in_n * 2.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ui.end_row();

                                                let w = bits_to_f32(
                                                    ef.flanger_width_ms.load(Ordering::Relaxed),
                                                );
                                                let mut w_n = (w / 15.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Width",
                                                    &mut w_n,
                                                    6.98 / 15.0,
                                                    &format!("{:.2} ms", w),
                                                ) {
                                                    ef.flanger_width_ms.store(
                                                        f32_to_bits(w_n * 15.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                lfo_selector(
                                                    ui,
                                                    &format!("flanger_lfo_{}", ch),
                                                    &ef.flanger_wave,
                                                );

                                                let out_g = bits_to_f32(
                                                    ef.flanger_out_gain.load(Ordering::Relaxed),
                                                );
                                                let mut out_n = (out_g / 2.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Output Gain",
                                                    &mut out_n,
                                                    0.25,
                                                    &format!("{:.0} %", out_g * 100.0),
                                                ) {
                                                    ef.flanger_out_gain.store(
                                                        f32_to_bits(out_n * 2.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ui.end_row();
                                            });
                                    });

                                Self::draw_extra_fx_preset_row(
                                    ui,
                                    ch,
                                    ExtraFxKind::Flanger,
                                    &mut pending_extra_dlg,
                                    &mut pending_extra_copy,
                                );

                                ui.add_space(4.0);
                                ui.separator();

                                // 3. PHASER
                                ui.horizontal(|ui| {
                                    let mut on = ef.phaser_enabled.load(Ordering::Relaxed);
                                    if ui
                                        .checkbox(&mut on, "")
                                        .on_hover_text("Enable / Bypass 6-Stage Stereo Phaser")
                                        .changed()
                                    {
                                        ef.phaser_enabled.store(on, Ordering::Relaxed);
                                    }
                                    ui.heading("Phaser");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("Reset").clicked() {
                                                ef.phaser_delay_ms
                                                    .store(f32_to_bits(1.60), Ordering::Relaxed);
                                                ef.phaser_speed_hz
                                                    .store(f32_to_bits(0.15), Ordering::Relaxed);
                                                ef.phaser_width_ms
                                                    .store(f32_to_bits(1.60), Ordering::Relaxed);
                                                ef.phaser_depth
                                                    .store(f32_to_bits(0.50), Ordering::Relaxed);
                                                ef.phaser_feedback
                                                    .store(f32_to_bits(0.20), Ordering::Relaxed);
                                                ef.phaser_wave.store(0, Ordering::Relaxed);
                                                ef.phaser_in_gain
                                                    .store(f32_to_bits(0.50), Ordering::Relaxed);
                                                ef.phaser_out_gain
                                                    .store(f32_to_bits(1.00), Ordering::Relaxed);
                                            }
                                        },
                                    );
                                });
                                egui::Frame::none()
                                    .fill(frame_fill)
                                    .stroke(frame_stroke)
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                                    .show(ui, |ui| {
                                        ui.set_min_width(FX_RACK_W - 24.0);
                                        egui::Grid::new(format!("phaser_grid_{}", ch))
                                            .spacing([12.0, 8.0])
                                            .show(ui, |ui| {
                                                let d = bits_to_f32(
                                                    ef.phaser_delay_ms.load(Ordering::Relaxed),
                                                );
                                                let mut d_n =
                                                    ((d - 0.1) / 9.9).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Delay",
                                                    &mut d_n,
                                                    (1.60 - 0.1) / 9.9,
                                                    &format!("{:.2} ms", d),
                                                ) {
                                                    ef.phaser_delay_ms.store(
                                                        f32_to_bits(0.1 + d_n * 9.9),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let dep = bits_to_f32(
                                                    ef.phaser_depth.load(Ordering::Relaxed),
                                                );
                                                let mut dep_n = dep.clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Depth",
                                                    &mut dep_n,
                                                    0.50,
                                                    &format!("{:.0} %", dep * 100.0),
                                                ) {
                                                    ef.phaser_depth.store(
                                                        f32_to_bits(dep_n),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                ui.label("");
                                                ui.end_row();

                                                let spd = bits_to_f32(
                                                    ef.phaser_speed_hz.load(Ordering::Relaxed),
                                                );
                                                let mut spd_n =
                                                    ((spd - 0.05) / 4.95).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Speed",
                                                    &mut spd_n,
                                                    (0.15 - 0.05) / 4.95,
                                                    &format!("{:.2} Hz", spd),
                                                ) {
                                                    ef.phaser_speed_hz.store(
                                                        f32_to_bits(0.05 + spd_n * 4.95),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let fb = bits_to_f32(
                                                    ef.phaser_feedback.load(Ordering::Relaxed),
                                                );
                                                let mut fb_n =
                                                    ((fb + 0.95) / 1.90).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Feedback",
                                                    &mut fb_n,
                                                    (0.20 + 0.95) / 1.90,
                                                    &format!("{:.0}", fb * 100.0),
                                                ) {
                                                    ef.phaser_feedback.store(
                                                        f32_to_bits(-0.95 + fb_n * 1.90),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let in_g = bits_to_f32(
                                                    ef.phaser_in_gain.load(Ordering::Relaxed),
                                                );
                                                let mut in_n = (in_g / 2.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Input Gain",
                                                    &mut in_n,
                                                    0.25,
                                                    &format!("{:.0} %", in_g * 100.0),
                                                ) {
                                                    ef.phaser_in_gain.store(
                                                        f32_to_bits(in_n * 2.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ui.end_row();

                                                let w = bits_to_f32(
                                                    ef.phaser_width_ms.load(Ordering::Relaxed),
                                                );
                                                let mut w_n = (w / 10.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Width",
                                                    &mut w_n,
                                                    1.60 / 10.0,
                                                    &format!("{:.2} ms", w),
                                                ) {
                                                    ef.phaser_width_ms.store(
                                                        f32_to_bits(w_n * 10.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                lfo_selector(
                                                    ui,
                                                    &format!("phaser_lfo_{}", ch),
                                                    &ef.phaser_wave,
                                                );

                                                let out_g = bits_to_f32(
                                                    ef.phaser_out_gain.load(Ordering::Relaxed),
                                                );
                                                let mut out_n = (out_g / 2.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Output Gain",
                                                    &mut out_n,
                                                    0.50,
                                                    &format!("{:.0} %", out_g * 100.0),
                                                ) {
                                                    ef.phaser_out_gain.store(
                                                        f32_to_bits(out_n * 2.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ui.end_row();
                                            });
                                    });

                                Self::draw_extra_fx_preset_row(
                                    ui,
                                    ch,
                                    ExtraFxKind::Phaser,
                                    &mut pending_extra_dlg,
                                    &mut pending_extra_copy,
                                );

                                ui.add_space(4.0);
                                ui.separator();

                                // 4. DISTORTION
                                ui.horizontal(|ui| {
                                    let mut on = ef.dist_enabled.load(Ordering::Relaxed);
                                    if ui
                                        .checkbox(&mut on, "")
                                        .on_hover_text("Enable / Bypass Stereo Distortion")
                                        .changed()
                                    {
                                        ef.dist_enabled.store(on, Ordering::Relaxed);
                                    }
                                    ui.heading("Distortion");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("Reset").clicked() {
                                                ef.dist_level_db
                                                    .store(f32_to_bits(20.0), Ordering::Relaxed);
                                                ef.dist_threshold_db
                                                    .store(f32_to_bits(-18.06), Ordering::Relaxed);
                                                ef.dist_gate_db
                                                    .store(f32_to_bits(-24.29), Ordering::Relaxed);
                                                ef.dist_hi_hz
                                                    .store(f32_to_bits(3000.0), Ordering::Relaxed);
                                                ef.dist_lo_hz
                                                    .store(f32_to_bits(800.0), Ordering::Relaxed);
                                                ef.dist_in_gain
                                                    .store(f32_to_bits(1.0), Ordering::Relaxed);
                                                ef.dist_out_gain
                                                    .store(f32_to_bits(1.35), Ordering::Relaxed);
                                            }
                                        },
                                    );
                                });
                                egui::Frame::none()
                                    .fill(frame_fill)
                                    .stroke(frame_stroke)
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                                    .show(ui, |ui| {
                                        ui.set_min_width(FX_RACK_W - 24.0);
                                        egui::Grid::new(format!("dist_grid_{}", ch))
                                            .spacing([12.0, 8.0])
                                            .show(ui, |ui| {
                                                let lvl = bits_to_f32(
                                                    ef.dist_level_db.load(Ordering::Relaxed),
                                                );
                                                let mut lvl_n = (lvl / 36.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Level",
                                                    &mut lvl_n,
                                                    20.0 / 36.0,
                                                    &format!("{:.2} dB", lvl),
                                                ) {
                                                    ef.dist_level_db.store(
                                                        f32_to_bits(lvl_n * 36.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let hi = bits_to_f32(
                                                    ef.dist_hi_hz.load(Ordering::Relaxed),
                                                );
                                                let mut hi_n =
                                                    ((hi - 300.0) / 17700.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Hi Cutoff",
                                                    &mut hi_n,
                                                    (3000.0 - 300.0) / 17700.0,
                                                    &format!("{:.0} Hz", hi),
                                                ) {
                                                    ef.dist_hi_hz.store(
                                                        f32_to_bits(300.0 + hi_n * 17700.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let in_g = bits_to_f32(
                                                    ef.dist_in_gain.load(Ordering::Relaxed),
                                                );
                                                let mut in_n = (in_g / 2.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Input Gain",
                                                    &mut in_n,
                                                    0.50,
                                                    &format!("{:.0} %", in_g * 100.0),
                                                ) {
                                                    ef.dist_in_gain.store(
                                                        f32_to_bits(in_n * 2.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ui.end_row();

                                                let th = bits_to_f32(
                                                    ef.dist_threshold_db.load(Ordering::Relaxed),
                                                );
                                                let mut th_n =
                                                    ((th + 40.0) / 40.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Threshold",
                                                    &mut th_n,
                                                    (-18.06 + 40.0) / 40.0,
                                                    &format!("{:.2} dB", th),
                                                ) {
                                                    ef.dist_threshold_db.store(
                                                        f32_to_bits(-40.0 + th_n * 40.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let lo = bits_to_f32(
                                                    ef.dist_lo_hz.load(Ordering::Relaxed),
                                                );
                                                let mut lo_n =
                                                    ((lo - 20.0) / 1980.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Lo Cutoff",
                                                    &mut lo_n,
                                                    (800.0 - 20.0) / 1980.0,
                                                    &format!("{:.0} Hz", lo),
                                                ) {
                                                    ef.dist_lo_hz.store(
                                                        f32_to_bits(20.0 + lo_n * 1980.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }

                                                let out_g = bits_to_f32(
                                                    ef.dist_out_gain.load(Ordering::Relaxed),
                                                );
                                                let mut out_n = (out_g / 2.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Output Gain",
                                                    &mut out_n,
                                                    1.35 / 2.0,
                                                    &format!("{:.0} %", out_g * 100.0),
                                                ) {
                                                    ef.dist_out_gain.store(
                                                        f32_to_bits(out_n * 2.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ui.end_row();

                                                let gate = bits_to_f32(
                                                    ef.dist_gate_db.load(Ordering::Relaxed),
                                                );
                                                let mut g_n =
                                                    ((gate + 80.0) / 80.0).clamp(0.0, 1.0);
                                                if Self::draw_fx_module_dial(
                                                    ui,
                                                    "Noise Gate",
                                                    &mut g_n,
                                                    (-24.29 + 80.0) / 80.0,
                                                    &format!("{:.2} dB", gate),
                                                ) {
                                                    ef.dist_gate_db.store(
                                                        f32_to_bits(-80.0 + g_n * 80.0),
                                                        Ordering::Relaxed,
                                                    );
                                                }
                                                ui.label("");
                                                ui.label("");
                                                ui.end_row();
                                            });
                                    });

                                Self::draw_extra_fx_preset_row(
                                    ui,
                                    ch,
                                    ExtraFxKind::Distortion,
                                    &mut pending_extra_dlg,
                                    &mut pending_extra_copy,
                                );
                            } else {
                                // TAB 3: FX ORDER (Re-order all 10 channel processing stages)
                                let mut order =
                                    unpack_fx_order(c.fx_order_bits.load(Ordering::Relaxed));
                                let ef = &c.extra_fx;
                                let vst_count = self.channel_vst_ui[ch].len();
                                let vst_any_active = self.channel_vst_ui[ch]
                                    .iter()
                                    .any(|v| !v.bypassed.load(Ordering::Relaxed));

                                ui.label(
                                    egui::RichText::new("Channel FX Signal Flow")
                                        .size(13.0)
                                        .strong()
                                        .color(pal.text),
                                );
                                ui.label(
                                    egui::RichText::new(
                                        "Audio flows top to bottom (Instrument -> Stage 01 -> ... -> Stage 10 -> Fader). Loaded VST2 plugins process as a single step in their internal load order.",
                                    )
                                    .size(10.5)
                                    .color(pal.text_muted),
                                );
                                ui.add_space(6.0);

                                let mut swap_req: Option<(usize, usize)> = None;

                                egui::Frame::none()
                                    .fill(Color32::from_rgb(28, 32, 39))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(56, 62, 74)))
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                                    .show(ui, |ui| {
                                        ui.set_min_width(FX_RACK_W - 20.0);
                                        ui.spacing_mut().item_spacing.y = 4.0;

                                        for pos in 0..FX_STAGE_COUNT {
                                            let stage_id = order[pos];
                                            let is_active = match stage_id {
                                                0 => vst_any_active,
                                                1 => ef.dist_enabled.load(Ordering::Relaxed),
                                                2 => ef.comp_enabled.load(Ordering::Relaxed),
                                                3 => ef.chorus_enabled.load(Ordering::Relaxed),
                                                4 => ef.flanger_enabled.load(Ordering::Relaxed),
                                                5 => ef.phaser_enabled.load(Ordering::Relaxed),
                                                6 => ef.delay_enabled.load(Ordering::Relaxed),
                                                7 => ef.tap_enabled.load(Ordering::Relaxed),
                                                8 => c.eq_enabled.load(Ordering::Relaxed),
                                                9 => c.reverb_enabled.load(Ordering::Relaxed),
                                                _ => false,
                                            };

                                            let row_fill = if is_active {
                                                Color32::from_rgb(36, 43, 55)
                                            } else {
                                                Color32::from_rgb(24, 27, 33)
                                            };
                                            let row_stroke = if is_active {
                                                Stroke::new(1.0_f32, Color32::from_rgb(70, 84, 106))
                                            } else {
                                                Stroke::new(1.0_f32, Color32::from_rgb(44, 49, 58))
                                            };

                                            egui::Frame::none()
                                                .fill(row_fill)
                                                .stroke(row_stroke)
                                                .rounding(Rounding::same(3.0))
                                                .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                                                .show(ui, |ui| {
                                                    ui.set_min_width(FX_RACK_W - 36.0);
                                                    ui.horizontal(|ui| {
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "{:02}.",
                                                                pos + 1
                                                            ))
                                                            .size(11.0)
                                                            .monospace()
                                                            .color(pal.text_muted),
                                                        );

                                                        let (dot_r, _) = ui.allocate_exact_size(
                                                            Vec2::new(8.0, 12.0),
                                                            egui::Sense::hover(),
                                                        );
                                                        ui.painter().circle_filled(
                                                            dot_r.center(),
                                                            3.2,
                                                            if is_active {
                                                                Color32::from_rgb(55, 225, 145)
                                                            } else {
                                                                Color32::from_rgb(80, 88, 102)
                                                            },
                                                        );

                                                        let name = if stage_id == 0 {
                                                            if vst_count > 0 {
                                                                format!(
                                                                    "VST2 Effect Chain ({} loaded)",
                                                                    vst_count
                                                                )
                                                            } else {
                                                                "VST2 Effect Chain (empty)"
                                                                    .to_string()
                                                            }
                                                        } else {
                                                            fx_stage_label(stage_id).to_string()
                                                        };
                                                        ui.label(
                                                            egui::RichText::new(name)
                                                                .size(11.5)
                                                                .color(if is_active {
                                                                    pal.text
                                                                } else {
                                                                    pal.text_muted
                                                                }),
                                                        );

                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                ui.spacing_mut().item_spacing.x =
                                                                    3.0;
                                                                if ui
                                                                    .add_enabled(
                                                                        pos + 1 < FX_STAGE_COUNT,
                                                                        egui::Button::new("Dn")
                                                                            .min_size(Vec2::new(
                                                                                30.0, 20.0,
                                                                            )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    swap_req =
                                                                        Some((pos, pos + 1));
                                                                }
                                                                if ui
                                                                    .add_enabled(
                                                                        pos > 0,
                                                                        egui::Button::new("Up")
                                                                            .min_size(Vec2::new(
                                                                                30.0, 20.0,
                                                                            )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    swap_req =
                                                                        Some((pos, pos - 1));
                                                                }
                                                            },
                                                        );
                                                    });
                                                });
                                        }
                                    });

                                if let Some((a, b)) = swap_req {
                                    order.swap(a, b);
                                    c.fx_order_bits
                                        .store(pack_fx_order(order), Ordering::Relaxed);
                                }

                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    if ui
                                        .button("Reset Default Order")
                                        .on_hover_text(
                                            "Restore the default order: VST2 -> Dist -> Comp -> Chorus -> Flanger -> Phaser -> Delay -> 4-Tap -> EQ -> Reverb",
                                        )
                                        .clicked()
                                    {
                                        c.fx_order_bits.store(
                                            pack_fx_order(DEFAULT_FX_ORDER),
                                            Ordering::Relaxed,
                                        );
                                    }

                                    let copy_btn = ui.button("Copy Order To...");
                                    let popup_id = ui
                                        .make_persistent_id(format!("copy_fx_order_pop_{}", ch));
                                    if copy_btn.clicked() {
                                        ui.memory_mut(|mem| mem.toggle_popup(popup_id));
                                    }
                                    egui::popup_below_widget(
                                        ui,
                                        popup_id,
                                        &copy_btn,
                                        egui::PopupCloseBehavior::CloseOnClick,
                                        |ui| {
                                            ui.label(
                                                egui::RichText::new("Copy FX Order To:")
                                                    .strong()
                                                    .size(11.5),
                                            );
                                            ui.add_space(4.0);
                                            egui::Grid::new(format!("copy_fx_order_grid_{}", ch))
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
                                                                pending_order_copy =
                                                                    Some(Some(target_idx));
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
                                                        egui::RichText::new("All 16 Tracks")
                                                            .strong(),
                                                    ),
                                                )
                                                .clicked()
                                            {
                                                pending_order_copy = Some(None);
                                            }
                                        },
                                    );
                                });
                            }
                        });

                    if let Some(dlg) = pending_extra_dlg {
                        self.pending_file_dialog = Some(dlg);
                    }
                    if let Some((kind, target_opt)) = pending_extra_copy {
                        Self::copy_extra_fx_between_channels(
                            &self.shared.channels,
                            ch,
                            kind,
                            target_opt,
                        );
                    }
                    if let Some(target_opt) = pending_order_copy {
                        let bits = self.shared.channels[ch]
                            .fx_order_bits
                            .load(Ordering::Relaxed);
                        match target_opt {
                            Some(t_ch) => {
                                if t_ch < NUM_CHANNELS && t_ch != ch {
                                    self.shared.channels[t_ch]
                                        .fx_order_bits
                                        .store(bits, Ordering::Relaxed);
                                }
                            }
                            None => {
                                for other in &self.shared.channels {
                                    other.fx_order_bits.store(bits, Ordering::Relaxed);
                                }
                            }
                        }
                    }
    }

    fn render_master_fx_body(&mut self, ui: &mut egui::Ui, is_detached: bool) {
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
                                if !is_detached {
                                    self.drop_zones
                                        .master_vst_row_rects
                                        .push((idx, row_resp.response.rect));
                                }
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
    }

    fn render_scratchpad_body(&mut self, ui: &mut egui::Ui, ch: usize) {
        let avail = ui.available_size();
        let editor_h = (avail.y - 28.0).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt(format!("scratchpad_scroll_{}", ch))
            .max_height(editor_h)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.channel_scratchpads[ch])
                        .desired_width(f32::INFINITY)
                        .desired_rows(7)
                        .hint_text("Notes about this channel or instrument..."),
                );
            });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let chars = self.channel_scratchpads[ch].chars().count();
            ui.label(
                egui::RichText::new(format!("{} chars (saved with session)", chars))
                    .size(10.0)
                    .color(Color32::from_rgb(145, 154, 170)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.channel_scratchpads[ch].is_empty(),
                        egui::Button::new("Clear"),
                    )
                    .clicked()
                {
                    self.channel_scratchpads[ch].clear();
                }
            });
        });
    }

    // ========================================================================
    // CHANNEL & MASTER FX POPUP WINDOWS (NATIVE OS VIEWPORTS OR EMBEDDED)
    // ========================================================================
    pub(crate) fn render_fx_popups(&mut self, ctx: &egui::Context) {
        let detached = self.config.detach_tool_windows;
        self.drop_zones.channel_fx_window_rect = None;
        self.drop_zones.master_fx_window_rect = None;
        let pal = self.active_palette();

        if let Some(ch) = self.open_fx_drawer_ch {
            let title = format!("Channel {:02} — Effects Rack", ch + 1);
            if detached {
                let mut close_win = false;
                let mut embedded_rect = None;
                ctx.show_viewport_immediate(
                    Self::channel_fx_viewport_id(ch),
                    egui::ViewportBuilder::default()
                        .with_title(title.as_str())
                        .with_decorations(true)
                        .with_window_level(egui::viewport::WindowLevel::Normal)
                        .with_inner_size([FX_RACK_W + 34.0, 620.0])
                        .with_min_inner_size([FX_RACK_W + 34.0, 320.0])
                        .with_resizable(true),
                    |child_ctx, class| {
                        if class == egui::ViewportClass::Embedded {
                            let mut open = true;
                            let resp = egui::Window::new(title.as_str())
                                .id(egui::Id::new(("channel_fx_window", ch)))
                                .open(&mut open)
                                .default_width(FX_RACK_W + 14.0)
                                .default_height(620.0)
                                .min_width(FX_RACK_W + 14.0)
                                .resizable(true)
                                .collapsible(false)
                                .show(child_ctx, |ui| {
                                    self.render_channel_fx_body(ui, ch, false);
                                });
                            if let Some(ir) = resp {
                                embedded_rect = Some(ir.response.rect);
                            }
                            if !open {
                                close_win = true;
                            }
                        } else {
                            if child_ctx.input(|i| i.viewport().close_requested()) {
                                close_win = true;
                                return;
                            }
                            egui::CentralPanel::default()
                                .frame(
                                    egui::Frame::none()
                                        .fill(pal.bg)
                                        .inner_margin(egui::Margin::same(10.0)),
                                )
                                .show(child_ctx, |ui| {
                                    self.render_channel_fx_body(ui, ch, true);
                                });
                        }
                    },
                );
                self.drop_zones.channel_fx_window_rect = embedded_rect;
                if close_win {
                    self.open_fx_drawer_ch = None;
                }
            } else {
                let mut open = true;
                let ch_fx_win_resp = egui::Window::new(title.as_str())
                    .id(egui::Id::new(("channel_fx_window", ch)))
                    .open(&mut open)
                    .default_width(FX_RACK_W + 14.0)
                    .default_height(620.0)
                    .min_width(FX_RACK_W + 14.0)
                    .resizable(true)
                    .collapsible(false)
                    .show(ctx, |ui| {
                        self.render_channel_fx_body(ui, ch, false);
                    });
                if let Some(ir) = ch_fx_win_resp {
                    self.drop_zones.channel_fx_window_rect = Some(ir.response.rect);
                }
                if !open {
                    self.open_fx_drawer_ch = None;
                }
            }
        }

        // MASTER EFFECTS WINDOW (64-BIT VST2 CHAIN)
        if self.show_master_fx_drawer {
            let title = "Master Output — 64-Bit VST2 Effect Chain";
            if detached {
                let mut close_win = false;
                let mut embedded_rect = None;
                ctx.show_viewport_immediate(
                    Self::master_fx_viewport_id(),
                    egui::ViewportBuilder::default()
                        .with_title(title)
                        .with_decorations(true)
                        .with_window_level(egui::viewport::WindowLevel::Normal)
                        .with_inner_size([460.0, 260.0])
                        .with_min_inner_size([400.0, 160.0])
                        .with_resizable(true),
                    |child_ctx, class| {
                        if class == egui::ViewportClass::Embedded {
                            let mut open = true;
                            let resp = egui::Window::new(title)
                                .id(egui::Id::new("master_fx_window"))
                                .open(&mut open)
                                .default_width(440.0)
                                .default_height(240.0)
                                .min_width(400.0)
                                .resizable(true)
                                .collapsible(false)
                                .show(child_ctx, |ui| {
                                    self.render_master_fx_body(ui, false);
                                });
                            if let Some(ir) = resp {
                                embedded_rect = Some(ir.response.rect);
                            }
                            if !open {
                                close_win = true;
                            }
                        } else {
                            if child_ctx.input(|i| i.viewport().close_requested()) {
                                close_win = true;
                                return;
                            }
                            egui::CentralPanel::default()
                                .frame(
                                    egui::Frame::none()
                                        .fill(pal.bg)
                                        .inner_margin(egui::Margin::same(10.0)),
                                )
                                .show(child_ctx, |ui| {
                                    self.render_master_fx_body(ui, true);
                                });
                        }
                    },
                );
                self.drop_zones.master_fx_window_rect = embedded_rect;
                if close_win {
                    self.show_master_fx_drawer = false;
                }
            } else {
                let mut open = true;
                let master_fx_win_resp = egui::Window::new(title)
                    .id(egui::Id::new("master_fx_window"))
                    .open(&mut open)
                    .default_width(440.0)
                    .default_height(240.0)
                    .min_width(400.0)
                    .resizable(true)
                    .collapsible(false)
                    .show(ctx, |ui| {
                        self.render_master_fx_body(ui, false);
                    });
                if let Some(ir) = master_fx_win_resp {
                    self.drop_zones.master_fx_window_rect = Some(ir.response.rect);
                }
                if !open {
                    self.show_master_fx_drawer = false;
                }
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

        // FLOATING PER-CHANNEL SCRATCH PAD WINDOWS
        for ch in 0..NUM_CHANNELS {
            if !self.open_scratchpad_ch[ch] {
                continue;
            }
            let title = format!("Ch {:02} Scratch Pad", ch + 1);
            if detached {
                let mut close_win = false;
                ctx.show_viewport_immediate(
                    Self::scratchpad_viewport_id(ch),
                    egui::ViewportBuilder::default()
                        .with_title(title.as_str())
                        .with_decorations(true)
                        .with_window_level(egui::viewport::WindowLevel::Normal)
                        .with_inner_size([320.0, 230.0])
                        .with_min_inner_size([220.0, 140.0])
                        .with_resizable(true),
                    |child_ctx, class| {
                        if class == egui::ViewportClass::Embedded {
                            let mut open = true;
                            egui::Window::new(title.as_str())
                                .id(egui::Id::new(("channel_scratchpad_win", ch)))
                                .open(&mut open)
                                .default_width(300.0)
                                .default_height(210.0)
                                .min_width(220.0)
                                .min_height(130.0)
                                .resizable(true)
                                .collapsible(false)
                                .show(child_ctx, |ui| {
                                    self.render_scratchpad_body(ui, ch);
                                });
                            if !open {
                                close_win = true;
                            }
                        } else {
                            if child_ctx.input(|i| i.viewport().close_requested()) {
                                close_win = true;
                                return;
                            }
                            egui::CentralPanel::default()
                                .frame(
                                    egui::Frame::none()
                                        .fill(pal.bg)
                                        .inner_margin(egui::Margin::same(10.0)),
                                )
                                .show(child_ctx, |ui| {
                                    self.render_scratchpad_body(ui, ch);
                                });
                        }
                    },
                );
                if close_win {
                    self.open_scratchpad_ch[ch] = false;
                }
            } else {
                let mut open = true;
                egui::Window::new(title.as_str())
                    .id(egui::Id::new(("channel_scratchpad_win", ch)))
                    .open(&mut open)
                    .default_width(300.0)
                    .default_height(210.0)
                    .min_width(220.0)
                    .min_height(130.0)
                    .resizable(true)
                    .collapsible(false)
                    .show(ctx, |ui| {
                        self.render_scratchpad_body(ui, ch);
                    });
                if !open {
                    self.open_scratchpad_ch[ch] = false;
                }
            }
        }
    }
}
