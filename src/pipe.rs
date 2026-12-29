use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "windows")]
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;

use crossbeam_channel::Sender;

use crate::config::{IncomingMidiEvent, MidiSource, SharedMixerState, NUM_CHANNELS};
use crate::midi_engine::AudioCmd;

#[cfg(target_os = "windows")]
mod win32 {
    use core::ffi::c_void;

    pub(super) type Handle = *mut c_void;
    pub(super) const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

    pub(super) const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
    pub(super) const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    pub(super) const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    pub(super) const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    pub(super) const PIPE_WAIT: u32 = 0x0000_0000;
    pub(super) const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
    pub(super) const MAX_PIPE_INSTANCES: u32 = 16;

    pub(super) const ERROR_PIPE_CONNECTED: u32 = 535;
    pub(super) const ERROR_IO_PENDING: u32 = 997;

    pub(super) const WAIT_OBJECT_0: u32 = 0;
    pub(super) const INFINITE: u32 = 0xFFFF_FFFF;

    #[repr(C)]
    pub(super) struct Overlapped {
        pub(super) internal: usize,
        pub(super) internal_high: usize,
        pub(super) offset: u32,
        pub(super) offset_high: u32,
        pub(super) h_event: Handle,
    }

    pub(super) const ERROR_ALREADY_EXISTS: u32 = 183;
    pub(super) const GENERIC_WRITE: u32 = 0x4000_0000;
    pub(super) const OPEN_EXISTING: u32 = 3;
    pub(super) const ASFW_ANY: u32 = 0xFFFF_FFFF;

    #[link(name = "kernel32")]
    extern "system" {
        pub(super) fn CreateMutexW(
            lp_mutex_attributes: *mut c_void,
            b_initial_owner: i32,
            lp_name: *const u16,
        ) -> Handle;
        pub(super) fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *mut c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: Handle,
        ) -> Handle;
        pub(super) fn WriteFile(
            h_file: Handle,
            lp_buffer: *const u8,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut Overlapped,
        ) -> i32;
        pub(super) fn FlushFileBuffers(h_file: Handle) -> i32;
        pub(super) fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *mut c_void,
        ) -> Handle;
        pub(super) fn ConnectNamedPipe(
            h_named_pipe: Handle,
            lp_overlapped: *mut Overlapped,
        ) -> i32;
        pub(super) fn DisconnectNamedPipe(h_named_pipe: Handle) -> i32;
        pub(super) fn ReadFile(
            h_file: Handle,
            lp_buffer: *mut u8,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut Overlapped,
        ) -> i32;
        pub(super) fn CreateEventW(
            lp_event_attributes: *mut c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> Handle;
        pub(super) fn SetEvent(h_event: Handle) -> i32;
        pub(super) fn ResetEvent(h_event: Handle) -> i32;
        pub(super) fn CancelIoEx(h_file: Handle, lp_overlapped: *mut Overlapped) -> i32;
        pub(super) fn GetOverlappedResult(
            h_file: Handle,
            lp_overlapped: *mut Overlapped,
            lp_number_of_bytes_transferred: *mut u32,
            b_wait: i32,
        ) -> i32;
        pub(super) fn WaitForSingleObject(h_handle: Handle, dw_milliseconds: u32) -> u32;
        pub(super) fn WaitForMultipleObjects(
            n_count: u32,
            lp_handles: *const Handle,
            b_wait_all: i32,
            dw_milliseconds: u32,
        ) -> u32;
        pub(super) fn CloseHandle(h_object: Handle) -> i32;
        pub(super) fn GetLastError() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        pub(super) fn AllowSetForegroundWindow(dw_process_id: u32) -> i32;
    }
}

#[cfg(unix)]
pub(crate) const VIRTUAL_MIDI_PORT_NAME: &str = "rSynth";

pub(crate) fn is_own_virtual_midi_port_name(name: &str) -> bool {
    #[cfg(unix)]
    {
        name == VIRTUAL_MIDI_PORT_NAME || name.starts_with("rSynth:")
    }
    #[cfg(not(unix))]
    {
        let _ = name;
        false
    }
}

pub(crate) struct PipeControl {
    shutdown: Arc<AtomicBool>,
    #[cfg(target_os = "windows")]
    wake_event_raw: isize,
    #[cfg(target_os = "windows")]
    join_handle: Option<std::thread::JoinHandle<()>>,
    #[cfg(unix)]
    virtual_midi_conn: Option<midir::MidiInputConnection<()>>,
}

impl PipeControl {
    pub(crate) fn wake(&self) {
        #[cfg(target_os = "windows")]
        if self.wake_event_raw != 0 {
            unsafe {
                let _ = win32::SetEvent(self.wake_event_raw as win32::Handle);
            }
        }
    }

    pub(crate) fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.wake();
        #[cfg(target_os = "windows")]
        if let Some(jh) = self.join_handle.take() {
            let _ = jh.join();
        }
        #[cfg(target_os = "windows")]
        if self.wake_event_raw != 0 {
            unsafe {
                let _ = win32::CloseHandle(self.wake_event_raw as win32::Handle);
            }
            self.wake_event_raw = 0;
        }
        #[cfg(unix)]
        if let Some(conn) = self.virtual_midi_conn.take() {
            conn.close();
        }
    }
}

impl Drop for PipeControl {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(target_os = "windows")]
fn read_exact_overlapped(
    pipe: win32::Handle,
    buf: &mut [u8],
    io_event: win32::Handle,
    stop_event: win32::Handle,
    shared: &SharedMixerState,
    shutdown: &AtomicBool,
) -> bool {
    let mut total = 0usize;
    while total < buf.len() {
        if shutdown.load(Ordering::Acquire) || !shared.allow_rabit_pipe.load(Ordering::Relaxed) {
            return false;
        }
        unsafe {
            let _ = win32::ResetEvent(io_event);
        }
        let mut ov = win32::Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: io_event,
        };
        let mut bytes_read: u32 = 0;
        let ok = unsafe {
            win32::ReadFile(
                pipe,
                buf[total..].as_mut_ptr(),
                (buf.len() - total) as u32,
                &mut bytes_read,
                &mut ov,
            )
        };
        if ok != 0 {
            if bytes_read == 0 {
                return false;
            }
            total += bytes_read as usize;
            continue;
        }

        let err = unsafe { win32::GetLastError() };
        if err != win32::ERROR_IO_PENDING {
            return false;
        }

        loop {
            let handles = [io_event, stop_event];
            let wait_res =
                unsafe { win32::WaitForMultipleObjects(2, handles.as_ptr(), 0, win32::INFINITE) };
            if wait_res == win32::WAIT_OBJECT_0 {
                let mut transferred: u32 = 0;
                let res = unsafe { win32::GetOverlappedResult(pipe, &mut ov, &mut transferred, 0) };
                if res == 0 || transferred == 0 {
                    return false;
                }
                total += transferred as usize;
                break;
            } else {
                unsafe {
                    let _ = win32::CancelIoEx(pipe, &mut ov);
                    let mut dummy = 0u32;
                    let _ = win32::GetOverlappedResult(pipe, &mut ov, &mut dummy, 1);
                }
                return false;
            }
        }
    }
    true
}

#[cfg(target_os = "windows")]
fn run_pipe_client_reader(
    pipe_raw: isize,
    stop_event_raw: isize,
    shared: Arc<SharedMixerState>,
    midi_tx: Sender<IncomingMidiEvent>,
    audio_tx: Sender<AudioCmd>,
    shutdown: Arc<AtomicBool>,
    active_conns: Arc<AtomicUsize>,
) {
    use core::ptr::{null, null_mut};

    let pipe = pipe_raw as win32::Handle;
    let stop_event = stop_event_raw as win32::Handle;
    let io_event = unsafe { win32::CreateEventW(null_mut(), 1, 0, null()) };

    if !io_event.is_null() {
        let mut len_buf = [0u8; 1];
        let mut msg_buf = [0u8; 64];

        loop {
            if !read_exact_overlapped(
                pipe,
                &mut len_buf,
                io_event,
                stop_event,
                &shared,
                &shutdown,
            ) {
                break;
            }
            let pkt_len = len_buf[0] as usize;
            if pkt_len == 0 || pkt_len > 63 {
                break;
            }
            if !read_exact_overlapped(
                pipe,
                &mut msg_buf[..pkt_len],
                io_event,
                stop_event,
                &shared,
                &shutdown,
            ) {
                break;
            }

            if shared.midi_playing.load(Ordering::Relaxed)
                || shared.midi_paused.load(Ordering::Relaxed)
                || !shared.allow_rabit_pipe.load(Ordering::Relaxed)
            {
                continue;
            }

            if pkt_len >= 2 {
                let status = msg_buf[0];
                let status_hi = status & 0xF0;
                if (0x80..=0xE0).contains(&status_hi) {
                    let now_ms = shared.elapsed_ms();
                    shared
                        .global_midi_activity_ms
                        .store(now_ms, Ordering::Relaxed);
                    let ch = (status & 0x0F) as usize;
                    if ch < NUM_CHANNELS {
                        shared.channels[ch]
                            .midi_activity_ms
                            .store(now_ms, Ordering::Relaxed);
                    }
                    let _ = midi_tx.send(IncomingMidiEvent {
                        status,
                        data1: msg_buf[1],
                        data2: if pkt_len >= 3 { msg_buf[2] } else { 0 },
                        source: MidiSource::Rabit,
                    });
                }
            }
        }

        unsafe {
            let _ = win32::CloseHandle(io_event);
        }
    }

    if active_conns.fetch_sub(1, Ordering::AcqRel) == 1 {
        shared.rabit_connected.store(false, Ordering::Relaxed);
        if !shutdown.load(Ordering::Acquire) {
            let _ = audio_tx.send(AudioCmd::RabitDisconnectedPanic);
        }
    }

    unsafe {
        let _ = win32::DisconnectNamedPipe(pipe);
        let _ = win32::CloseHandle(pipe);
    }
}

#[cfg(target_os = "windows")]
fn reap_finished_readers(handles: &mut Vec<std::thread::JoinHandle<()>>) {
    let mut i = 0;
    while i < handles.len() {
        if handles[i].is_finished() {
            let jh = handles.swap_remove(i);
            let _ = jh.join();
        } else {
            i += 1;
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn spawn_rabit_pipe_server(
    shared: Arc<SharedMixerState>,
    midi_tx: Sender<IncomingMidiEvent>,
    audio_tx: Sender<AudioCmd>,
) -> PipeControl {
    use core::ptr::{null, null_mut};

    let shutdown = Arc::new(AtomicBool::new(false));
    let wake_event = unsafe { win32::CreateEventW(null_mut(), 0, 0, null()) };
    if wake_event.is_null() {
        return PipeControl {
            shutdown,
            wake_event_raw: 0,
            join_handle: None,
        };
    }

    let wake_raw = wake_event as isize;
    let shutdown_thread = Arc::clone(&shutdown);

    let join_handle = std::thread::Builder::new()
        .name("rsynth-midi-pipe".to_string())
        .spawn(move || {
            let wake_h = wake_raw as win32::Handle;
            let io_event = unsafe { win32::CreateEventW(null_mut(), 1, 0, null()) };
            if io_event.is_null() {
                return;
            }
            // Manual-reset stop event shared with active reader threads while this acceptor runs
            let stop_readers_event = unsafe { win32::CreateEventW(null_mut(), 1, 0, null()) };
            if stop_readers_event.is_null() {
                unsafe {
                    let _ = win32::CloseHandle(io_event);
                }
                return;
            }

            let pipe_name: Vec<u16> = "\\\\.\\pipe\\rsynth-midi\0".encode_utf16().collect();
            let active_conns = Arc::new(AtomicUsize::new(0));
            let mut reader_handles: Vec<std::thread::JoinHandle<()>> = Vec::new();
            let mut reader_seq: u64 = 0;

            while !shutdown_thread.load(Ordering::Acquire) {
                reap_finished_readers(&mut reader_handles);

                if !shared.allow_rabit_pipe.load(Ordering::Relaxed) {
                    unsafe {
                        let _ = win32::SetEvent(stop_readers_event);
                    }
                    for jh in reader_handles.drain(..) {
                        let _ = jh.join();
                    }
                    shared.rabit_connected.store(false, Ordering::Relaxed);
                    unsafe {
                        let _ = win32::WaitForSingleObject(wake_h, win32::INFINITE);
                    }
                    continue;
                }

                unsafe {
                    let _ = win32::ResetEvent(stop_readers_event);
                }

                let pipe = unsafe {
                    win32::CreateNamedPipeW(
                        pipe_name.as_ptr(),
                        win32::PIPE_ACCESS_INBOUND | win32::FILE_FLAG_OVERLAPPED,
                        win32::PIPE_TYPE_BYTE
                            | win32::PIPE_READMODE_BYTE
                            | win32::PIPE_WAIT
                            | win32::PIPE_REJECT_REMOTE_CLIENTS,
                        win32::MAX_PIPE_INSTANCES,
                        0,
                        4096,
                        50,
                        null_mut(),
                    )
                };

                if pipe == win32::INVALID_HANDLE_VALUE || pipe.is_null() {
                    unsafe {
                        let _ = win32::WaitForSingleObject(wake_h, 250);
                    }
                    continue;
                }

                unsafe {
                    let _ = win32::ResetEvent(io_event);
                }
                let mut ov = win32::Overlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: 0,
                    offset_high: 0,
                    h_event: io_event,
                };

                let conn_ret = unsafe { win32::ConnectNamedPipe(pipe, &mut ov) };
                let mut connected = false;
                if conn_ret != 0 {
                    connected = true;
                } else {
                    let err = unsafe { win32::GetLastError() };
                    if err == win32::ERROR_PIPE_CONNECTED {
                        connected = true;
                    } else if err == win32::ERROR_IO_PENDING {
                        loop {
                            let handles = [io_event, wake_h];
                            let wait_res = unsafe {
                                win32::WaitForMultipleObjects(
                                    2,
                                    handles.as_ptr(),
                                    0,
                                    win32::INFINITE,
                                )
                            };
                            if wait_res == win32::WAIT_OBJECT_0 {
                                let mut dummy = 0u32;
                                connected = unsafe {
                                    win32::GetOverlappedResult(pipe, &mut ov, &mut dummy, 0)
                                } != 0;
                                break;
                            } else if wait_res == win32::WAIT_OBJECT_0 + 1 {
                                if shutdown_thread.load(Ordering::Acquire)
                                    || !shared.allow_rabit_pipe.load(Ordering::Relaxed)
                                {
                                    unsafe {
                                        let _ = win32::CancelIoEx(pipe, &mut ov);
                                        let mut dummy = 0u32;
                                        let _ = win32::GetOverlappedResult(
                                            pipe, &mut ov, &mut dummy, 1,
                                        );
                                    }
                                    break;
                                }
                            } else {
                                unsafe {
                                    let _ = win32::CancelIoEx(pipe, &mut ov);
                                    let mut dummy = 0u32;
                                    let _ =
                                        win32::GetOverlappedResult(pipe, &mut ov, &mut dummy, 1);
                                }
                                break;
                            }
                        }
                    }
                }

                if connected
                    && !shutdown_thread.load(Ordering::Acquire)
                    && shared.allow_rabit_pipe.load(Ordering::Relaxed)
                {
                    active_conns.fetch_add(1, Ordering::AcqRel);
                    shared.rabit_connected.store(true, Ordering::Relaxed);

                    reader_seq = reader_seq.wrapping_add(1);
                    let pipe_raw = pipe as isize;
                    let stop_raw = stop_readers_event as isize;
                    let shared_c = Arc::clone(&shared);
                    let midi_tx_c = midi_tx.clone();
                    let audio_tx_c = audio_tx.clone();
                    let shutdown_c = Arc::clone(&shutdown_thread);
                    let active_conns_c = Arc::clone(&active_conns);

                    match std::thread::Builder::new()
                        .name(format!("rsynth-midi-pipe-{}", reader_seq))
                        .spawn(move || {
                            run_pipe_client_reader(
                                pipe_raw,
                                stop_raw,
                                shared_c,
                                midi_tx_c,
                                audio_tx_c,
                                shutdown_c,
                                active_conns_c,
                            );
                        }) {
                        Ok(jh) => {
                            reader_handles.push(jh);
                        }
                        Err(_) => {
                            if active_conns.fetch_sub(1, Ordering::AcqRel) == 1 {
                                shared.rabit_connected.store(false, Ordering::Relaxed);
                            }
                            unsafe {
                                let _ = win32::DisconnectNamedPipe(pipe);
                                let _ = win32::CloseHandle(pipe);
                            }
                        }
                    }
                } else {
                    unsafe {
                        let _ = win32::CloseHandle(pipe);
                    }
                }
            }

            unsafe {
                let _ = win32::SetEvent(stop_readers_event);
            }
            for jh in reader_handles.drain(..) {
                let _ = jh.join();
            }

            shared.rabit_connected.store(false, Ordering::Relaxed);
            unsafe {
                let _ = win32::CloseHandle(stop_readers_event);
                let _ = win32::CloseHandle(io_event);
            }
        })
        .ok();

    PipeControl {
        shutdown,
        wake_event_raw: wake_raw,
        join_handle,
    }
}

#[cfg(unix)]
pub(crate) fn spawn_rabit_pipe_server(
    shared: Arc<SharedMixerState>,
    midi_tx: Sender<IncomingMidiEvent>,
    _audio_tx: Sender<AudioCmd>,
) -> PipeControl {
    use midir::os::unix::VirtualInput;
    use midir::{Ignore, MidiInput};

    let virtual_midi_conn = match MidiInput::new(VIRTUAL_MIDI_PORT_NAME) {
        Ok(mut midi_in) => {
            midi_in.ignore(Ignore::None);
            let shared_cb = Arc::clone(&shared);
            match midi_in.create_virtual(
                VIRTUAL_MIDI_PORT_NAME,
                move |_stamp, msg, _| {
                    if shared_cb.midi_playing.load(Ordering::Relaxed)
                        || shared_cb.midi_paused.load(Ordering::Relaxed)
                    {
                        return;
                    }
                    if msg.len() >= 2 {
                        let status = msg[0];
                        let status_hi = status & 0xF0;
                        if (0x80..=0xE0).contains(&status_hi) {
                            let now_ms = shared_cb.elapsed_ms();
                            shared_cb
                                .global_midi_activity_ms
                                .store(now_ms, Ordering::Relaxed);
                            let ch = (status & 0x0F) as usize;
                            if ch < NUM_CHANNELS {
                                shared_cb.channels[ch]
                                    .midi_activity_ms
                                    .store(now_ms, Ordering::Relaxed);
                            }
                            let _ = midi_tx.send(IncomingMidiEvent {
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
                Ok(conn) => {
                    if shared.debug.is_enabled() {
                        shared.debug.log(&format!(
                            "[MIDI] Created native virtual MIDI input port '{}'",
                            VIRTUAL_MIDI_PORT_NAME
                        ));
                    }
                    Some(conn)
                }
                Err(e) => {
                    eprintln!(
                        "rSynth: failed to create virtual MIDI input port '{}': {}",
                        VIRTUAL_MIDI_PORT_NAME, e
                    );
                    None
                }
            }
        }
        Err(e) => {
            eprintln!("rSynth: failed to initialize virtual MIDI input: {}", e);
            None
        }
    };

    PipeControl {
        shutdown: Arc::new(AtomicBool::new(false)),
        virtual_midi_conn,
    }
}

#[cfg(all(not(target_os = "windows"), not(unix)))]
pub(crate) fn spawn_rabit_pipe_server(
    _shared: Arc<SharedMixerState>,
    _midi_tx: Sender<IncomingMidiEvent>,
    _audio_tx: Sender<AudioCmd>,
) -> PipeControl {
    PipeControl {
        shutdown: Arc::new(AtomicBool::new(false)),
    }
}

// ============================================================================
// SINGLE-INSTANCE LOCK & "OPEN WITH..." FORWARDING
// ============================================================================
const SINGLE_INSTANCE_MAX_PAYLOAD: usize = 65_536;

pub(crate) enum SingleInstanceMsg {
    Focus,
    OpenFiles(Vec<std::path::PathBuf>),
}

pub(crate) struct SingleInstanceGuard {
    rx: crossbeam_channel::Receiver<SingleInstanceMsg>,
    ctx_slot: Arc<std::sync::Mutex<Option<eframe::egui::Context>>>,
    shutdown: Arc<AtomicBool>,
    #[cfg(target_os = "windows")]
    wake_event_raw: isize,
    #[cfg(target_os = "windows")]
    mutex_raw: isize,
    #[cfg(target_os = "windows")]
    join_handle: Option<std::thread::JoinHandle<()>>,
    #[cfg(unix)]
    socket_path: std::path::PathBuf,
    #[cfg(unix)]
    join_handle: Option<std::thread::JoinHandle<()>>,
}

impl SingleInstanceGuard {
    pub(crate) fn rx(&self) -> &crossbeam_channel::Receiver<SingleInstanceMsg> {
        &self.rx
    }

    pub(crate) fn ctx_slot(&self) -> Arc<std::sync::Mutex<Option<eframe::egui::Context>>> {
        Arc::clone(&self.ctx_slot)
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        #[cfg(target_os = "windows")]
        {
            if self.wake_event_raw != 0 {
                unsafe {
                    let _ = win32::SetEvent(self.wake_event_raw as win32::Handle);
                }
            }
            if let Some(jh) = self.join_handle.take() {
                let _ = jh.join();
            }
            if self.wake_event_raw != 0 {
                unsafe {
                    let _ = win32::CloseHandle(self.wake_event_raw as win32::Handle);
                }
                self.wake_event_raw = 0;
            }
            if self.mutex_raw != 0 {
                unsafe {
                    let _ = win32::CloseHandle(self.mutex_raw as win32::Handle);
                }
                self.mutex_raw = 0;
            }
        }
        #[cfg(unix)]
        {
            // Wake the blocking UnixListener::accept() call cleanly.
            let _ = std::os::unix::net::UnixStream::connect(&self.socket_path);
            if let Some(jh) = self.join_handle.take() {
                let _ = jh.join();
            }
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }
}

fn resolve_forwardable_paths(args: &[std::ffi::OsString]) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for arg in args {
        if let Some(s) = arg.to_str() {
            if s.starts_with("--") {
                continue;
            }
        }
        let p = std::path::PathBuf::from(arg);
        if !p.is_file() {
            continue;
        }
        let abs = std::fs::canonicalize(&p).unwrap_or_else(|_| {
            std::env::current_dir()
                .map(|cwd| cwd.join(&p))
                .unwrap_or(p)
        });
        #[cfg(target_os = "windows")]
        let abs = {
            if let Some(s) = abs.to_str() {
                if let Some(stripped) = s.strip_prefix("\\\\?\\") {
                    if stripped.len() >= 3 && stripped.as_bytes()[1] == b':' {
                        std::path::PathBuf::from(stripped)
                    } else {
                        abs
                    }
                } else {
                    abs
                }
            } else {
                abs
            }
        };
        out.push(abs);
    }
    out
}

fn encode_forward_payload(paths: &[std::path::PathBuf]) -> Vec<u8> {
    if paths.is_empty() {
        return b"FOCUS\n".to_vec();
    }
    let mut payload = Vec::new();
    for p in paths {
        if let Some(s) = p.to_str() {
            if s.contains('\n') || s.contains('\r') || s.len() > 4096 {
                continue;
            }
            let line_len = 5 + s.len() + 1;
            if payload.len() + line_len > SINGLE_INSTANCE_MAX_PAYLOAD {
                break;
            }
            payload.extend_from_slice(b"OPEN\t");
            payload.extend_from_slice(s.as_bytes());
            payload.push(b'\n');
        }
    }
    if payload.is_empty() {
        b"FOCUS\n".to_vec()
    } else {
        payload
    }
}

fn parse_forward_payload(data: &[u8]) -> Option<SingleInstanceMsg> {
    let text = std::str::from_utf8(data).ok()?;
    let mut paths = Vec::new();
    let mut saw_focus = false;
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some(p_str) = line.strip_prefix("OPEN\t") {
            if !p_str.is_empty() && p_str.len() <= 4096 {
                paths.push(std::path::PathBuf::from(p_str));
            }
        } else if line == "FOCUS" {
            saw_focus = true;
        }
    }
    if !paths.is_empty() {
        Some(SingleInstanceMsg::OpenFiles(paths))
    } else if saw_focus {
        Some(SingleInstanceMsg::Focus)
    } else {
        None
    }
}

fn dispatch_single_instance_msg(
    msg: SingleInstanceMsg,
    tx: &crossbeam_channel::Sender<SingleInstanceMsg>,
    ctx_slot: &std::sync::Mutex<Option<eframe::egui::Context>>,
) {
    let _ = tx.send(msg);
    if let Ok(guard) = ctx_slot.lock() {
        if let Some(ctx) = guard.as_ref() {
            ctx.request_repaint();
        }
    }
}

#[cfg(target_os = "windows")]
fn single_instance_pipe_name() -> Vec<u16> {
    let user = std::env::var("USERNAME")
        .unwrap_or_else(|_| "default".to_string())
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(48)
        .collect::<String>();
    let suffix = if user.is_empty() { "default" } else { &user };
    format!("\\\\.\\pipe\\rSynth_OpenWith_{}\0", suffix)
        .encode_utf16()
        .collect()
}

#[cfg(target_os = "windows")]
fn forward_to_existing_windows_instance(pipe_name: &[u16], payload: &[u8]) {
    use core::ptr::null_mut;
    unsafe {
        let _ = win32::AllowSetForegroundWindow(win32::ASFW_ANY);
    }
    for _ in 0..25 {
        let handle = unsafe {
            win32::CreateFileW(
                pipe_name.as_ptr(),
                win32::GENERIC_WRITE,
                0,
                null_mut(),
                win32::OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if !handle.is_null() && handle != win32::INVALID_HANDLE_VALUE {
            let mut offset = 0usize;
            while offset < payload.len() {
                let mut written: u32 = 0;
                let ok = unsafe {
                    win32::WriteFile(
                        handle,
                        payload[offset..].as_ptr(),
                        (payload.len() - offset) as u32,
                        &mut written,
                        null_mut(),
                    )
                };
                if ok == 0 || written == 0 {
                    break;
                }
                offset += written as usize;
            }
            unsafe {
                let _ = win32::FlushFileBuffers(handle);
                let _ = win32::CloseHandle(handle);
            }
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn acquire_single_instance_or_forward(
    args: &[std::ffi::OsString],
) -> Option<SingleInstanceGuard> {
    use core::ptr::{null, null_mut};

    let mutex_name: Vec<u16> = "Local\\rSynth_SingleInstance_Mutex\0".encode_utf16().collect();
    let pipe_name = single_instance_pipe_name();

    let mutex = unsafe { win32::CreateMutexW(null_mut(), 0, mutex_name.as_ptr()) };
    if !mutex.is_null() && unsafe { win32::GetLastError() } == win32::ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = win32::CloseHandle(mutex);
        }
        let paths = resolve_forwardable_paths(args);
        let payload = encode_forward_payload(&paths);
        forward_to_existing_windows_instance(&pipe_name, &payload);
        return None;
    }

    let (tx, rx) = crossbeam_channel::unbounded::<SingleInstanceMsg>();
    let ctx_slot = Arc::new(std::sync::Mutex::new(None));
    let shutdown = Arc::new(AtomicBool::new(false));
    let wake_event = unsafe { win32::CreateEventW(null_mut(), 1, 0, null()) };
    let wake_raw = wake_event as isize;
    let mutex_raw = mutex as isize;

    let shutdown_t = Arc::clone(&shutdown);
    let ctx_slot_t = Arc::clone(&ctx_slot);
    let join_handle = if !wake_event.is_null() {
        std::thread::Builder::new()
            .name("rsynth-single-instance".to_string())
            .spawn(move || {
                let stop_h = wake_raw as win32::Handle;
                let io_event = unsafe { win32::CreateEventW(null_mut(), 1, 0, null()) };
                if io_event.is_null() {
                    return;
                }

                while !shutdown_t.load(Ordering::Acquire) {
                    let pipe = unsafe {
                        win32::CreateNamedPipeW(
                            pipe_name.as_ptr(),
                            win32::PIPE_ACCESS_INBOUND | win32::FILE_FLAG_OVERLAPPED,
                            win32::PIPE_TYPE_BYTE
                                | win32::PIPE_READMODE_BYTE
                                | win32::PIPE_WAIT
                                | win32::PIPE_REJECT_REMOTE_CLIENTS,
                            1,
                            0,
                            SINGLE_INSTANCE_MAX_PAYLOAD as u32,
                            50,
                            null_mut(),
                        )
                    };
                    if pipe.is_null() || pipe == win32::INVALID_HANDLE_VALUE {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        continue;
                    }

                    unsafe {
                        let _ = win32::ResetEvent(io_event);
                    }
                    let mut ov = win32::Overlapped {
                        internal: 0,
                        internal_high: 0,
                        offset: 0,
                        offset_high: 0,
                        h_event: io_event,
                    };
                    let conn_ok = unsafe { win32::ConnectNamedPipe(pipe, &mut ov) };
                    let mut connected = false;
                    if conn_ok != 0 {
                        connected = true;
                    } else {
                        let err = unsafe { win32::GetLastError() };
                        if err == win32::ERROR_PIPE_CONNECTED {
                            connected = true;
                        } else if err == win32::ERROR_IO_PENDING {
                            let handles = [io_event, stop_h];
                            let w = unsafe {
                                win32::WaitForMultipleObjects(
                                    2,
                                    handles.as_ptr(),
                                    0,
                                    win32::INFINITE,
                                )
                            };
                            if w == win32::WAIT_OBJECT_0 {
                                let mut dummy: u32 = 0;
                                connected = unsafe {
                                    win32::GetOverlappedResult(pipe, &mut ov, &mut dummy, 0) != 0
                                };
                            } else {
                                unsafe {
                                    let _ = win32::CancelIoEx(pipe, &mut ov);
                                }
                            }
                        }
                    }

                    if connected && !shutdown_t.load(Ordering::Acquire) {
                        let mut data: Vec<u8> = Vec::with_capacity(512);
                        let mut chunk = [0u8; 4096];
                        while data.len() < SINGLE_INSTANCE_MAX_PAYLOAD
                            && !shutdown_t.load(Ordering::Acquire)
                        {
                            unsafe {
                                let _ = win32::ResetEvent(io_event);
                            }
                            let mut rov = win32::Overlapped {
                                internal: 0,
                                internal_high: 0,
                                offset: 0,
                                offset_high: 0,
                                h_event: io_event,
                            };
                            let mut got: u32 = 0;
                            let remain = (SINGLE_INSTANCE_MAX_PAYLOAD - data.len()).min(chunk.len());
                            let ok = unsafe {
                                win32::ReadFile(
                                    pipe,
                                    chunk.as_mut_ptr(),
                                    remain as u32,
                                    &mut got,
                                    &mut rov,
                                )
                            };
                            if ok != 0 {
                                if got == 0 {
                                    break;
                                }
                                data.extend_from_slice(&chunk[..got as usize]);
                                continue;
                            }
                            let err = unsafe { win32::GetLastError() };
                            if err != win32::ERROR_IO_PENDING {
                                break;
                            }
                            let handles = [io_event, stop_h];
                            let w = unsafe {
                                win32::WaitForMultipleObjects(2, handles.as_ptr(), 0, 500)
                            };
                            if w == win32::WAIT_OBJECT_0 {
                                let mut xfer: u32 = 0;
                                let g_ok = unsafe {
                                    win32::GetOverlappedResult(pipe, &mut rov, &mut xfer, 0)
                                };
                                if g_ok == 0 || xfer == 0 {
                                    break;
                                }
                                data.extend_from_slice(&chunk[..xfer as usize]);
                            } else {
                                unsafe {
                                    let _ = win32::CancelIoEx(pipe, &mut rov);
                                }
                                break;
                            }
                        }

                        if let Some(msg) = parse_forward_payload(&data) {
                            dispatch_single_instance_msg(msg, &tx, &ctx_slot_t);
                        }
                    }

                    unsafe {
                        let _ = win32::DisconnectNamedPipe(pipe);
                        let _ = win32::CloseHandle(pipe);
                    }
                }

                unsafe {
                    let _ = win32::CloseHandle(io_event);
                }
            })
            .ok()
    } else {
        None
    };

    Some(SingleInstanceGuard {
        rx,
        ctx_slot,
        shutdown,
        wake_event_raw: wake_raw,
        mutex_raw,
        join_handle,
    })
}

#[cfg(unix)]
pub(crate) fn acquire_single_instance_or_forward(
    args: &[std::ffi::OsString],
) -> Option<SingleInstanceGuard> {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};

    let sock_path = crate::config::AppConfig::data_dir().join("rsynth.sock");
    let send_payload = |mut stream: UnixStream| {
        let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(500)));
        let paths = resolve_forwardable_paths(args);
        let payload = encode_forward_payload(&paths);
        let _ = stream.write_all(&payload);
        let _ = stream.flush();
    };

    if let Ok(stream) = UnixStream::connect(&sock_path) {
        send_payload(stream);
        return None;
    }

    let _ = std::fs::remove_file(&sock_path);
    let listener = match UnixListener::bind(&sock_path) {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            if let Ok(stream) = UnixStream::connect(&sock_path) {
                send_payload(stream);
                return None;
            }
            return None;
        }
        Err(_) => {
            // If socket creation fails for an unusual FS reason, don't block startup.
            let (_tx, rx) = crossbeam_channel::unbounded::<SingleInstanceMsg>();
            return Some(SingleInstanceGuard {
                rx,
                ctx_slot: Arc::new(std::sync::Mutex::new(None)),
                shutdown: Arc::new(AtomicBool::new(false)),
                socket_path: sock_path,
                join_handle: None,
            });
        }
    };
    let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));

    let (tx, rx) = crossbeam_channel::unbounded::<SingleInstanceMsg>();
    let ctx_slot = Arc::new(std::sync::Mutex::new(None));
    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_t = Arc::clone(&shutdown);
    let ctx_slot_t = Arc::clone(&ctx_slot);

    let join_handle = std::thread::Builder::new()
        .name("rsynth-single-instance".to_string())
        .spawn(move || {
            for conn in listener.incoming() {
                if shutdown_t.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(stream) = conn {
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                    let mut buf = Vec::with_capacity(512);
                    let _ = stream
                        .take(SINGLE_INSTANCE_MAX_PAYLOAD as u64)
                        .read_to_end(&mut buf);
                    if let Some(msg) = parse_forward_payload(&buf) {
                        dispatch_single_instance_msg(msg, &tx, &ctx_slot_t);
                    }
                }
            }
        })
        .ok();

    Some(SingleInstanceGuard {
        rx,
        ctx_slot,
        shutdown,
        socket_path: sock_path,
        join_handle,
    })
}

#[cfg(all(not(target_os = "windows"), not(unix)))]
pub(crate) fn acquire_single_instance_or_forward(
    _args: &[std::ffi::OsString],
) -> Option<SingleInstanceGuard> {
    let (_tx, rx) = crossbeam_channel::unbounded::<SingleInstanceMsg>();
    Some(SingleInstanceGuard {
        rx,
        ctx_slot: Arc::new(std::sync::Mutex::new(None)),
        shutdown: Arc::new(AtomicBool::new(false)),
    })
}
