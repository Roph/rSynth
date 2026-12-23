#[cfg(windows)]
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;
#[cfg(windows)]
use std::sync::atomic::Ordering;
#[cfg(windows)]
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

#[cfg(windows)]
pub(crate) struct PeSectionHeader {
    virtual_size: u32,
    virtual_address: u32,
    size_of_raw_data: u32,
    pointer_to_raw_data: u32,
}

#[cfg(windows)]
fn pe_read_bytes_at(file: &mut std::fs::File, offset: u64, buf: &mut [u8]) -> Result<(), ()> {
    use std::io::{Read, Seek, SeekFrom};
    file.seek(SeekFrom::Start(offset)).map_err(|_| ())?;
    file.read_exact(buf).map_err(|_| ())
}

#[cfg(windows)]
fn pe_read_u16_le(file: &mut std::fs::File, offset: u64) -> Result<u16, ()> {
    let mut b = [0u8; 2];
    pe_read_bytes_at(file, offset, &mut b)?;
    Ok(u16::from_le_bytes(b))
}

#[cfg(windows)]
fn pe_read_u32_le(file: &mut std::fs::File, offset: u64) -> Result<u32, ()> {
    let mut b = [0u8; 4];
    pe_read_bytes_at(file, offset, &mut b)?;
    Ok(u32::from_le_bytes(b))
}

#[cfg(windows)]
fn pe_rva_to_offset(rva: u32, sections: &[PeSectionHeader], file_len: u64) -> Option<u64> {
    for s in sections {
        let span = s.virtual_size.max(s.size_of_raw_data);
        if rva >= s.virtual_address && rva < s.virtual_address.saturating_add(span) {
            let delta = (rva - s.virtual_address) as u64;
            let raw = (s.pointer_to_raw_data as u64).saturating_add(delta);
            if raw < file_len {
                return Some(raw);
            }
        }
    }
    None
}

/// Statically inspects a .dll file's PE headers and Export Table on disk without
/// loading it into the process or executing any code (`DllMain` is never invoked).
#[cfg(windows)]
pub(crate) fn verify_static_vst2_dll(path: &Path) -> Result<(), String> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(path)
        .map_err(|e| format!("Could not open DLL file: {}", e))?;
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if file_len < 256 {
        return Err("File is too small to be a valid 64-bit VST2 DLL.".to_string());
    }

    let dos_magic = pe_read_u16_le(&mut file, 0)
        .map_err(|_| "File is not a valid Windows executable/DLL.".to_string())?;
    if dos_magic != 0x5A4D {
        return Err("File does not have a valid MZ header.".to_string());
    }

    let e_lfanew = pe_read_u32_le(&mut file, 0x3C)
        .map_err(|_| "Invalid PE header offset.".to_string())? as u64;
    if e_lfanew < 64 || e_lfanew.saturating_add(24 + 120) > file_len {
        return Err("Invalid or truncated PE header.".to_string());
    }

    let pe_sig = pe_read_u32_le(&mut file, e_lfanew)
        .map_err(|_| "Failed to read PE signature.".to_string())?;
    if pe_sig != 0x0000_4550 {
        return Err("File is not a valid Windows PE binary.".to_string());
    }

    let machine = pe_read_u16_le(&mut file, e_lfanew + 4)
        .map_err(|_| "Failed to read PE machine type.".to_string())?;
    if machine == 0x014C {
        return Err("32-bit DLLs are not supported (rSynth requires 64-bit VST2 plugins).".to_string());
    }
    if machine != 0x8664 {
        return Err("DLL is not compiled for 64-bit x86-64 Windows.".to_string());
    }

    let num_sections = pe_read_u16_le(&mut file, e_lfanew + 6)
        .map_err(|_| "Failed to read section count.".to_string())?;
    if num_sections == 0 || num_sections > 96 {
        return Err("Invalid PE section table.".to_string());
    }

    let size_of_opt = pe_read_u16_le(&mut file, e_lfanew + 20)
        .map_err(|_| "Failed to read optional header size.".to_string())? as u64;
    let characteristics = pe_read_u16_le(&mut file, e_lfanew + 22)
        .map_err(|_| "Failed to read PE characteristics.".to_string())?;
    if (characteristics & 0x2000) == 0 {
        return Err("PE binary is not flagged as a DLL.".to_string());
    }

    let opt_off = e_lfanew + 24;
    if size_of_opt < 120 || opt_off.saturating_add(size_of_opt) > file_len {
        return Err("Invalid PE32+ optional header.".to_string());
    }

    let opt_magic = pe_read_u16_le(&mut file, opt_off)
        .map_err(|_| "Failed to read optional header magic.".to_string())?;
    if opt_magic != 0x020B {
        return Err("DLL is not a 64-bit PE32+ binary.".to_string());
    }

    let num_rva_sizes = pe_read_u32_le(&mut file, opt_off + 108)
        .map_err(|_| "Failed to read data directory count.".to_string())?;
    if num_rva_sizes < 1 {
        return Err("DLL has no export directory.".to_string());
    }

    let export_rva = pe_read_u32_le(&mut file, opt_off + 112)
        .map_err(|_| "Failed to read export table RVA.".to_string())?;
    let export_size = pe_read_u32_le(&mut file, opt_off + 116)
        .map_err(|_| "Failed to read export table size.".to_string())?;
    if export_rva == 0 || export_size < 40 {
        return Err("DLL exports no functions (not a VST2 plugin).".to_string());
    }

    let sec_table_off = opt_off + size_of_opt;
    if sec_table_off.saturating_add((num_sections as u64) * 40) > file_len {
        return Err("Truncated PE section headers.".to_string());
    }

    let mut sections = Vec::with_capacity(num_sections as usize);
    for i in 0..(num_sections as u64) {
        let s_off = sec_table_off + i * 40;
        let virtual_size = pe_read_u32_le(&mut file, s_off + 8).map_err(|_| "Invalid section".to_string())?;
        let virtual_address = pe_read_u32_le(&mut file, s_off + 12).map_err(|_| "Invalid section".to_string())?;
        let size_of_raw_data = pe_read_u32_le(&mut file, s_off + 16).map_err(|_| "Invalid section".to_string())?;
        let pointer_to_raw_data = pe_read_u32_le(&mut file, s_off + 20).map_err(|_| "Invalid section".to_string())?;
        sections.push(PeSectionHeader {
            virtual_size,
            virtual_address,
            size_of_raw_data,
            pointer_to_raw_data,
        });
    }

    let exp_off = pe_rva_to_offset(export_rva, &sections, file_len)
        .ok_or_else(|| "Export directory RVA does not map to file data.".to_string())?;
    if exp_off.saturating_add(40) > file_len {
        return Err("Truncated export directory.".to_string());
    }

    let num_names = pe_read_u32_le(&mut file, exp_off + 24)
        .map_err(|_| "Failed to read export name count.".to_string())?;
    let addr_names_rva = pe_read_u32_le(&mut file, exp_off + 32)
        .map_err(|_| "Failed to read export names RVA.".to_string())?;
    let names_off = pe_rva_to_offset(addr_names_rva, &sections, file_len)
        .ok_or_else(|| "Export name table RVA is invalid.".to_string())?;

    let mut name_buf = [0u8; 64];
    for idx in 0..num_names.min(8192) {
        let entry_off = names_off.saturating_add((idx as u64) * 4);
        if entry_off.saturating_add(4) > file_len {
            break;
        }
        let Ok(name_rva) = pe_read_u32_le(&mut file, entry_off) else {
            continue;
        };
        let Some(str_off) = pe_rva_to_offset(name_rva, &sections, file_len) else {
            continue;
        };
        if file.seek(SeekFrom::Start(str_off)).is_err() {
            continue;
        }
        let Ok(n) = file.read(&mut name_buf) else {
            continue;
        };
        let nul_pos = name_buf[..n].iter().position(|&b| b == 0).unwrap_or(n);
        if let Ok(sym) = std::str::from_utf8(&name_buf[..nul_pos]) {
            if sym == "VSTPluginMain" || sym == "main" {
                return Ok(());
            }
        }
    }

    Err("DLL does not export a VST2 entry point (VSTPluginMain / main).".to_string())
}

#[cfg(not(windows))]
pub(crate) fn verify_static_vst2_dll(_path: &Path) -> Result<(), String> {
    Err("VST2 plugin hosting is currently supported on Windows only (CLAP/VST3 planned).".to_string())
}

// ============================================================================
// 64-BIT VST2 HOSTING, STATE SERIALIZATION & NATIVE WIN32 PLUGIN GUI MANAGER
// ============================================================================
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VstCapturedState {
    #[serde(default)]
    pub chunk_bytes: Option<Vec<u8>>,
    #[serde(default)]
    pub parameters: Vec<f32>,
}

#[cfg(windows)]
#[allow(deprecated)]
pub(crate) mod vst2_host {
    use super::*;
    use std::ffi::c_void;
    use std::sync::Arc;
    use vst::buffer::AudioBuffer;
    use vst::editor::Editor;
    use vst::host::{Host, PluginInstance, PluginLoader};
    use vst::plugin::{Category, Plugin};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{GetStockObject, UpdateWindow, BLACK_BRUSH};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, IsWindow, LoadCursorW,
        RegisterClassW, SetWindowPos, ShowWindow, CS_HREDRAW, CS_OWNDC, CS_VREDRAW, CW_USEDEFAULT,
        IDC_ARROW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_SHOW, WNDCLASSW, WS_CAPTION,
        WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_APPWINDOW, WS_MINIMIZEBOX, WS_OVERLAPPED,
        WS_SYSMENU,
    };

    const MAX_VST_BLOCK: usize = 2048;
    const MAX_VST_MIDI_EVENTS: usize = 128;

    /// Matches Steinberg VST 2.4 `VstMidiEvent` (32 bytes, `#[repr(C)]`).
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RawVstMidiEvent {
        event_type: i32,
        byte_size: i32,
        delta_frames: i32,
        flags: i32,
        note_length: i32,
        note_offset: i32,
        midi_data: [u8; 4],
        detune: i8,
        note_off_velocity: u8,
        reserved1: u8,
        reserved2: u8,
    }

    /// Matches Steinberg VST 2.4 `VstEvents` with inline pointer storage so
    /// flushing MIDI to a VST2i never allocates on the real-time audio thread.
    #[repr(C)]
    struct RawVstEvents<const N: usize> {
        num_events: i32,
        reserved: isize,
        events: [*mut vst::api::Event; N],
    }

    pub struct SimpleVstHost;
    impl Host for SimpleVstHost {
        fn automate(&self, _index: i32, _value: f32) {}
        fn get_plugin_id(&self) -> i32 {
            0x524F5048 // 'ROPH'
        }
        fn idle(&self) {}
        fn get_info(&self) -> (isize, String, String) {
            (2400, "rSynth".to_string(), "rSynth".to_string())
        }
        fn get_block_size(&self) -> isize {
            MAX_VST_BLOCK as isize
        }
    }

    pub struct TrackVstSlot {
        pub id: u64,
        pub name: String,
        pub bypassed: Arc<AtomicBool>,
        _host: Arc<Mutex<SimpleVstHost>>,
        instance: PluginInstance,
        num_in: usize,
        num_out: usize,
        in_bufs: Vec<Vec<f32>>,
        out_bufs: Vec<Vec<f32>>,
        in_ptrs: Vec<*const f32>,
        out_ptrs: Vec<*mut f32>,
        midi_queue: Vec<RawVstMidiEvent>,
    }

    unsafe impl Send for TrackVstSlot {}

    impl TrackVstSlot {
        pub fn load(
            id: u64,
            path: &Path,
            sample_rate: f32,
            bypassed: Arc<AtomicBool>,
        ) -> Result<(Self, Option<Box<dyn Editor>>), String> {
            let host = Arc::new(Mutex::new(SimpleVstHost));
            let mut loader = PluginLoader::load(path, Arc::clone(&host))
                .map_err(|e| format!("Failed to load VST2 DLL: {:?}", e))?;
            let mut instance = loader
                .instance()
                .map_err(|e| format!("Failed to instantiate VST2 plugin: {:?}", e))?;

            let info = instance.get_info();
            let name = if info.name.trim().is_empty() {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("VST2 Effect")
                    .to_string()
            } else {
                info.name.trim().to_string()
            };

            if info.inputs <= 0 || info.outputs <= 0 {
                instance.suspend();
                drop(instance);
                return Err(format!(
                    "'{}' does not accept stereo/audio inputs and cannot be loaded as a VST2 effect.",
                    name
                ));
            }

            instance.init();
            instance.set_sample_rate(sample_rate);
            instance.set_block_size(MAX_VST_BLOCK as i64);
            instance.resume();

            let editor = instance.get_editor();
            let num_in = info.inputs.max(0) as usize;
            let num_out = info.outputs.max(0) as usize;
            let buf_in = num_in.max(2);
            let buf_out = num_out.max(2);

            Ok((
                Self {
                    id,
                    name,
                    bypassed,
                    _host: host,
                    instance,
                    num_in,
                    num_out,
                    in_bufs: vec![vec![0.0; MAX_VST_BLOCK]; buf_in],
                    out_bufs: vec![vec![0.0; MAX_VST_BLOCK]; buf_out],
                    in_ptrs: vec![std::ptr::null(); buf_in],
                    out_ptrs: vec![std::ptr::null_mut(); buf_out],
                    midi_queue: Vec::new(),
                },
                editor,
            ))
        }

        pub fn load_instrument(
            id: u64,
            path: &Path,
            sample_rate: f32,
            bypassed: Arc<AtomicBool>,
        ) -> Result<(Self, Option<Box<dyn Editor>>), String> {
            let host = Arc::new(Mutex::new(SimpleVstHost));
            let mut loader = PluginLoader::load(path, Arc::clone(&host))
                .map_err(|e| format!("Failed to load VST2i DLL: {:?}", e))?;
            let mut instance = loader
                .instance()
                .map_err(|e| format!("Failed to instantiate VST2i plugin: {:?}", e))?;

            let info = instance.get_info();
            let name = if info.name.trim().is_empty() {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("VST2i Instrument")
                    .to_string()
            } else {
                info.name.trim().to_string()
            };

            if info.outputs <= 0 || (!matches!(info.category, Category::Synth) && info.inputs > 0) {
                instance.suspend();
                drop(instance);
                return Err(format!(
                    "'{}' does not identify as a VST2 instrument (not Category::Synth and has audio inputs).",
                    name
                ));
            }

            instance.init();
            instance.set_sample_rate(sample_rate);
            instance.set_block_size(MAX_VST_BLOCK as i64);
            instance.resume();

            let editor = instance.get_editor();
            let num_in = info.inputs.max(0) as usize;
            let num_out = info.outputs.max(0) as usize;
            let buf_in = num_in.max(2);
            let buf_out = num_out.max(2);

            Ok((
                Self {
                    id,
                    name,
                    bypassed,
                    _host: host,
                    instance,
                    num_in,
                    num_out,
                    in_bufs: vec![vec![0.0; MAX_VST_BLOCK]; buf_in],
                    out_bufs: vec![vec![0.0; MAX_VST_BLOCK]; buf_out],
                    in_ptrs: vec![std::ptr::null(); buf_in],
                    out_ptrs: vec![std::ptr::null_mut(); buf_out],
                    midi_queue: Vec::with_capacity(MAX_VST_MIDI_EVENTS),
                },
                editor,
            ))
        }

        pub fn queue_midi_event(&mut self, status: u8, data1: u8, data2: u8) {
            if self.midi_queue.len() >= MAX_VST_MIDI_EVENTS {
                return;
            }
            self.midi_queue.push(RawVstMidiEvent {
                event_type: 1, // kVstMidiType
                byte_size: std::mem::size_of::<RawVstMidiEvent>() as i32,
                delta_frames: 0,
                flags: 0,
                note_length: 0,
                note_offset: 0,
                midi_data: [status, data1 & 0x7F, data2 & 0x7F, 0],
                detune: 0,
                note_off_velocity: 0,
                reserved1: 0,
                reserved2: 0,
            });
        }

        pub fn shutdown_and_drop(mut self) {
            self.instance.suspend();
            drop(self.instance);
        }

        pub fn set_sample_rate(&mut self, sample_rate: f32) {
            self.instance.suspend();
            self.instance.set_sample_rate(sample_rate);
            self.instance.resume();
        }

        pub fn capture_state(&mut self) -> VstCapturedState {
            let info = self.instance.get_info();
            let mut chunk_bytes = None;
            if info.preset_chunks {
                let params_obj = self.instance.get_parameter_object();
                let data = params_obj.get_preset_data();
                if !data.is_empty() {
                    chunk_bytes = Some(data);
                }
            }
            let num_params = info.parameters.max(0).min(8192);
            let mut parameters = Vec::with_capacity(num_params as usize);
            let params_obj = self.instance.get_parameter_object();
            for i in 0..num_params {
                parameters.push(params_obj.get_parameter(i));
            }
            VstCapturedState {
                chunk_bytes,
                parameters,
            }
        }

        pub fn apply_state(&mut self, state: &VstCapturedState) {
            let info = self.instance.get_info();
            if info.preset_chunks {
                if let Some(chunk) = &state.chunk_bytes {
                    if !chunk.is_empty() {
                        let params_obj = self.instance.get_parameter_object();
                        params_obj.load_preset_data(chunk);
                        return;
                    }
                }
            }
            if !state.parameters.is_empty() {
                let num_params = info.parameters.max(0) as usize;
                let count = num_params.min(state.parameters.len());
                let params_obj = self.instance.get_parameter_object();
                for i in 0..count {
                    params_obj.set_parameter(i as i32, state.parameters[i]);
                }
            }
        }

        pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
            if self.bypassed.load(Ordering::Relaxed) {
                return;
            }
            let total_frames = left.len().min(right.len());
            let num_in = self.num_in;
            let num_out = self.num_out;
            if total_frames == 0 || num_in == 0 || num_out == 0 {
                return;
            }

            let mut offset = 0;
            while offset < total_frames {
                let frames = (total_frames - offset).min(MAX_VST_BLOCK);
                let l_slice = &mut left[offset..offset + frames];
                let r_slice = &mut right[offset..offset + frames];

                for (ch_idx, buf) in self.in_bufs.iter_mut().take(num_in).enumerate() {
                    if ch_idx == 0 {
                        buf[..frames].copy_from_slice(l_slice);
                    } else if ch_idx == 1 {
                        buf[..frames].copy_from_slice(r_slice);
                    } else {
                        buf[..frames].fill(0.0);
                    }
                    self.in_ptrs[ch_idx] = buf.as_ptr();
                }

                for (ch_idx, buf) in self.out_bufs.iter_mut().take(num_out).enumerate() {
                    buf[..frames].fill(0.0);
                    self.out_ptrs[ch_idx] = buf.as_mut_ptr();
                }

                unsafe {
                    let mut audio_buf = AudioBuffer::from_raw(
                        num_in,
                        num_out,
                        self.in_ptrs.as_mut_ptr(),
                        self.out_ptrs.as_mut_ptr(),
                        frames,
                    );
                    self.instance.process(&mut audio_buf);
                }

                l_slice.copy_from_slice(&self.out_bufs[0][..frames]);
                if num_out >= 2 {
                    r_slice.copy_from_slice(&self.out_bufs[1][..frames]);
                } else {
                    r_slice.copy_from_slice(&self.out_bufs[0][..frames]);
                }
                offset += frames;
            }
        }

        pub fn process_instrument(&mut self, left: &mut [f32], right: &mut [f32]) {
            if !self.midi_queue.is_empty() {
                let count = self.midi_queue.len().min(MAX_VST_MIDI_EVENTS);
                let mut raw_events = RawVstEvents {
                    num_events: count as i32,
                    reserved: 0,
                    events: [std::ptr::null_mut(); MAX_VST_MIDI_EVENTS],
                };
                for (i, ev) in self.midi_queue.iter_mut().take(count).enumerate() {
                    raw_events.events[i] = ev as *mut RawVstMidiEvent as *mut vst::api::Event;
                }
                unsafe {
                    let ev_ptr = (&raw_events) as *const RawVstEvents<MAX_VST_MIDI_EVENTS>
                        as *const vst::api::Events;
                    self.instance.process_events(&*ev_ptr);
                }
                self.midi_queue.clear();
            }

            if self.bypassed.load(Ordering::Relaxed) {
                left.fill(0.0);
                right.fill(0.0);
                return;
            }

            let total_frames = left.len().min(right.len());
            let num_in = self.num_in;
            let num_out = self.num_out;
            if total_frames == 0 || num_out == 0 {
                return;
            }

            let mut offset = 0;
            while offset < total_frames {
                let frames = (total_frames - offset).min(MAX_VST_BLOCK);
                let l_slice = &mut left[offset..offset + frames];
                let r_slice = &mut right[offset..offset + frames];

                for (ch_idx, buf) in self.in_bufs.iter_mut().take(num_in).enumerate() {
                    buf[..frames].fill(0.0);
                    self.in_ptrs[ch_idx] = buf.as_ptr();
                }

                for (ch_idx, buf) in self.out_bufs.iter_mut().take(num_out).enumerate() {
                    buf[..frames].fill(0.0);
                    self.out_ptrs[ch_idx] = buf.as_mut_ptr();
                }

                unsafe {
                    let mut audio_buf = AudioBuffer::from_raw(
                        num_in,
                        num_out,
                        self.in_ptrs.as_mut_ptr(),
                        self.out_ptrs.as_mut_ptr(),
                        frames,
                    );
                    self.instance.process(&mut audio_buf);
                }

                l_slice.copy_from_slice(&self.out_bufs[0][..frames]);
                if num_out >= 2 {
                    r_slice.copy_from_slice(&self.out_bufs[1][..frames]);
                } else {
                    r_slice.copy_from_slice(&self.out_bufs[0][..frames]);
                }
                offset += frames;
            }
        }
    }

    pub struct OpenVstWindow {
        pub slot_id: u64,
        pub name: String,
        pub hwnd: HWND,
        pub editor: Box<dyn Editor>,
    }

    unsafe extern "system" fn vst_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub struct VstGuiManager {
        class_registered: bool,
        pub stored_editors: HashMap<u64, (String, Box<dyn Editor>)>,
        pub open_windows: Vec<OpenVstWindow>,
    }

    impl VstGuiManager {
        pub fn new() -> Self {
            Self {
                class_registered: false,
                stored_editors: HashMap::new(),
                open_windows: Vec::new(),
            }
        }

        pub fn register_editor(&mut self, slot_id: u64, name: String, editor: Box<dyn Editor>) {
            self.stored_editors.insert(slot_id, (name, editor));
        }

        pub fn destroy_slot_editor(&mut self, slot_id: u64) {
            if let Some(pos) = self.open_windows.iter().position(|w| w.slot_id == slot_id) {
                let mut w = self.open_windows.remove(pos);
                w.editor.close();
                unsafe {
                    if IsWindow(w.hwnd) != 0 {
                        DestroyWindow(w.hwnd);
                    }
                }
                drop(w.editor);
            }
            if let Some((_name, mut ed)) = self.stored_editors.remove(&slot_id) {
                ed.close();
                drop(ed);
            }
        }

        fn ensure_win32_env(&mut self) {
            if !self.class_registered {
                let class_name: Vec<u16> = "RophSynthVstHostWnd\0".encode_utf16().collect();
                unsafe {
                    let hinstance = GetModuleHandleW(std::ptr::null());
                    let wc = WNDCLASSW {
                        style: CS_HREDRAW | CS_VREDRAW | CS_OWNDC,
                        lpfnWndProc: Some(vst_wnd_proc),
                        cbClsExtra: 0,
                        cbWndExtra: 0,
                        hInstance: hinstance,
                        hIcon: std::ptr::null_mut(),
                        hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                        hbrBackground: GetStockObject(BLACK_BRUSH),
                        lpszMenuName: std::ptr::null(),
                        lpszClassName: class_name.as_ptr(),
                    };
                    RegisterClassW(&wc);
                }
                self.class_registered = true;
            }
        }

        pub fn open_editor(&mut self, slot_id: u64) {
            if let Some(existing) = self.open_windows.iter_mut().find(|w| w.slot_id == slot_id) {
                unsafe {
                    if IsWindow(existing.hwnd) != 0 {
                        ShowWindow(existing.hwnd, SW_SHOW);
                        existing.editor.idle();
                        return;
                    }
                }
            }

            if let Some(pos) = self.open_windows.iter().position(|w| w.slot_id == slot_id) {
                let mut existing = self.open_windows.remove(pos);
                existing.editor.close();
                self.stored_editors
                    .insert(slot_id, (existing.name, existing.editor));
            }

            let Some((name, mut editor)) = self.stored_editors.remove(&slot_id) else {
                return;
            };

            self.ensure_win32_env();
            let (ed_w, ed_h) = editor.size();
            let w = if ed_w > 0 { ed_w } else { 640 };
            let h = if ed_h > 0 { ed_h } else { 420 };

            let style = WS_OVERLAPPED
                | WS_CAPTION
                | WS_SYSMENU
                | WS_MINIMIZEBOX
                | WS_CLIPCHILDREN
                | WS_CLIPSIBLINGS;
            let ex_style = WS_EX_APPWINDOW;
            let mut rect = windows_sys::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            unsafe {
                AdjustWindowRectEx(&mut rect, style, 0, ex_style);
            }
            let win_w = rect.right - rect.left;
            let win_h = rect.bottom - rect.top;

            let title_w: Vec<u16> = format!("{} - VST2 Editor\0", name)
                .encode_utf16()
                .collect();
            let class_name: Vec<u16> = "RophSynthVstHostWnd\0".encode_utf16().collect();

            let hwnd = unsafe {
                let hinstance = GetModuleHandleW(std::ptr::null());
                CreateWindowExW(
                    ex_style,
                    class_name.as_ptr(),
                    title_w.as_ptr(),
                    style,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    win_w,
                    win_h,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    hinstance,
                    std::ptr::null(),
                )
            };

            if hwnd.is_null() {
                self.stored_editors.insert(slot_id, (name, editor));
                return;
            }

            unsafe {
                ShowWindow(hwnd, SW_SHOW);
                UpdateWindow(hwnd);
            }

            editor.open(hwnd as *mut c_void);

            let (actual_w, actual_h) = editor.size();
            if actual_w > 0 && actual_h > 0 {
                unsafe {
                    let mut rect = windows_sys::Win32::Foundation::RECT {
                        left: 0,
                        top: 0,
                        right: actual_w,
                        bottom: actual_h,
                    };
                    AdjustWindowRectEx(&mut rect, style, 0, ex_style);
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        0,
                        0,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }

            editor.idle();

            self.open_windows.push(OpenVstWindow {
                slot_id,
                name,
                hwnd,
                editor,
            });
        }

        pub fn pump_idle(&mut self) {
            if self.open_windows.is_empty() {
                return;
            }

            let mut i = 0;
            while i < self.open_windows.len() {
                let hwnd = self.open_windows[i].hwnd;
                let still_open = unsafe { IsWindow(hwnd) != 0 };
                if !still_open {
                    let mut closed = self.open_windows.remove(i);
                    closed.editor.close();
                    self.stored_editors
                        .insert(closed.slot_id, (closed.name, closed.editor));
                } else {
                    self.open_windows[i].editor.idle();
                    i += 1;
                }
            }
        }
    }
}

#[cfg(not(windows))]
pub(crate) mod vst2_host {
    use super::*;
    use std::sync::Arc;

    pub struct TrackVstSlot {
        pub id: u64,
        pub name: String,
    }

    impl TrackVstSlot {
        pub fn load(
            _id: u64,
            _path: &Path,
            _sample_rate: f32,
            _bypassed: Arc<AtomicBool>,
        ) -> Result<(Self, Option<()>), String> {
            Err(
                "VST2 plugin hosting is currently supported on Windows only (CLAP/VST3 planned)."
                    .to_string(),
            )
        }

        pub fn load_instrument(
            _id: u64,
            _path: &Path,
            _sample_rate: f32,
            _bypassed: Arc<AtomicBool>,
        ) -> Result<(Self, Option<()>), String> {
            Err(
                "VST2i instrument hosting is currently supported on Windows only (CLAP/VST3 planned)."
                    .to_string(),
            )
        }

        pub fn queue_midi_event(&mut self, _status: u8, _data1: u8, _data2: u8) {}

        pub fn shutdown_and_drop(self) {}

        pub fn set_sample_rate(&mut self, _sample_rate: f32) {}

        pub fn capture_state(&mut self) -> VstCapturedState {
            VstCapturedState::default()
        }

        pub fn apply_state(&mut self, _state: &VstCapturedState) {}

        pub fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {}

        pub fn process_instrument(&mut self, _left: &mut [f32], _right: &mut [f32]) {}
    }

    pub struct VstGuiManager;

    impl VstGuiManager {
        pub fn new() -> Self {
            Self
        }

        pub fn register_editor(&mut self, _slot_id: u64, _name: String, _editor: ()) {}

        pub fn destroy_slot_editor(&mut self, _slot_id: u64) {}

        pub fn open_editor(&mut self, _slot_id: u64) {}

        pub fn pump_idle(&mut self) {}
    }
}

pub(crate) use vst2_host::{TrackVstSlot, VstGuiManager};
