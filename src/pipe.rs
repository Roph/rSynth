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

    #[link(name = "kernel32")]
    extern "system" {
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
