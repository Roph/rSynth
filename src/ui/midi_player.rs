use std::path::PathBuf;
use std::sync::atomic::Ordering;

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Rounding, Sense, Stroke, Vec2};

use crate::config::*;
use crate::midi_engine::{format_mm_ss, AudioCmd, RepeatMode};
use crate::RophSynthApp;

impl RophSynthApp {
    // ========================================================================
    // MIDI FILE PLAYER & 16-TRACK VISUALIZER TAB
    // ========================================================================
    pub(crate) fn render_midi_player_tab(&mut self, ctx: &egui::Context) {
        self.render_bottom_status_bar(ctx);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(38, 42, 48))
                    .inner_margin(egui::Margin::same(5.0)),
            )
            .show(ctx, |ui| {
                let is_playing = self.shared.midi_playing.load(Ordering::Relaxed);
                let is_paused = self.shared.midi_paused.load(Ordering::Relaxed);
                let pos_sec = bits_to_f64(self.shared.midi_pos_sec_bits.load(Ordering::Relaxed));
                let dur_sec = bits_to_f64(self.shared.midi_dur_sec_bits.load(Ordering::Relaxed));
                let cur_bpm = bits_to_f32(self.shared.midi_current_bpm_bits.load(Ordering::Relaxed));
                let mut tempo_pct =
                    bits_to_f32(self.shared.midi_tempo_pct_bits.load(Ordering::Relaxed));
                let mut key_shift = self.shared.midi_key_shift.load(Ordering::Relaxed);
                let note_fade_ms = self.shared.note_fade_ms.load(Ordering::Relaxed) as u64;
                let note_dim_after_ms = self.shared.note_dim_after_ms.load(Ordering::Relaxed) as u64;
                let note_dim_frac =
                    (self.shared.note_dim_percent.load(Ordering::Relaxed).min(100) as f32) / 100.0;

                let total_w = ui.available_width();
                let gap_x = 6.0;
                let left_w = ((total_w - gap_x) * 0.56).floor();
                let right_w = (total_w - gap_x - left_w).max(240.0);
                let top_h = 136.0;

                // ------------------------------------------------------------
                // TOP ROW: EXPLICIT 2-COLUMN RECT ALLOCATION
                // ------------------------------------------------------------
                let (top_row_rect, _) =
                    ui.allocate_exact_size(Vec2::new(total_w, top_h), Sense::hover());
                let left_rect =
                    Rect::from_min_size(top_row_rect.min, Vec2::new(left_w, top_h));
                let right_rect = Rect::from_min_size(
                    Pos2::new(left_rect.right() + gap_x, top_row_rect.top()),
                    Vec2::new(right_w, top_h),
                );

                // LEFT PANEL: SONG INFO, TRANSPORT, SCRUBBER & VOLUME / TEMPO / KEY
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(left_rect), |ui| {
                    egui::Frame::none()
                        .fill(Color32::from_rgb(138, 143, 152))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(65, 70, 80)))
                        .rounding(Rounding::same(3.0))
                        .inner_margin(egui::Margin::symmetric(6.0, 5.0))
                        .show(ui, |ui| {
                            ui.set_min_size(Vec2::new(left_w - 14.0, top_h - 12.0));
                            ui.set_max_size(Vec2::new(left_w - 14.0, top_h - 12.0));

                            // Row 1: Open .MID button + Dark Teal LCD Info Box + MIDI Out toggle
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                if ui
                                    .add_sized(
                                        [72.0, 21.0],
                                        egui::Button::new(
                                            egui::RichText::new("Open...")
                                                .size(10.5)
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(Color32::from_rgb(56, 62, 72)),
                                    )
                                    .clicked()
                                {
                                    self.pending_file_dialog =
                                        Some(PendingFileDialog::OpenMidiFile);
                                }

                                let item_sp = ui.spacing().item_spacing.x;
                                let midi_out_btn_w = 72.0;
                                let lcd_w =
                                    (ui.available_width() - midi_out_btn_w - item_sp).max(120.0);
                                egui::Frame::none()
                                    .fill(Color32::from_rgb(12, 42, 54))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(48, 86, 102)))
                                    .rounding(Rounding::same(2.0))
                                    .inner_margin(egui::Margin::symmetric(6.0, 2.0))
                                    .show(ui, |ui| {
                                        let inner_w = (lcd_w - 14.0).max(96.0);
                                        let (lcd_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(inner_w, 16.0),
                                            Sense::hover(),
                                        );
                                        let song_title = self
                                            .midi_loaded_song
                                            .as_ref()
                                            .map(|s| s.file_name.as_str())
                                            .unwrap_or("No MIDI File Loaded");
                                        let bpm_txt = format!(
                                            "{:.0} BPM | {} / {}",
                                            cur_bpm,
                                            format_mm_ss(pos_sec),
                                            format_mm_ss(dur_sec)
                                        );
                                        let bpm_col = Color32::from_rgb(170, 240, 250);
                                        let bpm_galley = ui.painter().layout_no_wrap(
                                            bpm_txt,
                                            FontId::monospace(10.5),
                                            bpm_col,
                                        );
                                        let bpm_w = bpm_galley.size().x;
                                        let bpm_pos = Pos2::new(
                                            lcd_rect.right() - bpm_w,
                                            lcd_rect.center().y - bpm_galley.size().y * 0.5,
                                        );
                                        ui.painter().galley(bpm_pos, bpm_galley, bpm_col);

                                        let gap_w = 10.0;
                                        let title_avail_w = (inner_w - bpm_w - gap_w).max(20.0);
                                        let title_rect = Rect::from_min_max(
                                            lcd_rect.min,
                                            Pos2::new(lcd_rect.min.x + title_avail_w, lcd_rect.max.y),
                                        );
                                        let title_col = Color32::from_rgb(125, 232, 248);
                                        let title_galley = ui.painter().layout_no_wrap(
                                            song_title.to_string(),
                                            FontId::proportional(11.0),
                                            title_col,
                                        );
                                        let title_w = title_galley.size().x;
                                        let title_y =
                                            title_rect.center().y - title_galley.size().y * 0.5;
                                        let title_painter = ui.painter_at(title_rect);
                                        if title_w <= title_avail_w {
                                            title_painter.galley(
                                                Pos2::new(title_rect.left(), title_y),
                                                title_galley,
                                                title_col,
                                            );
                                        } else {
                                            let wrap_gap = 36.0_f32;
                                            let cycle_dist = title_w + wrap_gap;
                                            let speed_px_s = 32.0_f64;
                                            let pause_s = 1.5_f64;
                                            let scroll_s = (cycle_dist as f64) / speed_px_s;
                                            let total_s = pause_s + scroll_s;
                                            let t = ctx.input(|i| i.time) % total_s;
                                            let offset = if t < pause_s {
                                                0.0_f32
                                            } else {
                                                ((t - pause_s) * speed_px_s) as f32
                                            };
                                            title_painter.galley(
                                                Pos2::new(title_rect.left() - offset, title_y),
                                                title_galley.clone(),
                                                title_col,
                                            );
                                            title_painter.galley(
                                                Pos2::new(
                                                    title_rect.left() - offset + cycle_dist,
                                                    title_y,
                                                ),
                                                title_galley,
                                                title_col,
                                            );
                                            ctx.request_repaint_after(
                                                std::time::Duration::from_millis(33),
                                            );
                                        }
                                    });

                                let midi_out_on =
                                    self.shared.midi_out_enabled.load(Ordering::Relaxed);
                                let midi_out_fill = if midi_out_on {
                                    Color32::from_rgb(36, 128, 82)
                                } else {
                                    Color32::from_rgb(56, 62, 72)
                                };
                                let mut midi_out_tip = if midi_out_on {
                                    "MIDI Out: ON — Local MIDI playback routes to the selected MIDI output device instead of the SoundFont synth".to_string()
                                } else {
                                    "MIDI Out: OFF — Route local MIDI playback to the selected MIDI output device instead of the SoundFont synth".to_string()
                                };
                                if let Ok(err_guard) = self.shared.midi_out_error.lock() {
                                    if let Some(err) = err_guard.as_deref() {
                                        midi_out_tip
                                            .push_str(&format!("\n\nLast MIDI Out error: {}", err));
                                    }
                                }
                                if ui
                                    .add_sized(
                                        [midi_out_btn_w, 21.0],
                                        egui::Button::new(
                                            egui::RichText::new("MIDI Out")
                                                .size(10.5)
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(midi_out_fill),
                                    )
                                    .on_hover_text(midi_out_tip)
                                    .clicked()
                                {
                                    let next = !midi_out_on;
                                    self.shared.midi_out_enabled.store(next, Ordering::Relaxed);
                                    let _ = self.audio_tx.send(AudioCmd::SetMidiOutEnabled(next));
                                }
                            });

                            ui.add_space(4.0);

                            // Row 2: 6 Transport Buttons + Rec Button + Interactive Seek Scrubber
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                if Self::draw_transport_icon_button(
                                    ui,
                                    "prev",
                                    false,
                                    "Previous Song (or Restart Current Song)",
                                ) {
                                    self.advance_playlist_prev();
                                }
                                if Self::draw_transport_icon_button(
                                    ui,
                                    "play",
                                    is_playing,
                                    "Play MIDI File",
                                ) {
                                    if self.midi_loaded_song.is_none()
                                        && !self.midi_playlist.is_empty()
                                    {
                                        let idx = self.midi_selected_idx.unwrap_or(0);
                                        self.load_midi_at_playlist_index(idx, true);
                                    } else if self.midi_loaded_song.is_some() {
                                        self.request_midi_play_or_prompt();
                                    }
                                }
                                if Self::draw_transport_icon_button(
                                    ui,
                                    "pause",
                                    is_paused,
                                    "Pause MIDI Playback",
                                ) {
                                    let _ = self.audio_tx.send(AudioCmd::MidiPause);
                                }
                                if Self::draw_transport_icon_button(
                                    ui,
                                    "step_fwd",
                                    false,
                                    "Fast-Forward +5 Seconds",
                                ) {
                                    if dur_sec > 0.0 {
                                        let _ = self.audio_tx.send(AudioCmd::MidiSeek {
                                            target_sec: (pos_sec + 5.0).min(dur_sec),
                                        });
                                    }
                                }
                                if Self::draw_transport_icon_button(
                                    ui,
                                    "stop",
                                    !is_playing && !is_paused && pos_sec <= 0.001,
                                    "Stop & Rewind to 00:00",
                                ) {
                                    let _ = self.audio_tx.send(AudioCmd::MidiStop);
                                }
                                if Self::draw_transport_icon_button(
                                    ui,
                                    "next",
                                    false,
                                    "Next Song in Playlist",
                                ) {
                                    self.advance_playlist_next(false);
                                }

                                // 24-bit WAV Record button (synchronized with Master Rec button)
                                let is_rec = self.shared.is_recording.load(Ordering::Relaxed);
                                let (rec_rect, rec_resp) = ui.allocate_exact_size(
                                    Vec2::new(30.0, 22.0),
                                    Sense::click(),
                                );
                                let rec_resp = rec_resp.on_hover_text(
                                    "Left-click: Start / Stop 24-bit WAV recording\nRight-click: Open default recordings folder",
                                );
                                if ui.is_rect_visible(rec_rect) {
                                    let painter = ui.painter();
                                    let fill = if is_rec {
                                        Color32::from_rgb(215, 35, 35)
                                    } else if rec_resp.hovered() {
                                        Color32::from_rgb(68, 76, 88)
                                    } else {
                                        Color32::from_rgb(52, 58, 68)
                                    };
                                    painter.rect_filled(rec_rect, Rounding::same(3.0), fill);
                                    painter.rect_stroke(
                                        rec_rect,
                                        Rounding::same(3.0),
                                        Stroke::new(1.0_f32, Color32::from_rgb(28, 32, 38)),
                                    );
                                    painter.circle_filled(
                                        rec_rect.center(),
                                        5.2,
                                        Color32::from_rgb(232, 238, 246),
                                    );
                                }

                                if rec_resp.clicked() {
                                    if is_rec {
                                        self.pending_file_dialog =
                                            Some(PendingFileDialog::StopRecordingSaveAs);
                                    } else {
                                        let tmp_path = AppConfig::temp_recording_path();
                                        self.active_temp_rec_path = Some(tmp_path.clone());
                                        let _ = self
                                            .audio_tx
                                            .send(AudioCmd::StartRecording { path: tmp_path });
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

                                ui.add_space(2.0);

                                let scrub_w = ui.available_width().max(40.0);
                                let (s_rect, s_resp) = ui.allocate_exact_size(
                                    Vec2::new(scrub_w, 20.0),
                                    Sense::click_and_drag(),
                                );
                                if (s_resp.clicked() || s_resp.dragged()) && dur_sec > 0.0 {
                                    if let Some(ptr) = s_resp.interact_pointer_pos() {
                                        let frac = ((ptr.x - s_rect.left()) / s_rect.width())
                                            .clamp(0.0, 1.0);
                                        let _ = self.audio_tx.send(AudioCmd::MidiSeek {
                                            target_sec: frac as f64 * dur_sec,
                                        });
                                    }
                                }
                                let p = ui.painter();
                                let track_r = Rect::from_center_size(
                                    s_rect.center(),
                                    Vec2::new(s_rect.width(), 10.0),
                                );
                                p.rect_filled(
                                    track_r,
                                    Rounding::same(2.0),
                                    Color32::from_rgb(16, 36, 46),
                                );
                                p.rect_stroke(
                                    track_r,
                                    Rounding::same(2.0),
                                    Stroke::new(1.0_f32, Color32::from_rgb(56, 64, 76)),
                                );
                                let prog_frac = if dur_sec > 0.0 {
                                    (pos_sec / dur_sec).clamp(0.0, 1.0) as f32
                                } else {
                                    0.0
                                };
                                if prog_frac > 0.0 {
                                    let fill_r = Rect::from_min_size(
                                        track_r.min,
                                        Vec2::new(track_r.width() * prog_frac, track_r.height()),
                                    );
                                    p.rect_filled(
                                        fill_r,
                                        Rounding::same(2.0),
                                        Color32::from_rgb(38, 128, 178),
                                    );
                                }
                                let head_x = track_r.left() + track_r.width() * prog_frac;
                                let head_r = Rect::from_center_size(
                                    Pos2::new(head_x, track_r.center().y),
                                    Vec2::new(8.0, 14.0),
                                );
                                p.rect_filled(
                                    head_r,
                                    Rounding::same(2.0),
                                    Color32::from_rgb(232, 236, 242),
                                );
                                p.rect_stroke(
                                    head_r,
                                    Rounding::same(2.0),
                                    Stroke::new(1.0_f32, Color32::from_rgb(28, 32, 38)),
                                );
                            });

                            ui.add_space(4.0);

                            // Rows 3, 4, 5: Volume, Tempo, Key each on its own vertical row
                            let draw_param_row =
                                |ui: &mut egui::Ui,
                                 lbl: &str,
                                 val_txt: &str,
                                 norm: &mut f32,
                                 def_norm: f32,
                                 salt: &str|
                                 -> bool {
                                    let mut chg = false;
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        ui.add_sized(
                                            [48.0, 15.0],
                                            egui::Label::new(
                                                egui::RichText::new(lbl)
                                                    .size(10.5)
                                                    .strong()
                                                    .color(Color32::from_rgb(24, 28, 34)),
                                            ),
                                        );
                                        egui::Frame::none()
                                            .fill(Color32::from_rgb(14, 44, 56))
                                            .rounding(Rounding::same(2.0))
                                            .inner_margin(egui::Margin::symmetric(4.0, 0.5))
                                            .show(ui, |ui| {
                                                ui.set_width(52.0);
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            egui::RichText::new(val_txt)
                                                                .size(10.0)
                                                                .monospace()
                                                                .color(Color32::from_rgb(
                                                                    125, 235, 248,
                                                                )),
                                                        );
                                                    },
                                                );
                                            });
                                        let sw = ui.available_width().max(40.0);
                                        if Self::draw_horizontal_hardware_slider(
                                            ui, salt, sw, norm, def_norm,
                                        ) {
                                            chg = true;
                                        }
                                    });
                                    chg
                                };

                            let m_db_l =
                                bits_to_f32(self.shared.master.fader_l_db.load(Ordering::Relaxed));
                            let mut vol_norm = db_to_fader_norm(m_db_l);
                            let vol_txt = if m_db_l <= -59.9 {
                                "-inf dB".to_string()
                            } else {
                                format!("{:.1} dB", m_db_l)
                            };
                            if draw_param_row(
                                ui,
                                "Volume",
                                &vol_txt,
                                &mut vol_norm,
                                db_to_fader_norm(0.0),
                                "midi_tab_vol",
                            ) {
                                let new_db = fader_norm_to_db(vol_norm);
                                self.shared
                                    .master
                                    .fader_l_db
                                    .store(f32_to_bits(new_db), Ordering::Relaxed);
                                self.shared
                                    .master
                                    .fader_r_db
                                    .store(f32_to_bits(new_db), Ordering::Relaxed);
                            }

                            let mut tempo_norm = ((tempo_pct - 25.0) / 225.0).clamp(0.0, 1.0);
                            let tempo_txt = format!("{:.0} %", tempo_pct);
                            if draw_param_row(
                                ui,
                                "Tempo",
                                &tempo_txt,
                                &mut tempo_norm,
                                (100.0 - 25.0) / 225.0,
                                "midi_tab_tempo",
                            ) {
                                let raw_pct = 25.0 + tempo_norm * 225.0;
                                tempo_pct = if (raw_pct - 100.0).abs() < 1.5 {
                                    100.0
                                } else {
                                    raw_pct.round()
                                };
                                self.shared
                                    .midi_tempo_pct_bits
                                    .store(f32_to_bits(tempo_pct), Ordering::Relaxed);
                            }

                            let mut key_norm = ((key_shift as f32 + 24.0) / 48.0).clamp(0.0, 1.0);
                            let key_txt = if key_shift > 0 {
                                format!("+{}", key_shift)
                            } else {
                                format!("{}", key_shift)
                            };
                            if draw_param_row(
                                ui,
                                "Key",
                                &key_txt,
                                &mut key_norm,
                                0.5,
                                "midi_tab_key",
                            ) {
                                let new_shift = ((key_norm * 48.0) - 24.0).round() as i32;
                                if new_shift != key_shift {
                                    key_shift = new_shift.clamp(-24, 24);
                                    self.shared.midi_key_shift.store(key_shift, Ordering::Relaxed);
                                    let _ = self.audio_tx.send(AudioCmd::AllNotesOff);
                                }
                            }
                        });
                });

                // RIGHT PANEL: PLAYLIST MANAGER (FULLY VISIBLE SIDE-BY-SIDE)
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(right_rect), |ui| {
                    egui::Frame::none()
                        .fill(Color32::from_rgb(138, 143, 152))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(65, 70, 80)))
                        .rounding(Rounding::same(3.0))
                        .inner_margin(egui::Margin::symmetric(6.0, 5.0))
                        .show(ui, |ui| {
                            ui.set_min_size(Vec2::new(right_w - 14.0, top_h - 12.0));
                            ui.set_max_size(Vec2::new(right_w - 14.0, top_h - 12.0));

                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(
                                    egui::RichText::new("PLAYLIST")
                                        .size(11.0)
                                        .strong()
                                        .color(Color32::from_rgb(22, 26, 32)),
                                );

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;
                                        if ui
                                            .add(egui::Button::new(
                                                egui::RichText::new("Sort A-Z")
                                                    .size(9.5)
                                                    .color(Color32::WHITE),
                                            ))
                                            .clicked()
                                        {
                                            let selected_path = self
                                                .midi_selected_idx
                                                .and_then(|i| self.midi_playlist.get(i).cloned());
                                            self.midi_playlist.sort_by(|a, b| {
                                                let an = format_midi_display_name(a)
                                                    .to_ascii_lowercase();
                                                let bn = format_midi_display_name(b)
                                                    .to_ascii_lowercase();
                                                an.cmp(&bn)
                                            });
                                            if let Some(sp) = selected_path {
                                                self.midi_selected_idx = self
                                                    .midi_playlist
                                                    .iter()
                                                    .position(|p| p == &sp);
                                            }
                                        }

                                        if ui
                                            .add(egui::Button::new(
                                                egui::RichText::new("- Remove")
                                                    .size(9.5)
                                                    .color(Color32::WHITE),
                                            ))
                                            .clicked()
                                        {
                                            if let Some(sel) = self.midi_selected_idx {
                                                if sel < self.midi_playlist.len() {
                                                    self.midi_playlist.remove(sel);
                                                    if self.midi_playlist.is_empty() {
                                                        self.midi_selected_idx = None;
                                                        self.midi_loaded_song = None;
                                                        let _ = self
                                                            .audio_tx
                                                            .send(AudioCmd::ClearMidiSong);
                                                    } else {
                                                        let next_sel = sel
                                                            .min(self.midi_playlist.len() - 1);
                                                        self.load_midi_at_playlist_index(
                                                            next_sel, false,
                                                        );
                                                    }
                                                }
                                            }
                                        }

                                        if ui
                                            .add(egui::Button::new(
                                                egui::RichText::new("+ Add")
                                                    .size(9.5)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            ))
                                            .clicked()
                                        {
                                            self.pending_file_dialog =
                                                Some(PendingFileDialog::AddMidiPlaylistFiles);
                                        }

                                        let mut pick_embedded: Option<PathBuf> = None;
                                        ui.menu_button(
                                            egui::RichText::new("Built-in")
                                                .size(9.5)
                                                .color(Color32::WHITE),
                                            |ui| {
                                                if ui
                                                    .button(format!(
                                                        "{} (Demo)",
                                                        EMBEDDED_DEMO_MIDI_DISPLAY_NAME
                                                    ))
                                                    .clicked()
                                                {
                                                    pick_embedded =
                                                        Some(PathBuf::from(EMBEDDED_DEMO_MIDI_ID));
                                                    ui.close_menu();
                                                }
                                                if !BUNDLED_MIDIS.is_empty() {
                                                    ui.separator();
                                                    for (id, name, _) in BUNDLED_MIDIS {
                                                        if ui.button(*name).clicked() {
                                                            pick_embedded =
                                                                Some(PathBuf::from(*id));
                                                            ui.close_menu();
                                                        }
                                                    }
                                                }
                                            },
                                        );
                                        if let Some(emb_path) = pick_embedded {
                                            if let Some(existing_idx) = self
                                                .midi_playlist
                                                .iter()
                                                .position(|x| x == &emb_path)
                                            {
                                                self.load_midi_at_playlist_index(
                                                    existing_idx,
                                                    true,
                                                );
                                            } else {
                                                let new_idx = self.midi_playlist.len();
                                                self.midi_playlist.push(emb_path);
                                                self.load_midi_at_playlist_index(new_idx, true);
                                            }
                                        }
                                    },
                                );
                            });

                            ui.add_space(3.0);

                            let list_h = 74.0;
                            let mut double_clicked_idx: Option<usize> = None;
                            let mut clicked_idx: Option<usize> = None;
                            let mut export_tbt_path: Option<PathBuf> = None;

                            let playlist_resp = egui::Frame::none()
                                .fill(Color32::from_rgb(12, 34, 46))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(48, 72, 86)))
                                .rounding(Rounding::same(2.0))
                                .inner_margin(egui::Margin::same(2.0))
                                .show(ui, |ui| {
                                    ui.set_height(list_h);
                                    egui::ScrollArea::vertical()
                                        .id_salt("midi_playlist_scroll")
                                        .max_height(list_h - 4.0)
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            if self.midi_playlist.is_empty() {
                                                ui.label(
                                                    egui::RichText::new(
                                                        "Playlist is empty. Click '+ Add' or 'Open...'.",
                                                    )
                                                    .size(10.0)
                                                    .italics()
                                                    .color(Color32::from_rgb(130, 175, 195)),
                                                );
                                            } else {
                                                for (idx, path) in
                                                    self.midi_playlist.iter().enumerate()
                                                {
                                                    let is_sel =
                                                        self.midi_selected_idx == Some(idx);
                                                    let fname = format_midi_display_name(path);
                                                    let label_txt =
                                                        format!("{:02}. {}", idx + 1, fname);

                                                    let (row_r, resp) = ui.allocate_exact_size(
                                                        Vec2::new(ui.available_width(), 15.0),
                                                        Sense::click(),
                                                    );
                                                    if is_sel {
                                                        ui.painter().rect_filled(
                                                            row_r,
                                                            Rounding::same(2.0),
                                                            Color32::from_rgb(36, 102, 138),
                                                        );
                                                    } else if resp.hovered() {
                                                        ui.painter().rect_filled(
                                                            row_r,
                                                            Rounding::same(2.0),
                                                            Color32::from_rgb(22, 54, 72),
                                                        );
                                                    }
                                                    ui.painter().text(
                                                        Pos2::new(
                                                            row_r.left() + 5.0,
                                                            row_r.center().y,
                                                        ),
                                                        egui::Align2::LEFT_CENTER,
                                                        label_txt,
                                                        FontId::proportional(10.5),
                                                        if is_sel {
                                                            Color32::from_rgb(255, 232, 115)
                                                        } else {
                                                            Color32::from_rgb(145, 228, 244)
                                                        },
                                                    );

                                                    if resp.double_clicked() {
                                                        double_clicked_idx = Some(idx);
                                                    } else if resp.clicked() {
                                                        clicked_idx = Some(idx);
                                                    }

                                                    if path
                                                        .extension()
                                                        .and_then(|s| s.to_str())
                                                        .map(|e| e.eq_ignore_ascii_case("tbt"))
                                                        .unwrap_or(false)
                                                    {
                                                        resp.context_menu(|ui| {
                                                            if ui
                                                                .button("Convert to .MID...")
                                                                .clicked()
                                                            {
                                                                export_tbt_path =
                                                                    Some(path.clone());
                                                                ui.close_menu();
                                                            }
                                                        });
                                                    }
                                                }
                                            }
                                        });
                                });
                            self.drop_zones.midi_playlist_rect = Some(playlist_resp.response.rect);

                            if let Some(tbt_path) = export_tbt_path {
                                self.pending_file_dialog = Some(
                                    PendingFileDialog::ExportTbtToMidi {
                                        source_path: tbt_path,
                                    },
                                );
                            }
                            if let Some(idx) = double_clicked_idx {
                                self.load_midi_at_playlist_index(idx, true);
                            } else if let Some(idx) = clicked_idx {
                                if self.midi_selected_idx != Some(idx) {
                                    let was_playing =
                                        self.shared.midi_playing.load(Ordering::Relaxed);
                                    self.load_midi_at_playlist_index(idx, was_playing);
                                }
                            }

                            ui.add_space(3.0);

                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                if ui
                                    .add_sized(
                                        [82.0, 18.0],
                                        egui::Button::new(
                                            egui::RichText::new(if self.midi_autoplay {
                                                "Autoplay [ON]"
                                            } else {
                                                "Autoplay [OFF]"
                                            })
                                            .size(9.5)
                                            .strong()
                                            .color(Color32::WHITE),
                                        )
                                        .fill(if self.midi_autoplay {
                                            Color32::from_rgb(36, 128, 82)
                                        } else {
                                            Color32::from_rgb(66, 72, 82)
                                        }),
                                    )
                                    .clicked()
                                {
                                    self.midi_autoplay = !self.midi_autoplay;
                                }

                                if ui
                                    .add_sized(
                                        [78.0, 18.0],
                                        egui::Button::new(
                                            egui::RichText::new(if self.midi_shuffle {
                                                "Shuffle [ON]"
                                            } else {
                                                "Shuffle [OFF]"
                                            })
                                            .size(9.5)
                                            .strong()
                                            .color(Color32::WHITE),
                                        )
                                        .fill(if self.midi_shuffle {
                                            Color32::from_rgb(38, 108, 185)
                                        } else {
                                            Color32::from_rgb(66, 72, 82)
                                        }),
                                    )
                                    .clicked()
                                {
                                    self.midi_shuffle = !self.midi_shuffle;
                                }

                                let rep_lbl = format!("Repeat [{}]", self.midi_repeat_mode.label());
                                let rep_col = match self.midi_repeat_mode {
                                    RepeatMode::Off => Color32::from_rgb(66, 72, 82),
                                    RepeatMode::All => Color32::from_rgb(38, 108, 185),
                                    RepeatMode::Song => Color32::from_rgb(185, 95, 42),
                                };
                                if ui
                                    .add_sized(
                                        [86.0, 18.0],
                                        egui::Button::new(
                                            egui::RichText::new(rep_lbl)
                                                .size(9.5)
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(rep_col),
                                    )
                                    .clicked()
                                {
                                    self.midi_repeat_mode = match self.midi_repeat_mode {
                                        RepeatMode::Off => RepeatMode::All,
                                        RepeatMode::All => RepeatMode::Song,
                                        RepeatMode::Song => RepeatMode::Off,
                                    };
                                }
                            });
                        });
                });

                ui.add_space(4.0);

                // ------------------------------------------------------------
                // BOTTOM PANEL: ALL 16 TRACKS GUARANTEED VISIBLE AT DEFAULT SIZE
                // ------------------------------------------------------------
                let preset_names = self
                    .shared
                    .preset_names
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_else(|_| vec![String::new(); NUM_CHANNELS]);
                let post_fader = self.shared.meter_post_fader.load(Ordering::Relaxed);
                let now_ms = self.shared.elapsed_ms();

                egui::Frame::none()
                    .fill(Color32::from_rgb(12, 22, 28))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(48, 62, 74)))
                    .rounding(Rounding::same(3.0))
                    .inner_margin(egui::Margin::symmetric(5.0, 3.0))
                    .show(ui, |ui| {
                        // Override egui's default 18.0px button minimum height so 16 rows fit cleanly
                        ui.spacing_mut().interact_size.y = 14.0;
                        ui.spacing_mut().item_spacing.y = 0.0;

                        let avail_h = ui.available_height().max(240.0);
                        let row_gap = 2.0_f32;
                        let row_h = ((avail_h - row_gap * 15.0) / 16.0).floor().max(15.0);
                        let mut locate_ch: Option<usize> = None;

                        for ch in 0..NUM_CHANNELS {
                            let c_atom = &self.shared.channels[ch];
                            let is_muted = c_atom.mute.load(Ordering::Relaxed);
                            let is_emphasized = c_atom.emphasis.load(Ordering::Relaxed);

                            ui.allocate_ui_with_layout(
                                Vec2::new(ui.available_width(), row_h),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;

                                    // M (Mute) Button: Dark maroon when unmuted, bright red when muted
                                    if ui
                                        .add_sized(
                                            [18.0, row_h],
                                            egui::Button::new(
                                                egui::RichText::new("M")
                                                    .size(9.5)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(if is_muted {
                                                Color32::from_rgb(215, 42, 42)
                                            } else {
                                                Color32::from_rgb(56, 15, 19)
                                            }),
                                        )
                                        .on_hover_text("Mute Track")
                                        .clicked()
                                    {
                                        c_atom.mute.store(!is_muted, Ordering::Relaxed);
                                    }

                                    // E (Emphasis) Button: Attenuates all non-emphasized tracks by 75%
                                    let e_btn = ui
                                        .add_sized(
                                            [18.0, row_h],
                                            egui::Button::new(
                                                egui::RichText::new("E")
                                                    .size(9.5)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(if is_emphasized {
                                                Color32::from_rgb(28, 175, 196)
                                            } else {
                                                Color32::from_rgb(16, 48, 56)
                                            }),
                                        )
                                        .on_hover_text(
                                            "Emphasize Track (reduces all non-emphasized tracks by 75%)",
                                        );
                                    if e_btn.clicked() {
                                        c_atom.emphasis.store(!is_emphasized, Ordering::Relaxed);
                                    }

                                    // Horizontal Segmented Stereo Peak Level Meter
                                    let meter_w = 124.0;
                                    let (m_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(meter_w, row_h),
                                        Sense::hover(),
                                    );
                                    let (raw_l, raw_r) = if post_fader {
                                        (
                                            bits_to_f32(c_atom.peak_out_l.load(Ordering::Relaxed)),
                                            bits_to_f32(c_atom.peak_out_r.load(Ordering::Relaxed)),
                                        )
                                    } else {
                                        (
                                            bits_to_f32(c_atom.peak_inst_l.load(Ordering::Relaxed)),
                                            bits_to_f32(c_atom.peak_inst_r.load(Ordering::Relaxed)),
                                        )
                                    };
                                    let peak_norm =
                                        level_to_meter_norm(raw_l.max(raw_r)).clamp(0.0, 1.0);
                                    let mp = ui.painter();
                                    mp.rect_filled(
                                        m_rect,
                                        Rounding::same(1.5),
                                        Color32::from_rgb(10, 18, 24),
                                    );

                                    let segs = 22;
                                    let gap = 1.5;
                                    let inner_w = m_rect.width() - 2.0;
                                    let seg_w = ((inner_w - gap * (segs as f32 - 1.0))
                                        / (segs as f32))
                                        .max(2.0);
                                    for s in 0..segs {
                                        let frac = (s as f32 + 0.5) / (segs as f32);
                                        let sx0 =
                                            m_rect.left() + 1.0 + (s as f32) * (seg_w + gap);
                                        let sr = Rect::from_min_max(
                                            Pos2::new(sx0, m_rect.top() + 1.5),
                                            Pos2::new(sx0 + seg_w, m_rect.bottom() - 1.5),
                                        );
                                        let (on_c, off_c) = if frac > 0.86 {
                                            (
                                                Color32::from_rgb(235, 52, 48),
                                                Color32::from_rgb(56, 20, 20),
                                            )
                                        } else if frac > 0.72 {
                                            (
                                                Color32::from_rgb(235, 165, 28),
                                                Color32::from_rgb(58, 38, 12),
                                            )
                                        } else {
                                            (
                                                Color32::from_rgb(38, 224, 242),
                                                Color32::from_rgb(14, 48, 56),
                                            )
                                        };
                                        mp.rect_filled(
                                            sr,
                                            Rounding::ZERO,
                                            if peak_norm >= frac { on_c } else { off_c },
                                        );
                                    }

                                    // Channel Number + Active Patch Name (clickable to locate in SF2 tab)
                                    let inst_w = 104.0;
                                    let (inst_rect, inst_resp) = ui.allocate_exact_size(
                                        Vec2::new(inst_w, row_h),
                                        Sense::click(),
                                    );
                                    let patch_txt = preset_names
                                        .get(ch)
                                        .map(|s| s.as_str())
                                        .unwrap_or("Piano 1");
                                    let row_label = format!("{:02}:{}", ch + 1, patch_txt);
                                    let txt_col = if inst_resp.hovered() {
                                        Color32::from_rgb(165, 245, 255)
                                    } else {
                                        Color32::from_rgb(28, 196, 224)
                                    };
                                    ui.painter().text(
                                        Pos2::new(inst_rect.left() + 3.0, inst_rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        row_label,
                                        FontId::proportional(10.5),
                                        txt_col,
                                    );
                                    if inst_resp
                                        .on_hover_text("Click to locate instrument in SF Explorer")
                                        .clicked()
                                    {
                                        locate_ch = Some(ch);
                                    }

                                    // Two-Row Piano-Key Static Note LED Matrix (All 128 MIDI notes: 0..127)
                                    let matrix_w = ui.available_width().max(80.0);
                                    let (mat_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(matrix_w, row_h),
                                        Sense::hover(),
                                    );
                                    let gp = ui.painter();

                                    let num_white = 75.0_f32;
                                    let w_gap = 1.0_f32;
                                    let w_step = mat_rect.width() / num_white;
                                    let w_led_w = (w_step - w_gap).max(1.5);
                                    let b_led_w = (w_led_w * 0.85).max(1.5);

                                    let row_v_gap = 1.0_f32;
                                    let half_h =
                                        ((mat_rect.height() - row_v_gap) * 0.5).max(3.0);
                                    let top_y0 = mat_rect.top();
                                    let bot_y0 = top_y0 + half_h + row_v_gap;

                                    let sustain_brightness = |on_age_ms: u64| -> f32 {
                                        if note_dim_after_ms == 0
                                            || note_dim_frac <= 0.0
                                            || on_age_ms < note_dim_after_ms
                                        {
                                            1.0
                                        } else if note_fade_ms == 0 {
                                            (1.0 - note_dim_frac).clamp(0.0, 1.0)
                                        } else {
                                            let t = ((on_age_ms - note_dim_after_ms) as f32
                                                / note_fade_ms as f32)
                                                .clamp(0.0, 1.0);
                                            (1.0 - note_dim_frac * t).clamp(0.0, 1.0)
                                        }
                                    };

                                    let note_led_color =
                                        |midi_note: usize, octave_idx: usize| -> Color32 {
                                            let is_on = c_atom.note_is_on[midi_note]
                                                .load(Ordering::Acquire);
                                            let on_ms = c_atom.note_on_ms[midi_note]
                                                .load(Ordering::Acquire);
                                            let off_ms = c_atom.note_off_ms[midi_note]
                                                .load(Ordering::Acquire);
                                            let alt_octave = (octave_idx % 2) == 1;
                                            let (base_r, base_g, base_b) = if alt_octave {
                                                (26.0_f32, 58.0_f32, 70.0_f32)
                                            } else {
                                                (18.0_f32, 42.0_f32, 52.0_f32)
                                            };

                                            let level = if is_on {
                                                let on_age = if on_ms > 0 {
                                                    now_ms.saturating_sub(on_ms)
                                                } else {
                                                    0
                                                };
                                                sustain_brightness(on_age)
                                            } else if off_ms > 0 && note_fade_ms > 0 {
                                                let off_age = now_ms.saturating_sub(off_ms);
                                                if off_age < note_fade_ms {
                                                    let held_ms = if on_ms > 0 {
                                                        off_ms.saturating_sub(on_ms)
                                                    } else {
                                                        0
                                                    };
                                                    let start_level = sustain_brightness(held_ms);
                                                    let fade = 1.0
                                                        - (off_age as f32 / note_fade_ms as f32);
                                                    start_level * fade
                                                } else {
                                                    0.0
                                                }
                                            } else {
                                                0.0
                                            };

                                            if level <= 0.0 {
                                                Color32::from_rgb(
                                                    base_r as u8,
                                                    base_g as u8,
                                                    base_b as u8,
                                                )
                                            } else {
                                                Color32::from_rgb(
                                                    (base_r + (235.0 - base_r) * level) as u8,
                                                    (base_g + (252.0 - base_g) * level) as u8,
                                                    (base_b + (255.0 - base_b) * level) as u8,
                                                )
                                            }
                                        };

                                    // Bottom Row: 75 White Keys
                                    let mut white_idx = 0usize;
                                    let mut white_x_centers = [0.0_f32; 128];
                                    for note in 0usize..128usize {
                                        let semi = note % 12;
                                        let is_black = matches!(semi, 1 | 3 | 6 | 8 | 10);
                                        if !is_black {
                                            let x0 = mat_rect.left() + (white_idx as f32) * w_step;
                                            white_x_centers[note] = x0 + w_led_w * 0.5;
                                            let col = note_led_color(note, note / 12);
                                            gp.rect_filled(
                                                Rect::from_min_size(
                                                    Pos2::new(x0, bot_y0),
                                                    Vec2::new(w_led_w, half_h),
                                                ),
                                                Rounding::same(0.8),
                                                col,
                                            );
                                            white_idx += 1;
                                        }
                                    }

                                    // Top Row: 53 Black Keys staggered directly over white key gaps
                                    for note in 0usize..128usize {
                                        let semi = note % 12;
                                        let is_black = matches!(semi, 1 | 3 | 6 | 8 | 10);
                                        if is_black {
                                            let left_w_center = white_x_centers[note - 1];
                                            let cx = left_w_center + w_step * 0.5;
                                            let col = note_led_color(note, note / 12);
                                            gp.rect_filled(
                                                Rect::from_center_size(
                                                    Pos2::new(cx, top_y0 + half_h * 0.5),
                                                    Vec2::new(b_led_w, half_h),
                                                ),
                                                Rounding::same(0.8),
                                                col,
                                            );
                                        }
                                    }
                                },
                            );

                            if ch + 1 < NUM_CHANNELS {
                                ui.add_space(row_gap);
                            }
                        }

                        if let Some(ch) = locate_ch {
                            self.locate_channel_instrument_in_explorer(ch);
                        }
                    });
            });
    }
}
