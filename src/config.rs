use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui;
use serde::{Deserialize, Serialize};

pub(crate) const APP_VERSION: &str = "2.9.1";
pub(crate) const NUM_CHANNELS: usize = 16;
pub(crate) const SYNTH_GAIN: f32 = 0.4;
pub(crate) const EMBEDDED_LOGO_PNG: &[u8] = include_bytes!("../assets/logo.png");
pub(crate) const EMBEDDED_GENERALUSER_SF3: &[u8] = include_bytes!("../assets/GeneralUser-GS.sf3");
pub(crate) const EMBEDDED_GENERALUSER_ID: &str = "<embedded:GeneralUser-GS>";
pub(crate) const EMBEDDED_GENERALUSER_DISPLAY_NAME: &str = "GeneralUser GS (Built-in)";
pub(crate) const EMBEDDED_DEMO_SESSION_JSON: &[u8] = include_bytes!("../assets/Kazenone.json");
pub(crate) const EMBEDDED_DEMO_MIDI_BYTES: &[u8] = include_bytes!("../assets/kazenone.mid");
pub(crate) const EMBEDDED_DEMO_MIDI_ID: &str = "<embedded:demo/kazenone.mid>";
pub(crate) const EMBEDDED_DEMO_MIDI_DISPLAY_NAME: &str = "Kazenone.mid";

include!(concat!(env!("OUT_DIR"), "/bundled_midis.rs"));

pub(crate) fn is_embedded_sf2_path(p: &Path) -> bool {
    p == Path::new(EMBEDDED_GENERALUSER_ID)
}

pub(crate) fn format_sf2_display_name(p: &Path) -> String {
    if is_embedded_sf2_path(p) {
        EMBEDDED_GENERALUSER_DISPLAY_NAME.to_string()
    } else {
        p.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("SoundFont.sf2/3")
            .to_string()
    }
}

pub(crate) fn is_embedded_midi_path(p: &Path) -> bool {
    let s = p.to_string_lossy();
    s == EMBEDDED_DEMO_MIDI_ID || BUNDLED_MIDIS.iter().any(|(id, _, _)| *id == s)
}

pub(crate) fn resolve_embedded_midi_bytes(p: &Path) -> Option<(&'static str, &'static [u8])> {
    let s = p.to_string_lossy();
    if s == EMBEDDED_DEMO_MIDI_ID {
        return Some((EMBEDDED_DEMO_MIDI_DISPLAY_NAME, EMBEDDED_DEMO_MIDI_BYTES));
    }
    BUNDLED_MIDIS
        .iter()
        .find(|(id, _, _)| *id == s)
        .map(|(_, name, bytes)| (*name, *bytes))
}

pub(crate) fn format_midi_display_name(p: &Path) -> String {
    if let Some((name, _)) = resolve_embedded_midi_bytes(p) {
        name.to_string()
    } else {
        p.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("song.mid")
            .to_string()
    }
}

pub(crate) fn default_true() -> bool {
    true
}
pub(crate) fn default_autosave_minutes() -> u32 {
    5
}
pub(crate) fn default_note_fade_ms() -> u32 {
    150
}
pub(crate) fn default_note_dim_after_ms() -> u32 {
    750
}
pub(crate) fn default_note_dim_percent() -> u32 {
    60
}
pub(crate) fn default_synth_gain() -> f32 {
    SYNTH_GAIN
}
pub(crate) fn default_theme_name() -> String {
    "Midnight Studio".to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub(crate) enum SynthInterpolation {
    None,
    Linear,
    #[default]
    Point4,
    Sinc7,
}

impl SynthInterpolation {
    pub(crate) const ALL: [Self; 4] = [Self::None, Self::Linear, Self::Point4, Self::Sinc7];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::None => "Nearest Neighbor",
            Self::Linear => "Linear (2-point)",
            Self::Point4 => "Cubic (4-point)",
            Self::Sinc7 => "Windowed Sinc (7-point)",
        }
    }

    pub(crate) fn short_desc(self) -> &'static str {
        match self {
            Self::None => "Sample-and-hold; gritty, retro aliasing on transposed notes.",
            Self::Linear => "Straight line between adjacent samples; fast and slightly softer.",
            Self::Point4 => "4-point cubic; balanced default with clean highs and low CPU.",
            Self::Sinc7 => "7-point windowed sinc; cleanest transposition, slightly higher CPU.",
        }
    }

    pub(crate) fn to_rsynth(self) -> rsynth_sf::Interpolation {
        match self {
            Self::None => rsynth_sf::Interpolation::None,
            Self::Linear => rsynth_sf::Interpolation::Linear,
            Self::Point4 => rsynth_sf::Interpolation::Point4,
            Self::Sinc7 => rsynth_sf::Interpolation::Sinc7,
        }
    }
}

// ============================================================================
// PERSISTENT APPLICATION CONFIG (rSynth Config.json) & AUTOSAVE
// ============================================================================
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AppConfig {
    #[serde(default)]
    pub(crate) debug: bool,
    #[serde(default)]
    pub(crate) firstrun: bool,
    #[serde(default)]
    pub(crate) always_load_generaluser_gs: bool,
    #[serde(default)]
    pub(crate) allow_rabit_pipe: bool,
    #[serde(default = "default_true")]
    pub(crate) rabit_ignore_other_midi: bool,
    #[serde(default = "default_true")]
    pub(crate) autosave_enabled: bool,
    #[serde(default = "default_autosave_minutes")]
    pub(crate) autosave_minutes: u32,
    #[serde(default = "default_true")]
    pub(crate) bypass_cc_remap_for_local_midi: bool,
    #[serde(default)]
    pub(crate) save_midi_input_while_recording: bool,
    #[serde(default = "default_note_fade_ms")]
    pub(crate) note_fade_ms: u32,
    #[serde(default = "default_note_dim_after_ms")]
    pub(crate) note_dim_after_ms: u32,
    #[serde(default = "default_note_dim_percent")]
    pub(crate) note_dim_percent: u32,
    #[serde(default = "default_synth_gain")]
    pub(crate) synth_gain: f32,
    #[serde(default)]
    pub(crate) synth_interpolation: SynthInterpolation,
    #[serde(default)]
    pub(crate) use_asio: bool,
    #[serde(default)]
    pub(crate) audio_output_device: Option<String>,
    #[serde(default)]
    pub(crate) audio_buffer_size: Option<u32>,
    #[serde(default)]
    pub(crate) midi_output_device: Option<String>,
    #[serde(default)]
    pub(crate) cc_remaps: BTreeMap<u8, u8>,
    #[serde(default)]
    pub(crate) last_sf2_dir: Option<String>,
    #[serde(default)]
    pub(crate) last_midi_dir: Option<String>,
    #[serde(default)]
    pub(crate) last_vst_dir: Option<String>,
    #[serde(default)]
    pub(crate) last_fx_dir: Option<String>,
    #[serde(default)]
    pub(crate) last_session_dir: Option<String>,
    #[serde(default)]
    pub(crate) last_rec_dir: Option<String>,
    #[serde(default = "default_theme_name")]
    pub(crate) active_theme_name: String,
    #[serde(default)]
    pub(crate) last_session_path: Option<String>,
    #[serde(default = "default_true")]
    pub(crate) detach_tool_windows: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            debug: false,
            firstrun: false,
            always_load_generaluser_gs: false,
            allow_rabit_pipe: false,
            rabit_ignore_other_midi: true,
            autosave_enabled: true,
            autosave_minutes: 5,
            bypass_cc_remap_for_local_midi: true,
            save_midi_input_while_recording: false,
            note_fade_ms: 150,
            note_dim_after_ms: 750,
            note_dim_percent: 60,
            synth_gain: SYNTH_GAIN,
            synth_interpolation: SynthInterpolation::default(),
            use_asio: false,
            audio_output_device: None,
            audio_buffer_size: None,
            midi_output_device: None,
            cc_remaps: BTreeMap::new(),
            last_sf2_dir: None,
            last_midi_dir: None,
            last_vst_dir: None,
            last_fx_dir: None,
            last_session_dir: None,
            last_rec_dir: None,
            active_theme_name: default_theme_name(),
            last_session_path: None,
            detach_tool_windows: true,
        }
    }
}

impl AppConfig {
    pub(crate) fn data_dir() -> PathBuf {
        #[cfg(target_os = "windows")]
        let base = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("LOCALAPPDATA")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            });

        #[cfg(target_os = "macos")]
        let base = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|h| PathBuf::from(h).join("Library").join("Application Support"));

        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".config"))
            });

        let base = base
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        let dir = base.join("rSynth");
        let _ = fs::create_dir_all(&dir);
        dir
    }

    pub(crate) fn config_path() -> PathBuf {
        Self::data_dir().join("rSynth Config.json")
    }

    pub(crate) fn autosave_path() -> PathBuf {
        Self::data_dir().join("rSynth Autosave.json")
    }

    pub(crate) fn temp_recording_path() -> PathBuf {
        Self::data_dir().join("rSynth_TempRec.wav")
    }

    pub(crate) fn debug_log_path() -> PathBuf {
        Self::data_dir().join("rSynth Debug.log")
    }

    pub(crate) fn crash_log_path() -> PathBuf {
        Self::data_dir().join("rSynth Crash.log")
    }

    fn ensure_default_subfolder(
        base: &Path,
        folder_name: &str,
        slot: &mut Option<String>,
    ) -> bool {
        let target = base.join(folder_name);
        if !target.exists() && fs::create_dir_all(&target).is_ok() {
            let is_unset = slot
                .as_ref()
                .map(|s| s.trim().is_empty())
                .unwrap_or(true);
            if is_unset {
                *slot = Some(target.to_string_lossy().to_string());
                return true;
            }
        }
        false
    }

    fn ensure_default_subfolders(cfg: &mut Self) -> bool {
        let base = Self::data_dir();
        let mut changed = false;
        changed |= Self::ensure_default_subfolder(&base, "Sessions", &mut cfg.last_session_dir);
        changed |= Self::ensure_default_subfolder(&base, "Presets", &mut cfg.last_fx_dir);
        changed |= Self::ensure_default_subfolder(&base, "Recordings", &mut cfg.last_rec_dir);
        let _ = fs::create_dir_all(base.join("themes"));
        changed
    }

    pub(crate) fn load() -> Self {
        let p = Self::config_path();
        let mut should_save = false;
        let mut cfg = if let Ok(text) = fs::read_to_string(&p) {
            if let Ok(mut loaded) = serde_json::from_str::<AppConfig>(&text) {
                loaded.note_fade_ms = loaded.note_fade_ms.min(1500);
                loaded.note_dim_after_ms = loaded.note_dim_after_ms.min(5000);
                loaded.note_dim_percent = loaded.note_dim_percent.min(100);
                loaded.synth_gain = if loaded.synth_gain.is_finite() {
                    loaded.synth_gain.clamp(0.05, 2.0)
                } else {
                    SYNTH_GAIN
                };
                if loaded.autosave_minutes == 0 {
                    loaded.autosave_minutes = 5;
                } else {
                    loaded.autosave_minutes = loaded.autosave_minutes.min(120);
                }
                loaded
            } else {
                should_save = true;
                Self::default()
            }
        } else {
            should_save = true;
            Self::default()
        };

        if Self::ensure_default_subfolders(&mut cfg) {
            should_save = true;
        }

        if should_save {
            cfg.save();
        }
        cfg
    }

    pub(crate) fn save(&self) {
        let p = Self::config_path();
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(p, json);
        }
    }

    pub(crate) fn populate_dir_if_empty(slot: &mut Option<String>, file_path: &Path) {
        let is_empty = slot
            .as_ref()
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if is_empty {
            if let Some(parent) = file_path.parent() {
                *slot = Some(parent.to_string_lossy().to_string());
            }
        }
    }
}

// ============================================================================
// DEBUG LOGGER (ENABLED WHEN "debug": true IN rSynth Config.json)
// ============================================================================
pub(crate) struct DebugLogger {
    pub(crate) enabled: AtomicBool,
    pub(crate) lines: Mutex<VecDeque<String>>,
    pub(crate) log_file: Mutex<Option<File>>,
}

impl DebugLogger {
    pub(crate) fn new(enabled: bool) -> Self {
        let file = if enabled {
            OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(AppConfig::debug_log_path())
                .ok()
        } else {
            None
        };
        let logger = Self {
            enabled: AtomicBool::new(enabled),
            lines: Mutex::new(VecDeque::with_capacity(400)),
            log_file: Mutex::new(file),
        };
        if enabled {
            logger.log(&format!(
                "rSynth {} Debug Logging Enabled (writing to rSynth Debug.log)",
                APP_VERSION
            ));
        }
        logger
    }

    #[allow(dead_code)]
    pub(crate) fn set_enabled(&self, enabled: bool) {
        let was = self.enabled.swap(enabled, Ordering::Relaxed);
        if enabled && !was {
            if let Ok(mut guard) = self.log_file.lock() {
                *guard = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(AppConfig::debug_log_path())
                    .ok();
            }
            self.log("Debug logging enabled.");
        }
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub(crate) fn log(&self, msg: &str) {
        if !self.is_enabled() {
            return;
        }
        if let Ok(mut q) = self.lines.try_lock() {
            if q.len() >= 350 {
                q.pop_front();
            }
            q.push_back(msg.to_string());
        }
        if let Ok(mut f_guard) = self.log_file.try_lock() {
            if let Some(f) = f_guard.as_mut() {
                let _ = writeln!(f, "{}", msg);
            }
        }
    }

    pub(crate) fn snapshot_lines(&self) -> Vec<String> {
        self.lines
            .lock()
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut q) = self.lines.lock() {
            q.clear();
        }
    }
}

// ============================================================================
// PLATFORM DIALOGS, FILE MANAGER, EMBEDDED LOGO ICON & TELEMETRY HELPERS
// ============================================================================
pub(crate) fn show_windows_error_dialog(title: &str, message: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let msg_w: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                msg_w.as_ptr(),
                title_w.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    #[cfg(not(windows))]
    {
        eprintln!("[{}] {}", title, message);
    }
}

pub(crate) fn open_directory_in_file_manager(path: &str) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

pub(crate) fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let msg = format!(
            "rSynth {} encountered an unexpected error:\n\n{}",
            APP_VERSION, info
        );
        let _ = fs::write(AppConfig::crash_log_path(), &msg);
        show_windows_error_dialog("rSynth Error", &msg);
    }));
}

pub(crate) fn sanitize_filename_component(raw: &str) -> String {
    let invalid = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if invalid.contains(&c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "VST2".to_string()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn ensure_compound_extension(path: PathBuf, suffix: &str) -> PathBuf {
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Preset");
    if fname
        .to_ascii_lowercase()
        .ends_with(&suffix.to_ascii_lowercase())
    {
        return path;
    }
    let stem = fname.strip_suffix(".json").unwrap_or(fname);
    let new_name = format!("{}{}", stem, suffix);
    path.with_file_name(new_name)
}

pub(crate) fn load_embedded_logo_rgba() -> (Vec<u8>, u32, u32) {
    if let Ok(img) = image::load_from_memory(EMBEDDED_LOGO_PNG) {
        let rgba_img = img.to_rgba8();
        let (w, h) = rgba_img.dimensions();
        return (rgba_img.into_raw(), w, h);
    }
    (vec![0, 0, 0, 255], 1, 1)
}

pub(crate) fn build_app_icon() -> egui::IconData {
    let (rgba, width, height) = load_embedded_logo_rgba();
    egui::IconData {
        rgba,
        width,
        height,
    }
}

pub(crate) struct ProcessTelemetry {
    pub(crate) last_sample: Instant,
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) prev_sys_idle: u64,
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) prev_sys_kernel: u64,
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) prev_sys_user: u64,
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) prev_proc_kernel: u64,
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) prev_proc_user: u64,
    pub(crate) cpu_percent: f32,
    pub(crate) ram_mb: f32,
}

impl ProcessTelemetry {
    pub(crate) fn new() -> Self {
        let mut s = Self {
            last_sample: Instant::now() - std::time::Duration::from_secs(2),
            #[cfg(any(windows, target_os = "linux"))]
            prev_sys_idle: 0,
            #[cfg(any(windows, target_os = "linux"))]
            prev_sys_kernel: 0,
            #[cfg(any(windows, target_os = "linux"))]
            prev_sys_user: 0,
            #[cfg(any(windows, target_os = "linux"))]
            prev_proc_kernel: 0,
            #[cfg(any(windows, target_os = "linux"))]
            prev_proc_user: 0,
            cpu_percent: 0.0,
            ram_mb: 0.0,
        };
        s.poll();
        s
    }

    pub(crate) fn poll(&mut self) {
        if self.last_sample.elapsed().as_millis() < 500 {
            return;
        }
        self.last_sample = Instant::now();

        #[cfg(windows)]
        {
            #[repr(C)]
            struct FileTime {
                low: u32,
                high: u32,
            }
            impl FileTime {
                fn to_u64(&self) -> u64 {
                    ((self.high as u64) << 32) | (self.low as u64)
                }
            }

            #[repr(C)]
            struct ProcessMemoryCounters {
                cb: u32,
                page_fault_count: u32,
                peak_working_set_size: usize,
                working_set_size: usize,
                quota_peak_paged_pool_usage: usize,
                quota_paged_pool_usage: usize,
                quota_peak_non_paged_pool_usage: usize,
                quota_non_paged_pool_usage: usize,
                pagefile_usage: usize,
                peak_pagefile_usage: usize,
            }

            extern "system" {
                fn GetCurrentProcess() -> *mut std::ffi::c_void;
                fn GetSystemTimes(
                    idle: *mut FileTime,
                    kernel: *mut FileTime,
                    user: *mut FileTime,
                ) -> i32;
                fn GetProcessTimes(
                    process: *mut std::ffi::c_void,
                    creation: *mut FileTime,
                    exit: *mut FileTime,
                    kernel: *mut FileTime,
                    user: *mut FileTime,
                ) -> i32;
                fn K32GetProcessMemoryInfo(
                    process: *mut std::ffi::c_void,
                    ppsmem_counters: *mut ProcessMemoryCounters,
                    cb: u32,
                ) -> i32;
            }

            unsafe {
                let proc = GetCurrentProcess();
                let mut idle = FileTime { low: 0, high: 0 };
                let mut sys_k = FileTime { low: 0, high: 0 };
                let mut sys_u = FileTime { low: 0, high: 0 };
                let mut c_t = FileTime { low: 0, high: 0 };
                let mut e_t = FileTime { low: 0, high: 0 };
                let mut proc_k = FileTime { low: 0, high: 0 };
                let mut proc_u = FileTime { low: 0, high: 0 };

                if GetSystemTimes(&mut idle, &mut sys_k, &mut sys_u) != 0
                    && GetProcessTimes(proc, &mut c_t, &mut e_t, &mut proc_k, &mut proc_u) != 0
                {
                    let si = idle.to_u64();
                    let sk = sys_k.to_u64();
                    let su = sys_u.to_u64();
                    let pk = proc_k.to_u64();
                    let pu = proc_u.to_u64();

                    if self.prev_sys_kernel > 0 {
                        let sys_total = (sk.saturating_sub(self.prev_sys_kernel))
                            + (su.saturating_sub(self.prev_sys_user));
                        let proc_total = (pk.saturating_sub(self.prev_proc_kernel))
                            + (pu.saturating_sub(self.prev_proc_user));
                        if sys_total > 0 {
                            self.cpu_percent = ((proc_total as f64 / sys_total as f64) * 100.0)
                                .clamp(0.0, 100.0) as f32;
                        }
                    }
                    self.prev_sys_idle = si;
                    self.prev_sys_kernel = sk;
                    self.prev_sys_user = su;
                    self.prev_proc_kernel = pk;
                    self.prev_proc_user = pu;
                }

                let mut pmc: ProcessMemoryCounters = std::mem::zeroed();
                pmc.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
                if K32GetProcessMemoryInfo(proc, &mut pmc, pmc.cb) != 0 {
                    self.ram_mb = pmc.working_set_size as f32 / (1024.0 * 1024.0);
                }
            }
        }

        #[cfg(target_os = "linux")]
        {
            if let Ok(stat) = fs::read_to_string("/proc/stat") {
                if let Some(cpu_line) = stat.lines().next() {
                    let sys_total: u64 = cpu_line
                        .split_whitespace()
                        .skip(1)
                        .filter_map(|v| v.parse::<u64>().ok())
                        .sum();
                    if let Ok(pstat) = fs::read_to_string("/proc/self/stat") {
                        if let Some(after_comm) = pstat.rfind(") ") {
                            let fields: Vec<&str> =
                                pstat[after_comm + 2..].split_whitespace().collect();
                            if fields.len() >= 13 {
                                let utime = fields[11].parse::<u64>().unwrap_or(0);
                                let stime = fields[12].parse::<u64>().unwrap_or(0);
                                if self.prev_sys_kernel > 0 {
                                    let d_sys = sys_total.saturating_sub(self.prev_sys_kernel);
                                    let d_proc = (utime.saturating_sub(self.prev_proc_user))
                                        + (stime.saturating_sub(self.prev_proc_kernel));
                                    if d_sys > 0 {
                                        self.cpu_percent = ((d_proc as f64 / d_sys as f64) * 100.0)
                                            .clamp(0.0, 100.0)
                                            as f32;
                                    }
                                }
                                self.prev_sys_idle = 0;
                                self.prev_sys_kernel = sys_total;
                                self.prev_sys_user = 0;
                                self.prev_proc_user = utime;
                                self.prev_proc_kernel = stime;
                            }
                        }
                    }
                }
            }
            if let Ok(status) = fs::read_to_string("/proc/self/status") {
                for line in status.lines() {
                    if let Some(rest) = line.strip_prefix("VmRSS:") {
                        if let Some(kb_str) = rest.split_whitespace().next() {
                            if let Ok(kb) = kb_str.parse::<f32>() {
                                self.ram_mb = kb / 1024.0;
                            }
                        }
                        break;
                    }
                }
            }
        }
    }
}

// ============================================================================
// ATOMIC HELPERS & LOCK-FREE AUDIO/UI TELEMETRY
// ============================================================================
pub(crate) fn f32_to_bits(v: f32) -> u32 {
    v.to_bits()
}
pub(crate) fn bits_to_f32(b: u32) -> f32 {
    f32::from_bits(b)
}
pub(crate) fn f64_to_bits(v: f64) -> u64 {
    v.to_bits()
}
pub(crate) fn bits_to_f64(b: u64) -> f64 {
    f64::from_bits(b)
}

#[inline]
pub(crate) fn db_to_gain(db: f32) -> f32 {
    if db <= -59.95 {
        0.0
    } else {
        10.0_f32.powf(db / 20.0)
    }
}

#[inline]
pub(crate) fn fader_norm_to_db(norm: f32) -> f32 {
    let t = norm.clamp(0.0, 1.0);
    if t <= 0.001 {
        -60.0
    } else if t < 0.65 {
        let u = t / 0.65;
        -60.0 * (1.0 - u).powf(1.55)
    } else {
        let u = (t - 0.65) / 0.35;
        24.0 * u
    }
}

#[inline]
pub(crate) fn db_to_fader_norm(db: f32) -> f32 {
    let d = db.clamp(-60.0, 24.0);
    if d <= -59.95 {
        0.0
    } else if d <= 0.0 {
        let u = 1.0 - (-d / 60.0).powf(1.0 / 1.55);
        (u * 0.65).clamp(0.0, 0.65)
    } else {
        (0.65 + (d / 24.0) * 0.35).clamp(0.65, 1.0)
    }
}

#[inline]
pub(crate) fn reverb_dial_norm_to_db(norm: f32) -> f32 {
    let t = norm.clamp(0.0, 1.0);
    if t <= 0.001 {
        -60.0
    } else if t <= 0.25 {
        let u = t / 0.25;
        -10.0 - 50.0 * (1.0 - u).powf(1.8)
    } else {
        let u = (t - 0.25) / 0.75;
        -10.0 + u * 22.0
    }
}

#[inline]
pub(crate) fn reverb_db_to_dial_norm(db: f32) -> f32 {
    let d = db.clamp(-60.0, 12.0);
    if d <= -59.95 {
        0.0
    } else if d <= -10.0 {
        let u = 1.0 - ((-10.0 - d) / 50.0).clamp(0.0, 1.0).powf(1.0 / 1.8);
        (u * 0.25).clamp(0.0, 0.25)
    } else {
        let u = (d + 10.0) / 22.0;
        (0.25 + u * 0.75).clamp(0.25, 1.0)
    }
}

#[inline]
pub(crate) fn level_to_meter_norm(linear: f32) -> f32 {
    if linear <= 1e-5 {
        return 0.0;
    }
    let db = 20.0 * linear.log10();
    // Extend floor to -66 dBFS and apply a concave curve to boost quiet-level visibility
    // while keeping strong sensitivity compression near the yellow/red top end.
    let t = ((db + 66.0) / 72.0).clamp(0.0, 1.0);
    t.powf(0.68)
}

pub(crate) struct ExtraFxAtomics {
    // Simple Delay
    pub(crate) delay_enabled: AtomicBool,
    pub(crate) delay_ms: AtomicU32,
    pub(crate) delay_feedback: AtomicU32,
    pub(crate) delay_wet: AtomicU32,
    // 4-Tap Delay
    pub(crate) tap_enabled: AtomicBool,
    pub(crate) tap_delay_ms: [AtomicU32; 4],
    pub(crate) tap_mix: [AtomicU32; 4],
    pub(crate) tap_feedback: AtomicU32,
    pub(crate) tap_wet: AtomicU32,
    // Compressor
    pub(crate) comp_enabled: AtomicBool,
    pub(crate) comp_threshold_db: AtomicU32,
    pub(crate) comp_ratio: AtomicU32,
    pub(crate) comp_release_ms: AtomicU32,
    pub(crate) comp_output_db: AtomicU32,
    pub(crate) comp_gr_db: AtomicU32,
    // Flanger
    pub(crate) flanger_enabled: AtomicBool,
    pub(crate) flanger_delay_ms: AtomicU32,
    pub(crate) flanger_speed_hz: AtomicU32,
    pub(crate) flanger_width_ms: AtomicU32,
    pub(crate) flanger_depth: AtomicU32,
    pub(crate) flanger_feedback: AtomicU32,
    pub(crate) flanger_wave: AtomicU32,
    pub(crate) flanger_in_gain: AtomicU32,
    pub(crate) flanger_out_gain: AtomicU32,
    // Chorus
    pub(crate) chorus_enabled: AtomicBool,
    pub(crate) chorus_delay_ms: AtomicU32,
    pub(crate) chorus_speed_hz: AtomicU32,
    pub(crate) chorus_width_ms: AtomicU32,
    pub(crate) chorus_depth: AtomicU32,
    pub(crate) chorus_wave: AtomicU32,
    pub(crate) chorus_count: AtomicU32,
    pub(crate) chorus_in_gain: AtomicU32,
    pub(crate) chorus_out_gain: AtomicU32,
    // Phaser
    pub(crate) phaser_enabled: AtomicBool,
    pub(crate) phaser_delay_ms: AtomicU32,
    pub(crate) phaser_speed_hz: AtomicU32,
    pub(crate) phaser_width_ms: AtomicU32,
    pub(crate) phaser_depth: AtomicU32,
    pub(crate) phaser_feedback: AtomicU32,
    pub(crate) phaser_wave: AtomicU32,
    pub(crate) phaser_in_gain: AtomicU32,
    pub(crate) phaser_out_gain: AtomicU32,
    // Distortion
    pub(crate) dist_enabled: AtomicBool,
    pub(crate) dist_level_db: AtomicU32,
    pub(crate) dist_threshold_db: AtomicU32,
    pub(crate) dist_gate_db: AtomicU32,
    pub(crate) dist_hi_hz: AtomicU32,
    pub(crate) dist_lo_hz: AtomicU32,
    pub(crate) dist_in_gain: AtomicU32,
    pub(crate) dist_out_gain: AtomicU32,
}

impl ExtraFxAtomics {
    pub(crate) fn new() -> Self {
        Self {
            delay_enabled: AtomicBool::new(false),
            delay_ms: AtomicU32::new(f32_to_bits(375.0)),
            delay_feedback: AtomicU32::new(f32_to_bits(0.33)),
            delay_wet: AtomicU32::new(f32_to_bits(0.33)),

            tap_enabled: AtomicBool::new(false),
            tap_delay_ms: [
                AtomicU32::new(f32_to_bits(0.0)),
                AtomicU32::new(f32_to_bits(333.0)),
                AtomicU32::new(f32_to_bits(666.0)),
                AtomicU32::new(f32_to_bits(999.0)),
            ],
            tap_mix: [
                AtomicU32::new(f32_to_bits(1.0)),
                AtomicU32::new(f32_to_bits(0.66)),
                AtomicU32::new(f32_to_bits(0.33)),
                AtomicU32::new(f32_to_bits(0.15)),
            ],
            tap_feedback: AtomicU32::new(f32_to_bits(0.33)),
            tap_wet: AtomicU32::new(f32_to_bits(1.0)),

            comp_enabled: AtomicBool::new(false),
            comp_threshold_db: AtomicU32::new(f32_to_bits(-20.0)),
            comp_ratio: AtomicU32::new(f32_to_bits(2.0)),
            comp_release_ms: AtomicU32::new(f32_to_bits(100.0)),
            comp_output_db: AtomicU32::new(f32_to_bits(0.0)),
            comp_gr_db: AtomicU32::new(f32_to_bits(0.0)),

            flanger_enabled: AtomicBool::new(false),
            flanger_delay_ms: AtomicU32::new(f32_to_bits(1.24)),
            flanger_speed_hz: AtomicU32::new(f32_to_bits(0.10)),
            flanger_width_ms: AtomicU32::new(f32_to_bits(6.98)),
            flanger_depth: AtomicU32::new(f32_to_bits(0.70)),
            flanger_feedback: AtomicU32::new(f32_to_bits(0.75)),
            flanger_wave: AtomicU32::new(0),
            flanger_in_gain: AtomicU32::new(f32_to_bits(1.0)),
            flanger_out_gain: AtomicU32::new(f32_to_bits(0.50)),

            chorus_enabled: AtomicBool::new(false),
            chorus_delay_ms: AtomicU32::new(f32_to_bits(1.69)),
            chorus_speed_hz: AtomicU32::new(f32_to_bits(0.10)),
            chorus_width_ms: AtomicU32::new(f32_to_bits(7.00)),
            chorus_depth: AtomicU32::new(f32_to_bits(0.70)),
            chorus_wave: AtomicU32::new(0),
            chorus_count: AtomicU32::new(4),
            chorus_in_gain: AtomicU32::new(f32_to_bits(0.75)),
            chorus_out_gain: AtomicU32::new(f32_to_bits(0.65)),

            phaser_enabled: AtomicBool::new(false),
            phaser_delay_ms: AtomicU32::new(f32_to_bits(1.60)),
            phaser_speed_hz: AtomicU32::new(f32_to_bits(0.15)),
            phaser_width_ms: AtomicU32::new(f32_to_bits(1.60)),
            phaser_depth: AtomicU32::new(f32_to_bits(0.50)),
            phaser_feedback: AtomicU32::new(f32_to_bits(0.20)),
            phaser_wave: AtomicU32::new(0),
            phaser_in_gain: AtomicU32::new(f32_to_bits(0.50)),
            phaser_out_gain: AtomicU32::new(f32_to_bits(1.00)),

            dist_enabled: AtomicBool::new(false),
            dist_level_db: AtomicU32::new(f32_to_bits(20.0)),
            dist_threshold_db: AtomicU32::new(f32_to_bits(-18.06)),
            dist_gate_db: AtomicU32::new(f32_to_bits(-24.29)),
            dist_hi_hz: AtomicU32::new(f32_to_bits(3000.0)),
            dist_lo_hz: AtomicU32::new(f32_to_bits(800.0)),
            dist_in_gain: AtomicU32::new(f32_to_bits(1.00)),
            dist_out_gain: AtomicU32::new(f32_to_bits(1.35)),
        }
    }

    pub(crate) fn reset(&self) {
        self.delay_enabled.store(false, Ordering::Relaxed);
        self.delay_ms.store(f32_to_bits(375.0), Ordering::Relaxed);
        self.delay_feedback.store(f32_to_bits(0.33), Ordering::Relaxed);
        self.delay_wet.store(f32_to_bits(0.33), Ordering::Relaxed);

        self.tap_enabled.store(false, Ordering::Relaxed);
        let d_defs = [0.0_f32, 333.0, 666.0, 999.0];
        let m_defs = [1.0_f32, 0.66, 0.33, 0.15];
        for t in 0..4 {
            self.tap_delay_ms[t].store(f32_to_bits(d_defs[t]), Ordering::Relaxed);
            self.tap_mix[t].store(f32_to_bits(m_defs[t]), Ordering::Relaxed);
        }
        self.tap_feedback.store(f32_to_bits(0.33), Ordering::Relaxed);
        self.tap_wet.store(f32_to_bits(1.0), Ordering::Relaxed);

        self.comp_enabled.store(false, Ordering::Relaxed);
        self.comp_threshold_db.store(f32_to_bits(-20.0), Ordering::Relaxed);
        self.comp_ratio.store(f32_to_bits(2.0), Ordering::Relaxed);
        self.comp_release_ms.store(f32_to_bits(100.0), Ordering::Relaxed);
        self.comp_output_db.store(f32_to_bits(0.0), Ordering::Relaxed);
        self.comp_gr_db.store(f32_to_bits(0.0), Ordering::Relaxed);

        self.flanger_enabled.store(false, Ordering::Relaxed);
        self.flanger_delay_ms.store(f32_to_bits(1.24), Ordering::Relaxed);
        self.flanger_speed_hz.store(f32_to_bits(0.10), Ordering::Relaxed);
        self.flanger_width_ms.store(f32_to_bits(6.98), Ordering::Relaxed);
        self.flanger_depth.store(f32_to_bits(0.70), Ordering::Relaxed);
        self.flanger_feedback.store(f32_to_bits(0.75), Ordering::Relaxed);
        self.flanger_wave.store(0, Ordering::Relaxed);
        self.flanger_in_gain.store(f32_to_bits(1.0), Ordering::Relaxed);
        self.flanger_out_gain.store(f32_to_bits(0.50), Ordering::Relaxed);

        self.chorus_enabled.store(false, Ordering::Relaxed);
        self.chorus_delay_ms.store(f32_to_bits(1.69), Ordering::Relaxed);
        self.chorus_speed_hz.store(f32_to_bits(0.10), Ordering::Relaxed);
        self.chorus_width_ms.store(f32_to_bits(7.00), Ordering::Relaxed);
        self.chorus_depth.store(f32_to_bits(0.70), Ordering::Relaxed);
        self.chorus_wave.store(0, Ordering::Relaxed);
        self.chorus_count.store(4, Ordering::Relaxed);
        self.chorus_in_gain.store(f32_to_bits(0.75), Ordering::Relaxed);
        self.chorus_out_gain.store(f32_to_bits(0.65), Ordering::Relaxed);

        self.phaser_enabled.store(false, Ordering::Relaxed);
        self.phaser_delay_ms.store(f32_to_bits(1.60), Ordering::Relaxed);
        self.phaser_speed_hz.store(f32_to_bits(0.15), Ordering::Relaxed);
        self.phaser_width_ms.store(f32_to_bits(1.60), Ordering::Relaxed);
        self.phaser_depth.store(f32_to_bits(0.50), Ordering::Relaxed);
        self.phaser_feedback.store(f32_to_bits(0.20), Ordering::Relaxed);
        self.phaser_wave.store(0, Ordering::Relaxed);
        self.phaser_in_gain.store(f32_to_bits(0.50), Ordering::Relaxed);
        self.phaser_out_gain.store(f32_to_bits(1.00), Ordering::Relaxed);

        self.dist_enabled.store(false, Ordering::Relaxed);
        self.dist_level_db.store(f32_to_bits(20.0), Ordering::Relaxed);
        self.dist_threshold_db.store(f32_to_bits(-18.06), Ordering::Relaxed);
        self.dist_gate_db.store(f32_to_bits(-24.29), Ordering::Relaxed);
        self.dist_hi_hz.store(f32_to_bits(3000.0), Ordering::Relaxed);
        self.dist_lo_hz.store(f32_to_bits(800.0), Ordering::Relaxed);
        self.dist_in_gain.store(f32_to_bits(1.00), Ordering::Relaxed);
        self.dist_out_gain.store(f32_to_bits(1.35), Ordering::Relaxed);
    }

    pub(crate) fn any_delay_comp_active(&self) -> bool {
        self.delay_enabled.load(Ordering::Relaxed)
            || self.tap_enabled.load(Ordering::Relaxed)
            || self.comp_enabled.load(Ordering::Relaxed)
    }

    pub(crate) fn any_mod_drive_active(&self) -> bool {
        self.chorus_enabled.load(Ordering::Relaxed)
            || self.flanger_enabled.load(Ordering::Relaxed)
            || self.phaser_enabled.load(Ordering::Relaxed)
            || self.dist_enabled.load(Ordering::Relaxed)
    }
}

pub(crate) struct ChannelAtomics {
    pub(crate) fader_l_db: AtomicU32,
    pub(crate) fader_r_db: AtomicU32,
    pub(crate) linked: AtomicBool,
    pub(crate) pan: AtomicU32,
    pub(crate) mute: AtomicBool,
    pub(crate) solo: AtomicBool,
    pub(crate) emphasis: AtomicBool,
    pub(crate) limiter: AtomicBool,
    pub(crate) fx_enabled: AtomicBool,
    pub(crate) reverb_enabled: AtomicBool,
    pub(crate) reverb_algo: AtomicU32,
    pub(crate) reverb_mix: AtomicU32,
    pub(crate) reverb_dry_db: AtomicU32,
    pub(crate) reverb_size: AtomicU32,
    pub(crate) reverb_width: AtomicU32,
    pub(crate) reverb_damp: AtomicU32,
    pub(crate) reverb_feedback: AtomicU32,
    pub(crate) eq_enabled: AtomicBool,
    pub(crate) eq_preamp_db: AtomicU32,
    pub(crate) eq_bands_db: [AtomicU32; 12],
    pub(crate) extra_fx: ExtraFxAtomics,
    pub(crate) fx_order_bits: AtomicU64,
    pub(crate) peak_inst_l: AtomicU32,
    pub(crate) peak_inst_r: AtomicU32,
    pub(crate) peak_out_l: AtomicU32,
    pub(crate) peak_out_r: AtomicU32,
    pub(crate) clip_l: AtomicBool,
    pub(crate) clip_r: AtomicBool,
    pub(crate) midi_activity_ms: AtomicU64,
    /// Per-MIDI-note (0..127) held state (true while NOTE ON with vel > 0 is active)
    pub(crate) note_is_on: [AtomicBool; 128],
    /// Per-MIDI-note (0..127) timestamp in elapsed_ms() when NOTE ON occurred (for 750ms sustain dim)
    pub(crate) note_on_ms: [AtomicU64; 128],
    /// Per-MIDI-note (0..127) timestamp in elapsed_ms() when NOTE OFF occurred (for LED fade-out)
    pub(crate) note_off_ms: [AtomicU64; 128],
}

pub(crate) const FX_STAGE_COUNT: usize = 10;
pub(crate) const DEFAULT_FX_ORDER: [u8; FX_STAGE_COUNT] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

pub(crate) fn fx_stage_label(id: u8) -> &'static str {
    match id {
        0 => "VST2 Effect Chain",
        1 => "Distortion",
        2 => "Compressor",
        3 => "Chorus",
        4 => "Flanger",
        5 => "Phaser",
        6 => "Simple Delay",
        7 => "4-Tap Delay",
        8 => "12-Band Graphic EQ",
        9 => "Stereo Reverb",
        _ => "Unknown",
    }
}

pub(crate) fn pack_fx_order(order: [u8; FX_STAGE_COUNT]) -> u64 {
    let mut bits = 0_u64;
    for (i, &stage) in order.iter().enumerate() {
        bits |= ((stage as u64) & 0xF) << (i * 4);
    }
    bits
}

pub(crate) fn unpack_fx_order(bits: u64) -> [u8; FX_STAGE_COUNT] {
    let mut out = [0_u8; FX_STAGE_COUNT];
    let mut seen = [false; FX_STAGE_COUNT];
    for i in 0..FX_STAGE_COUNT {
        let v = ((bits >> (i * 4)) & 0xF) as usize;
        if v >= FX_STAGE_COUNT || seen[v] {
            return DEFAULT_FX_ORDER;
        }
        seen[v] = true;
        out[i] = v as u8;
    }
    out
}

pub(crate) fn normalize_fx_order_slice(raw: &[u8]) -> [u8; FX_STAGE_COUNT] {
    if raw.len() != FX_STAGE_COUNT {
        return DEFAULT_FX_ORDER;
    }
    let mut out = [0_u8; FX_STAGE_COUNT];
    let mut seen = [false; FX_STAGE_COUNT];
    for (i, &v) in raw.iter().enumerate() {
        let idx = v as usize;
        if idx >= FX_STAGE_COUNT || seen[idx] {
            return DEFAULT_FX_ORDER;
        }
        seen[idx] = true;
        out[i] = v;
    }
    out
}

impl ChannelAtomics {
    pub(crate) fn new(is_master: bool) -> Self {
        Self {
            fader_l_db: AtomicU32::new(f32_to_bits(0.0)),
            fader_r_db: AtomicU32::new(f32_to_bits(0.0)),
            linked: AtomicBool::new(true),
            pan: AtomicU32::new(f32_to_bits(0.0)),
            mute: AtomicBool::new(false),
            solo: AtomicBool::new(false),
            emphasis: AtomicBool::new(false),
            limiter: AtomicBool::new(is_master),
            fx_enabled: AtomicBool::new(true),
            reverb_enabled: AtomicBool::new(true),
            reverb_algo: AtomicU32::new(0),
            reverb_mix: AtomicU32::new(f32_to_bits(-12.0)),
            reverb_dry_db: AtomicU32::new(f32_to_bits(0.0)),
            reverb_size: AtomicU32::new(f32_to_bits(0.60)),
            reverb_width: AtomicU32::new(f32_to_bits(1.0)),
            reverb_damp: AtomicU32::new(f32_to_bits(0.50)),
            reverb_feedback: AtomicU32::new(f32_to_bits(0.75)),
            eq_enabled: AtomicBool::new(true),
            eq_preamp_db: AtomicU32::new(f32_to_bits(0.0)),
            eq_bands_db: std::array::from_fn(|_| AtomicU32::new(f32_to_bits(0.0))),
            extra_fx: ExtraFxAtomics::new(),
            fx_order_bits: AtomicU64::new(pack_fx_order(DEFAULT_FX_ORDER)),
            peak_inst_l: AtomicU32::new(0),
            peak_inst_r: AtomicU32::new(0),
            peak_out_l: AtomicU32::new(0),
            peak_out_r: AtomicU32::new(0),
            clip_l: AtomicBool::new(false),
            clip_r: AtomicBool::new(false),
            midi_activity_ms: AtomicU64::new(0),
            note_is_on: std::array::from_fn(|_| AtomicBool::new(false)),
            note_on_ms: std::array::from_fn(|_| AtomicU64::new(0)),
            note_off_ms: std::array::from_fn(|_| AtomicU64::new(0)),
        }
    }

    pub(crate) fn update_peaks(
        &self,
        inst_l: f32,
        inst_r: f32,
        out_l: f32,
        out_r: f32,
        clip_l_hit: bool,
        clip_r_hit: bool,
    ) {
        let decay = |cur: f32, prev: f32| -> f32 {
            let v = cur.max(prev * 0.88);
            if v < 1.0e-6 { 0.0 } else { v }
        };
        let prev_il = bits_to_f32(self.peak_inst_l.load(Ordering::Relaxed));
        let prev_ir = bits_to_f32(self.peak_inst_r.load(Ordering::Relaxed));
        self.peak_inst_l
            .store(f32_to_bits(decay(inst_l, prev_il)), Ordering::Relaxed);
        self.peak_inst_r
            .store(f32_to_bits(decay(inst_r, prev_ir)), Ordering::Relaxed);

        let prev_ol = bits_to_f32(self.peak_out_l.load(Ordering::Relaxed));
        let prev_or = bits_to_f32(self.peak_out_r.load(Ordering::Relaxed));
        self.peak_out_l
            .store(f32_to_bits(decay(out_l, prev_ol)), Ordering::Relaxed);
        self.peak_out_r
            .store(f32_to_bits(decay(out_r, prev_or)), Ordering::Relaxed);

        if clip_l_hit {
            self.clip_l.store(true, Ordering::Relaxed);
        }
        if clip_r_hit {
            self.clip_r.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn clear_note_hits(&self) {
        for i in 0..128 {
            self.note_is_on[i].store(false, Ordering::Relaxed);
            self.note_on_ms[i].store(0, Ordering::Relaxed);
            self.note_off_ms[i].store(0, Ordering::Relaxed);
        }
    }
}

pub(crate) struct SharedMixerState {
    pub(crate) channels: [ChannelAtomics; NUM_CHANNELS],
    pub(crate) master: ChannelAtomics,
    pub(crate) soft_limiter_mode: AtomicBool,
    pub(crate) meter_post_fader: AtomicBool,
    pub(crate) is_recording: AtomicBool,
    pub(crate) bypass_cc_remap_local_midi: AtomicBool,
    pub(crate) save_midi_input_while_recording: AtomicBool,
    pub(crate) allow_rabit_pipe: AtomicBool,
    pub(crate) rabit_ignore_other_midi: AtomicBool,
    pub(crate) rabit_connected: AtomicBool,
    pub(crate) note_fade_ms: AtomicU32,
    pub(crate) note_dim_after_ms: AtomicU32,
    pub(crate) note_dim_percent: AtomicU32,
    pub(crate) synth_gain_bits: AtomicU32,
    pub(crate) cc_map: [AtomicU32; 128],
    pub(crate) preset_names: Mutex<Vec<String>>,
    pub(crate) channel_bank_patch: Mutex<[(u16, u8); NUM_CHANNELS]>,
    pub(crate) global_midi_activity_ms: AtomicU64,
    pub(crate) active_polyphony: AtomicU32,
    pub(crate) start_instant: Instant,
    pub(crate) debug: DebugLogger,

    // MIDI File Player Telemetry & Real-time Controls
    pub(crate) midi_playing: AtomicBool,
    pub(crate) midi_paused: AtomicBool,
    pub(crate) midi_out_enabled: AtomicBool,
    pub(crate) midi_out_error: Mutex<Option<String>>,
    pub(crate) midi_pos_sec_bits: AtomicU64,
    pub(crate) midi_dur_sec_bits: AtomicU64,
    pub(crate) midi_current_bpm_bits: AtomicU32,
    pub(crate) midi_tempo_pct_bits: AtomicU32,
    pub(crate) midi_key_shift: AtomicI32,
    pub(crate) midi_song_finished_count: AtomicU32,
}

impl SharedMixerState {
    pub(crate) fn new(cfg: &AppConfig) -> Self {
        let channels = std::array::from_fn(|_| ChannelAtomics::new(false));
        let master = ChannelAtomics::new(true);
        let cc_map = std::array::from_fn(|i| AtomicU32::new(i as u32));
        for (&src, &dst) in &cfg.cc_remaps {
            if (src as usize) < 128 && (dst as usize) < 128 {
                cc_map[src as usize].store(dst as u32, Ordering::Relaxed);
            }
        }
        let preset_names = (0..NUM_CHANNELS)
            .map(|i| {
                if i == 9 {
                    "STANDARD".to_string()
                } else {
                    "Piano 1".to_string()
                }
            })
            .collect();
        let bank_patch = std::array::from_fn(|ch| if ch == 9 { (128, 0) } else { (0, 0) });

        Self {
            channels,
            master,
            soft_limiter_mode: AtomicBool::new(true),
            meter_post_fader: AtomicBool::new(true),
            is_recording: AtomicBool::new(false),
            bypass_cc_remap_local_midi: AtomicBool::new(cfg.bypass_cc_remap_for_local_midi),
            save_midi_input_while_recording: AtomicBool::new(cfg.save_midi_input_while_recording),
            allow_rabit_pipe: AtomicBool::new(cfg.allow_rabit_pipe),
            rabit_ignore_other_midi: AtomicBool::new(cfg.rabit_ignore_other_midi),
            rabit_connected: AtomicBool::new(false),
            note_fade_ms: AtomicU32::new(cfg.note_fade_ms.min(1500)),
            note_dim_after_ms: AtomicU32::new(cfg.note_dim_after_ms.min(5000)),
            note_dim_percent: AtomicU32::new(cfg.note_dim_percent.min(100)),
            synth_gain_bits: AtomicU32::new(f32_to_bits(cfg.synth_gain.clamp(0.05, 2.0))),
            cc_map,
            preset_names: Mutex::new(preset_names),
            channel_bank_patch: Mutex::new(bank_patch),
            global_midi_activity_ms: AtomicU64::new(0),
            active_polyphony: AtomicU32::new(0),
            start_instant: Instant::now(),
            debug: DebugLogger::new(cfg.debug),

            midi_playing: AtomicBool::new(false),
            midi_paused: AtomicBool::new(false),
            midi_out_enabled: AtomicBool::new(false),
            midi_out_error: Mutex::new(None),
            midi_pos_sec_bits: AtomicU64::new(f64_to_bits(0.0)),
            midi_dur_sec_bits: AtomicU64::new(f64_to_bits(0.0)),
            midi_current_bpm_bits: AtomicU32::new(f32_to_bits(120.0)),
            midi_tempo_pct_bits: AtomicU32::new(f32_to_bits(100.0)),
            midi_key_shift: AtomicI32::new(0),
            midi_song_finished_count: AtomicU32::new(0),
        }
    }

    pub(crate) fn elapsed_ms(&self) -> u64 {
        self.start_instant.elapsed().as_millis() as u64 + 1
    }

    pub(crate) fn clear_all_peaks(&self) {
        for ch in &self.channels {
            ch.clip_l.store(false, Ordering::Relaxed);
            ch.clip_r.store(false, Ordering::Relaxed);
            ch.peak_inst_l.store(0, Ordering::Relaxed);
            ch.peak_inst_r.store(0, Ordering::Relaxed);
            ch.peak_out_l.store(0, Ordering::Relaxed);
            ch.peak_out_r.store(0, Ordering::Relaxed);
        }
        self.master.clip_l.store(false, Ordering::Relaxed);
        self.master.clip_r.store(false, Ordering::Relaxed);
        self.master.peak_inst_l.store(0, Ordering::Relaxed);
        self.master.peak_inst_r.store(0, Ordering::Relaxed);
        self.master.peak_out_l.store(0, Ordering::Relaxed);
        self.master.peak_out_r.store(0, Ordering::Relaxed);
    }

    pub(crate) fn clear_all_note_hits(&self) {
        for ch in &self.channels {
            ch.clear_note_hits();
        }
    }
}

pub(crate) enum PendingFileDialog {
    LoadGlobalSf2,
    LoadChannelSf2 { ch: usize },
    BrowseExplorerSf2,
    OpenMidiFile,
    AddMidiPlaylistFiles,
    SaveSession,
    LoadSession,
    StopRecordingSaveAs,
    AddChannelVst { ch: usize },
    AddMasterVst,
    SaveReverb { ch: usize },
    LoadReverb { ch: usize },
    LoadReverbVfxb { ch: usize },
    SaveEq { ch: usize },
    LoadEq { ch: usize },
    SaveExtraFx { ch: usize, kind: ExtraFxKind },
    LoadExtraFx { ch: usize, kind: ExtraFxKind },
    LoadChannelVsti { ch: usize },
    SaveChannelVstiPreset { ch: usize },
    LoadChannelVstiPreset { ch: usize },
    SaveChannelVstPreset { ch: usize, slot_idx: usize },
    LoadChannelVstPreset { ch: usize, slot_idx: usize },
    SaveMasterVstPreset { slot_idx: usize },
    LoadMasterVstPreset { slot_idx: usize },
    BrowseConfigDir { target: ConfigDirTarget },
    ExportTbtToMidi { source_path: PathBuf },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ExtraFxKind {
    SimpleDelay,
    FourTapDelay,
    Compressor,
    Chorus,
    Flanger,
    Phaser,
    Distortion,
}

impl ExtraFxKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::SimpleDelay => "Simple Delay",
            Self::FourTapDelay => "4-Tap Delay",
            Self::Compressor => "Compressor",
            Self::Chorus => "Chorus",
            Self::Flanger => "Flanger",
            Self::Phaser => "Phaser",
            Self::Distortion => "Distortion",
        }
    }

    pub(crate) fn ext(self) -> &'static str {
        match self {
            Self::SimpleDelay => "sdelay.json",
            Self::FourTapDelay => "tapdelay.json",
            Self::Compressor => "comp.json",
            Self::Chorus => "chorus.json",
            Self::Flanger => "flanger.json",
            Self::Phaser => "phaser.json",
            Self::Distortion => "dist.json",
        }
    }

    pub(crate) fn suffix(self) -> String {
        format!(".{}", self.ext())
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ConfigDirTarget {
    Sf2,
    Midi,
    Vst,
    Fx,
    Session,
    Rec,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MidiSource {
    Hardware,
    Rabit,
}

pub(crate) struct IncomingMidiEvent {
    pub(crate) status: u8,
    pub(crate) data1: u8,
    pub(crate) data2: u8,
    pub(crate) source: MidiSource,
}

#[derive(Clone)]
pub(crate) struct UiVstInfo {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) dll_path: PathBuf,
    pub(crate) bypassed: Arc<AtomicBool>,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(crate) enum ActiveTab {
    Mixer,
    Sf2Explorer,
    MidiPlayer,
    Config,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(crate) enum ConfigTab {
    General,
    Audio,
    Display,
}
