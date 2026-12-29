#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio_io;
mod config;
mod dsp;
mod midi_engine;
mod pipe;
mod session;
mod tbt;
mod theme;
mod ui;
mod vst;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crossbeam_channel::{unbounded, Receiver, Sender};
use eframe::egui;
use midir::{Ignore, MidiInput, MidiInputConnection};
use rsynth_sf::{parse_soundfont_with_progress, SoundFont};

use crate::audio_io::{
    build_and_start_audio_stream, enumerate_audio_output_devices, is_asio_available,
};
use crate::config::*;
use crate::dsp::{ChannelExtraFx, StereoGraphicEq12, StereoReverb};
use crate::midi_engine::{
    enumerate_midi_output_devices, parse_standard_midi_file, spawn_midi_out_worker, AudioCmd,
    AudioThreadDsp, LoadedMidiSong, MidiOutCmd, RepeatMode, Sf2Catalog,
};
use crate::pipe::{
    acquire_single_instance_or_forward, spawn_rabit_pipe_server, PipeControl, SingleInstanceMsg,
};
use crate::session::{
    parse_vsampler_reverb_vfxb, AutosaveFileData, ChorusPresetData, CompressorPresetData,
    DistortionPresetData, EqPresetData, FlangerPresetData, FourTapDelayPresetData,
    MixerSessionData, PhaserPresetData, ReverbPresetData, SimpleDelayPresetData, VstPresetFileData,
};
use crate::theme::{apply_theme_to_egui, Theme, ThemeColors, ThemePalette};
use crate::ui::dnd::UiDropZones;
use crate::vst::{verify_static_vst2_dll, TrackVstSlot, VstCapturedState, VstGuiManager};

// ============================================================================
// ASYNC SOUNDFONT LOADING
// ============================================================================
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SfLoadTarget {
    Global,
    Channel(usize),
    Explorer,
}

#[derive(Clone)]
pub(crate) enum SfLoadSource {
    Path(PathBuf),
    EmbeddedGeneralUser,
}

pub(crate) struct SfLoadProgress {
    pub(crate) done: AtomicUsize,
    pub(crate) total: AtomicUsize,
}

pub(crate) struct SfLoadResult {
    pub(crate) request_id: u64,
    pub(crate) target: SfLoadTarget,
    pub(crate) path: PathBuf,
    pub(crate) is_embedded: bool,
    pub(crate) result: Result<(Arc<SoundFont>, Sf2Catalog), String>,
}

// ============================================================================
// MAIN APPLICATION STATE
// ============================================================================
pub(crate) struct RophSynthApp {
    pub(crate) shared: Arc<SharedMixerState>,
    pub(crate) audio_tx: Sender<AudioCmd>,
    pub(crate) sample_rate: f32,

    // Must be declared before `dsp` and `_audio_stream` so plugin editors drop
    // before `PluginInstance` / `AEffect` on exit or panic unwind.
    pub(crate) vst_gui_manager: VstGuiManager,
    pub(crate) dsp: Arc<Mutex<AudioThreadDsp>>,
    pub(crate) _audio_stream: Option<cpal::Stream>,
    pub(crate) asio_available: bool,
    pub(crate) active_audio_is_asio: bool,
    pub(crate) audio_output_devices: Vec<String>,
    pub(crate) active_audio_device_name: Option<String>,
    pub(crate) audio_device_error: Option<String>,
    pub(crate) midi_out_tx: Sender<MidiOutCmd>,
    pub(crate) midi_out_port_names: Vec<String>,

    pub(crate) midi_port_names: Vec<String>,
    pub(crate) selected_midi_port: Option<usize>,
    pub(crate) _midi_conn: Option<MidiInputConnection<()>>,
    pub(crate) midi_tx: Sender<IncomingMidiEvent>,
    pub(crate) pipe_control: PipeControl,
    pub(crate) single_instance_rx: Receiver<SingleInstanceMsg>,

    pub(crate) active_tab: ActiveTab,
    pub(crate) embedded_sf_cache: Option<Arc<SoundFont>>,
    pub(crate) global_sf2: Option<Arc<SoundFont>>,
    pub(crate) global_sf2_path: Option<PathBuf>,
    pub(crate) global_sf2_catalog: Sf2Catalog,

    pub(crate) channel_custom_sf2: [Option<Arc<SoundFont>>; NUM_CHANNELS],
    pub(crate) channel_custom_sf2_path: [Option<PathBuf>; NUM_CHANNELS],
    pub(crate) channel_custom_catalog: [Option<Sf2Catalog>; NUM_CHANNELS],
    pub(crate) channel_locked_preset: [Option<(u16, u8)>; NUM_CHANNELS],

    pub(crate) sf_load_tx: Sender<SfLoadResult>,
    pub(crate) sf_load_rx: Receiver<SfLoadResult>,
    pub(crate) sf_next_request_id: u64,
    pub(crate) sf_active_global_req: Option<u64>,
    pub(crate) sf_active_channel_req: [Option<u64>; NUM_CHANNELS],
    pub(crate) sf_active_explorer_req: Option<u64>,
    pub(crate) sf_active_loads: Vec<(u64, Arc<SfLoadProgress>, String)>,
    pub(crate) pending_session_snapshot: bool,

    pub(crate) explorer_sf2: Option<Arc<SoundFont>>,
    pub(crate) explorer_sf2_path: Option<PathBuf>,
    pub(crate) explorer_catalog: Sf2Catalog,
    pub(crate) explorer_selected_bank: u16,
    pub(crate) explorer_selected_patch: u8,
    pub(crate) explorer_scroll_to_selected_frames: u8,
    pub(crate) explorer_scroll_piano_center: bool,
    pub(crate) explorer_held_key: Option<i32>,
    pub(crate) sf2_search_open: bool,
    pub(crate) sf2_search_query: String,
    pub(crate) sf2_search_focus_next: bool,
    pub(crate) sf2_search_match_idx: usize,

    // MIDI File Player & Playlist State
    pub(crate) midi_playlist: Vec<PathBuf>,
    pub(crate) midi_selected_idx: Option<usize>,
    pub(crate) midi_loaded_song: Option<Arc<LoadedMidiSong>>,
    pub(crate) midi_autoplay: bool,
    pub(crate) midi_shuffle: bool,
    pub(crate) midi_repeat_mode: RepeatMode,
    pub(crate) last_observed_song_finish_count: u32,
    pub(crate) shuffle_rng_state: u64,

    pub(crate) next_vst_id: u64,
    pub(crate) channel_vsti_ui: [Option<UiVstInfo>; NUM_CHANNELS],
    pub(crate) channel_vst_ui: [Vec<UiVstInfo>; NUM_CHANNELS],
    pub(crate) master_vst_ui: Vec<UiVstInfo>,
    pub(crate) pending_vfxb_import: Option<(usize, String, Vec<(String, ReverbPresetData)>)>,

    pub(crate) open_fx_drawer_ch: Option<usize>,
    pub(crate) fx_drawer_tab: usize,
    pub(crate) channel_scratchpads: [String; NUM_CHANNELS],
    pub(crate) open_scratchpad_ch: [bool; NUM_CHANNELS],
    pub(crate) show_master_fx_drawer: bool,
    pub(crate) pending_file_dialog: Option<PendingFileDialog>,
    pub(crate) active_config_tab: ConfigTab,
    pub(crate) themes: Vec<Theme>,
    pub(crate) new_theme_name: String,
    pub(crate) theme_status_notice: Option<String>,
    pub(crate) show_debug_window: bool,
    pub(crate) about_logo_texture: Option<egui::TextureHandle>,
    pub(crate) cc_src_input: usize,
    pub(crate) cc_dst_input: usize,
    pub(crate) active_temp_rec_path: Option<PathBuf>,

    pub(crate) config: AppConfig,
    pub(crate) last_autosave_tick: Instant,
    pub(crate) session_path: Option<PathBuf>,
    pub(crate) session_name: Option<String>,
    pub(crate) last_window_title: String,
    pub(crate) saved_session_snapshot: Option<String>,
    pub(crate) prompt_restore_autosave: Option<AutosaveFileData>,
    pub(crate) prompt_resume_last_session: Option<PathBuf>,
    pub(crate) prompt_unsaved_exit: bool,
    pub(crate) prompt_unsaved_demo: bool,
    pub(crate) prompt_reset_all: bool,
    pub(crate) prompt_missing_midi_output: bool,
    pub(crate) prompt_debug_enabled: bool,
    pub(crate) prompt_first_run_generaluser: bool,
    pub(crate) resume_play_after_output_prompt: bool,
    pub(crate) allow_close_now: bool,

    pub(crate) drop_zones: UiDropZones,
    pub(crate) dll_vst_verify_cache: HashMap<PathBuf, bool>,

    pub(crate) telemetry: ProcessTelemetry,
}

impl RophSynthApp {
    pub(crate) fn new(single_instance_rx: Receiver<SingleInstanceMsg>) -> Result<Self, String> {
        let config = AppConfig::load();
        let shared = Arc::new(SharedMixerState::new(&config));
        let (audio_tx, audio_rx) = unbounded::<AudioCmd>();
        let (midi_tx, midi_rx) = unbounded::<IncomingMidiEvent>();
        let (sf_load_tx, sf_load_rx) = unbounded::<SfLoadResult>();
        let midi_out_tx = spawn_midi_out_worker(Arc::clone(&shared));
        if config.midi_output_device.is_some() {
            let _ = midi_out_tx.send(MidiOutCmd::SetDevice(config.midi_output_device.clone()));
        }

        let initial_sr = 44100.0_f32;
        let dsp = Arc::new(Mutex::new(AudioThreadDsp {
            sample_rate: initial_sr,
            audio_rx,
            midi_rx,
            midi_out_tx: midi_out_tx.clone(),
            midi_out_enabled: false,
            global_sf2: None,
            custom_sf2: std::array::from_fn(|_| None),
            locked_preset: [None; NUM_CHANNELS],
            synths: std::array::from_fn(|_| None),
            audition_sf2: None,
            audition_bank: 0,
            audition_patch: 0,
            audition_synth: None,
            bank_msb: [0; NUM_CHANNELS],
            bank_lsb: [0; NUM_CHANNELS],
            program: [0; NUM_CHANNELS],
            cc7_val: [100; NUM_CHANNELS],
            cc11_val: [127; NUM_CHANNELS],
            synth_gain: config.synth_gain.clamp(0.05, 2.0),
            synth_interpolation: config.synth_interpolation.to_rsynth(),
            active_notes: [[false; 128]; NUM_CHANNELS],
            rabit_active_notes: [[false; 128]; NUM_CHANNELS],
            audition_notes: [false; 128],
            debug_watch_ch: None,
            reverbs: std::array::from_fn(|_| StereoReverb::new(initial_sr)),
            eqs: std::array::from_fn(|_| StereoGraphicEq12::new(initial_sr)),
            extra_fx: std::array::from_fn(|_| ChannelExtraFx::new(initial_sr)),
            channel_vsti: std::array::from_fn(|_| None),
            channel_vsts: std::array::from_fn(|_| Vec::new()),
            master_vsts: Vec::new(),
            wav_writer: None,
            active_rec_path: None,
            rec_saw_local_midi: false,
            rec_sample_cursor: 0,
            rec_sample_rate: initial_sr,
            rec_events: Vec::with_capacity(131_072),
            ch_l: vec![0.0; 4096],
            ch_r: vec![0.0; 4096],
            aud_l: vec![0.0; 4096],
            aud_r: vec![0.0; 4096],
            mix_l: vec![0.0; 4096],
            mix_r: vec![0.0; 4096],
            out_scratch: vec![0.0; 8192],
            stream_fade_in_rem: 0,
            stream_fade_in_total: 0,
            live_channel_state_backup: None,

            midi_song: None,
            midi_event_cursor: 0,
            midi_playhead_sec: 0.0,
            midi_playing: false,
            midi_paused: false,
            midi_active_us_per_qn: 500_000,
        }));

        let asio_available = is_asio_available();
        let mut active_audio_is_asio = config.use_asio && asio_available;
        let mut startup_audio_error: Option<String> = None;

        let (stream, sample_rate, actual_audio_name) = match build_and_start_audio_stream(
            active_audio_is_asio,
            config.audio_output_device.as_deref(),
            config.audio_buffer_size,
            &dsp,
            &shared,
        ) {
            Ok(res) => res,
            Err(first_err) => {
                if config.audio_output_device.is_some() {
                    match build_and_start_audio_stream(
                        active_audio_is_asio,
                        None,
                        config.audio_buffer_size,
                        &dsp,
                        &shared,
                    ) {
                        Ok(res) => res,
                        Err(second_err) if active_audio_is_asio => {
                            active_audio_is_asio = false;
                            startup_audio_error = Some(second_err);
                            build_and_start_audio_stream(false, None, None, &dsp, &shared)?
                        }
                        Err(e) => return Err(e),
                    }
                } else if active_audio_is_asio {
                    active_audio_is_asio = false;
                    startup_audio_error = Some(first_err);
                    build_and_start_audio_stream(false, None, None, &dsp, &shared)?
                } else {
                    return Err(first_err);
                }
            }
        };

        let audio_output_devices = enumerate_audio_output_devices(config.use_asio && asio_available);

        let mut prompt_restore_autosave: Option<AutosaveFileData> = None;
        let autosave_p = AppConfig::autosave_path();
        if autosave_p.exists() {
            if let Ok(txt) = fs::read_to_string(&autosave_p) {
                if let Ok(auto_data) = serde_json::from_str::<AutosaveFileData>(&txt) {
                    if auto_data.dirty {
                        prompt_restore_autosave = Some(auto_data);
                    }
                }
            }
        }

        let prompt_resume_last_session = if prompt_restore_autosave.is_none() {
            config
                .last_session_path
                .as_ref()
                .map(PathBuf::from)
                .filter(|p| p.exists())
        } else {
            None
        };

        let debug_initial = config.debug;
        let pipe_control = spawn_rabit_pipe_server(
            Arc::clone(&shared),
            midi_tx.clone(),
            audio_tx.clone(),
        );
        let mut app = Self {
            shared,
            audio_tx,
            sample_rate,
            dsp,
            _audio_stream: Some(stream),
            asio_available,
            active_audio_is_asio,
            audio_output_devices,
            active_audio_device_name: Some(actual_audio_name),
            audio_device_error: startup_audio_error,
            midi_out_tx,
            midi_out_port_names: enumerate_midi_output_devices(),
            midi_port_names: Vec::new(),
            selected_midi_port: None,
            _midi_conn: None,
            midi_tx,
            pipe_control,
            active_tab: ActiveTab::Mixer,
            embedded_sf_cache: None,
            global_sf2: None,
            global_sf2_path: None,
            global_sf2_catalog: Sf2Catalog::default(),
            channel_custom_sf2: std::array::from_fn(|_| None),
            channel_custom_sf2_path: std::array::from_fn(|_| None),
            channel_custom_catalog: std::array::from_fn(|_| None),
            channel_locked_preset: [None; NUM_CHANNELS],
            sf_load_tx,
            sf_load_rx,
            single_instance_rx,
            sf_next_request_id: 1,
            sf_active_global_req: None,
            sf_active_channel_req: [None; NUM_CHANNELS],
            sf_active_explorer_req: None,
            sf_active_loads: Vec::new(),
            pending_session_snapshot: false,
            explorer_sf2: None,
            explorer_sf2_path: None,
            explorer_catalog: Sf2Catalog::default(),
            explorer_selected_bank: 0,
            explorer_selected_patch: 0,
            explorer_scroll_to_selected_frames: 0,
            explorer_scroll_piano_center: true,
            explorer_held_key: None,
            sf2_search_open: false,
            sf2_search_query: String::new(),
            sf2_search_focus_next: false,
            sf2_search_match_idx: 0,
            midi_playlist: Vec::new(),
            midi_selected_idx: None,
            midi_loaded_song: None,
            midi_autoplay: true,
            midi_shuffle: false,
            midi_repeat_mode: RepeatMode::All,
            last_observed_song_finish_count: 0,
            shuffle_rng_state: 0x5EED_CAFE_BABE_1234,
            next_vst_id: 1,
            channel_vsti_ui: std::array::from_fn(|_| None),
            channel_vst_ui: std::array::from_fn(|_| Vec::new()),
            master_vst_ui: Vec::new(),
            pending_vfxb_import: None,
            vst_gui_manager: VstGuiManager::new(),
            open_fx_drawer_ch: None,
            fx_drawer_tab: 0,
            channel_scratchpads: std::array::from_fn(|_| String::new()),
            open_scratchpad_ch: [false; NUM_CHANNELS],
            show_master_fx_drawer: false,
            pending_file_dialog: None,
            active_config_tab: ConfigTab::General,
            themes: {
                let mut loaded = Theme::load_themes_from_disk();
                if loaded.is_empty() {
                    loaded.push(Theme::midnight_studio());
                }
                loaded
            },
            new_theme_name: String::new(),
            theme_status_notice: None,
            show_debug_window: debug_initial,
            about_logo_texture: None,
            cc_src_input: 91,
            cc_dst_input: 7,
            active_temp_rec_path: None,
            config,
            last_autosave_tick: Instant::now(),
            session_path: None,
            session_name: None,
            last_window_title: String::new(),
            saved_session_snapshot: None,
            prompt_restore_autosave,
            prompt_resume_last_session,
            prompt_unsaved_exit: false,
            prompt_unsaved_demo: false,
            prompt_reset_all: false,
            prompt_missing_midi_output: false,
            prompt_debug_enabled: debug_initial,
            prompt_first_run_generaluser: false,
            resume_play_after_output_prompt: false,
            allow_close_now: false,
            drop_zones: UiDropZones::default(),
            dll_vst_verify_cache: HashMap::new(),
            telemetry: ProcessTelemetry::new(),
        };

        app.refresh_midi_ports(true);

        // Handle command-line file arguments ("Open with -> rSynth")
        let cli_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
        let (handled_cli_file, cli_loaded_sf2_or_session) =
            app.open_paths_from_cli(cli_paths, true);
        if handled_cli_file {
            app.prompt_resume_last_session = None;
        }

        if !app.config.firstrun {
            if app.config.always_load_generaluser_gs || cli_loaded_sf2_or_session {
                app.config.firstrun = true;
                app.config.save();
            } else {
                app.prompt_first_run_generaluser = true;
            }
        }

        Ok(app)
    }

    pub(crate) fn refresh_audio_devices(&mut self) {
        self.asio_available = is_asio_available();
        self.audio_output_devices =
            enumerate_audio_output_devices(self.config.use_asio && self.asio_available);
    }

    pub(crate) fn switch_audio_output_config(
        &mut self,
        use_asio: bool,
        target_name: Option<String>,
        buffer_size: Option<u32>,
    ) {
        let prev_use_asio = self.active_audio_is_asio;
        let prev_device = self.config.audio_output_device.clone();
        let prev_buffer = self.config.audio_buffer_size;

        // Drop the active CPAL stream first so the audio thread shuts down cleanly
        let _ = self._audio_stream.take();
        self.explorer_held_key = None;

        match build_and_start_audio_stream(
            use_asio,
            target_name.as_deref(),
            buffer_size,
            &self.dsp,
            &self.shared,
        ) {
            Ok((stream, sr, actual_name)) => {
                self._audio_stream = Some(stream);
                self.sample_rate = sr;
                self.active_audio_device_name = Some(actual_name);
                self.active_audio_is_asio = use_asio;
                self.audio_device_error = None;
                self.config.use_asio = use_asio;
                self.config.audio_output_device = target_name;
                self.config.audio_buffer_size = buffer_size;
                self.audio_output_devices = enumerate_audio_output_devices(use_asio);
                self.config.save();
            }
            Err(err_msg) => {
                self.audio_device_error = Some(err_msg);
                // Restore previous working audio stream (or Windows default fallback)
                if let Ok((stream, sr, actual_name)) = build_and_start_audio_stream(
                    prev_use_asio,
                    prev_device.as_deref(),
                    prev_buffer,
                    &self.dsp,
                    &self.shared,
                ) {
                    self._audio_stream = Some(stream);
                    self.sample_rate = sr;
                    self.active_audio_device_name = Some(actual_name);
                    self.active_audio_is_asio = prev_use_asio;
                } else if let Ok((stream, sr, actual_name)) =
                    build_and_start_audio_stream(false, None, None, &self.dsp, &self.shared)
                {
                    self._audio_stream = Some(stream);
                    self.sample_rate = sr;
                    self.active_audio_device_name = Some(actual_name);
                    self.active_audio_is_asio = false;
                }
            }
        }
    }

    pub(crate) fn refresh_midi_ports(&mut self, auto_connect_first: bool) {
        self.midi_out_port_names = enumerate_midi_output_devices();
        self.midi_port_names.clear();
        if let Ok(mut midi_in) = MidiInput::new("RophSynthScan") {
            midi_in.ignore(Ignore::None);
            for p in midi_in.ports() {
                if let Ok(name) = midi_in.port_name(&p) {
                    if !crate::pipe::is_own_virtual_midi_port_name(name.trim()) {
                        self.midi_port_names.push(name);
                    }
                }
            }
        }
        if auto_connect_first && !self.midi_port_names.is_empty() {
            self.connect_midi_port(0);
        }
    }

    pub(crate) fn connect_midi_port(&mut self, port_idx: usize) {
        self._midi_conn = None;
        self.selected_midi_port = None;

        let Ok(mut midi_in) = MidiInput::new("RophSynthIn") else {
            return;
        };
        midi_in.ignore(Ignore::None);
        let ports: Vec<_> = midi_in
            .ports()
            .into_iter()
            .filter(|p| {
                midi_in
                    .port_name(p)
                    .ok()
                    .map(|n| !crate::pipe::is_own_virtual_midi_port_name(n.trim()))
                    .unwrap_or(true)
            })
            .collect();
        let Some(port) = ports.get(port_idx) else {
            return;
        };

        let tx = self.midi_tx.clone();
        let shared_ref = Arc::clone(&self.shared);

        if let Ok(conn) = midi_in.connect(
            port,
            "RophSynthMidiPort",
            move |_stamp, msg, _| {
                // Ignore external MIDI hardware while a local MIDI file is playing/paused,
                // or while Rabit Direct Link is connected with exclusive input enabled.
                if shared_ref.midi_playing.load(Ordering::Relaxed)
                    || shared_ref.midi_paused.load(Ordering::Relaxed)
                    || (shared_ref.rabit_connected.load(Ordering::Relaxed)
                        && shared_ref.rabit_ignore_other_midi.load(Ordering::Relaxed))
                {
                    return;
                }
                if msg.len() >= 2 {
                    let status = msg[0];
                    let status_hi = status & 0xF0;
                    if status_hi >= 0x80 && status_hi <= 0xE0 {
                        let now_ms = shared_ref.elapsed_ms();
                        shared_ref
                            .global_midi_activity_ms
                            .store(now_ms, Ordering::Relaxed);
                        let ch = (status & 0x0F) as usize;
                        if ch < NUM_CHANNELS {
                            shared_ref.channels[ch]
                                .midi_activity_ms
                                .store(now_ms, Ordering::Relaxed);
                        }
                        let _ = tx.send(IncomingMidiEvent {
                            status,
                            data1: msg[1],
                            data2: if msg.len() >= 3 { msg[2] } else { 0 },
                            source: MidiSource::Hardware,
                        });
                    }
                }
            },
            (),
        ) {
            self._midi_conn = Some(conn);
            self.selected_midi_port = Some(port_idx);
        }
    }

    fn spawn_sf_load(&mut self, target: SfLoadTarget, source: SfLoadSource) {
        let request_id = self.sf_next_request_id;
        self.sf_next_request_id = self.sf_next_request_id.wrapping_add(1).max(1);

        let (prev_req, label, display_path, is_embedded) = match &source {
            SfLoadSource::Path(p) => (
                match target {
                    SfLoadTarget::Global => self.sf_active_global_req.replace(request_id),
                    SfLoadTarget::Channel(ch) => self.sf_active_channel_req[ch].replace(request_id),
                    SfLoadTarget::Explorer => self.sf_active_explorer_req.replace(request_id),
                },
                format_sf2_display_name(p),
                p.clone(),
                false,
            ),
            SfLoadSource::EmbeddedGeneralUser => (
                match target {
                    SfLoadTarget::Global => self.sf_active_global_req.replace(request_id),
                    SfLoadTarget::Channel(ch) => self.sf_active_channel_req[ch].replace(request_id),
                    SfLoadTarget::Explorer => self.sf_active_explorer_req.replace(request_id),
                },
                EMBEDDED_GENERALUSER_DISPLAY_NAME.to_string(),
                PathBuf::from(EMBEDDED_GENERALUSER_ID),
                true,
            ),
        };
        if let Some(old_id) = prev_req {
            self.sf_active_loads.retain(|(id, _, _)| *id != old_id);
        }

        let progress = Arc::new(SfLoadProgress {
            done: AtomicUsize::new(0),
            total: AtomicUsize::new(0),
        });
        self.sf_active_loads
            .push((request_id, Arc::clone(&progress), label));

        let tx = self.sf_load_tx.clone();
        std::thread::spawn(move || {
            let progress_cb = Arc::clone(&progress);
            let parsed = match source {
                SfLoadSource::Path(p) => fs::read(&p)
                    .map_err(|e| format!("Failed to read \"{}\": {}", p.display(), e))
                    .and_then(|bytes| {
                        parse_soundfont_with_progress(&bytes, |done, total| {
                            progress_cb.total.store(total, Ordering::Relaxed);
                            progress_cb.done.store(done, Ordering::Relaxed);
                        })
                        .map_err(|e| format!("Failed to parse \"{}\": {}", p.display(), e))
                    }),
                SfLoadSource::EmbeddedGeneralUser => {
                    parse_soundfont_with_progress(EMBEDDED_GENERALUSER_SF3, |done, total| {
                        progress_cb.total.store(total, Ordering::Relaxed);
                        progress_cb.done.store(done, Ordering::Relaxed);
                    })
                    .map_err(|e| format!("Failed to parse embedded GeneralUser GS: {}", e))
                }
            };

            let result = parsed.map(|sf| {
                let arc_sf = Arc::new(sf);
                let cat = Sf2Catalog::from_soundfont(&arc_sf);
                (arc_sf, cat)
            });

            let _ = tx.send(SfLoadResult {
                request_id,
                target,
                path: display_path,
                is_embedded,
                result,
            });
        });
    }

    pub(crate) fn sf_load_progress(&self) -> Option<(f32, bool)> {
        if self.sf_active_loads.is_empty() {
            return None;
        }
        let mut total_all = 0usize;
        let mut done_all = 0usize;
        let mut any_indeterminate = false;
        for (_, prog, _) in &self.sf_active_loads {
            let t = prog.total.load(Ordering::Relaxed);
            let d = prog.done.load(Ordering::Relaxed).min(t);
            if t == 0 {
                any_indeterminate = true;
            } else {
                total_all = total_all.saturating_add(t);
                done_all = done_all.saturating_add(d);
            }
        }
        if total_all == 0 || (any_indeterminate && done_all == 0) {
            Some((0.0, true))
        } else {
            let frac = (done_all as f32 / total_all as f32).clamp(0.0, 1.0);
            Some((frac, false))
        }
    }

    fn apply_global_sf_loaded(
        &mut self,
        arc_sf2: Arc<SoundFont>,
        cat: Sf2Catalog,
        path: PathBuf,
        is_embedded: bool,
    ) {
        let diag_label = if is_embedded {
            EMBEDDED_GENERALUSER_DISPLAY_NAME.to_string()
        } else {
            path.display().to_string()
        };
        self.log_sf_diagnostics_if_debug(&diag_label, &arc_sf2);
        let _ = self.audio_tx.send(AudioCmd::LoadGlobalSf2 {
            sf2: Arc::clone(&arc_sf2),
        });

        if self.explorer_sf2.is_none() || self.explorer_sf2_path == self.global_sf2_path {
            self.explorer_sf2 = Some(Arc::clone(&arc_sf2));
            self.explorer_sf2_path = Some(path.clone());
            self.explorer_catalog = cat.clone();
            self.explorer_selected_bank = *cat.banks.first().unwrap_or(&0);
            self.explorer_selected_patch = 0;
            self.sync_audition_synth();
        }

        self.global_sf2 = Some(arc_sf2);
        self.global_sf2_path = Some(path.clone());
        self.global_sf2_catalog = cat;

        if !is_embedded {
            AppConfig::populate_dir_if_empty(&mut self.config.last_sf2_dir, &path);
            self.config.save();
        }
    }

    fn apply_channel_sf_loaded(
        &mut self,
        ch: usize,
        arc_sf2: Arc<SoundFont>,
        cat: Sf2Catalog,
        path: PathBuf,
        is_embedded: bool,
    ) {
        if !is_embedded {
            self.log_sf_diagnostics_if_debug(
                &format!("Ch {} custom {}", ch + 1, path.display()),
                &arc_sf2,
            );
        }
        let _ = self.audio_tx.send(AudioCmd::LoadChannelSf2 {
            ch,
            sf2: Some(Arc::clone(&arc_sf2)),
        });
        self.channel_custom_sf2[ch] = Some(arc_sf2);
        self.channel_custom_sf2_path[ch] = Some(path.clone());
        self.channel_custom_catalog[ch] = Some(cat);

        if !is_embedded {
            AppConfig::populate_dir_if_empty(&mut self.config.last_sf2_dir, &path);
            self.config.save();
        }
    }

    fn poll_sf_loads(&mut self) {
        while let Ok(msg) = self.sf_load_rx.try_recv() {
            self.sf_active_loads
                .retain(|(id, _, _)| *id != msg.request_id);

            let is_current = match msg.target {
                SfLoadTarget::Global => {
                    if self.sf_active_global_req == Some(msg.request_id) {
                        self.sf_active_global_req = None;
                        true
                    } else {
                        false
                    }
                }
                SfLoadTarget::Channel(ch) => {
                    if ch < NUM_CHANNELS && self.sf_active_channel_req[ch] == Some(msg.request_id) {
                        self.sf_active_channel_req[ch] = None;
                        true
                    } else {
                        false
                    }
                }
                SfLoadTarget::Explorer => {
                    if self.sf_active_explorer_req == Some(msg.request_id) {
                        self.sf_active_explorer_req = None;
                        true
                    } else {
                        false
                    }
                }
            };

            if !is_current {
                continue;
            }

            match msg.result {
                Ok((arc_sf2, cat)) => {
                    if msg.is_embedded && self.embedded_sf_cache.is_none() {
                        self.embedded_sf_cache = Some(Arc::clone(&arc_sf2));
                    }
                    match msg.target {
                        SfLoadTarget::Global => {
                            self.apply_global_sf_loaded(arc_sf2, cat, msg.path, msg.is_embedded);
                        }
                        SfLoadTarget::Channel(ch) => {
                            self.apply_channel_sf_loaded(
                                ch,
                                arc_sf2,
                                cat,
                                msg.path,
                                msg.is_embedded,
                            );
                        }
                        SfLoadTarget::Explorer => {
                            self.explorer_sf2 = Some(arc_sf2);
                            self.explorer_sf2_path = Some(msg.path.clone());
                            self.explorer_catalog = cat.clone();
                            self.explorer_selected_bank = *cat.banks.first().unwrap_or(&0);
                            self.explorer_selected_patch = 0;
                            self.explorer_scroll_to_selected_frames = 3;
                            self.sync_audition_synth();

                            if !msg.is_embedded {
                                AppConfig::populate_dir_if_empty(
                                    &mut self.config.last_sf2_dir,
                                    &msg.path,
                                );
                                self.config.save();
                            }
                        }
                    }
                }
                Err(err) => {
                    show_windows_error_dialog("SoundFont Load Error", &err);
                }
            }
        }

        if self.pending_session_snapshot && self.sf_active_loads.is_empty() {
            self.pending_session_snapshot = false;
            if let Ok(canonical_json) = serde_json::to_string_pretty(&self.capture_session_data()) {
                self.saved_session_snapshot = Some(canonical_json);
            }
        }
    }

    fn log_sf_diagnostics_if_debug(&self, label: &str, sf: &SoundFont) {
        if !self.shared.debug.is_enabled() {
            return;
        }
        self.shared
            .debug
            .log(&format!("[SF2 DEBUG] Loaded {}", label));
        for line in sf.stereo_diagnostics(57) {
            self.shared.debug.log(&line);
        }
    }

    pub(crate) fn load_global_sf2_from_path(&mut self, path: PathBuf) {
        self.spawn_sf_load(SfLoadTarget::Global, SfLoadSource::Path(path));
    }

    pub(crate) fn load_embedded_generaluser_global(&mut self) {
        if let Some(cached) = self.embedded_sf_cache.as_ref().map(Arc::clone) {
            if let Some(old_id) = self.sf_active_global_req.take() {
                self.sf_active_loads.retain(|(id, _, _)| *id != old_id);
            }
            let cat = Sf2Catalog::from_soundfont(&cached);
            self.apply_global_sf_loaded(
                cached,
                cat,
                PathBuf::from(EMBEDDED_GENERALUSER_ID),
                true,
            );
        } else {
            self.spawn_sf_load(SfLoadTarget::Global, SfLoadSource::EmbeddedGeneralUser);
        }
    }

    pub(crate) fn load_embedded_generaluser_channel(&mut self, ch: usize) {
        if ch >= NUM_CHANNELS {
            return;
        }
        if let Some(cached) = self.embedded_sf_cache.as_ref().map(Arc::clone) {
            if let Some(old_id) = self.sf_active_channel_req[ch].take() {
                self.sf_active_loads.retain(|(id, _, _)| *id != old_id);
            }
            let cat = Sf2Catalog::from_soundfont(&cached);
            self.apply_channel_sf_loaded(
                ch,
                cached,
                cat,
                PathBuf::from(EMBEDDED_GENERALUSER_ID),
                true,
            );
        } else {
            self.spawn_sf_load(SfLoadTarget::Channel(ch), SfLoadSource::EmbeddedGeneralUser);
        }
    }

    pub(crate) fn load_channel_custom_sf2(&mut self, ch: usize, path: PathBuf) {
        if ch >= NUM_CHANNELS {
            return;
        }
        self.spawn_sf_load(SfLoadTarget::Channel(ch), SfLoadSource::Path(path));
    }

    pub(crate) fn revert_channel_custom_sf2(&mut self, ch: usize) {
        if let Some(old_id) = self.sf_active_channel_req[ch].take() {
            self.sf_active_loads.retain(|(id, _, _)| *id != old_id);
        }
        self.channel_custom_sf2[ch] = None;
        self.channel_custom_sf2_path[ch] = None;
        self.channel_custom_catalog[ch] = None;
        let _ = self
            .audio_tx
            .send(AudioCmd::LoadChannelSf2 { ch, sf2: None });
    }

    pub(crate) fn reset_all_to_defaults(&mut self) {
        let reset_strip = |c: &ChannelAtomics, is_master: bool| {
            c.fader_l_db.store(f32_to_bits(0.0), Ordering::Relaxed);
            c.fader_r_db.store(f32_to_bits(0.0), Ordering::Relaxed);
            c.linked.store(true, Ordering::Relaxed);
            c.pan.store(f32_to_bits(0.0), Ordering::Relaxed);
            c.mute.store(false, Ordering::Relaxed);
            c.solo.store(false, Ordering::Relaxed);
            c.emphasis.store(false, Ordering::Relaxed);
            c.limiter.store(is_master, Ordering::Relaxed);
            c.fx_enabled.store(true, Ordering::Relaxed);
            c.reverb_enabled.store(true, Ordering::Relaxed);
            c.reverb_algo.store(0, Ordering::Relaxed);
            c.reverb_mix.store(f32_to_bits(-12.0), Ordering::Relaxed);
            c.reverb_dry_db.store(f32_to_bits(0.0), Ordering::Relaxed);
            c.reverb_size.store(f32_to_bits(0.60), Ordering::Relaxed);
            c.reverb_width.store(f32_to_bits(1.0), Ordering::Relaxed);
            c.reverb_damp.store(f32_to_bits(0.50), Ordering::Relaxed);
            c.reverb_feedback.store(f32_to_bits(0.75), Ordering::Relaxed);
            c.eq_enabled.store(true, Ordering::Relaxed);
            c.eq_preamp_db.store(f32_to_bits(0.0), Ordering::Relaxed);
            for b in 0..12 {
                c.eq_bands_db[b].store(f32_to_bits(0.0), Ordering::Relaxed);
            }
            c.extra_fx.reset();
            c.fx_order_bits
                .store(pack_fx_order(DEFAULT_FX_ORDER), Ordering::Relaxed);
        };

        // Stop & clear MIDI playback and reset player transport parameters
        let _ = self.audio_tx.send(AudioCmd::ClearMidiSong);
        self.midi_loaded_song = None;
        self.midi_selected_idx = None;
        self.shared
            .midi_tempo_pct_bits
            .store(f32_to_bits(100.0), Ordering::Relaxed);
        self.shared.midi_key_shift.store(0, Ordering::Relaxed);
        self.shared
            .midi_current_bpm_bits
            .store(f32_to_bits(120.0), Ordering::Relaxed);

        // Unload all channel VST2is, channel & master VSTs and close drawers
        for ch in 0..NUM_CHANNELS {
            self.unload_channel_vsti(ch);
            self.unload_all_channel_vsts(ch);
        }
        self.unload_all_master_vsts();
        self.pending_vfxb_import = None;
        self.open_fx_drawer_ch = None;
        self.fx_drawer_tab = 0;
        for ch in 0..NUM_CHANNELS {
            self.channel_scratchpads[ch].clear();
        }
        self.open_scratchpad_ch = [false; NUM_CHANNELS];
        self.show_master_fx_drawer = false;

        // Reset all 16 channel strips + Master strip to cold-open defaults
        for ch in 0..NUM_CHANNELS {
            reset_strip(&self.shared.channels[ch], false);
        }
        reset_strip(&self.shared.master, true);
        self.shared.soft_limiter_mode.store(true, Ordering::Relaxed);
        self.shared.meter_post_fader.store(true, Ordering::Relaxed);

        // Clear per-channel custom SoundFonts and locked presets
        for ch in 0..NUM_CHANNELS {
            self.channel_custom_sf2[ch] = None;
            self.channel_custom_sf2_path[ch] = None;
            self.channel_custom_catalog[ch] = None;
            let _ = self.audio_tx.send(AudioCmd::LoadChannelSf2 { ch, sf2: None });
            self.channel_locked_preset[ch] = None;
            let _ = self.audio_tx.send(AudioCmd::SetChannelLock { ch, lock: None });
        }

        // Clear global SoundFont and explorer state (then reload GeneralUser GS if configured)
        self.sf_active_global_req = None;
        self.sf_active_channel_req = [None; NUM_CHANNELS];
        self.sf_active_explorer_req = None;
        self.sf_active_loads.clear();
        self.pending_session_snapshot = false;
        self.global_sf2 = None;
        self.global_sf2_path = None;
        self.global_sf2_catalog = Sf2Catalog::default();
        self.explorer_sf2 = None;
        self.explorer_sf2_path = None;
        self.explorer_catalog = Sf2Catalog::default();
        self.explorer_selected_bank = 0;
        self.explorer_selected_patch = 0;
        self.explorer_held_key = None;
        self.sf2_search_open = false;
        self.sf2_search_query.clear();
        self.sf2_search_match_idx = 0;
        let _ = self.audio_tx.send(AudioCmd::ClearGlobalSf2);
        let _ = self.audio_tx.send(AudioCmd::ResetMidiEngineState);

        if self.config.always_load_generaluser_gs {
            self.load_embedded_generaluser_global();
        }

        // Clear meters, clip LEDs, and active session association
        self.shared.clear_all_peaks();
        self.session_path = None;
        self.session_name = None;
        self.saved_session_snapshot = None;
    }

    pub(crate) fn assign_explorer_instrument_to_channel(&mut self, ch: usize) {
        let Some(exp_sf2) = &self.explorer_sf2 else {
            return;
        };
        let bank = self.explorer_selected_bank;
        let patch = self.explorer_selected_patch;

        if self.explorer_sf2_path != self.global_sf2_path {
            let _ = self.audio_tx.send(AudioCmd::LoadChannelSf2 {
                ch,
                sf2: Some(Arc::clone(exp_sf2)),
            });
            self.channel_custom_sf2[ch] = Some(Arc::clone(exp_sf2));
            self.channel_custom_sf2_path[ch] = self.explorer_sf2_path.clone();
            self.channel_custom_catalog[ch] = Some(self.explorer_catalog.clone());
        } else if self.channel_custom_sf2[ch].is_some() {
            self.revert_channel_custom_sf2(ch);
        }

        self.channel_locked_preset[ch] = Some((bank, patch));
        let _ = self.audio_tx.send(AudioCmd::SetChannelLock {
            ch,
            lock: Some((bank, patch)),
        });
    }

    pub(crate) fn release_channel_lock(&mut self, ch: usize) {
        self.channel_locked_preset[ch] = None;
        let _ = self
            .audio_tx
            .send(AudioCmd::SetChannelLock { ch, lock: None });
    }

    pub(crate) fn locate_channel_instrument_in_explorer(&mut self, ch: usize) {
        if let Some(custom_sf2) = &self.channel_custom_sf2[ch] {
            self.explorer_sf2 = Some(Arc::clone(custom_sf2));
            self.explorer_sf2_path = self.channel_custom_sf2_path[ch].clone();
            self.explorer_catalog = self.channel_custom_catalog[ch]
                .clone()
                .unwrap_or_else(|| Sf2Catalog::from_soundfont(custom_sf2));
        } else if let Some(global_sf2) = &self.global_sf2 {
            self.explorer_sf2 = Some(Arc::clone(global_sf2));
            self.explorer_sf2_path = self.global_sf2_path.clone();
            self.explorer_catalog = self.global_sf2_catalog.clone();
        } else {
            return;
        }

        let (bank, patch) = if let Some(locked) = self.channel_locked_preset[ch] {
            locked
        } else if let Ok(bp) = self.shared.channel_bank_patch.lock() {
            bp[ch]
        } else {
            (0, 0)
        };

        self.explorer_selected_bank = bank;
        self.explorer_selected_patch = patch;
        self.explorer_scroll_to_selected_frames = 3;
        self.sync_audition_synth();
        self.active_tab = ActiveTab::Sf2Explorer;
    }

    pub(crate) fn sync_audition_synth(&self) {
        if let Some(sf2) = &self.explorer_sf2 {
            let _ = self.audio_tx.send(AudioCmd::SetAuditionSf2 {
                sf2: Arc::clone(sf2),
                bank: self.explorer_selected_bank,
                patch: self.explorer_selected_patch,
            });
        }
    }

    // ========================================================================
    // MIDI FILE PLAYER & PLAYLIST HELPERS
    // ========================================================================
    pub(crate) fn has_midi_playback_output(&self) -> bool {
        self.global_sf2.is_some() || self.shared.midi_out_enabled.load(Ordering::Relaxed)
    }

    pub(crate) fn request_midi_play_or_prompt(&mut self) {
        if self.has_midi_playback_output() {
            let _ = self.audio_tx.send(AudioCmd::MidiPlay);
        } else {
            self.prompt_missing_midi_output = true;
            self.resume_play_after_output_prompt = true;
        }
    }

    pub(crate) fn load_midi_at_playlist_index(&mut self, idx: usize, start_playback: bool) {
        let Some(path) = self.midi_playlist.get(idx).cloned() else {
            return;
        };
        match parse_standard_midi_file(&path) {
            Ok(song) => {
                let actually_play = if start_playback && !self.has_midi_playback_output() {
                    self.prompt_missing_midi_output = true;
                    self.resume_play_after_output_prompt = true;
                    false
                } else {
                    start_playback
                };
                let arc_song = Arc::new(song);
                self.midi_selected_idx = Some(idx);
                self.midi_loaded_song = Some(Arc::clone(&arc_song));
                let _ = self.audio_tx.send(AudioCmd::LoadMidiSong {
                    song: arc_song,
                    auto_play: actually_play,
                });
            }
            Err(err) => {
                show_windows_error_dialog("MIDI Load Error", &err);
            }
        }
    }

    pub(crate) fn add_midi_files_to_playlist(&mut self, paths: Vec<PathBuf>, select_and_play_first: bool) {
        if paths.is_empty() {
            return;
        }
        AppConfig::populate_dir_if_empty(&mut self.config.last_midi_dir, &paths[0]);
        self.config.save();

        let mut first_added_idx = None;
        for p in paths {
            if let Some(existing_idx) = self.midi_playlist.iter().position(|x| x == &p) {
                if first_added_idx.is_none() {
                    first_added_idx = Some(existing_idx);
                }
            } else {
                let new_idx = self.midi_playlist.len();
                self.midi_playlist.push(p);
                if first_added_idx.is_none() {
                    first_added_idx = Some(new_idx);
                }
            }
        }

        if let Some(idx) = first_added_idx {
            if select_and_play_first || self.midi_loaded_song.is_none() {
                self.load_midi_at_playlist_index(idx, select_and_play_first);
            }
        }
    }

    pub(crate) fn next_shuffle_index(&mut self, current: usize, len: usize) -> usize {
        if len <= 1 {
            return 0;
        }
        self.shuffle_rng_state = self
            .shuffle_rng_state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let candidate = ((self.shuffle_rng_state >> 32) as usize) % len;
        if candidate == current {
            (current + 1) % len
        } else {
            candidate
        }
    }

    pub(crate) fn advance_playlist_next(&mut self, auto_triggered: bool) {
        let len = self.midi_playlist.len();
        if len == 0 {
            return;
        }
        let cur = self.midi_selected_idx.unwrap_or(0);

        if auto_triggered && self.midi_repeat_mode == RepeatMode::Song {
            self.load_midi_at_playlist_index(cur, true);
            return;
        }

        let next_idx = if self.midi_shuffle {
            Some(self.next_shuffle_index(cur, len))
        } else if cur + 1 < len {
            Some(cur + 1)
        } else if self.midi_repeat_mode == RepeatMode::All {
            Some(0)
        } else {
            None
        };

        if let Some(target) = next_idx {
            let should_play = if auto_triggered {
                self.midi_autoplay
            } else {
                self.shared.midi_playing.load(Ordering::Relaxed)
            };
            self.load_midi_at_playlist_index(target, should_play);
        }
    }

    pub(crate) fn advance_playlist_prev(&mut self) {
        let len = self.midi_playlist.len();
        if len == 0 {
            return;
        }
        let pos = bits_to_f64(self.shared.midi_pos_sec_bits.load(Ordering::Relaxed));
        if pos > 3.0 {
            let _ = self.audio_tx.send(AudioCmd::MidiSeek { target_sec: 0.0 });
            return;
        }
        let cur = self.midi_selected_idx.unwrap_or(0);
        let prev_idx = if cur > 0 { cur - 1 } else { len - 1 };
        let was_playing = self.shared.midi_playing.load(Ordering::Relaxed);
        self.load_midi_at_playlist_index(prev_idx, was_playing);
    }

    // ========================================================================
    // SAFE VST2 TEARDOWN & UNLOADING ON MAIN UI/WIN32 THREAD
    // ========================================================================
    pub(crate) fn unload_channel_vst(&mut self, ch: usize, slot_id: u64) {
        self.vst_gui_manager.destroy_slot_editor(slot_id);

        let (tx, rx) = unbounded();
        let _ = self.audio_tx.send(AudioCmd::DetachChannelVst {
            ch,
            slot_id,
            reply: tx,
        });
        if let Ok(Some(slot)) = rx.recv_timeout(std::time::Duration::from_millis(500)) {
            slot.shutdown_and_drop();
        }
    }

    pub(crate) fn unload_all_channel_vsts(&mut self, ch: usize) {
        for old in self.channel_vst_ui[ch].drain(..) {
            self.vst_gui_manager.destroy_slot_editor(old.id);
        }
        let (tx, rx) = unbounded();
        let _ = self
            .audio_tx
            .send(AudioCmd::DetachAllChannelVsts { ch, reply: tx });
        if let Ok(slots) = rx.recv_timeout(std::time::Duration::from_millis(500)) {
            for slot in slots {
                slot.shutdown_and_drop();
            }
        }
    }

    pub(crate) fn unload_master_vst(&mut self, slot_id: u64) {
        self.vst_gui_manager.destroy_slot_editor(slot_id);

        let (tx, rx) = unbounded();
        let _ = self
            .audio_tx
            .send(AudioCmd::DetachMasterVst { slot_id, reply: tx });
        if let Ok(Some(slot)) = rx.recv_timeout(std::time::Duration::from_millis(500)) {
            slot.shutdown_and_drop();
        }
    }

    pub(crate) fn unload_all_master_vsts(&mut self) {
        for old in self.master_vst_ui.drain(..) {
            self.vst_gui_manager.destroy_slot_editor(old.id);
        }
        let (tx, rx) = unbounded();
        let _ = self
            .audio_tx
            .send(AudioCmd::DetachAllMasterVsts { reply: tx });
        if let Ok(slots) = rx.recv_timeout(std::time::Duration::from_millis(500)) {
            for slot in slots {
                slot.shutdown_and_drop();
            }
        }
    }

    // ========================================================================
    // VST2 STATE CAPTURE & COPY-TO-CHANNEL HELPER
    // ========================================================================
    pub(crate) fn request_channel_vst_state(&self, ch: usize, slot_id: u64) -> Option<VstCapturedState> {
        let (tx, rx) = unbounded();
        let _ = self
            .audio_tx
            .send(AudioCmd::CaptureChannelVstState { ch, slot_id, reply: tx });
        rx.recv_timeout(std::time::Duration::from_millis(250))
            .ok()
            .flatten()
    }

    pub(crate) fn request_master_vst_state(&self, slot_id: u64) -> Option<VstCapturedState> {
        let (tx, rx) = unbounded();
        let _ = self
            .audio_tx
            .send(AudioCmd::CaptureMasterVstState { slot_id, reply: tx });
        rx.recv_timeout(std::time::Duration::from_millis(250))
            .ok()
            .flatten()
    }

    pub(crate) fn copy_vst_to_channel(
        &mut self,
        src_info: &UiVstInfo,
        captured_state: Option<VstCapturedState>,
        target_ch: usize,
    ) {
        if target_ch >= NUM_CHANNELS {
            return;
        }
        if let Some(existing) = self.channel_vst_ui[target_ch]
            .iter()
            .find(|v| v.dll_path == src_info.dll_path || v.name == src_info.name)
            .cloned()
        {
            existing
                .bypassed
                .store(src_info.bypassed.load(Ordering::Relaxed), Ordering::Relaxed);
            if let Some(st) = captured_state {
                let _ = self.audio_tx.send(AudioCmd::ApplyChannelVstState {
                    ch: target_ch,
                    slot_id: existing.id,
                    state: st,
                });
            }
            return;
        }

        let id = self.next_vst_id;
        self.next_vst_id += 1;
        let byp = Arc::new(AtomicBool::new(src_info.bypassed.load(Ordering::Relaxed)));
        match TrackVstSlot::load(id, &src_info.dll_path, self.sample_rate, Arc::clone(&byp)) {
            Ok((mut slot, editor_opt)) => {
                if let Some(st) = captured_state {
                    slot.apply_state(&st);
                }
                let name = slot.name.clone();
                if let Some(ed) = editor_opt {
                    self.vst_gui_manager.register_editor(id, name.clone(), ed);
                }
                self.channel_vst_ui[target_ch].push(UiVstInfo {
                    id,
                    name,
                    dll_path: src_info.dll_path.clone(),
                    bypassed: byp,
                });
                let _ = self
                    .audio_tx
                    .send(AudioCmd::AddChannelVst { ch: target_ch, slot });
            }
            Err(err) => {
                show_windows_error_dialog("VST2 Copy Error", &err);
            }
        }
    }

    pub(crate) fn load_explorer_sf2_from_path(&mut self, path: PathBuf) {
        self.spawn_sf_load(SfLoadTarget::Explorer, SfLoadSource::Path(path));
    }

    pub(crate) fn unload_channel_vsti(&mut self, ch: usize) {
        if ch >= NUM_CHANNELS {
            return;
        }
        if let Some(old) = self.channel_vsti_ui[ch].take() {
            self.vst_gui_manager.destroy_slot_editor(old.id);
        }
        let (tx, rx) = unbounded();
        let _ = self
            .audio_tx
            .send(AudioCmd::DetachChannelVsti { ch, reply: tx });
        if let Ok(Some(slot)) = rx.recv_timeout(std::time::Duration::from_millis(500)) {
            slot.shutdown_and_drop();
        }
    }

    pub(crate) fn request_channel_vsti_state(&self, ch: usize) -> Option<VstCapturedState> {
        let (tx, rx) = unbounded();
        let _ = self
            .audio_tx
            .send(AudioCmd::CaptureChannelVstiState { ch, reply: tx });
        rx.recv_timeout(std::time::Duration::from_millis(300))
            .ok()
            .flatten()
    }

    pub(crate) fn load_channel_vsti_from_path(
        &mut self,
        ch: usize,
        path: PathBuf,
        silent_on_reject: bool,
    ) {
        if ch >= NUM_CHANNELS {
            return;
        }
        if let Err(err) = verify_static_vst2_dll(&path) {
            if !silent_on_reject {
                show_windows_error_dialog("VST2i Load Error", &err);
            }
            return;
        }
        let id = self.next_vst_id;
        self.next_vst_id += 1;
        let byp = Arc::new(AtomicBool::new(false));
        match TrackVstSlot::load_instrument(id, &path, self.sample_rate, Arc::clone(&byp)) {
            Ok((slot, editor_opt)) => {
                self.unload_channel_vsti(ch);
                let name = slot.name.clone();
                if let Some(ed) = editor_opt {
                    self.vst_gui_manager.register_editor(id, name.clone(), ed);
                }
                self.channel_vsti_ui[ch] = Some(UiVstInfo {
                    id,
                    name,
                    dll_path: path.clone(),
                    bypassed: byp,
                });
                let _ = self.audio_tx.send(AudioCmd::SetChannelVsti { ch, slot });
                AppConfig::populate_dir_if_empty(&mut self.config.last_vst_dir, &path);
                self.config.save();
            }
            Err(err) => {
                if !silent_on_reject {
                    show_windows_error_dialog("VST2i Load Error", &err);
                }
            }
        }
    }

    pub(crate) fn load_channel_vsti_preset_from_path(&mut self, ch: usize, path: PathBuf) {
        if ch >= NUM_CHANNELS {
            return;
        }
        let Some(info) = self.channel_vsti_ui[ch].clone() else {
            return;
        };
        let Ok(txt) = fs::read_to_string(&path) else {
            return;
        };
        let Ok(pr) = serde_json::from_str::<VstPresetFileData>(&txt) else {
            return;
        };
        if !Self::vst_preset_matches_slot(&info, &pr) {
            show_windows_error_dialog(
                "VST2i Preset Mismatch",
                &format!(
                    "Preset '{}' does not match the loaded VST2i '{}' on Channel {:02}.",
                    pr.vst_name,
                    info.name,
                    ch + 1
                ),
            );
            return;
        }
        let _ = self.audio_tx.send(AudioCmd::ApplyChannelVstiState {
            ch,
            state: pr.state,
        });
        AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &path);
        self.config.save();
    }

    pub(crate) fn load_channel_vst_from_path(
        &mut self,
        ch: usize,
        path: PathBuf,
        silent_on_reject: bool,
    ) {
        if ch >= NUM_CHANNELS {
            return;
        }
        if let Err(err) = verify_static_vst2_dll(&path) {
            if !silent_on_reject {
                show_windows_error_dialog("VST2 Load Error", &err);
            }
            return;
        }
        let id = self.next_vst_id;
        self.next_vst_id += 1;
        let byp = Arc::new(AtomicBool::new(false));
        match TrackVstSlot::load(id, &path, self.sample_rate, Arc::clone(&byp)) {
            Ok((slot, editor_opt)) => {
                let name = slot.name.clone();
                if let Some(ed) = editor_opt {
                    self.vst_gui_manager.register_editor(id, name.clone(), ed);
                }
                self.channel_vst_ui[ch].push(UiVstInfo {
                    id,
                    name,
                    dll_path: path.clone(),
                    bypassed: byp,
                });
                let _ = self.audio_tx.send(AudioCmd::AddChannelVst { ch, slot });
                AppConfig::populate_dir_if_empty(&mut self.config.last_vst_dir, &path);
                self.config.save();
            }
            Err(err) => {
                if !silent_on_reject {
                    show_windows_error_dialog("VST2 Load Error", &err);
                }
            }
        }
    }

    pub(crate) fn load_master_vst_from_path(&mut self, path: PathBuf, silent_on_reject: bool) {
        if let Err(err) = verify_static_vst2_dll(&path) {
            if !silent_on_reject {
                show_windows_error_dialog("VST2 Load Error", &err);
            }
            return;
        }
        let id = self.next_vst_id;
        self.next_vst_id += 1;
        let byp = Arc::new(AtomicBool::new(false));
        match TrackVstSlot::load(id, &path, self.sample_rate, Arc::clone(&byp)) {
            Ok((slot, editor_opt)) => {
                let name = slot.name.clone();
                if let Some(ed) = editor_opt {
                    self.vst_gui_manager.register_editor(id, name.clone(), ed);
                }
                self.master_vst_ui.push(UiVstInfo {
                    id,
                    name,
                    dll_path: path.clone(),
                    bypassed: byp,
                });
                let _ = self.audio_tx.send(AudioCmd::AddMasterVst { slot });
                AppConfig::populate_dir_if_empty(&mut self.config.last_vst_dir, &path);
                self.config.save();
            }
            Err(err) => {
                if !silent_on_reject {
                    show_windows_error_dialog("VST2 Load Error", &err);
                }
            }
        }
    }

    pub(crate) fn apply_reverb_preset(&mut self, ch: usize, pr: &ReverbPresetData) {
        if ch >= NUM_CHANNELS {
            return;
        }
        let c = &self.shared.channels[ch];
        c.reverb_algo.store(pr.reverb_algo, Ordering::Relaxed);
        c.reverb_mix
            .store(f32_to_bits(pr.reverb_mix), Ordering::Relaxed);
        c.reverb_dry_db
            .store(f32_to_bits(pr.reverb_dry_db), Ordering::Relaxed);
        c.reverb_size
            .store(f32_to_bits(pr.reverb_size), Ordering::Relaxed);
        c.reverb_width
            .store(f32_to_bits(pr.reverb_width), Ordering::Relaxed);
        c.reverb_damp
            .store(f32_to_bits(pr.reverb_damp), Ordering::Relaxed);
        c.reverb_feedback
            .store(f32_to_bits(pr.reverb_feedback), Ordering::Relaxed);
    }

    pub(crate) fn load_reverb_preset_from_path(&mut self, ch: usize, path: PathBuf) {
        if ch >= NUM_CHANNELS {
            return;
        }
        let is_vfxb = path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("vfxb"));
        if is_vfxb {
            match fs::read(&path) {
                Ok(bytes) => match parse_vsampler_reverb_vfxb(&bytes) {
                    Ok(presets) if presets.len() == 1 => {
                        self.apply_reverb_preset(ch, &presets[0].1);
                        AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &path);
                        self.config.save();
                    }
                    Ok(presets) => {
                        let fname = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("reverb.vfxb")
                            .to_string();
                        self.pending_vfxb_import = Some((ch, fname, presets));
                        AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &path);
                        self.config.save();
                    }
                    Err(err) => {
                        show_windows_error_dialog("VSampler .vfxb Import Error", &err);
                    }
                },
                Err(err) => {
                    show_windows_error_dialog(
                        "VSampler .vfxb Import Error",
                        &format!("Could not read .vfxb file: {}", err),
                    );
                }
            }
            return;
        }
        if let Ok(txt) = fs::read_to_string(&path) {
            if let Ok(pr) = serde_json::from_str::<ReverbPresetData>(&txt) {
                self.apply_reverb_preset(ch, &pr);
                AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &path);
                self.config.save();
            }
        }
    }

    pub(crate) fn load_eq_preset_from_path(&mut self, ch: usize, path: PathBuf) {
        if ch >= NUM_CHANNELS {
            return;
        }
        if let Ok(txt) = fs::read_to_string(&path) {
            if let Ok(pr) = serde_json::from_str::<EqPresetData>(&txt) {
                let c = &self.shared.channels[ch];
                c.eq_preamp_db
                    .store(f32_to_bits(pr.eq_preamp_db), Ordering::Relaxed);
                for b in 0..12 {
                    let g = pr.eq_bands_db.get(b).copied().unwrap_or(0.0);
                    c.eq_bands_db[b].store(f32_to_bits(g), Ordering::Relaxed);
                }
                AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &path);
                self.config.save();
            }
        }
    }

    fn vst_preset_matches_slot(info: &UiVstInfo, pr: &VstPresetFileData) -> bool {
        if info.name.eq_ignore_ascii_case(&pr.vst_name) {
            return true;
        }
        if let Some(dp) = &pr.dll_path {
            let preset_fname = Path::new(dp).file_name().and_then(|s| s.to_str());
            let slot_fname = info.dll_path.file_name().and_then(|s| s.to_str());
            if let (Some(a), Some(b)) = (preset_fname, slot_fname) {
                if a.eq_ignore_ascii_case(b) {
                    return true;
                }
            }
        }
        false
    }

    pub(crate) fn load_channel_vst_preset_from_path(
        &mut self,
        ch: usize,
        slot_idx_opt: Option<usize>,
        path: PathBuf,
    ) {
        if ch >= NUM_CHANNELS {
            return;
        }
        let Ok(txt) = fs::read_to_string(&path) else {
            return;
        };
        let Ok(pr) = serde_json::from_str::<VstPresetFileData>(&txt) else {
            return;
        };

        let target_info = if let Some(idx) = slot_idx_opt {
            self.channel_vst_ui[ch]
                .get(idx)
                .filter(|info| Self::vst_preset_matches_slot(info, &pr))
                .cloned()
        } else {
            self.channel_vst_ui[ch]
                .iter()
                .find(|info| Self::vst_preset_matches_slot(info, &pr))
                .cloned()
        };

        let Some(info) = target_info else {
            show_windows_error_dialog(
                "VST2 Preset Mismatch",
                &format!(
                    "Preset '{}' does not match the target VST2 slot on Channel {:02}.",
                    pr.vst_name,
                    ch + 1
                ),
            );
            return;
        };

        let _ = self.audio_tx.send(AudioCmd::ApplyChannelVstState {
            ch,
            slot_id: info.id,
            state: pr.state,
        });
        AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &path);
        self.config.save();
    }

    pub(crate) fn load_master_vst_preset_from_path(
        &mut self,
        slot_idx_opt: Option<usize>,
        path: PathBuf,
    ) {
        let Ok(txt) = fs::read_to_string(&path) else {
            return;
        };
        let Ok(pr) = serde_json::from_str::<VstPresetFileData>(&txt) else {
            return;
        };

        let target_info = if let Some(idx) = slot_idx_opt {
            self.master_vst_ui
                .get(idx)
                .filter(|info| Self::vst_preset_matches_slot(info, &pr))
                .cloned()
        } else {
            self.master_vst_ui
                .iter()
                .find(|info| Self::vst_preset_matches_slot(info, &pr))
                .cloned()
        };

        let Some(info) = target_info else {
            show_windows_error_dialog(
                "VST2 Preset Mismatch",
                &format!(
                    "Preset '{}' does not match the target Master VST2 slot.",
                    pr.vst_name
                ),
            );
            return;
        };

        let _ = self.audio_tx.send(AudioCmd::ApplyMasterVstState {
            slot_id: info.id,
            state: pr.state,
        });
        AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &path);
        self.config.save();
    }

    // ========================================================================
    // DEFERRED FILE DIALOG EXECUTION (OUTSIDE EGUI RENDER PASS)
    // ========================================================================
    pub(crate) fn process_pending_file_dialog(&mut self) {
        let Some(req) = self.pending_file_dialog.take() else {
            return;
        };

        match req {
            PendingFileDialog::LoadGlobalSf2 => {
                let mut dlg = rfd::FileDialog::new().add_filter("SoundFont (.sf2, .sf3)", &["sf2", "sf3"]);
                if let Some(dir) = &self.config.last_sf2_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(path) = dlg.pick_file() {
                    self.load_global_sf2_from_path(path);
                }
                if self.resume_play_after_output_prompt {
                    self.resume_play_after_output_prompt = false;
                    if self.global_sf2.is_some() && self.midi_loaded_song.is_some() {
                        let _ = self.audio_tx.send(AudioCmd::MidiPlay);
                    }
                }
            }
            PendingFileDialog::LoadChannelSf2 { ch } => {
                let mut dlg = rfd::FileDialog::new().add_filter("SoundFont (.sf2, .sf3)", &["sf2", "sf3"]);
                if let Some(dir) = &self.config.last_sf2_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(path) = dlg.pick_file() {
                    self.load_channel_custom_sf2(ch, path);
                }
            }
            PendingFileDialog::BrowseExplorerSf2 => {
                let mut dlg = rfd::FileDialog::new().add_filter("SoundFont (.sf2, .sf3)", &["sf2", "sf3"]);
                if let Some(dir) = &self.config.last_sf2_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(path) = dlg.pick_file() {
                    self.load_explorer_sf2_from_path(path);
                }
            }
            PendingFileDialog::OpenMidiFile => {
                let mut dlg = rfd::FileDialog::new()
                    .add_filter("MIDI & TabIt Files", &["mid", "midi", "tbt"]);
                if let Some(dir) = &self.config.last_midi_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(path) = dlg.pick_file() {
                    self.add_midi_files_to_playlist(vec![path], true);
                }
            }
            PendingFileDialog::AddMidiPlaylistFiles => {
                let mut dlg = rfd::FileDialog::new()
                    .add_filter("MIDI & TabIt Files", &["mid", "midi", "tbt"]);
                if let Some(dir) = &self.config.last_midi_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(paths) = dlg.pick_files() {
                    self.add_midi_files_to_playlist(paths, false);
                }
            }
            PendingFileDialog::SaveSession => {
                let mut dlg = rfd::FileDialog::new().add_filter("rSynth Session", &["json"]);
                if let Some(dir) = &self.config.last_session_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(path) = dlg.save_file() {
                    self.save_session_to_path(path);
                }
            }
            PendingFileDialog::LoadSession => {
                let mut dlg = rfd::FileDialog::new().add_filter("rSynth Session", &["json"]);
                if let Some(dir) = &self.config.last_session_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(path) = dlg.pick_file() {
                    self.load_session_from_path(path);
                }
            }
            PendingFileDialog::StopRecordingSaveAs => {
                let mut dlg = rfd::FileDialog::new()
                    .add_filter("24-bit WAV", &["wav"])
                    .set_file_name("rSynth_Recording.wav");
                if let Some(dir) = &self.config.last_rec_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                let save_to = dlg.save_file();
                if let Some(ref p) = save_to {
                    AppConfig::populate_dir_if_empty(&mut self.config.last_rec_dir, p);
                    self.config.save();
                }
                let _ = self
                    .audio_tx
                    .send(AudioCmd::StopRecording { save_to });
                self.active_temp_rec_path = None;
            }
            PendingFileDialog::AddChannelVst { ch } => {
                let mut dlg = rfd::FileDialog::new().add_filter("VST2 Plugin", &["dll"]);
                if let Some(dir) = &self.config.last_vst_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(p) = dlg.pick_file() {
                    self.load_channel_vst_from_path(ch, p, false);
                }
            }
            PendingFileDialog::AddMasterVst => {
                let mut dlg = rfd::FileDialog::new().add_filter("VST2 Plugin", &["dll"]);
                if let Some(dir) = &self.config.last_vst_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(p) = dlg.pick_file() {
                    self.load_master_vst_from_path(p, false);
                }
            }
            PendingFileDialog::SaveReverb { ch } => {
                let mut dlg = rfd::FileDialog::new().add_filter("Reverb Preset", &["reverb.json"]);
                if let Some(dir) = &self.config.last_fx_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(raw_p) = dlg.save_file() {
                    let p = ensure_compound_extension(raw_p, ".reverb.json");
                    let c = &self.shared.channels[ch];
                    let preset = ReverbPresetData {
                        reverb_algo: c.reverb_algo.load(Ordering::Relaxed),
                        reverb_mix: bits_to_f32(c.reverb_mix.load(Ordering::Relaxed)),
                        reverb_dry_db: bits_to_f32(c.reverb_dry_db.load(Ordering::Relaxed)),
                        reverb_size: bits_to_f32(c.reverb_size.load(Ordering::Relaxed)),
                        reverb_width: bits_to_f32(c.reverb_width.load(Ordering::Relaxed)),
                        reverb_damp: bits_to_f32(c.reverb_damp.load(Ordering::Relaxed)),
                        reverb_feedback: bits_to_f32(c.reverb_feedback.load(Ordering::Relaxed)),
                    };
                    if let Ok(json) = serde_json::to_string_pretty(&preset) {
                        let _ = fs::write(&p, json);
                        AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &p);
                        self.config.save();
                    }
                }
            }
            PendingFileDialog::LoadReverb { ch } => {
                let mut dlg = rfd::FileDialog::new()
                    .add_filter("Reverb Preset", &["reverb.json", "vfxb"]);
                if let Some(dir) = &self.config.last_fx_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(p) = dlg.pick_file() {
                    self.load_reverb_preset_from_path(ch, p);
                }
            }
            PendingFileDialog::LoadReverbVfxb { ch } => {
                let mut dlg = rfd::FileDialog::new()
                    .add_filter("VSampler Reverb Bank (*.vfxb)", &["vfxb"]);
                if let Some(dir) = &self.config.last_fx_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(p) = dlg.pick_file() {
                    self.load_reverb_preset_from_path(ch, p);
                }
            }
            PendingFileDialog::LoadChannelVsti { ch } => {
                let mut dlg =
                    rfd::FileDialog::new().add_filter("64-bit VST2i Instrument (*.dll)", &["dll"]);
                if let Some(dir) = &self.config.last_vst_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(p) = dlg.pick_file() {
                    self.load_channel_vsti_from_path(ch, p, false);
                }
            }
            PendingFileDialog::SaveChannelVstiPreset { ch } => {
                if let Some(info) = self.channel_vsti_ui[ch].clone() {
                    if let Some(st) = self.request_channel_vsti_state(ch) {
                        let safe_vst = sanitize_filename_component(&info.name);
                        let suffix = format!(".{}.vst.json", safe_vst);
                        let default_fname = format!("Preset{}", suffix);
                        let mut dlg = rfd::FileDialog::new()
                            .add_filter(&format!("{} Preset", info.name), &["vst.json"])
                            .set_file_name(&default_fname);
                        if let Some(dir) = &self.config.last_fx_dir {
                            if !dir.trim().is_empty() {
                                dlg = dlg.set_directory(dir);
                            }
                        }
                        if let Some(raw_p) = dlg.save_file() {
                            let p = ensure_compound_extension(raw_p, &suffix);
                            let preset = VstPresetFileData {
                                vst_name: info.name.clone(),
                                dll_path: Some(info.dll_path.to_string_lossy().to_string()),
                                state: st,
                            };
                            if let Ok(json) = serde_json::to_string_pretty(&preset) {
                                let _ = fs::write(&p, json);
                                AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &p);
                                self.config.save();
                            }
                        }
                    }
                }
            }
            PendingFileDialog::LoadChannelVstiPreset { ch } => {
                if let Some(info) = self.channel_vsti_ui[ch].clone() {
                    let safe_vst = sanitize_filename_component(&info.name);
                    let specific_ext = format!("{}.vst.json", safe_vst);
                    let mut dlg = rfd::FileDialog::new().add_filter(
                        &format!("{} Preset (*{})", info.name, specific_ext),
                        &[specific_ext.as_str()],
                    );
                    if let Some(dir) = &self.config.last_fx_dir {
                        if !dir.trim().is_empty() {
                            dlg = dlg.set_directory(dir);
                        }
                    }
                    if let Some(p) = dlg.pick_file() {
                        self.load_channel_vsti_preset_from_path(ch, p);
                    }
                }
            }
            PendingFileDialog::SaveEq { ch } => {
                let mut dlg = rfd::FileDialog::new().add_filter("EQ Preset", &["eq.json"]);
                if let Some(dir) = &self.config.last_fx_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(raw_p) = dlg.save_file() {
                    let p = ensure_compound_extension(raw_p, ".eq.json");
                    let c = &self.shared.channels[ch];
                    let pre_db = bits_to_f32(c.eq_preamp_db.load(Ordering::Relaxed));
                    let bands: Vec<f32> = (0..12)
                        .map(|b| bits_to_f32(c.eq_bands_db[b].load(Ordering::Relaxed)))
                        .collect();
                    let preset = EqPresetData {
                        eq_preamp_db: pre_db,
                        eq_bands_db: bands,
                    };
                    if let Ok(json) = serde_json::to_string_pretty(&preset) {
                        let _ = fs::write(&p, json);
                        AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &p);
                        self.config.save();
                    }
                }
            }
            PendingFileDialog::LoadEq { ch } => {
                let mut dlg = rfd::FileDialog::new().add_filter("EQ Preset", &["eq.json"]);
                if let Some(dir) = &self.config.last_fx_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(p) = dlg.pick_file() {
                    self.load_eq_preset_from_path(ch, p);
                }
            }
            PendingFileDialog::SaveExtraFx { ch, kind } => {
                if ch < NUM_CHANNELS {
                    let suffix = kind.suffix();
                    let filter_name = format!("{} Preset", kind.label());
                    let mut dlg = rfd::FileDialog::new()
                        .add_filter(&filter_name, &[kind.ext()]);
                    if let Some(dir) = &self.config.last_fx_dir {
                        if !dir.trim().is_empty() {
                            dlg = dlg.set_directory(dir);
                        }
                    }
                    if let Some(raw_p) = dlg.save_file() {
                        let p = ensure_compound_extension(raw_p, &suffix);
                        let ef = &self.shared.channels[ch].extra_fx;
                        let json_res = match kind {
                            ExtraFxKind::SimpleDelay => {
                                serde_json::to_string_pretty(&SimpleDelayPresetData::from_atomics(ef))
                            }
                            ExtraFxKind::FourTapDelay => {
                                serde_json::to_string_pretty(&FourTapDelayPresetData::from_atomics(ef))
                            }
                            ExtraFxKind::Compressor => {
                                serde_json::to_string_pretty(&CompressorPresetData::from_atomics(ef))
                            }
                            ExtraFxKind::Chorus => {
                                serde_json::to_string_pretty(&ChorusPresetData::from_atomics(ef))
                            }
                            ExtraFxKind::Flanger => {
                                serde_json::to_string_pretty(&FlangerPresetData::from_atomics(ef))
                            }
                            ExtraFxKind::Phaser => {
                                serde_json::to_string_pretty(&PhaserPresetData::from_atomics(ef))
                            }
                            ExtraFxKind::Distortion => {
                                serde_json::to_string_pretty(&DistortionPresetData::from_atomics(ef))
                            }
                        };
                        if let Ok(json) = json_res {
                            let _ = fs::write(&p, json);
                            AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &p);
                            self.config.save();
                        }
                    }
                }
            }
            PendingFileDialog::LoadExtraFx { ch, kind } => {
                if ch < NUM_CHANNELS {
                    let filter_name = format!("{} Preset", kind.label());
                    let mut dlg = rfd::FileDialog::new()
                        .add_filter(&filter_name, &[kind.ext()]);
                    if let Some(dir) = &self.config.last_fx_dir {
                        if !dir.trim().is_empty() {
                            dlg = dlg.set_directory(dir);
                        }
                    }
                    if let Some(p) = dlg.pick_file() {
                        if let Ok(txt) = fs::read_to_string(&p) {
                            let ef = &self.shared.channels[ch].extra_fx;
                            let applied = match kind {
                                ExtraFxKind::SimpleDelay => {
                                    serde_json::from_str::<SimpleDelayPresetData>(&txt)
                                        .map(|pr| pr.apply_to_atomics(ef))
                                        .is_ok()
                                }
                                ExtraFxKind::FourTapDelay => {
                                    serde_json::from_str::<FourTapDelayPresetData>(&txt)
                                        .map(|pr| pr.apply_to_atomics(ef))
                                        .is_ok()
                                }
                                ExtraFxKind::Compressor => {
                                    serde_json::from_str::<CompressorPresetData>(&txt)
                                        .map(|pr| pr.apply_to_atomics(ef))
                                        .is_ok()
                                }
                                ExtraFxKind::Chorus => {
                                    serde_json::from_str::<ChorusPresetData>(&txt)
                                        .map(|pr| pr.apply_to_atomics(ef))
                                        .is_ok()
                                }
                                ExtraFxKind::Flanger => {
                                    serde_json::from_str::<FlangerPresetData>(&txt)
                                        .map(|pr| pr.apply_to_atomics(ef))
                                        .is_ok()
                                }
                                ExtraFxKind::Phaser => {
                                    serde_json::from_str::<PhaserPresetData>(&txt)
                                        .map(|pr| pr.apply_to_atomics(ef))
                                        .is_ok()
                                }
                                ExtraFxKind::Distortion => {
                                    serde_json::from_str::<DistortionPresetData>(&txt)
                                        .map(|pr| pr.apply_to_atomics(ef))
                                        .is_ok()
                                }
                            };
                            if applied {
                                AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &p);
                                self.config.save();
                            }
                        }
                    }
                }
            }
            PendingFileDialog::SaveChannelVstPreset { ch, slot_idx } => {
                if let Some(info) = self.channel_vst_ui[ch].get(slot_idx).cloned() {
                    if let Some(st) = self.request_channel_vst_state(ch, info.id) {
                        let safe_vst = sanitize_filename_component(&info.name);
                        let suffix = format!(".{}.vst.json", safe_vst);
                        let default_fname = format!("Preset{}", suffix);
                        let mut dlg = rfd::FileDialog::new()
                            .add_filter(&format!("{} Preset", info.name), &["vst.json"])
                            .set_file_name(&default_fname);
                        if let Some(dir) = &self.config.last_fx_dir {
                            if !dir.trim().is_empty() {
                                dlg = dlg.set_directory(dir);
                            }
                        }
                        if let Some(raw_p) = dlg.save_file() {
                            let p = ensure_compound_extension(raw_p, &suffix);
                            let preset = VstPresetFileData {
                                vst_name: info.name.clone(),
                                dll_path: Some(info.dll_path.to_string_lossy().to_string()),
                                state: st,
                            };
                            if let Ok(json) = serde_json::to_string_pretty(&preset) {
                                let _ = fs::write(&p, json);
                                AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &p);
                                self.config.save();
                            }
                        }
                    }
                }
            }
            PendingFileDialog::LoadChannelVstPreset { ch, slot_idx } => {
                if let Some(info) = self.channel_vst_ui[ch].get(slot_idx).cloned() {
                    let safe_vst = sanitize_filename_component(&info.name);
                    let specific_ext = format!("{}.vst.json", safe_vst);
                    let mut dlg = rfd::FileDialog::new().add_filter(
                        &format!("{} Preset (*{})", info.name, specific_ext),
                        &[specific_ext.as_str()],
                    );
                    if let Some(dir) = &self.config.last_fx_dir {
                        if !dir.trim().is_empty() {
                            dlg = dlg.set_directory(dir);
                        }
                    }
                    if let Some(p) = dlg.pick_file() {
                        self.load_channel_vst_preset_from_path(ch, Some(slot_idx), p);
                    }
                }
            }
            PendingFileDialog::SaveMasterVstPreset { slot_idx } => {
                if let Some(info) = self.master_vst_ui.get(slot_idx).cloned() {
                    if let Some(st) = self.request_master_vst_state(info.id) {
                        let safe_vst = sanitize_filename_component(&info.name);
                        let suffix = format!(".{}.vst.json", safe_vst);
                        let default_fname = format!("Preset{}", suffix);
                        let mut dlg = rfd::FileDialog::new()
                            .add_filter(&format!("{} Preset", info.name), &["vst.json"])
                            .set_file_name(&default_fname);
                        if let Some(dir) = &self.config.last_fx_dir {
                            if !dir.trim().is_empty() {
                                dlg = dlg.set_directory(dir);
                            }
                        }
                        if let Some(raw_p) = dlg.save_file() {
                            let p = ensure_compound_extension(raw_p, &suffix);
                            let preset = VstPresetFileData {
                                vst_name: info.name.clone(),
                                dll_path: Some(info.dll_path.to_string_lossy().to_string()),
                                state: st,
                            };
                            if let Ok(json) = serde_json::to_string_pretty(&preset) {
                                let _ = fs::write(&p, json);
                                AppConfig::populate_dir_if_empty(&mut self.config.last_fx_dir, &p);
                                self.config.save();
                            }
                        }
                    }
                }
            }
            PendingFileDialog::LoadMasterVstPreset { slot_idx } => {
                if let Some(info) = self.master_vst_ui.get(slot_idx).cloned() {
                    let safe_vst = sanitize_filename_component(&info.name);
                    let specific_ext = format!("{}.vst.json", safe_vst);
                    let mut dlg = rfd::FileDialog::new().add_filter(
                        &format!("{} Preset (*{})", info.name, specific_ext),
                        &[specific_ext.as_str()],
                    );
                    if let Some(dir) = &self.config.last_fx_dir {
                        if !dir.trim().is_empty() {
                            dlg = dlg.set_directory(dir);
                        }
                    }
                    if let Some(p) = dlg.pick_file() {
                        self.load_master_vst_preset_from_path(Some(slot_idx), p);
                    }
                }
            }
            PendingFileDialog::BrowseConfigDir { target } => {
                let current_val = match target {
                    ConfigDirTarget::Sf2 => self.config.last_sf2_dir.clone(),
                    ConfigDirTarget::Midi => self.config.last_midi_dir.clone(),
                    ConfigDirTarget::Vst => self.config.last_vst_dir.clone(),
                    ConfigDirTarget::Fx => self.config.last_fx_dir.clone(),
                    ConfigDirTarget::Session => self.config.last_session_dir.clone(),
                    ConfigDirTarget::Rec => self.config.last_rec_dir.clone(),
                };
                let mut dlg = rfd::FileDialog::new();
                if let Some(dir) = current_val {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir.trim());
                    }
                }
                if let Some(folder) = dlg.pick_folder() {
                    let s = Some(folder.to_string_lossy().to_string());
                    match target {
                        ConfigDirTarget::Sf2 => self.config.last_sf2_dir = s,
                        ConfigDirTarget::Midi => self.config.last_midi_dir = s,
                        ConfigDirTarget::Vst => self.config.last_vst_dir = s,
                        ConfigDirTarget::Fx => self.config.last_fx_dir = s,
                        ConfigDirTarget::Session => self.config.last_session_dir = s,
                        ConfigDirTarget::Rec => self.config.last_rec_dir = s,
                    }
                    self.config.save();
                }
            }
            PendingFileDialog::ExportTbtToMidi { source_path } => {
                let stem = source_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("converted");
                let default_name = format!("{}.mid", stem);
                let mut dlg = rfd::FileDialog::new()
                    .add_filter("Standard MIDI File", &["mid"])
                    .set_file_name(&default_name);
                if let Some(parent) = source_path.parent().filter(|p| p.exists()) {
                    dlg = dlg.set_directory(parent);
                } else if let Some(dir) = &self.config.last_midi_dir {
                    if !dir.trim().is_empty() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(mut out_path) = dlg.save_file() {
                    if out_path.extension().is_none() {
                        out_path.set_extension("mid");
                    }
                    match fs::read(&source_path) {
                        Ok(raw) => match tbt::tbt_to_midi_bytes(&raw) {
                            Ok(midi_bytes) => {
                                if let Err(e) = fs::write(&out_path, midi_bytes) {
                                    show_windows_error_dialog(
                                        "TabIt Export Error",
                                        &format!("Failed to write MIDI file: {}", e),
                                    );
                                } else {
                                    AppConfig::populate_dir_if_empty(
                                        &mut self.config.last_midi_dir,
                                        &out_path,
                                    );
                                    self.config.save();
                                }
                            }
                            Err(err) => {
                                show_windows_error_dialog("TabIt Export Error", &err);
                            }
                        },
                        Err(e) => {
                            show_windows_error_dialog(
                                "TabIt Export Error",
                                &format!("Failed to read .tbt file: {}", e),
                            );
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn active_theme_index(&self) -> usize {
        self.themes
            .iter()
            .position(|t| t.name.eq_ignore_ascii_case(&self.config.active_theme_name))
            .unwrap_or(0)
    }

    pub(crate) fn active_theme_colors(&self) -> ThemeColors {
        self.themes
            .get(self.active_theme_index())
            .map(|t| t.colors.clone())
            .unwrap_or_default()
    }

    pub(crate) fn active_palette(&self) -> ThemePalette {
        ThemePalette::from_colors(&self.active_theme_colors())
    }

    pub(crate) fn apply_active_theme(&self, ctx: &egui::Context) {
        let colors = self.active_theme_colors();
        apply_theme_to_egui(ctx, &colors);
    }

    pub(crate) fn ensure_logo_texture(&mut self, ctx: &egui::Context) -> egui::TextureHandle {
        self.about_logo_texture
            .get_or_insert_with(|| {
                let (rgba, w, h) = load_embedded_logo_rgba();
                let color_img = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    &rgba,
                );
                ctx.load_texture(
                    "rophsynth_about_logo",
                    color_img,
                    egui::TextureOptions::LINEAR,
                )
            })
            .clone()
    }
    pub(crate) fn open_paths_from_cli(
        &mut self,
        paths: Vec<PathBuf>,
        allow_default_generaluser: bool,
    ) -> (bool, bool) {
        let mut cli_session: Option<PathBuf> = None;
        let mut cli_sf2: Option<PathBuf> = None;
        let mut cli_midi_paths: Vec<PathBuf> = Vec::new();
        for p in paths {
            if !p.is_file() {
                continue;
            }
            let fname_lower = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let ext_lower = p
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();

            if matches!(ext_lower.as_str(), "sf2" | "sf3") {
                cli_sf2 = Some(p);
            } else if matches!(ext_lower.as_str(), "mid" | "midi" | "tbt") {
                cli_midi_paths.push(p);
            } else if ext_lower == "json"
                && !fname_lower.ends_with(".reverb.json")
                && !fname_lower.ends_with(".eq.json")
                && !fname_lower.ends_with(".vst.json")
                && cli_session.is_none()
            {
                if let Ok(txt) = fs::read_to_string(&p) {
                    if serde_json::from_str::<MixerSessionData>(&txt).is_ok() {
                        cli_session = Some(p);
                    }
                }
            }
        }

        let loaded_sf2_or_session = cli_sf2.is_some() || cli_session.is_some();
        let mut handled_cli_file = false;
        if let Some(sess_path) = cli_session {
            self.load_session_from_path(sess_path);
            handled_cli_file = true;
        }
        if let Some(sf2_path) = cli_sf2 {
            self.load_global_sf2_from_path(sf2_path);
            handled_cli_file = true;
        } else if allow_default_generaluser
            && self.config.always_load_generaluser_gs
            && self.global_sf2.is_none()
            && self.sf_active_global_req.is_none()
        {
            self.load_embedded_generaluser_global();
        }
        if !cli_midi_paths.is_empty() {
            self.active_tab = ActiveTab::MidiPlayer;
            self.add_midi_files_to_playlist(cli_midi_paths, true);
            handled_cli_file = true;
        }
        (handled_cli_file, loaded_sf2_or_session)
    }

    pub(crate) fn poll_single_instance_messages(&mut self, ctx: &egui::Context) {
        let mut focus_requested = false;
        while let Ok(msg) = self.single_instance_rx.try_recv() {
            match msg {
                SingleInstanceMsg::Focus => {
                    focus_requested = true;
                }
                SingleInstanceMsg::OpenFiles(paths) => {
                    focus_requested = true;
                    let (handled, _) = self.open_paths_from_cli(paths, false);
                    if handled {
                        self.prompt_resume_last_session = None;
                    }
                }
            }
        }
        if focus_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }
}

impl eframe::App for RophSynthApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.vst_gui_manager.pump_idle();
        self.poll_sf_loads();
        self.poll_single_instance_messages(ctx);

        // Check if the MIDI File Sequencer reached the end of the current song
        let finish_count = self
            .shared
            .midi_song_finished_count
            .load(Ordering::Relaxed);
        if finish_count != self.last_observed_song_finish_count {
            self.last_observed_song_finish_count = finish_count;
            self.advance_playlist_next(true);
        }

        if self.config.autosave_enabled
            && self.config.autosave_minutes > 0
            && self.prompt_restore_autosave.is_none()
        {
            let interval_secs = (self.config.autosave_minutes as u64) * 60;
            if self.last_autosave_tick.elapsed().as_secs() >= interval_secs {
                self.last_autosave_tick = Instant::now();
                self.write_autosave_file(true);
            }
        }

        let title = if let Some(s_name) = &self.session_name {
            format!("rSynth {} - {}", APP_VERSION, s_name)
        } else {
            format!("rSynth {}", APP_VERSION)
        };
        if self.last_window_title != title {
            self.last_window_title = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close_now {
            if self.session_path.is_some() && self.has_unsaved_session_changes() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.prompt_unsaved_exit = true;
            } else {
                self.allow_close_now = true;
            }
        }

        self.drop_zones = UiDropZones::default();

        let pal = self.active_palette();
        self.render_title_bar(ctx);
        self.render_top_bar(ctx);

        match self.active_tab {
            ActiveTab::Mixer => self.render_mixer_tab(ctx),
            ActiveTab::Sf2Explorer => self.render_sf2_explorer_tab(ctx),
            ActiveTab::MidiPlayer => self.render_midi_player_tab(ctx),
            ActiveTab::Config => self.render_config_tab(ctx),
        }

        self.render_popups(ctx);
        self.render_drag_and_drop_overlay(ctx);
        self.handle_dropped_files(ctx);

        // Crisp 1px outer frame border for borderless window definition
        let outer = ctx.screen_rect();
        let border_painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("rsynth_borderless_frame"),
        ));
        border_painter.rect_stroke(
            outer.shrink(0.5),
            egui::Rounding::ZERO,
            egui::Stroke::new(1.0_f32, pal.border),
        );

        self.process_pending_file_dialog();

        let now_ms = self.shared.elapsed_ms();
        let last_midi_ms = self.shared.global_midi_activity_ms.load(Ordering::Relaxed);
        let recent_midi = last_midi_ms > 0 && now_ms.saturating_sub(last_midi_ms) < 600;
        let has_meter_activity = {
            let meter_live = |c: &ChannelAtomics| {
                bits_to_f32(c.peak_out_l.load(Ordering::Relaxed)) > 1e-4
                    || bits_to_f32(c.peak_out_r.load(Ordering::Relaxed)) > 1e-4
                    || bits_to_f32(c.peak_inst_l.load(Ordering::Relaxed)) > 1e-4
                    || bits_to_f32(c.peak_inst_r.load(Ordering::Relaxed)) > 1e-4
            };
            meter_live(&self.shared.master) || self.shared.channels.iter().any(meter_live)
        };
        let sf_loading = !self.sf_active_loads.is_empty();
        let ui_active = self.shared.midi_playing.load(Ordering::Relaxed)
            || self.shared.is_recording.load(Ordering::Relaxed)
            || self.shared.active_polyphony.load(Ordering::Relaxed) > 0
            || self.pending_file_dialog.is_some()
            || recent_midi
            || has_meter_activity;

        let repaint_delay = if sf_loading {
            std::time::Duration::from_millis(16)
        } else if ui_active {
            std::time::Duration::from_millis(33)
        } else {
            std::time::Duration::from_millis(250)
        };
        ctx.request_repaint_after(repaint_delay);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.shared.is_recording.load(Ordering::Relaxed) {
            let _ = self
                .audio_tx
                .send(AudioCmd::StopRecording { save_to: None });
        }

        for ch in 0..NUM_CHANNELS {
            self.unload_channel_vsti(ch);
            self.unload_all_channel_vsts(ch);
        }
        self.unload_all_master_vsts();

        let _ = self.midi_out_tx.send(MidiOutCmd::Close);
        self.pipe_control.shutdown();

        self.clear_autosave_dirty_flag();

        if let Some(p) = &self.session_path {
            self.config.last_session_path = Some(p.to_string_lossy().to_string());
        } else {
            self.config.last_session_path = None;
        }
        self.config.save();
    }
}

// ============================================================================
// ENTRY POINT
// ============================================================================
fn is_remote_desktop_session() -> bool {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
            windows_sys::Win32::UI::WindowsAndMessaging::SM_REMOTESESSION,
        ) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn main() {
    install_panic_hook();

    let raw_args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let Some(single_instance) = acquire_single_instance_or_forward(&raw_args) else {
        return;
    };
    let single_instance_rx = single_instance.rx().clone();
    let single_instance_ctx_slot = single_instance.ctx_slot();

    let force_wgpu = raw_args
        .iter()
        .any(|a| a == "--wgpu" || a == "--wgpu-fallback");
    let force_glow = raw_args.iter().any(|a| a == "--glow");
    let fallback_attempted = raw_args.iter().any(|a| a == "--wgpu-fallback");
    let in_remote_session = is_remote_desktop_session();

    let use_wgpu =
        force_wgpu || (!force_glow && (in_remote_session || cfg!(target_os = "macos")));

    let icon = build_app_icon();
    let app_title = format!("rSynth {}", APP_VERSION);
    let mut native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(&app_title)
            .with_decorations(false)
            .with_inner_size([972.0, 696.0])
            .with_min_inner_size([972.0, 696.0])
            .with_max_inner_size([972.0, 696.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(icon),
        ..Default::default()
    };

    if use_wgpu {
        let mut wgpu_options = eframe::egui_wgpu::WgpuConfiguration::default();
        wgpu_options.supported_backends = if in_remote_session {
            eframe::egui_wgpu::wgpu::Backends::DX12
        } else {
            eframe::egui_wgpu::wgpu::Backends::PRIMARY
        };
        native_options.renderer = eframe::Renderer::Wgpu;
        native_options.wgpu_options = wgpu_options;
    } else {
        native_options.renderer = eframe::Renderer::Glow;
    }

    let run_res = eframe::run_native(
        &app_title,
        native_options,
        Box::new(move |cc| {
            if let Ok(mut slot) = single_instance_ctx_slot.lock() {
                *slot = Some(cc.egui_ctx.clone());
            }
            match RophSynthApp::new(single_instance_rx) {
                Ok(app) => {
                    app.apply_active_theme(&cc.egui_ctx);
                    Ok(Box::new(app))
                }
                Err(err_msg) => {
                    show_windows_error_dialog("rSynth Startup Error", &err_msg);
                    std::process::exit(1);
                }
            }
        }),
    );

    // Release mutex/socket before potentially re-execing with --wgpu-fallback.
    drop(single_instance);

    if let Err(e) = run_res {
        if !use_wgpu && !force_glow && !fallback_attempted {
            if let Ok(exe_path) = std::env::current_exe() {
                let mut cmd = std::process::Command::new(exe_path);
                cmd.arg("--wgpu-fallback");
                for arg in &raw_args {
                    cmd.arg(arg);
                }
                if cmd.spawn().is_ok() {
                    return;
                }
            }
        }

        show_windows_error_dialog(
            "rSynth Window Error",
            &format!("Failed to start graphics window: {}", e),
        );
    }
}
