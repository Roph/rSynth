use std::sync::atomic::Ordering;
use std::time::Instant;

use eframe::egui::{self, Color32, Rounding, Stroke, Vec2};

use crate::config::*;
use crate::midi_engine::{AudioCmd, MidiOutCmd};
use crate::theme::{open_folder_in_file_manager, Theme};
use crate::ui::widgets::{
    modern_color_row, modern_danger_button, modern_primary_button, modern_secondary_button,
    modern_section_header, modern_tab_strip, vector_folder_button,
};
use crate::RophSynthApp;

impl RophSynthApp {
    // ========================================================================
    // FULL-TAB CONFIG & ABOUT (RABIT-MATCHED LAYOUT + THEME EDITOR)
    // ========================================================================
    pub(crate) fn render_config_tab(&mut self, ctx: &egui::Context) {
        self.render_bottom_status_bar(ctx);
        let pal = self.active_palette();
        let logo_tex = self.ensure_logo_texture(ctx);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(pal.panel_bg)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                let mut config_dirty = false;
                let total_h = ui.available_height();
                let about_w = 264.0;

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;

                    // LEFT: Settings Workspace with Rabit-style top-accented tab strip
                    let left_w = (ui.available_width() - about_w - 1.0).max(400.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(left_w, total_h),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            ui.set_width(left_w);
                            modern_tab_strip(
                                ui,
                                &pal,
                                &mut self.active_config_tab,
                                &[
                                    (ConfigTab::General, "General"),
                                    (ConfigTab::Audio, "Audio"),
                                    (ConfigTab::Display, "Display & Themes"),
                                ],
                            );

                            let body_h = ui.available_height();
                            egui::Frame::none()
                                .fill(pal.bg)
                                .inner_margin(egui::Margin::symmetric(18.0, 12.0))
                                .show(ui, |ui| {
                                    ui.set_min_height((body_h - 24.0).max(100.0));
                                    egui::ScrollArea::vertical()
                                        .id_salt("config_tab_content_scroll")
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            // Restore spacing after the outer left/About splitter zeroes item_spacing.x
                                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
                                            ui.spacing_mut().button_padding = Vec2::new(8.0, 3.0);
                                            ui.spacing_mut().interact_size.y = 20.0;
                                            match self.active_config_tab {
                                ConfigTab::General => {
                                    ui.heading("Default Directories");
                                    ui.label(
                                        egui::RichText::new(
                                            "Leave blank to auto-remember the first folder you use; set a path to lock it.",
                                        )
                                        .size(11.0)
                                        .color(Color32::from_rgb(165, 175, 190)),
                                    );
                                    ui.add_space(4.0);

                                    let mut pending_dir_browse: Option<ConfigDirTarget> = None;
                                    let mut render_dir_row =
                                        |ui: &mut egui::Ui,
                                         label: &str,
                                         slot: &mut Option<String>,
                                         target: ConfigDirTarget| {
                                            ui.horizontal(|ui| {
                                                ui.add_sized([108.0, 20.0], egui::Label::new(label));
                                                let mut buf = slot.clone().unwrap_or_default();
                                                let edit = ui.add_sized(
                                                    [245.0, 20.0],
                                                    egui::TextEdit::singleline(&mut buf)
                                                        .hint_text("Auto (unset)"),
                                                );
                                                if edit.changed() {
                                                    let trimmed = buf.trim().to_string();
                                                    *slot = if trimmed.is_empty() {
                                                        None
                                                    } else {
                                                        Some(trimmed)
                                                    };
                                                    config_dirty = true;
                                                }
                                                if ui.button("Browse...").clicked() {
                                                    pending_dir_browse = Some(target);
                                                }
                                                if ui.button("Clear").clicked() {
                                                    *slot = None;
                                                    config_dirty = true;
                                                }
                                            });
                                        };

                                    render_dir_row(
                                        ui,
                                        "SoundFonts:",
                                        &mut self.config.last_sf2_dir,
                                        ConfigDirTarget::Sf2,
                                    );
                                    render_dir_row(
                                        ui,
                                        "MIDI Files (.mid):",
                                        &mut self.config.last_midi_dir,
                                        ConfigDirTarget::Midi,
                                    );
                                    render_dir_row(
                                        ui,
                                        "VST2 Plugins:",
                                        &mut self.config.last_vst_dir,
                                        ConfigDirTarget::Vst,
                                    );
                                    render_dir_row(
                                        ui,
                                        "Saved FX Presets:",
                                        &mut self.config.last_fx_dir,
                                        ConfigDirTarget::Fx,
                                    );
                                    render_dir_row(
                                        ui,
                                        "Sessions:",
                                        &mut self.config.last_session_dir,
                                        ConfigDirTarget::Session,
                                    );
                                    render_dir_row(
                                        ui,
                                        "WAV Recordings:",
                                        &mut self.config.last_rec_dir,
                                        ConfigDirTarget::Rec,
                                    );

                                    if let Some(target) = pending_dir_browse {
                                        self.pending_file_dialog =
                                            Some(PendingFileDialog::BrowseConfigDir { target });
                                    }

                                    ui.add_space(6.0);
                                    ui.separator();

                                    ui.heading("Recovery");
                                    ui.add_space(2.0);
                                    ui.horizontal(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut self.config.autosave_enabled,
                                                "Auto-save session every",
                                            )
                                            .changed()
                                        {
                                            config_dirty = true;
                                            self.last_autosave_tick = Instant::now();
                                            if self.config.autosave_enabled
                                                && self.config.autosave_minutes > 0
                                            {
                                                self.write_autosave_file(true);
                                            } else {
                                                self.clear_autosave_dirty_flag();
                                            }
                                        }

                                        if ui
                                            .add_enabled(
                                                self.config.autosave_enabled,
                                                egui::DragValue::new(
                                                    &mut self.config.autosave_minutes,
                                                )
                                                .range(1..=120)
                                                .suffix(" min"),
                                            )
                                            .on_hover_text(
                                                "Interval between crash-recovery snapshots saved to %APPDATA%\\rSynth",
                                            )
                                            .changed()
                                        {
                                            config_dirty = true;
                                            self.last_autosave_tick = Instant::now();
                                            if self.config.autosave_enabled
                                                && self.config.autosave_minutes > 0
                                            {
                                                self.write_autosave_file(true);
                                            }
                                        }
                                    });

                                    ui.add_space(6.0);
                                    ui.separator();

                                    ui.heading("Demo Session");
                                    ui.label(
                                        egui::RichText::new(
                                            "Load the built-in Kazenone demo session using GeneralUser GS and start playback on the Mixer tab.",
                                        )
                                        .size(11.0)
                                        .color(Color32::from_rgb(165, 175, 190)),
                                    );
                                    ui.add_space(4.0);
                                    if ui
                                        .button("Load Default Demo Session")
                                        .on_hover_text(
                                            "Loads the embedded Kazenone demo mixer session and MIDI, and starts playback",
                                        )
                                        .clicked()
                                    {
                                        if self.session_path.is_some()
                                            && self.has_unsaved_session_changes()
                                        {
                                            self.prompt_unsaved_demo = true;
                                        } else {
                                            self.active_tab = ActiveTab::Mixer;
                                            self.load_default_demo_session();
                                        }
                                    }
                                }

                                ConfigTab::Audio => {
                                    ui.heading("Devices");
                                    let is_recording_audio =
                                        self.shared.is_recording.load(Ordering::Relaxed);
                                    let mut pending_driver_switch: Option<bool> = None;
                                    let mut pending_audio_switch: Option<Option<String>> = None;
                                    let mut pending_buffer_switch: Option<Option<u32>> = None;
                                    let mut do_audio_refresh = false;

                                    ui.horizontal(|ui| {
                                        ui.label("Driver:");
                                        let default_driver_name = if cfg!(target_os = "windows") {
                                            "Windows Audio (WASAPI)"
                                        } else if cfg!(target_os = "macos") {
                                            "CoreAudio"
                                        } else {
                                            "ALSA"
                                        };
                                        let driver_label = if self.config.use_asio {
                                            "ASIO (Low Latency)"
                                        } else {
                                            default_driver_name
                                        };
                                        ui.add_enabled_ui(!is_recording_audio, |ui| {
                                            egui::ComboBox::from_id_salt("cfg_audio_driver_combo")
                                                .selected_text(driver_label)
                                                .width(175.0)
                                                .show_ui(ui, |ui| {
                                                    if ui
                                                        .selectable_label(
                                                            !self.config.use_asio,
                                                            default_driver_name,
                                                        )
                                                        .clicked()
                                                        && self.config.use_asio
                                                    {
                                                        pending_driver_switch = Some(false);
                                                    }
                                                    ui.add_enabled_ui(self.asio_available, |ui| {
                                                        if ui
                                                            .selectable_label(
                                                                self.config.use_asio,
                                                                "ASIO (Low Latency)",
                                                            )
                                                            .on_disabled_hover_text(
                                                                "ASIO host not compiled in (enable cpal \"asio\" feature in Cargo.toml)",
                                                            )
                                                            .clicked()
                                                            && !self.config.use_asio
                                                        {
                                                            pending_driver_switch = Some(true);
                                                        }
                                                    });
                                                });
                                        })
                                        .response
                                        .on_disabled_hover_text(
                                            "Stop WAV recording before changing the audio driver",
                                        );

                                        ui.label("Buffer:");
                                        let buf_label = self
                                            .config
                                            .audio_buffer_size
                                            .map(|n| format!("{} smp", n))
                                            .unwrap_or_else(|| "Default".to_string());
                                        ui.add_enabled_ui(!is_recording_audio, |ui| {
                                            egui::ComboBox::from_id_salt("cfg_audio_buffer_combo")
                                                .selected_text(buf_label)
                                                .width(88.0)
                                                .show_ui(ui, |ui| {
                                                    if ui
                                                        .selectable_label(
                                                            self.config.audio_buffer_size.is_none(),
                                                            "Default",
                                                        )
                                                        .clicked()
                                                        && self.config.audio_buffer_size.is_some()
                                                    {
                                                        pending_buffer_switch = Some(None);
                                                    }
                                                    for frames in [64_u32, 128, 256, 512, 1024] {
                                                        let sel = self.config.audio_buffer_size
                                                            == Some(frames);
                                                        if ui
                                                            .selectable_label(
                                                                sel,
                                                                format!("{} samples", frames),
                                                            )
                                                            .clicked()
                                                            && !sel
                                                        {
                                                            pending_buffer_switch =
                                                                Some(Some(frames));
                                                        }
                                                    }
                                                });
                                        })
                                        .response
                                        .on_disabled_hover_text(
                                            "Stop WAV recording before changing the buffer size",
                                        );
                                    });

                                    ui.horizontal(|ui| {
                                        ui.add_sized(
                                            [125.0, 20.0],
                                            egui::Label::new("Audio Output Device:"),
                                        );
                                        let default_name = if self.config.use_asio {
                                            "Default ASIO Driver"
                                        } else {
                                            "System Default"
                                        };
                                        let selected_label = self
                                            .config
                                            .audio_output_device
                                            .as_deref()
                                            .unwrap_or(default_name);

                                        ui.add_enabled_ui(!is_recording_audio, |ui| {
                                            egui::ComboBox::from_id_salt("cfg_audio_output_combo")
                                                .selected_text(selected_label)
                                                .width(235.0)
                                                .show_ui(ui, |ui| {
                                                    let is_default =
                                                        self.config.audio_output_device.is_none();
                                                    if ui
                                                        .selectable_label(is_default, default_name)
                                                        .clicked()
                                                        && !is_default
                                                    {
                                                        pending_audio_switch = Some(None);
                                                    }
                                                    for dev_name in &self.audio_output_devices {
                                                        let is_sel = self
                                                            .config
                                                            .audio_output_device
                                                            .as_deref()
                                                            == Some(dev_name.as_str());
                                                        if ui
                                                            .selectable_label(is_sel, dev_name)
                                                            .clicked()
                                                            && !is_sel
                                                        {
                                                            pending_audio_switch =
                                                                Some(Some(dev_name.clone()));
                                                        }
                                                    }
                                                });
                                        })
                                        .response
                                        .on_disabled_hover_text(
                                            "Stop WAV recording before changing the audio output device",
                                        );

                                        if ui.button("Refresh").clicked() {
                                            do_audio_refresh = true;
                                        }
                                    });

                                    if do_audio_refresh {
                                        self.refresh_audio_devices();
                                    }
                                    if let Some(new_asio) = pending_driver_switch {
                                        self.switch_audio_output_config(
                                            new_asio,
                                            None,
                                            self.config.audio_buffer_size,
                                        );
                                    } else if let Some(target_dev) = pending_audio_switch {
                                        self.switch_audio_output_config(
                                            self.config.use_asio && self.asio_available,
                                            target_dev,
                                            self.config.audio_buffer_size,
                                        );
                                    } else if let Some(target_buf) = pending_buffer_switch {
                                        self.switch_audio_output_config(
                                            self.config.use_asio && self.asio_available,
                                            self.config.audio_output_device.clone(),
                                            target_buf,
                                        );
                                    }

                                    if let Some(err) = &self.audio_device_error {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "Audio device error: {}",
                                                err
                                            ))
                                            .size(11.0)
                                            .color(Color32::from_rgb(240, 120, 110)),
                                        );
                                    } else if self.config.use_asio && !self.active_audio_is_asio {
                                        let active_txt = self
                                            .active_audio_device_name
                                            .as_deref()
                                            .unwrap_or("System Default");
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "ASIO unavailable; currently using System Audio: {}",
                                                active_txt
                                            ))
                                            .size(11.0)
                                            .color(Color32::from_rgb(245, 195, 95)),
                                        );
                                    } else if let Some(saved_dev) = &self.config.audio_output_device
                                    {
                                        if self.active_audio_device_name.as_deref()
                                            != Some(saved_dev.as_str())
                                        {
                                            let active_txt = self
                                                .active_audio_device_name
                                                .as_deref()
                                                .unwrap_or("System Default");
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "Saved device unavailable; currently using: {}",
                                                    active_txt
                                                ))
                                                .size(11.0)
                                                .color(Color32::from_rgb(245, 195, 95)),
                                            );
                                        }
                                    }

                                    ui.add_space(4.0);
                                    let mut do_midi_refresh = false;

                                    ui.horizontal(|ui| {
                                        ui.add_sized(
                                            [125.0, 20.0],
                                            egui::Label::new("MIDI Input Device:"),
                                        );
                                        let current_name = self
                                            .selected_midi_port
                                            .and_then(|idx| self.midi_port_names.get(idx))
                                            .cloned()
                                            .unwrap_or_else(|| "None".to_string());

                                        egui::ComboBox::from_id_salt("cfg_midi_port_combo")
                                            .selected_text(current_name)
                                            .width(235.0)
                                            .show_ui(ui, |ui| {
                                                let ports = self.midi_port_names.clone();
                                                if ports.is_empty() {
                                                    ui.label("No MIDI inputs detected");
                                                } else {
                                                    for (idx, name) in ports.iter().enumerate() {
                                                        let sel = self.selected_midi_port
                                                            == Some(idx);
                                                        if ui
                                                            .selectable_label(sel, name)
                                                            .clicked()
                                                        {
                                                            self.connect_midi_port(idx);
                                                        }
                                                    }
                                                }
                                            });

                                        if ui.button("Refresh Ports").clicked() {
                                            do_midi_refresh = true;
                                        }
                                    });

                                    ui.add_space(2.0);
                                    if ui
                                        .checkbox(
                                            &mut self.config.allow_rabit_pipe,
                                            "Allow direct input from Rabit",
                                        )
                                        .on_hover_text(
                                            "Listen on \\\\.\\pipe\\rsynth-midi for direct MIDI input from Rabit without a virtual MIDI cable",
                                        )
                                        .changed()
                                    {
                                        config_dirty = true;
                                        self.shared.allow_rabit_pipe.store(
                                            self.config.allow_rabit_pipe,
                                            Ordering::Relaxed,
                                        );
                                        self.pipe_control.wake();
                                    }
                                    ui.horizontal(|ui| {
                                        ui.add_space(20.0);
                                        if ui
                                            .add_enabled(
                                                self.config.allow_rabit_pipe,
                                                egui::Checkbox::new(
                                                    &mut self.config.rabit_ignore_other_midi,
                                                    "Ignore other MIDI while connected to Rabit",
                                                ),
                                            )
                                            .on_hover_text(
                                                "When enabled (default), external MIDI hardware ports are muted while Rabit is connected; uncheck to mix both",
                                            )
                                            .changed()
                                        {
                                            config_dirty = true;
                                            self.shared.rabit_ignore_other_midi.store(
                                                self.config.rabit_ignore_other_midi,
                                                Ordering::Relaxed,
                                            );
                                        }
                                    });
                                    ui.add_space(2.0);

                                    ui.horizontal(|ui| {
                                        ui.add_sized(
                                            [125.0, 20.0],
                                            egui::Label::new("MIDI Output Device:"),
                                        );
                                        let current_out_name = self
                                            .config
                                            .midi_output_device
                                            .as_deref()
                                            .unwrap_or("System Default (MIDI Mapper)");

                                        let mut pending_midi_out: Option<Option<String>> = None;
                                        egui::ComboBox::from_id_salt("cfg_midi_out_port_combo")
                                            .selected_text(current_out_name)
                                            .width(235.0)
                                            .show_ui(ui, |ui| {
                                                let is_def =
                                                    self.config.midi_output_device.is_none();
                                                if ui
                                                    .selectable_label(
                                                        is_def,
                                                        "System Default (MIDI Mapper)",
                                                    )
                                                    .clicked()
                                                    && !is_def
                                                {
                                                    pending_midi_out = Some(None);
                                                }
                                                for dev_name in &self.midi_out_port_names {
                                                    let sel = self
                                                        .config
                                                        .midi_output_device
                                                        .as_deref()
                                                        == Some(dev_name.as_str());
                                                    if ui.selectable_label(sel, dev_name).clicked()
                                                        && !sel
                                                    {
                                                        pending_midi_out =
                                                            Some(Some(dev_name.clone()));
                                                    }
                                                }
                                            })
                                            .response
                                            .on_hover_text(
                                                "Destination MIDI output device used when the MIDI player's MIDI Out mode is enabled",
                                            );

                                        if ui.button("Refresh Ports").clicked() {
                                            do_midi_refresh = true;
                                        }

                                        if let Some(next_dev) = pending_midi_out {
                                            self.config.midi_output_device = next_dev.clone();
                                            config_dirty = true;
                                            let _ = self
                                                .midi_out_tx
                                                .send(MidiOutCmd::SetDevice(next_dev));
                                        }
                                    });

                                    if do_midi_refresh {
                                        self.refresh_midi_ports(false);
                                    }

                                    if let Ok(err_guard) = self.shared.midi_out_error.lock() {
                                        if let Some(err) = err_guard.as_deref() {
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "MIDI output error: {}",
                                                    err
                                                ))
                                                .size(11.0)
                                                .color(Color32::from_rgb(240, 120, 110)),
                                            );
                                        }
                                    }

                                    ui.add_space(4.0);
                                    if ui
                                        .checkbox(
                                            &mut self.config.save_midi_input_while_recording,
                                            "Save MIDI input while recording",
                                        )
                                        .on_hover_text(
                                            "When recording WAV from an external MIDI input device, also save the captured MIDI events as a .mid file next to the saved WAV (does not apply when playing a local MIDI file)",
                                        )
                                        .changed()
                                    {
                                        config_dirty = true;
                                        self.shared.save_midi_input_while_recording.store(
                                            self.config.save_midi_input_while_recording,
                                            Ordering::Relaxed,
                                        );
                                    }

                                    ui.separator();

                                    ui.heading("Soundfont");
                                    ui.horizontal(|ui| {
                                        if ui
                                            .button("Load built-in GeneralUser GS")
                                            .on_hover_text(
                                                "Load the embedded GeneralUser GS SoundFont as the Global SoundFont",
                                            )
                                            .clicked()
                                        {
                                            self.load_embedded_generaluser_global();
                                        }
                                        ui.add_space(6.0);
                                        if ui
                                            .checkbox(
                                                &mut self.config.always_load_generaluser_gs,
                                                "Always load GeneralUser GS when rSynth is opened",
                                            )
                                            .changed()
                                        {
                                            config_dirty = true;
                                        }
                                    });
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        let gain_tip = "Linear output gain (headroom) of the rsynth-sf engine (default: 0.40). Lower values prevent loud chords and multi-channel mixes from clipping or engaging limiters; higher values boost quiet SoundFonts.";
                                        ui.add_sized(
                                            [85.0, 20.0],
                                            egui::Label::new("Synth Gain:"),
                                        )
                                        .on_hover_text(gain_tip);
                                        if ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut self.config.synth_gain,
                                                    0.05..=2.0,
                                                )
                                                .fixed_decimals(2)
                                                .step_by(0.01),
                                            )
                                            .on_hover_text(gain_tip)
                                            .changed()
                                        {
                                            config_dirty = true;
                                            let _ = self
                                                .audio_tx
                                                .send(AudioCmd::SetSynthGain(self.config.synth_gain));
                                        }
                                        if ui
                                            .button("Reset")
                                            .on_hover_text("Reset Synth Gain to default (0.40)")
                                            .clicked()
                                        {
                                            self.config.synth_gain = SYNTH_GAIN;
                                            config_dirty = true;
                                            let _ = self
                                                .audio_tx
                                                .send(AudioCmd::SetSynthGain(SYNTH_GAIN));
                                        }
                                    });
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        let interp_tip = "Oscillator resampling algorithm used by rsynth-sf when transposing samples:\n\
                                            • Nearest Neighbor — sample-and-hold; gritty, retro aliasing (great for classic chiptune/tracker feel).\n\
                                            • Linear (2-point) — straight line between samples; lightweight and slightly softer.\n\
                                            • Cubic (4-point) — default; balanced clarity and low CPU.\n\
                                            • Windowed Sinc (7-point) — cleanest high-frequency response at a slight CPU cost.";
                                        ui.add_sized(
                                            [85.0, 20.0],
                                            egui::Label::new("Interpolation:"),
                                        )
                                        .on_hover_text(interp_tip);
                                        egui::ComboBox::from_id_salt("cfg_synth_interp_combo")
                                            .selected_text(self.config.synth_interpolation.label())
                                            .width(190.0)
                                            .show_ui(ui, |ui| {
                                                for mode in SynthInterpolation::ALL {
                                                    let sel =
                                                        self.config.synth_interpolation == mode;
                                                    if ui
                                                        .selectable_label(sel, mode.label())
                                                        .on_hover_text(mode.short_desc())
                                                        .clicked()
                                                    {
                                                        self.config.synth_interpolation = mode;
                                                        config_dirty = true;
                                                        let _ = self.audio_tx.send(
                                                            AudioCmd::SetInterpolation(
                                                                mode.to_rsynth(),
                                                            ),
                                                        );
                                                    }
                                                }
                                            })
                                            .response
                                            .on_hover_text(interp_tip);
                                        if ui
                                            .button("Reset")
                                            .on_hover_text(
                                                "Reset Interpolation to default (Cubic 4-point)",
                                            )
                                            .clicked()
                                        {
                                            self.config.synth_interpolation =
                                                SynthInterpolation::Point4;
                                            config_dirty = true;
                                            let _ = self.audio_tx.send(
                                                AudioCmd::SetInterpolation(
                                                    SynthInterpolation::Point4.to_rsynth(),
                                                ),
                                            );
                                        }
                                    });

                                    ui.separator();

                                    ui.heading("MIDI Handling");
                                    ui.horizontal(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut self.config.bypass_cc_remap_for_local_midi,
                                                "Bypass CC remap for local MIDI files",
                                            )
                                            .changed()
                                        {
                                            config_dirty = true;
                                            self.shared.bypass_cc_remap_local_midi.store(
                                                self.config.bypass_cc_remap_for_local_midi,
                                                Ordering::Relaxed,
                                            );
                                        }
                                        ui.add_space(12.0);
                                        if ui
                                            .button("State Reset")
                                            .on_hover_text(
                                                "Reset MIDI controller/effect state (Volume, Expression, Pan, Reverb, Chorus, Modulation, Sustain, Pitch Bend) to cold-open MIDI defaults without changing programs, banks, mixer strips, or VSTs",
                                            )
                                            .clicked()
                                        {
                                            let _ =
                                                self.audio_tx.send(AudioCmd::ResetMidiEngineState);
                                        }
                                    });

                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::DragValue::new(&mut self.cc_src_input)
                                                .range(0..=127)
                                                .prefix("In CC "),
                                        );
                                        ui.label("->");
                                        ui.add(
                                            egui::DragValue::new(&mut self.cc_dst_input)
                                                .range(0..=127)
                                                .prefix("Out CC "),
                                        );
                                        if ui.button("Apply Map").clicked() {
                                            let src = self.cc_src_input.min(127);
                                            let dst = self.cc_dst_input.min(127);
                                            self.shared.cc_map[src]
                                                .store(dst as u32, Ordering::Relaxed);
                                            if src == dst {
                                                self.config.cc_remaps.remove(&(src as u8));
                                            } else {
                                                self.config
                                                    .cc_remaps
                                                    .insert(src as u8, dst as u8);
                                            }
                                            config_dirty = true;
                                        }
                                        if ui.button("Reset Defaults").clicked() {
                                            for i in 0..128 {
                                                self.shared.cc_map[i]
                                                    .store(i as u32, Ordering::Relaxed);
                                            }
                                            self.config.cc_remaps.clear();
                                            config_dirty = true;
                                        }
                                    });

                                    ui.add_space(3.0);
                                    egui::ScrollArea::vertical()
                                        .id_salt("cfg_cc_map_scroll")
                                        .max_height(68.0)
                                        .show(ui, |ui| {
                                            for i in 0..128 {
                                                let mapped = self.shared.cc_map[i]
                                                    .load(Ordering::Relaxed)
                                                    as usize;
                                                if mapped != i {
                                                    ui.horizontal(|ui| {
                                                        ui.label(format!(
                                                            "CC {}  ->  CC {}",
                                                            i, mapped
                                                        ));
                                                        if ui.button("Clear").clicked() {
                                                            self.shared.cc_map[i]
                                                                .store(i as u32, Ordering::Relaxed);
                                                            self.config
                                                                .cc_remaps
                                                                .remove(&(i as u8));
                                                            config_dirty = true;
                                                        }
                                                    });
                                                }
                                            }
                                        });
                                }

                                ConfigTab::Display => {
                                    modern_section_header(
                                        ui,
                                        &pal,
                                        "Colors & Themes",
                                        Some("Themes save individually as .json files in %APPDATA%\\rSynth\\themes\\."),
                                    );

                                    let active_idx = self.active_theme_index();
                                    let active_name = self
                                        .themes
                                        .get(active_idx)
                                        .map(|t| t.name.clone())
                                        .unwrap_or_else(|| "Midnight Studio".to_string());
                                    let active_is_builtin = self
                                        .themes
                                        .get(active_idx)
                                        .map(|t| t.built_in)
                                        .unwrap_or(true);

                                    let mut theme_changed = false;
                                    let mut select_theme_name: Option<String> = None;
                                    let mut delete_active_theme = false;

                                    // Row 1: Theme selector + Open Folder + Delete Theme
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        ui.label(
                                            egui::RichText::new("Theme:")
                                                .size(11.5)
                                                .color(pal.text_muted),
                                        );
                                        egui::ComboBox::from_id_salt("rsynth_theme_selector")
                                            .selected_text(&active_name)
                                            .width(210.0)
                                            .show_ui(ui, |ui| {
                                                for t in &self.themes {
                                                    let label = if t.built_in {
                                                        format!("{} (Built-in)", t.name)
                                                    } else {
                                                        t.name.clone()
                                                    };
                                                    if ui
                                                        .selectable_label(
                                                            t.name == active_name,
                                                            label,
                                                        )
                                                        .clicked()
                                                    {
                                                        select_theme_name = Some(t.name.clone());
                                                    }
                                                }
                                            });

                                        if vector_folder_button(
                                            ui,
                                            &pal,
                                            &format!(
                                                "Open themes folder:\n{}",
                                                Theme::themes_dir().display()
                                            ),
                                        )
                                        .clicked()
                                        {
                                            open_folder_in_file_manager(&Theme::themes_dir());
                                        }

                                        ui.add_enabled_ui(!active_is_builtin, |ui| {
                                            if modern_secondary_button(
                                                ui,
                                                &pal,
                                                "Delete Theme",
                                                Vec2::new(96.0, 24.0),
                                            )
                                            .clicked()
                                            {
                                                delete_active_theme = true;
                                            }
                                        });
                                    });

                                    ui.add_space(4.0);

                                    // Row 2: New custom theme name + Create Custom Copy + Reload from disk
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        ui.add_sized(
                                            [258.0, 24.0],
                                            egui::TextEdit::singleline(&mut self.new_theme_name)
                                                .hint_text("New custom theme name..."),
                                        );
                                        if modern_primary_button(
                                            ui,
                                            &pal,
                                            "Create Custom Copy",
                                            Vec2::new(136.0, 24.0),
                                        )
                                        .clicked()
                                        {
                                            let raw_name = self.new_theme_name.trim().to_string();
                                            if raw_name.is_empty() {
                                                self.theme_status_notice =
                                                    Some("Enter a name for your custom theme.".to_string());
                                            } else if self
                                                .themes
                                                .iter()
                                                .any(|t| t.name.eq_ignore_ascii_case(&raw_name))
                                            {
                                                self.theme_status_notice = Some(format!(
                                                    "Theme '{}' already exists.",
                                                    raw_name
                                                ));
                                            } else {
                                                let base_colors = self.active_theme_colors();
                                                let custom = Theme {
                                                    name: raw_name.clone(),
                                                    built_in: false,
                                                    colors: base_colors,
                                                };
                                                match custom.save_theme_file() {
                                                    Ok(_) => {
                                                        self.themes.push(custom);
                                                        self.config.active_theme_name =
                                                            raw_name.clone();
                                                        self.new_theme_name.clear();
                                                        self.theme_status_notice = Some(format!(
                                                            "Saved custom theme '{}'.",
                                                            raw_name
                                                        ));
                                                        config_dirty = true;
                                                        theme_changed = true;
                                                    }
                                                    Err(err) => {
                                                        self.theme_status_notice = Some(err);
                                                    }
                                                }
                                            }
                                        }

                                        if modern_secondary_button(
                                            ui,
                                            &pal,
                                            "Reload",
                                            Vec2::new(62.0, 24.0),
                                        )
                                        .on_hover_text("Reload theme JSON files from disk")
                                        .clicked()
                                        {
                                            self.themes = Theme::load_themes_from_disk();
                                            self.theme_status_notice =
                                                Some("Reloaded themes from disk.".to_string());
                                            theme_changed = true;
                                        }
                                    });

                                    if let Some(msg) = &self.theme_status_notice {
                                        ui.add_space(2.0);
                                        ui.label(
                                            egui::RichText::new(msg)
                                                .size(10.5)
                                                .color(pal.accent_hover),
                                        );
                                    } else if active_is_builtin {
                                        ui.add_space(2.0);
                                        ui.label(
                                            egui::RichText::new(
                                                "Built-in theme: tweaks preview live — click Create Custom Copy to save as your own .json file.",
                                            )
                                            .size(10.5)
                                            .color(pal.text_muted),
                                        );
                                    }

                                    ui.add_space(8.0);

                                    // 2-Column Color Swatch Grid matching Rabit's Copy/Paste style
                                    let mut colors_edited = false;
                                    if let Some(theme) = self.themes.get_mut(active_idx) {
                                        ui.columns(2, |cols| {
                                            cols[0].vertical(|ui| {
                                                ui.label(
                                                    egui::RichText::new("Window Chrome")
                                                        .size(11.0)
                                                        .strong()
                                                        .color(pal.text_muted),
                                                );
                                                ui.add_space(2.0);
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Chrome Background",
                                                    &mut theme.colors.chrome_bg, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Chrome Surface",
                                                    &mut theme.colors.chrome_surface, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Chrome Border",
                                                    &mut theme.colors.chrome_border, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Chrome Text",
                                                    &mut theme.colors.chrome_text, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Accent / Selection",
                                                    &mut theme.colors.accent, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Workspace Backdrop",
                                                    &mut theme.colors.panel_bg, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "LCD Background",
                                                    &mut theme.colors.lcd_bg, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "LCD Text",
                                                    &mut theme.colors.lcd_text, 128.0,
                                                );
                                            });
                                            cols[1].vertical(|ui| {
                                                ui.label(
                                                    egui::RichText::new("Mixer Console & LEDs")
                                                        .size(11.0)
                                                        .strong()
                                                        .color(pal.text_muted),
                                                );
                                                ui.add_space(2.0);
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Console Background",
                                                    &mut theme.colors.console_bg, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Strip Surface",
                                                    &mut theme.colors.strip_bg, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Strip Border",
                                                    &mut theme.colors.strip_border, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Strip Text",
                                                    &mut theme.colors.strip_text, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Channel Header",
                                                    &mut theme.colors.ch_header_bg, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "VSTi Header",
                                                    &mut theme.colors.vsti_header_bg, 128.0,
                                                );
                                                colors_edited |= modern_color_row(
                                                    ui, ctx, &pal, "Active LED / Signal",
                                                    &mut theme.colors.led_active, 128.0,
                                                );
                                            });
                                        });

                                        if colors_edited {
                                            theme_changed = true;
                                            if !theme.built_in {
                                                match theme.save_theme_file() {
                                                    Ok(_) => {
                                                        self.theme_status_notice = Some(format!(
                                                            "Updated '{}'.",
                                                            theme.name
                                                        ));
                                                    }
                                                    Err(err) => {
                                                        self.theme_status_notice = Some(err);
                                                    }
                                                }
                                            }
                                        }
                                    }

                                    if let Some(new_name) = select_theme_name {
                                        self.config.active_theme_name = new_name;
                                        self.theme_status_notice = None;
                                        config_dirty = true;
                                        theme_changed = true;
                                    }

                                    if delete_active_theme && !active_is_builtin {
                                        let _ = Theme::delete_theme_file(&active_name);
                                        self.themes.retain(|t| t.name != active_name);
                                        self.config.active_theme_name = self
                                            .themes
                                            .first()
                                            .map(|t| t.name.clone())
                                            .unwrap_or_else(|| "Midnight Studio".to_string());
                                        self.theme_status_notice =
                                            Some(format!("Deleted theme '{}'.", active_name));
                                        config_dirty = true;
                                        theme_changed = true;
                                    }

                                    if theme_changed {
                                        self.apply_active_theme(ctx);
                                    }

                                    ui.add_space(10.0);
                                    modern_section_header(ui, &pal, "MIDI Visualizer LEDs", None);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new("Note LED Fade (ms):")
                                                .color(pal.text_muted),
                                        );
                                        if ui
                                            .add(
                                                egui::DragValue::new(&mut self.config.note_fade_ms)
                                                    .range(0..=1500)
                                                    .speed(5.0),
                                            )
                                            .on_hover_text(
                                                "Fade-out duration for triggered note LEDs in the MIDI tab (0 to 1500 ms)",
                                            )
                                            .changed()
                                        {
                                            config_dirty = true;
                                            self.shared.note_fade_ms.store(
                                                self.config.note_fade_ms,
                                                Ordering::Relaxed,
                                            );
                                        }
                                    });

                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new("Dim long notes after")
                                                .color(pal.text_muted),
                                        );
                                        if ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut self.config.note_dim_after_ms,
                                                )
                                                .range(0..=5000)
                                                .speed(10.0),
                                            )
                                            .on_hover_text(
                                                "Time a held note stays at full brightness before dimming (0 = disabled)",
                                            )
                                            .changed()
                                        {
                                            config_dirty = true;
                                            self.shared.note_dim_after_ms.store(
                                                self.config.note_dim_after_ms,
                                                Ordering::Relaxed,
                                            );
                                        }
                                        ui.label(
                                            egui::RichText::new("ms, by").color(pal.text_muted),
                                        );
                                        if ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut self.config.note_dim_percent,
                                                )
                                                .range(0..=100)
                                                .speed(1.0),
                                            )
                                            .on_hover_text(
                                                "How much held notes dim after the threshold (0% = no dimming, 100% = dim completely)",
                                            )
                                            .changed()
                                        {
                                            config_dirty = true;
                                            self.shared.note_dim_percent.store(
                                                self.config.note_dim_percent,
                                                Ordering::Relaxed,
                                            );
                                        }
                                        ui.label(egui::RichText::new("%").color(pal.text_muted));
                                    });

                                    ui.add_space(10.0);
                                    modern_section_header(ui, &pal, "Floating Windows", None);
                                    if ui
                                        .checkbox(
                                            &mut self.config.detach_tool_windows,
                                            "Detach FX racks & scratch pads into native OS windows",
                                        )
                                        .on_hover_text(
                                            "Opens Effects Racks and Channel Scratch Pads in native OS windows so they can be dragged outside the main rSynth window. Uses standard OS title bars and normal window layering so VST2 plugin GUIs remain accessible. Uncheck to keep them embedded inside the main window.",
                                        )
                                        .changed()
                                    {
                                        config_dirty = true;
                                    }
                                }
                                            } // match self.active_config_tab
                                        }); // ScrollArea
                                }); // Frame
                        },
                    );

                    // Crisp vertical hairline divider between settings & About panel
                    let (div_r, _) =
                        ui.allocate_exact_size(Vec2::new(1.0, total_h), egui::Sense::hover());
                    ui.painter().rect_filled(div_r, Rounding::ZERO, pal.border_subtle);

                    // RIGHT: Rabit-matched About Panel
                    egui::Frame::none()
                        .fill(pal.header_bg)
                        .inner_margin(egui::Margin::symmetric(18.0, 22.0))
                        .show(ui, |ui| {
                            ui.set_width((about_w - 36.0).max(160.0));
                            ui.set_min_height((total_h - 44.0).max(120.0));
                            ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                                ui.add_space(16.0);
                                let logo_resp = ui
                                    .add(
                                        egui::Image::new((
                                            logo_tex.id(),
                                            Vec2::new(124.0, 124.0),
                                        ))
                                        .sense(egui::Sense::click()),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text("https://roph.eu");
                                if logo_resp.clicked() {
                                    ctx.open_url(egui::OpenUrl::new_tab("https://roph.eu"));
                                }
                                ui.add_space(10.0);
                                let title_resp = ui
                                    .add(
                                        egui::Label::new(
                                            egui::RichText::new(format!("rSynth {}", APP_VERSION))
                                                .size(18.0)
                                                .strong()
                                                .color(pal.text),
                                        )
                                        .sense(egui::Sense::click()),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text("https://roph.eu");
                                if title_resp.clicked() {
                                    ctx.open_url(egui::OpenUrl::new_tab("https://roph.eu"));
                                }
                                ui.add_space(10.0);
                                ui.label(
                                    egui::RichText::new(
                                        "A 16-bus SoundFont (.sf2/.sf3) workstation, MIDI player, and hardware-style mixing console with per-channel DSP, VST2 hosting, and SoundFont inspection.",
                                    )
                                    .size(11.5)
                                    .color(pal.text_muted),
                                );
                                ui.add_space(10.0);
                                ui.label(
                                    egui::RichText::new(
                                        "Made in homage to VSampler and Vanbasco.",
                                    )
                                    .size(11.5)
                                    .color(pal.text),
                                );
                                ui.add_space(12.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.label(
                                        egui::RichText::new("TabIt support thanks to ")
                                            .size(11.0)
                                            .color(pal.text_muted),
                                    );
                                    ui.hyperlink_to(
                                        egui::RichText::new("Brenton Bostick")
                                            .size(11.0)
                                            .color(pal.accent_hover),
                                        "https://github.com/bostick/tabit-file-format",
                                    );
                                    ui.label(
                                        egui::RichText::new("'s research.")
                                            .size(11.0)
                                            .color(pal.text_muted),
                                    );
                                });
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.label(
                                        egui::RichText::new("Embedded SoundFont: ")
                                            .size(11.0)
                                            .color(pal.text_muted),
                                    );
                                    ui.hyperlink_to(
                                        egui::RichText::new("GeneralUser GS")
                                            .size(11.0)
                                            .color(pal.accent_hover),
                                        "https://www.schristiancollins.com/generaluser",
                                    );
                                    ui.label(
                                        egui::RichText::new(".")
                                            .size(11.0)
                                            .color(pal.text_muted),
                                    );
                                });
                                ui.add_space(10.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.label(
                                        egui::RichText::new(
                                            "Get new versions, source code and help at ",
                                        )
                                        .size(11.0)
                                        .color(pal.text_muted),
                                    );
                                    ui.hyperlink_to(
                                        egui::RichText::new("Github")
                                            .size(11.0)
                                            .color(pal.accent_hover),
                                        "https://github.com/Roph/rSynth",
                                    );
                                });
                                ui.with_layout(
                                    egui::Layout::bottom_up(egui::Align::Center),
                                    |ui| {
                                        ui.add_space(2.0);
                                        ui.label(
                                            egui::RichText::new(
                                                "Written with Gemini, in Rust, using rsynth-sf (pure-Rust SoundFont 2/3).",
                                            )
                                            .size(10.5)
                                            .italics()
                                            .color(pal.text_muted),
                                        );
                                    },
                                );
                            });
                        });
                });

                if config_dirty {
                    self.config.save();
                }
            });
    }

    // ========================================================================
    // STARTUP / EXIT / CONFIRMATION MODAL POPUPS
    // ========================================================================
    pub(crate) fn render_modal_popups(&mut self, ctx: &egui::Context) {
        let pal = self.active_palette();
        // DEBUG LOG CONSOLE WINDOW
        if self.shared.debug.is_enabled() && self.show_debug_window {
            let mut open = true;
            egui::Window::new("rSynth Debug Log (rSynth Debug.log)")
                .open(&mut open)
                .default_width(680.0)
                .default_height(260.0)
                .resizable(true)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if modern_secondary_button(ui, &pal, "Clear Log", Vec2::new(72.0, 22.0))
                            .clicked()
                        {
                            self.shared.debug.clear();
                        }
                        if modern_secondary_button(ui, &pal, "Copy All", Vec2::new(72.0, 22.0))
                            .clicked()
                        {
                            let txt = self.shared.debug.snapshot_lines().join("\n");
                            ctx.copy_text(txt);
                        }
                        ui.label(
                            egui::RichText::new(
                                "Logs MIDI Note-On, zone-safe velocity scaling, SoundFont attenuation, and render peaks.",
                            )
                            .size(11.0)
                            .color(pal.text_muted),
                        );
                    });
                    ui.separator();
                    let lines = self.shared.debug.snapshot_lines();
                    egui::ScrollArea::vertical()
                        .id_salt("debug_log_scroll")
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for line in &lines {
                                ui.label(
                                    egui::RichText::new(line)
                                        .monospace()
                                        .size(10.5)
                                        .color(pal.led_active),
                                );
                            }
                        });
                });
            if !open {
                self.show_debug_window = false;
            }
        }
        let _ = Stroke::NONE;

        // Startup Prompt when "debug": true was manually enabled in rSynth Config.json
        if self.prompt_debug_enabled {
            egui::Window::new("Debug Logging Enabled")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_max_width(400.0);
                    ui.label(
                        "Debug logging is currently enabled in rSynth Config.json and will remain active for this session.",
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "Log output: {}",
                            AppConfig::debug_log_path().display()
                        ))
                        .size(11.0)
                        .color(Color32::from_rgb(170, 182, 200)),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Disable for Next Launch").clicked() {
                            self.config.debug = false;
                            self.config.save();
                            self.prompt_debug_enabled = false;
                        }
                        if ui.button("Keep Enabled").clicked() {
                            self.prompt_debug_enabled = false;
                        }
                    });
                });
        }

        // Crash / Unclean Shutdown Auto-Save Recovery Prompt
        if let Some(auto_data) = self.prompt_restore_autosave.clone() {
            egui::Window::new("Recover Auto-Saved Session?")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(
                        "rSynth did not close cleanly last time, and an auto-saved session was found.",
                    );
                    if let Some(name) = &auto_data.source_session_name {
                        ui.label(
                            egui::RichText::new(format!("Active Session: {}", name))
                                .strong()
                                .color(Color32::from_rgb(130, 225, 245)),
                        );
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Restore from Auto-Save").clicked() {
                            self.prompt_restore_autosave = None;
                            self.restore_from_autosave(auto_data);
                        }
                        if ui.button("Discard & Start Fresh").clicked() {
                            self.prompt_restore_autosave = None;
                            self.clear_autosave_dirty_flag();
                        }
                    });
                });
        }

        if let Some(last_path) = self.prompt_resume_last_session.clone() {
            let fname = last_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Last Session")
                .to_string();
            egui::Window::new("Resume Previous Session?")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Would you like to reload your last active session '{}'?",
                        fname
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Load Last Session").clicked() {
                            self.prompt_resume_last_session = None;
                            self.load_session_from_path(last_path);
                        }
                        if ui.button("Start Fresh").clicked() {
                            self.prompt_resume_last_session = None;
                        }
                    });
                });
        }

        if self.prompt_missing_midi_output && self.has_midi_playback_output() {
            self.prompt_missing_midi_output = false;
            self.resume_play_after_output_prompt = false;
        }

        if self.prompt_missing_midi_output {
            egui::Window::new("No Sound Output Selected")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_max_width(450.0);
                    ui.label(
                        "No Global SoundFont (.sf2/.sf3) is loaded and MIDI Out is currently disabled.",
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Load a Global SoundFont (.sf2/.sf3) to synthesize audio, or enable MIDI Out to play through the system's default MIDI device.",
                        )
                        .size(11.5)
                        .color(Color32::from_rgb(190, 200, 215)),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Load SoundFont (.sf2/.sf3)...").clicked() {
                            self.prompt_missing_midi_output = false;
                            self.pending_file_dialog = Some(PendingFileDialog::LoadGlobalSf2);
                        }
                        if ui.button("Load GeneralUser GS").clicked() {
                            self.prompt_missing_midi_output = false;
                            self.load_embedded_generaluser_global();
                            if self.resume_play_after_output_prompt
                                && self.midi_loaded_song.is_some()
                            {
                                let _ = self.audio_tx.send(AudioCmd::MidiPlay);
                            }
                            self.resume_play_after_output_prompt = false;
                        }
                        if ui.button("Enable MIDI Out").clicked() {
                            self.prompt_missing_midi_output = false;
                            self.shared.midi_out_enabled.store(true, Ordering::Relaxed);
                            let _ = self.audio_tx.send(AudioCmd::SetMidiOutEnabled(true));
                            if self.resume_play_after_output_prompt
                                && self.midi_loaded_song.is_some()
                            {
                                let _ = self.audio_tx.send(AudioCmd::MidiPlay);
                            }
                            self.resume_play_after_output_prompt = false;
                        }
                        if ui.button("Cancel").clicked() {
                            self.prompt_missing_midi_output = false;
                            self.resume_play_after_output_prompt = false;
                        }
                    });
                });
        }

        if self.prompt_first_run_generaluser
            && self.prompt_restore_autosave.is_none()
            && !self.prompt_debug_enabled
        {
            egui::Window::new("Welcome to rSynth")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_max_width(440.0);
                    ui.label(
                        "Welcome to rSynth! Would you like to load the built-in Kazenone demo session (with GeneralUser GS and an example song) and start playback right away?",
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "You can reload the demo session anytime from Config -> General, or load GeneralUser GS by right-clicking the Load .SF2/3 button.",
                        )
                        .size(11.0)
                        .color(Color32::from_rgb(175, 185, 200)),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Load Demo Session").clicked() {
                            self.prompt_first_run_generaluser = false;
                            self.config.firstrun = true;
                            self.config.save();
                            self.load_default_demo_session();
                        }
                        if ui.button("Load GeneralUser Only").clicked() {
                            self.prompt_first_run_generaluser = false;
                            self.config.firstrun = true;
                            self.config.save();
                            self.load_embedded_generaluser_global();
                        }
                        if ui.button("Start Blank").clicked() {
                            self.prompt_first_run_generaluser = false;
                            self.config.firstrun = true;
                            self.config.save();
                        }
                    });
                });
        }

        if self.prompt_unsaved_demo {
            let s_name = self
                .session_name
                .as_deref()
                .unwrap_or("Active Session")
                .to_string();
            egui::Window::new("Unsaved Session Changes")
                .id(egui::Id::new("unsaved_demo_modal"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Session '{}' has been modified since it was last saved.",
                        s_name
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save & Load Demo").clicked() {
                            if let Some(p) = self.session_path.clone() {
                                self.save_session_to_path(p);
                            }
                            self.prompt_unsaved_demo = false;
                            self.active_tab = ActiveTab::Mixer;
                            self.load_default_demo_session();
                        }
                        if ui.button("Load Demo Without Saving").clicked() {
                            self.prompt_unsaved_demo = false;
                            self.active_tab = ActiveTab::Mixer;
                            self.load_default_demo_session();
                        }
                        if ui.button("Cancel").clicked() {
                            self.prompt_unsaved_demo = false;
                        }
                    });
                });
        }

        if self.prompt_reset_all {
            let reload_gu = self.config.always_load_generaluser_gs;
            let sf_note = if reload_gu {
                "Your global SoundFont will be reset to the built-in GeneralUser GS (per your Audio config)."
            } else {
                "Your global SoundFont will be unloaded."
            };
            egui::Window::new("Reset Mixer & Session?")
                .id(egui::Id::new("reset_all_modal"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_max_width(420.0);
                    ui.label(
                        "This will reset all 16 channels, Master controls, reverb, EQ, and limiter settings back to their default state.",
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "All loaded channel and Master VST plugins will be unloaded, custom per-channel SoundFonts and locks will be cleared, MIDI playback will stop, and {}",
                            sf_note
                        ))
                        .size(11.5)
                        .color(Color32::from_rgb(205, 195, 195)),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if modern_danger_button(ui, &pal, "Reset Everything", Vec2::new(118.0, 24.0))
                            .clicked()
                        {
                            self.prompt_reset_all = false;
                            self.reset_all_to_defaults();
                        }
                        if ui.button("Cancel").clicked() {
                            self.prompt_reset_all = false;
                        }
                    });
                });
        }

        if self.prompt_unsaved_exit {
            let s_name = self
                .session_name
                .as_deref()
                .unwrap_or("Active Session")
                .to_string();
            egui::Window::new("Unsaved Session Changes")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Session '{}' has been modified since it was last saved.",
                        s_name
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save & Exit").clicked() {
                            if let Some(p) = self.session_path.clone() {
                                self.save_session_to_path(p);
                            }
                            self.prompt_unsaved_exit = false;
                            self.allow_close_now = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.button("Exit Without Saving").clicked() {
                            self.prompt_unsaved_exit = false;
                            self.allow_close_now = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.button("Cancel").clicked() {
                            self.prompt_unsaved_exit = false;
                        }
                    });
                });
        }
    }
}
