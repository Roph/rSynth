use eframe::egui::{self, Color32, FontId, Pos2, Rect, Rounding, Sense, Stroke, Vec2};

use crate::config::*;
use crate::midi_engine::AudioCmd;
use crate::RophSynthApp;

impl RophSynthApp {
    // ========================================================================
    // SF2 EXPLORER & VIRTUAL PIANO TAB
    // ========================================================================
    pub(crate) fn render_sf2_explorer_tab(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(24, 28, 36))
                    .inner_margin(egui::Margin::same(8.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Browse .SF2 to Explore...").clicked() {
                        self.pending_file_dialog = Some(PendingFileDialog::BrowseExplorerSf2);
                    }

                    if self.global_sf2.is_some()
                        && self.explorer_sf2_path != self.global_sf2_path
                        && ui.button("Sync to Global .SF2").clicked()
                    {
                        self.explorer_sf2 = self.global_sf2.clone();
                        self.explorer_sf2_path = self.global_sf2_path.clone();
                        self.explorer_catalog = self.global_sf2_catalog.clone();
                        self.explorer_selected_bank =
                            *self.explorer_catalog.banks.first().unwrap_or(&0);
                        self.explorer_selected_patch = 0;
                        self.explorer_scroll_to_selected_frames = 3;
                        self.sync_audition_synth();
                    }

                    let exp_name = self
                        .explorer_sf2_path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("No SoundFont Loaded");
                    ui.label(
                        egui::RichText::new(format!("Exploring: {}", exp_name))
                            .strong()
                            .color(Color32::from_rgb(130, 225, 245)),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(
                                "Left-click cell to audition | Right-click cell to assign to Channel 1–16",
                            )
                            .size(11.0)
                            .color(Color32::from_rgb(170, 180, 195)),
                        );
                    });
                });

                ui.add_space(6.0);

                if self.explorer_sf2.is_none() {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            egui::RichText::new(
                                "Load a SoundFont via 'Load .SF2' or 'Browse .SF2 to Explore...' to inspect patches and banks.",
                            )
                            .size(14.0)
                            .color(Color32::from_rgb(180, 188, 200)),
                        );
                    });
                    return;
                }

                let avail_h = ui.available_height();
                let piano_panel_h = 152.0;
                let grid_h = (avail_h - piano_panel_h - 8.0).max(180.0);

                let banks = self.explorer_catalog.banks.clone();
                let mut assign_target: Option<(u16, u8, usize)> = None;
                let mut select_target: Option<(u16, u8)> = None;
                let should_scroll = self.explorer_scroll_to_selected_frames > 0;
                let mut did_scroll = false;

                let p_col_w = 38.0;
                let hdr_h = 22.0;
                let row_h = 20.0;
                let bank_col_w = 138.0;
                let grid_line_col = Color32::from_rgb(28, 48, 62);
                let cells_h = (grid_h - hdr_h).max(158.0);

                egui::Frame::none()
                    .fill(Color32::from_rgb(10, 22, 32))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(65, 85, 105)))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        let total_w = ui.available_width();
                        let (top_hdr_rect, _) =
                            ui.allocate_exact_size(Vec2::new(total_w, hdr_h), Sense::hover());

                        let mut patch_strip_rect = Rect::NOTHING;
                        let mut scroll_out_opt = None;

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::ZERO;
                            let (p_strip_rect, _) = ui.allocate_exact_size(
                                Vec2::new(p_col_w, cells_h),
                                Sense::hover(),
                            );
                            patch_strip_rect = p_strip_rect;

                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::ZERO;
                                ui.scope(|ui| {
                                    let mut scroll_style = egui::style::ScrollStyle::solid();
                                    scroll_style.bar_width = 8.0;
                                    scroll_style.bar_inner_margin = 4.0;
                                    scroll_style.bar_outer_margin = 2.0;
                                    ui.spacing_mut().scroll = scroll_style;
                                    let out = egui::ScrollArea::both()
                                        .id_salt("sf2_matrix_scroll")
                                        .auto_shrink([false, false])
                                        .max_height(cells_h)
                                        .show(ui, |ui| {
                                            ui.spacing_mut().item_spacing = Vec2::ZERO;

                                            for patch in 0u8..128u8 {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing = Vec2::ZERO;

                                                    for &bank in &banks {
                                                        let is_selected = self
                                                            .explorer_selected_bank
                                                            == bank
                                                            && self.explorer_selected_patch
                                                                == patch;
                                                        let (cell_rect, cell_resp) = ui
                                                            .allocate_exact_size(
                                                                Vec2::new(bank_col_w, row_h),
                                                                Sense::click(),
                                                            );

                                                        if is_selected && should_scroll {
                                                            ui.scroll_to_rect(
                                                                cell_rect,
                                                                Some(egui::Align::Center),
                                                            );
                                                            did_scroll = true;
                                                        }

                                                        if let Some(meta) = self
                                                            .explorer_catalog
                                                            .presets
                                                            .get(&(bank, patch))
                                                        {
                                                            let fill = if is_selected {
                                                                Color32::from_rgb(44, 92, 118)
                                                            } else if cell_resp.hovered() {
                                                                Color32::from_rgb(22, 46, 62)
                                                            } else {
                                                                Color32::from_rgb(12, 26, 38)
                                                            };
                                                            let stroke = if is_selected {
                                                                Stroke::new(
                                                                    1.5_f32,
                                                                    Color32::from_rgb(235, 205, 85),
                                                                )
                                                            } else {
                                                                Stroke::new(1.0_f32, grid_line_col)
                                                            };
                                                            let txt_col = if is_selected {
                                                                Color32::from_rgb(255, 225, 95)
                                                            } else {
                                                                Color32::from_rgb(95, 225, 245)
                                                            };

                                                            ui.painter().rect_filled(
                                                                cell_rect,
                                                                Rounding::ZERO,
                                                                fill,
                                                            );
                                                            ui.painter().rect_stroke(
                                                                cell_rect,
                                                                Rounding::ZERO,
                                                                stroke,
                                                            );
                                                            ui.painter().text(
                                                                Pos2::new(
                                                                    cell_rect.left() + 6.0,
                                                                    cell_rect.center().y,
                                                                ),
                                                                egui::Align2::LEFT_CENTER,
                                                                &meta.name,
                                                                FontId::proportional(11.0),
                                                                txt_col,
                                                            );

                                                            if cell_resp.clicked() {
                                                                select_target = Some((bank, patch));
                                                            }

                                                            cell_resp.context_menu(|ui| {
                                                                ui.label(
                                                                    egui::RichText::new(format!(
                                                                        "Assign '{}' (B{}:P{}) to Channel:",
                                                                        meta.name, bank, patch
                                                                    ))
                                                                    .strong()
                                                                    .size(11.5),
                                                                );
                                                                ui.add_space(4.0);
                                                                egui::Grid::new("assign_ch_4x4")
                                                                    .spacing([4.0, 4.0])
                                                                    .show(ui, |ui| {
                                                                        for row in 0..4 {
                                                                            for col in 0..4 {
                                                                                let ch_idx =
                                                                                    row * 4 + col;
                                                                                if ui
                                                                                    .add_sized(
                                                                                        [
                                                                                            38.0,
                                                                                            24.0,
                                                                                        ],
                                                                                        egui::Button::new(
                                                                                            egui::RichText::new(
                                                                                                format!(
                                                                                                    "{}",
                                                                                                    ch_idx + 1
                                                                                                ),
                                                                                            )
                                                                                            .strong(),
                                                                                        ),
                                                                                    )
                                                                                    .clicked()
                                                                                {
                                                                                    assign_target =
                                                                                        Some((
                                                                                            bank,
                                                                                            patch,
                                                                                            ch_idx,
                                                                                        ));
                                                                                    ui.close_menu();
                                                                                }
                                                                            }
                                                                            ui.end_row();
                                                                        }
                                                                    });
                                                            });
                                                        } else {
                                                            ui.painter().rect_filled(
                                                                cell_rect,
                                                                Rounding::ZERO,
                                                                Color32::from_rgb(10, 22, 32),
                                                            );
                                                            ui.painter().rect_stroke(
                                                                cell_rect,
                                                                Rounding::ZERO,
                                                                Stroke::new(1.0_f32, grid_line_col),
                                                            );
                                                        }
                                                    }
                                                });
                                            }
                                        });
                                    scroll_out_opt = Some(out);
                                });
                            });
                        });

                        if let Some(scroll_out) = scroll_out_opt {
                            let inner_rect = scroll_out.inner_rect;
                            let offset = scroll_out.state.offset;

                            // Sticky top header strip background
                            ui.painter().rect_filled(
                                top_hdr_rect,
                                Rounding::ZERO,
                                Color32::from_rgb(18, 34, 48),
                            );
                            ui.painter().line_segment(
                                [
                                    Pos2::new(top_hdr_rect.left(), top_hdr_rect.bottom()),
                                    Pos2::new(top_hdr_rect.right(), top_hdr_rect.bottom()),
                                ],
                                Stroke::new(1.0_f32, grid_line_col),
                            );

                            // Sticky left patch column background
                            ui.painter().rect_filled(
                                patch_strip_rect,
                                Rounding::ZERO,
                                Color32::from_rgb(12, 24, 34),
                            );
                            ui.painter().line_segment(
                                [
                                    Pos2::new(patch_strip_rect.right(), patch_strip_rect.top()),
                                    Pos2::new(
                                        patch_strip_rect.right(),
                                        patch_strip_rect.bottom(),
                                    ),
                                ],
                                Stroke::new(1.0_f32, grid_line_col),
                            );

                            // Sticky Bank Names along the top (scrolls horizontally only)
                            let bank_hdr_clip = Rect::from_min_max(
                                Pos2::new(inner_rect.left(), top_hdr_rect.top()),
                                Pos2::new(
                                    inner_rect.right().max(inner_rect.left()),
                                    top_hdr_rect.bottom(),
                                ),
                            );
                            let hdr_painter = ui.painter_at(bank_hdr_clip);
                            for (b_idx, &b) in banks.iter().enumerate() {
                                let x0 = inner_rect.left() - offset.x + (b_idx as f32) * bank_col_w;
                                let b_hdr_rect = Rect::from_min_size(
                                    Pos2::new(x0, top_hdr_rect.top()),
                                    Vec2::new(bank_col_w, hdr_h),
                                );
                                if b_hdr_rect.right() < bank_hdr_clip.left()
                                    || b_hdr_rect.left() > bank_hdr_clip.right()
                                {
                                    continue;
                                }
                                let b_lbl = if b == 128 {
                                    "Bank 128 (Drums)".to_string()
                                } else {
                                    format!("Bank {}", b)
                                };
                                hdr_painter.rect_filled(
                                    b_hdr_rect,
                                    Rounding::ZERO,
                                    Color32::from_rgb(18, 34, 48),
                                );
                                hdr_painter.rect_stroke(
                                    b_hdr_rect,
                                    Rounding::ZERO,
                                    Stroke::new(1.0_f32, grid_line_col),
                                );
                                hdr_painter.text(
                                    Pos2::new(b_hdr_rect.left() + 6.0, b_hdr_rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    b_lbl,
                                    FontId::proportional(11.5),
                                    Color32::from_rgb(150, 225, 250),
                                );
                            }

                            // Sticky Patch Numbers 000..127 along the left (scrolls vertically only)
                            let patch_col_clip = Rect::from_min_max(
                                Pos2::new(patch_strip_rect.left(), inner_rect.top()),
                                Pos2::new(
                                    patch_strip_rect.right(),
                                    inner_rect.bottom().max(inner_rect.top()),
                                ),
                            );
                            let p_painter = ui.painter_at(patch_col_clip);
                            for patch in 0u8..128u8 {
                                let y0 = inner_rect.top() - offset.y + (patch as f32) * row_h;
                                let p_rect = Rect::from_min_size(
                                    Pos2::new(patch_strip_rect.left(), y0),
                                    Vec2::new(p_col_w, row_h),
                                );
                                if p_rect.bottom() < patch_col_clip.top()
                                    || p_rect.top() > patch_col_clip.bottom()
                                {
                                    continue;
                                }
                                p_painter.rect_filled(
                                    p_rect,
                                    Rounding::ZERO,
                                    Color32::from_rgb(12, 24, 34),
                                );
                                p_painter.rect_stroke(
                                    p_rect,
                                    Rounding::ZERO,
                                    Stroke::new(1.0_f32, grid_line_col),
                                );
                                let badge_rect = p_rect.shrink2(Vec2::new(3.0, 2.0));
                                p_painter.rect_filled(
                                    badge_rect,
                                    Rounding::same(2.0),
                                    Color32::from_rgb(24, 58, 76),
                                );
                                p_painter.text(
                                    badge_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    format!("{:03}", patch),
                                    FontId::monospace(10.5),
                                    Color32::from_rgb(185, 220, 238),
                                );
                            }

                            // Fixed Top-Left Corner Cell ("P")
                            let p_hdr_rect = Rect::from_min_size(
                                top_hdr_rect.min,
                                Vec2::new(p_col_w, hdr_h),
                            );
                            ui.painter().rect_filled(
                                p_hdr_rect,
                                Rounding::ZERO,
                                Color32::from_rgb(18, 34, 48),
                            );
                            ui.painter().rect_stroke(
                                p_hdr_rect,
                                Rounding::ZERO,
                                Stroke::new(1.0_f32, grid_line_col),
                            );
                            ui.painter().text(
                                p_hdr_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "P",
                                FontId::proportional(11.5),
                                Color32::WHITE,
                            );
                        }
                    });

                if self.explorer_scroll_to_selected_frames > 0 && did_scroll {
                    self.explorer_scroll_to_selected_frames -= 1;
                }

                if let Some((b, p)) = select_target {
                    self.explorer_selected_bank = b;
                    self.explorer_selected_patch = p;
                    self.sync_audition_synth();
                }
                if let Some((b, p, ch_idx)) = assign_target {
                    self.explorer_selected_bank = b;
                    self.explorer_selected_patch = p;
                    self.sync_audition_synth();
                    self.assign_explorer_instrument_to_channel(ch_idx);
                }

                ui.add_space(6.0);

                self.render_virtual_piano(ui);
            });
    }

    pub(crate) fn render_virtual_piano(&mut self, ui: &mut egui::Ui) {
        let active_meta = self
            .explorer_catalog
            .presets
            .get(&(self.explorer_selected_bank, self.explorer_selected_patch))
            .cloned();

        let title_txt = if let Some(m) = &active_meta {
            format!(
                "Auditioning: {} (Bank {} / Patch {}) — Blue strip = sample key zones | Click higher = softer, lower = louder",
                m.name, m.bank, m.patch
            )
        } else {
            "Select an instrument cell above to audition on the keyboard".to_string()
        };
        ui.label(
            egui::RichText::new(title_txt)
                .size(11.0)
                .color(Color32::from_rgb(195, 205, 220)),
        );

        let is_black = |midi: u8| -> bool { matches!(midi % 12, 1 | 3 | 6 | 8 | 10) };

        let white_key_w = 22.0_f32;
        let num_white_keys = 75;
        let total_piano_w = num_white_keys as f32 * white_key_w;
        let strip_h = 18.0_f32;
        let piano_h = 98.0_f32;

        ui.scope(|ui| {
            let mut scroll_style = egui::style::ScrollStyle::solid();
            scroll_style.bar_width = 8.0;
            scroll_style.bar_inner_margin = 4.0;
            scroll_style.bar_outer_margin = 2.0;
            ui.spacing_mut().scroll = scroll_style;

            let mut scroll_area = egui::ScrollArea::horizontal().id_salt("sf2_piano_scroll");
            if self.explorer_scroll_piano_center {
                scroll_area = scroll_area.horizontal_scroll_offset((total_piano_w * 0.36).max(0.0));
                self.explorer_scroll_piano_center = false;
            }

            scroll_area.show(ui, |ui| {
            let (full_rect, resp) = ui.allocate_exact_size(
                Vec2::new(total_piano_w, strip_h + piano_h),
                Sense::click_and_drag(),
            );

            let strip_rect = Rect::from_min_max(
                full_rect.min,
                Pos2::new(full_rect.right(), full_rect.top() + strip_h),
            );
            let keys_rect = Rect::from_min_max(
                Pos2::new(full_rect.left(), strip_rect.bottom()),
                full_rect.max,
            );

            let mut key_x_spans: [(f32, f32); 128] = [(0.0, 0.0); 128];
            let mut white_rects: Vec<(u8, Rect)> = Vec::with_capacity(75);
            let mut black_rects: Vec<(u8, Rect)> = Vec::with_capacity(53);

            let mut w_idx = 0usize;
            for note in 0u8..128u8 {
                if !is_black(note) {
                    let x0 = keys_rect.left() + w_idx as f32 * white_key_w;
                    let x1 = x0 + white_key_w;
                    key_x_spans[note as usize] = (x0, x1);
                    white_rects.push((
                        note,
                        Rect::from_min_max(
                            Pos2::new(x0, keys_rect.top()),
                            Pos2::new(x1, keys_rect.bottom()),
                        ),
                    ));
                    w_idx += 1;
                }
            }

            let black_w = white_key_w * 0.62;
            let black_h = piano_h * 0.60;
            for note in 0u8..128u8 {
                if is_black(note) {
                    let prev_w = key_x_spans[(note - 1) as usize].1;
                    let x0 = prev_w - black_w * 0.5;
                    let x1 = x0 + black_w;
                    key_x_spans[note as usize] = (x0, x1);
                    black_rects.push((
                        note,
                        Rect::from_min_max(
                            Pos2::new(x0, keys_rect.top()),
                            Pos2::new(x1, keys_rect.top() + black_h),
                        ),
                    ));
                }
            }

            let pointer_down = ui.input(|i| i.pointer.primary_down());
            if pointer_down && (resp.hovered() || resp.dragged() || resp.is_pointer_button_down_on())
            {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if keys_rect.contains(pos) {
                        let mut hit_note: Option<(u8, f32)> = None;
                        for &(n, r) in &black_rects {
                            if r.contains(pos) {
                                let frac = ((pos.y - r.top()) / r.height()).clamp(0.0, 1.0);
                                hit_note = Some((n, frac));
                                break;
                            }
                        }
                        if hit_note.is_none() {
                            for &(n, r) in &white_rects {
                                if r.contains(pos) {
                                    let frac = ((pos.y - r.top()) / r.height()).clamp(0.0, 1.0);
                                    hit_note = Some((n, frac));
                                    break;
                                }
                            }
                        }

                        if let Some((note, y_frac)) = hit_note {
                            let new_key = note as i32;
                            if self.explorer_held_key != Some(new_key) {
                                if let Some(old_k) = self.explorer_held_key.take() {
                                    let _ = self
                                        .audio_tx
                                        .send(AudioCmd::AuditionNoteOff { key: old_k });
                                }
                                let vel = ((y_frac * 126.0).round() as i32 + 1).clamp(1, 127);
                                let _ = self.audio_tx.send(AudioCmd::AuditionNoteOn {
                                    key: new_key,
                                    vel,
                                });
                                self.explorer_held_key = Some(new_key);
                            }
                        }
                    }
                }
            } else if !pointer_down {
                if let Some(old_k) = self.explorer_held_key.take() {
                    let _ = self
                        .audio_tx
                        .send(AudioCmd::AuditionNoteOff { key: old_k });
                }
            }

            let painter = ui.painter();

            painter.rect_filled(strip_rect, Rounding::ZERO, Color32::from_rgb(16, 22, 30));
            painter.rect_stroke(
                strip_rect,
                Rounding::ZERO,
                Stroke::new(1.0_f32, Color32::from_rgb(55, 62, 74)),
            );

            if let Some(meta) = &active_meta {
                for &(lo, hi) in &meta.key_zones {
                    let x0 = key_x_spans[lo.min(127) as usize].0;
                    let x1 = key_x_spans[hi.min(127) as usize].1;
                    let z_rect = Rect::from_min_max(
                        Pos2::new(x0 + 0.5, strip_rect.top() + 2.0),
                        Pos2::new((x1 - 0.5).max(x0 + 3.0), strip_rect.bottom() - 2.0),
                    );
                    painter.rect_filled(
                        z_rect,
                        Rounding::same(2.0),
                        Color32::from_rgb(65, 138, 225),
                    );
                    painter.rect_stroke(
                        z_rect,
                        Rounding::same(2.0),
                        Stroke::new(1.0_f32, Color32::from_rgb(235, 210, 85)),
                    );
                }
            }

            for &(note, r) in &white_rects {
                let held = self.explorer_held_key == Some(note as i32);
                let fill = if held {
                    Color32::from_rgb(125, 205, 255)
                } else {
                    Color32::from_rgb(242, 244, 248)
                };
                painter.rect_filled(r, Rounding::ZERO, fill);
                painter.rect_stroke(
                    r,
                    Rounding::ZERO,
                    Stroke::new(1.0_f32, Color32::from_rgb(45, 50, 58)),
                );
                if note % 12 == 0 {
                    let octave = (note as i32 / 12) - 1;
                    painter.text(
                        Pos2::new(r.center().x, r.bottom() - 9.0),
                        egui::Align2::CENTER_CENTER,
                        format!("C{}", octave),
                        FontId::proportional(9.5),
                        Color32::from_rgb(40, 45, 55),
                    );
                }
            }

            for &(note, r) in &black_rects {
                let held = self.explorer_held_key == Some(note as i32);
                let fill = if held {
                    Color32::from_rgb(55, 145, 235)
                } else {
                    Color32::from_rgb(26, 28, 34)
                };
                painter.rect_filled(r, Rounding::same(1.5), fill);
                painter.rect_stroke(
                    r,
                    Rounding::same(1.5),
                    Stroke::new(1.0_f32, Color32::from_rgb(10, 12, 15)),
                );
            }
        });
        });
    }
}
