//! rSynth "Direct Link" — named-pipe MIDI transport between Rabit and rSynth.
//!
//! Protocol spec: see `RSYNTH_DIRECT_LINK.md` in the **Rabit** repo.
//!
//! Rabit is the *client*: it opens `\\.\pipe\rsynth-midi` for writing and
//! sends framed MIDI packets. rSynth is the *server*: it creates the pipe
//! instance, reads the packets, un-frames them and feeds the raw MIDI bytes
//! to its synth engine (`dispatch_midi_message`).
//!
//! This module is dependency-free (std only) so the same file compiles as
//! part of the Rabit binary, inside the standalone `mock-rsynth-pipe`
//! binary (via `#[path]`), and as a standalone test harness:
//!
//! ```text
//! rustc --test src/pipe_link.rs && ./pipe_link   # protocol tests, any OS
//! ```
//!
//! VENDORED COPY: taken from Rabit's `src/pipe_link.rs` (Roph/Rabit, branch
//! `rsynth-pipe-test`, PR #1). Keep the two copies in sync; the only rSynth-side
//! changes are this note and the `allow` below.

// Client-side helpers (encode_packet, describe, is_all_notes_off, …) are unused
// inside rSynth — they stay so this file remains a drop-in copy of the protocol
// module (and its tests keep validating the wire format).
#![allow(dead_code)]

/// Name of the named pipe (without the `\\.\pipe\` prefix).
pub const PIPE_NAME: &str = "rsynth-midi";
/// Full Windows named-pipe path Rabit connects to.
pub const PIPE_PATH: &str = r"\\.\pipe\rsynth-midi";
/// Largest MIDI payload Rabit will ever send (see `MidiEngine::send_raw`).
pub const MAX_MSG_LEN: usize = 63;
/// Largest framed packet: 1 length byte + payload.
pub const MAX_PACKET_LEN: usize = 1 + MAX_MSG_LEN;

// ---- MIDI channel-message status nibbles ----
pub const STATUS_NOTE_OFF: u8 = 0x80;
pub const STATUS_NOTE_ON: u8 = 0x90;
pub const STATUS_POLY_AT: u8 = 0xA0;
pub const STATUS_CC: u8 = 0xB0;
pub const STATUS_PROGRAM_CHANGE: u8 = 0xC0;
pub const STATUS_CHANNEL_AT: u8 = 0xD0;
pub const STATUS_PITCH_BEND: u8 = 0xE0;

/// Controller numbers Rabit uses for "stop everything".
pub const CC_ALL_NOTES_OFF: u8 = 123;
pub const CC_ALL_SOUND_OFF: u8 = 120;

// ---------------------------------------------------------------------------
// Client-side framing (what Rabit writes into the pipe)
// ---------------------------------------------------------------------------

/// Frame a MIDI message into a pipe packet: `[len u8][payload len bytes]`.
///
/// Returns `None` for messages outside the protocol's 1..=63 byte range
/// (Rabit never sends those).
pub fn encode_packet(msg: &[u8]) -> Option<Vec<u8>> {
    if msg.is_empty() || msg.len() > MAX_MSG_LEN {
        return None;
    }
    let mut pkt = Vec::with_capacity(1 + msg.len());
    pkt.push(msg.len() as u8);
    pkt.extend_from_slice(msg);
    Some(pkt)
}

// ---------------------------------------------------------------------------
// Server-side re-framing (what rSynth / the mock server reads from the pipe)
// ---------------------------------------------------------------------------

/// Incremental decoder for the wire format.
///
/// Feed it arbitrary byte chunks as they come off the transport; it returns
/// every MIDI message that became complete. Packets may straddle read
/// boundaries (byte-mode pipes, TCP-like streams, small read buffers), so
/// the decoder buffers partial packets instead of assuming one read == one
/// packet.
#[derive(Debug, Default)]
pub struct PipeDecoder {
    buf: Vec<u8>,
    violations: u64,
}

impl PipeDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed raw bytes; returns all MIDI messages completed by them.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            let Some(&len) = self.buf.first() else {
                break;
            };
            // Rabit only ever sends 1..=63. Anything else (including len 0)
            // means we are desynchronised: drop one byte and resync.
            if len == 0 || len as usize > MAX_MSG_LEN {
                self.violations += 1;
                self.buf.remove(0);
                continue;
            }
            let len = len as usize;
            if self.buf.len() < 1 + len {
                if self.buf.len() > MAX_PACKET_LEN {
                    // More buffered than the largest possible packet and we
                    // still lack a full one: desynchronised, resync.
                    self.violations += 1;
                    self.buf.remove(0);
                    continue;
                }
                break; // wait for more bytes
            }
            out.push(self.buf[1..1 + len].to_vec());
            self.buf.drain(..1 + len);
        }
        out
    }

    /// Number of framing violations seen so far (desync resyncs).
    pub fn violations(&self) -> u64 {
        self.violations
    }

    /// Bytes of an incomplete packet currently buffered.
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }
}

// ---------------------------------------------------------------------------
// Message inspection helpers (used by the mock server's logging)
// ---------------------------------------------------------------------------

/// Is this a Rabit "stop everything" message (CC 123 / CC 120, value 0)?
pub fn is_all_notes_off(msg: &[u8]) -> bool {
    msg.len() == 3
        && msg[0] & 0xF0 == STATUS_CC
        && (msg[1] == CC_ALL_NOTES_OFF || msg[1] == CC_ALL_SOUND_OFF)
        && msg[2] == 0
}

/// Human-readable one-liner for a raw MIDI message (for logs/tests).
pub fn describe(msg: &[u8]) -> String {
    let Some((&status, rest)) = msg.split_first() else {
        return "<empty message>".to_string();
    };
    let hi = status & 0xF0;
    let ch = status & 0x0F;
    let hex = |b: &[u8]| -> String {
        b.iter()
            .map(|x| format!("{x:02X}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    match hi {
        STATUS_NOTE_OFF | STATUS_NOTE_ON if rest.len() >= 2 => {
            let (note, vel) = (rest[0], rest[1]);
            let kind = if hi == STATUS_NOTE_ON && vel == 0 {
                "NOTE OFF (vel 0)"
            } else {
                match hi {
                    STATUS_NOTE_OFF => "NOTE OFF",
                    _ => "NOTE ON",
                }
            };
            format!("{kind} ch={ch} note={note} vel={vel}")
        }
        STATUS_POLY_AT if rest.len() >= 2 => {
            format!("POLY AT ch={ch} note={} vel={}", rest[0], rest[1])
        }
        STATUS_CC if rest.len() >= 2 => {
            let (ctrl, val) = (rest[0], rest[1]);
            match ctrl {
                CC_ALL_NOTES_OFF if val == 0 => format!("ALL NOTES OFF ch={ch}"),
                CC_ALL_SOUND_OFF if val == 0 => format!("ALL SOUND OFF ch={ch}"),
                _ => format!("CC ch={ch} ctrl={ctrl} val={val}"),
            }
        }
        STATUS_PROGRAM_CHANGE if !rest.is_empty() => {
            format!("PROGRAM CHANGE ch={ch} program={}", rest[0])
        }
        STATUS_CHANNEL_AT if !rest.is_empty() => {
            format!("CHANNEL AT ch={ch} val={}", rest[0])
        }
        STATUS_PITCH_BEND if rest.len() >= 2 => {
            let bend = ((rest[1] as i32) << 7) | rest[0] as i32;
            format!("PITCH BEND ch={ch} value={}", bend - 8192)
        }
        _ => format!("RAW [{}]", hex(msg)),
    }
}

// ---------------------------------------------------------------------------
// Server: Windows named pipe (the real rSynth Direct Link)
// ---------------------------------------------------------------------------

#[cfg(windows)]
pub mod server {
    //! Reference named-pipe server — this is the piece rSynth needs to grow.
    //!
    //! One blocking loop: create a pipe instance, wait for a client, read
    //! packets until the client disconnects, then create a fresh instance so
    //! a restarted Rabit can reconnect. Unlimited instances, message mode,
    //! default (current-session) security.

    use super::PipeDecoder;
    use std::io;
    use std::os::raw::c_void;

    type HANDLE = *mut c_void;
    const INVALID_HANDLE_VALUE: HANDLE = -1isize as HANDLE;

    // Verified against mingw-w64 / Windows SDK headers.
    const PIPE_ACCESS_INBOUND: u32 = 0x1; // client writes, server reads
    const PIPE_TYPE_MESSAGE: u32 = 0x4; // WriteFile boundaries preserved
    const PIPE_WAIT: u32 = 0x0; // blocking mode
    const ERROR_BROKEN_PIPE: u32 = 109; // client disconnected
    const ERROR_PIPE_CONNECTED: u32 = 535; // client connected before ConnectNamedPipe

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *const c_void,
        ) -> HANDLE;
        fn ConnectNamedPipe(h_pipe: HANDLE, lp_overlapped: *const c_void) -> i32;
        fn DisconnectNamedPipe(h_pipe: HANDLE) -> i32;
        fn ReadFile(
            h_file: HANDLE,
            lp_buffer: *mut c_void,
            n_to_read: u32,
            lp_nr_bytes_read: *mut u32,
            lp_overlapped: *const c_void,
        ) -> i32;
        fn CloseHandle(h_object: HANDLE) -> i32;
        fn GetLastError() -> u32;
    }

    /// Run the server on `\\.\pipe\<pipe_name>`. Blocks forever; returns
    /// only on a fatal error. `on_message` receives every decoded MIDI
    /// message (raw bytes, e.g. `[0x90, 60, 100]`).
    pub fn run<F>(pipe_name: &str, mut on_message: F) -> io::Result<()>
    where
        F: FnMut(&[u8]),
    {
        let wide: Vec<u16> = format!("{}\\{}\0", r"\\.\pipe", pipe_name)
            .encode_utf16()
            .collect();

        loop {
            // 1. Create a fresh pipe instance for the next client.
            let handle = unsafe {
                CreateNamedPipeW(
                    wide.as_ptr(),
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_MESSAGE | PIPE_WAIT,
                    u32::MAX, // unlimited instances: Rabit can reconnect freely
                    8192,
                    8192,
                    0, // blocking: ConnectNamedPipe/ReadFile wait
                    std::ptr::null(),
                )
            };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                let err = unsafe { GetLastError() };
                return Err(io::Error::from_raw_os_error(err as i32));
            }

            // 2. Wait for Rabit to connect.
            let ok = unsafe { ConnectNamedPipe(handle, std::ptr::null()) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_PIPE_CONNECTED {
                    unsafe { CloseHandle(handle) };
                    return Err(io::Error::from_raw_os_error(err as i32));
                }
                // Client beat us to it — fine, continue.
            }

            // 3. Read packets until the client goes away.
            let mut decoder = PipeDecoder::new();
            let mut buf = [0u8; 1024];
            let mut fatal = false;
            loop {
                let mut nr_bytes: u32 = 0;
                let ok = unsafe {
                    ReadFile(
                        handle,
                        buf.as_mut_ptr() as *mut c_void,
                        buf.len() as u32,
                        &mut nr_bytes,
                        std::ptr::null(),
                    )
                };
                if ok != 0 {
                    if nr_bytes > 0 {
                        for msg in decoder.feed(&buf[..nr_bytes as usize]) {
                            on_message(&msg);
                        }
                    }
                    continue;
                }
                let err = unsafe { GetLastError() };
                if err != ERROR_BROKEN_PIPE {
                    unsafe { CloseHandle(handle) };
                    fatal = true;
                }
                break; // client disconnected (or fatal error)
            }

            if fatal {
                let err = unsafe { GetLastError() };
                unsafe {
                    DisconnectNamedPipe(handle);
                    CloseHandle(handle);
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            unsafe {
                DisconnectNamedPipe(handle);
                CloseHandle(handle);
            }
            // Loop: new instance, ready for the next Rabit launch.
        }
    }
}

// ---------------------------------------------------------------------------
// Server: Unix domain socket (development stand-in for non-Windows hosts)
// ---------------------------------------------------------------------------

#[cfg(unix)]
pub mod server {
    //! Same protocol over a Unix domain socket, so the framing/decoder and
    //! the end-to-end tests can run on Linux/macOS development machines.
    //! rSynth itself only needs the Windows named-pipe server above.

    use super::PipeDecoder;
    use std::io::Read;
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::thread;

    /// Run the server on a Unix socket at `path` (replaces a stale socket
    /// file). Blocks forever; `on_message` receives every decoded MIDI
    /// message from every connected client.
    pub fn run<F>(path: &Path, on_message: F) -> std::io::Result<()>
    where
        F: Fn(&[u8]) + Send + 'static,
    {
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        let on_message = Arc::new(Mutex::new(on_message));

        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let on_message = Arc::clone(&on_message);
            thread::spawn(move || {
                let mut decoder = PipeDecoder::new();
                let mut buf = [0u8; 1024];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            for msg in decoder.feed(&buf[..n]) {
                                if let Ok(f) = on_message.lock() {
                                    f(&msg);
                                }
                            }
                        }
                    }
                }
            });
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    fn note_on(ch: u8, note: u8, vel: u8) -> Vec<u8> {
        vec![0x90 | ch, note, vel]
    }
    fn note_off(ch: u8, note: u8) -> Vec<u8> {
        vec![0x80 | ch, note, 0]
    }

    #[test]
    fn encode_rejects_empty_and_oversize() {
        assert!(encode_packet(&[]).is_none());
        assert!(encode_packet(&[0u8; 64]).is_none());
        assert!(encode_packet(&[0x90, 60, 100]).is_some());
        assert!(encode_packet(&[0u8; 63]).is_some());
    }

    #[test]
    fn encode_packet_format() {
        // Exactly what Rabit's send_raw puts on the wire for a note-on.
        assert_eq!(encode_packet(&[0x90, 60, 100]).unwrap(), vec![3, 0x90, 60, 100]);
        // Two-byte messages (program change) frame the same way.
        assert_eq!(encode_packet(&[0xC1, 45]).unwrap(), vec![2, 0xC1, 45]);
    }

    #[test]
    fn decoder_single_packet() {
        let mut d = PipeDecoder::new();
        let pkt = encode_packet(&note_on(0, 60, 100)).unwrap();
        assert_eq!(d.feed(&pkt), vec![note_on(0, 60, 100)]);
        assert_eq!(d.violations(), 0);
        assert_eq!(d.buffered(), 0);
    }

    #[test]
    fn decoder_packet_split_across_feeds() {
        let mut d = PipeDecoder::new();
        let pkt = encode_packet(&note_on(0, 60, 100)).unwrap();
        assert!(d.feed(&pkt[..1]).is_empty()); // length byte only
        assert!(d.feed(&pkt[1..2]).is_empty()); // status byte only
        assert!(d.feed(&pkt[2..3]).is_empty()); // data1 only
        assert_eq!(d.feed(&pkt[3..]), vec![note_on(0, 60, 100)]);
        assert_eq!(d.violations(), 0);
    }

    #[test]
    fn decoder_coalesced_packets() {
        let mut d = PipeDecoder::new();
        let mut stream = Vec::new();
        for m in [note_on(0, 60, 100), note_on(1, 64, 90), note_off(0, 60)] {
            stream.extend_from_slice(&encode_packet(&m).unwrap());
        }
        // One read delivering three packets at once.
        assert_eq!(d.feed(&stream), vec![note_on(0, 60, 100), note_on(1, 64, 90), note_off(0, 60)]);
    }

    #[test]
    fn decoder_zero_length_is_violation() {
        let mut d = PipeDecoder::new();
        // Rabit never sends len 0; a stray 0 byte must not wedge the decoder.
        assert!(d.feed(&[0]).is_empty());
        assert_eq!(d.violations(), 1);
        let pkt = encode_packet(&note_on(0, 60, 100)).unwrap();
        assert_eq!(d.feed(&pkt), vec![note_on(0, 60, 100)]);
    }

    #[test]
    fn decoder_oversize_claim_resyncs() {
        let mut d = PipeDecoder::new();
        // len=200 (> 63) is a protocol violation: the byte is dropped, then
        // the following 0x90 (144) is also > 63 and dropped too.
        assert!(d.feed(&[200, 0x90]).is_empty());
        assert_eq!(d.violations(), 2);
        // Decoder is live again.
        let pkt = encode_packet(&note_on(0, 60, 100)).unwrap();
        assert_eq!(d.feed(&pkt), vec![note_on(0, 60, 100)]);
        assert_eq!(d.violations(), 2);
    }

    #[test]
    fn decoder_random_split_stream() {
        // 200 messages delivered at pseudo-random chunk boundaries; every
        // message must come out intact and in order.
        let msgs: Vec<Vec<u8>> = (0..200u32)
            .map(|i| note_on((i % 16) as u8, (i % 128) as u8, ((i * 7) % 127 + 1) as u8))
            .collect();
        let mut stream = Vec::new();
        for m in &msgs {
            stream.extend_from_slice(&encode_packet(m).unwrap());
        }
        let mut d = PipeDecoder::new();
        let mut decoded = Vec::new();
        let mut i = 0usize;
        let mut seed = 0x1234_5678u32;
        while i < stream.len() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(10_139_04223);
            let chunk = 1 + (seed % 17) as usize;
            let end = (i + chunk).min(stream.len());
            decoded.extend(d.feed(&stream[i..end]));
            i = end;
        }
        assert_eq!(decoded, msgs);
        assert_eq!(d.violations(), 0);
        assert_eq!(d.buffered(), 0);
    }

    #[test]
    fn describe_and_all_notes_off() {
        assert!(is_all_notes_off(&[0xB0, CC_ALL_NOTES_OFF, 0]));
        assert!(is_all_notes_off(&[0xB7, CC_ALL_SOUND_OFF, 0]));
        assert!(!is_all_notes_off(&[0xB0, CC_ALL_NOTES_OFF, 64]));
        assert!(!is_all_notes_off(&[0x90, 60, 0]));
        assert!(describe(&note_on(0, 60, 100)).contains("NOTE ON ch=0 note=60 vel=100"));
        assert!(describe(&[0xB3, 123, 0]).contains("ALL NOTES OFF ch=3"));
        assert!(describe(&[0xC1, 45]).contains("PROGRAM CHANGE ch=1 program=45"));
        assert!(describe(&[0xE0, 0x00, 0x40]).contains("PITCH BEND ch=0 value=0"));
    }

    /// A realistic Rabit session: preview notes, a program change, note
    /// release, then the stop-everything burst on all 16 channels.
    fn session_messages() -> Vec<Vec<u8>> {
        let mut v = Vec::new();
        v.push(note_on(0, 60, 100));
        v.push(note_on(0, 64, 100));
        v.push(note_on(1, 67, 90));
        v.push(vec![0xC1, 45]); // program change (2-byte message)
        v.push(note_off(0, 60));
        v.push(note_off(0, 64));
        for ch in 0..16u8 {
            v.push(vec![0xB0 | ch, CC_ALL_NOTES_OFF, 0]);
            v.push(vec![0xB0 | ch, CC_ALL_SOUND_OFF, 0]);
        }
        v
    }

    fn wait_for_count(collected: &Arc<Mutex<Vec<Vec<u8>>>>, want: usize) -> Vec<Vec<u8>> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let got = collected.lock().unwrap().clone();
            if got.len() >= want || Instant::now() > deadline {
                return got;
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    /// End-to-end over a real transport: mock server thread + client that
    /// writes exactly the packets Rabit's `send_raw` would write, with
    /// deliberate byte-level splitting to exercise the re-framing decoder.
    #[cfg(unix)]
    #[test]
    fn e2e_unix_socket_roundtrip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir()
            .join(format!("rabit-pipe-e2e-{}-{}.sock", std::process::id(), nanos));
        let collected: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
        let c2 = Arc::clone(&collected);
        let p2 = path.clone();
        let _server = thread::spawn(move || {
            let _ = server::run(&p2, move |msg| {
                if let Ok(mut v) = c2.lock() {
                    v.push(msg.to_vec());
                }
            });
        });

        let msgs = session_messages();
        let mut stream = None;
        for _ in 0..200 {
            match std::os::unix::net::UnixStream::connect(&path) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(_) => thread::sleep(Duration::from_millis(25)),
            }
        }
        let mut stream = stream.expect("mock server did not start listening");
        for (i, m) in msgs.iter().enumerate() {
            let pkt = encode_packet(m).unwrap();
            if i % 3 == 0 && pkt.len() >= 3 {
                // Split this packet across three writes (worst-case framing).
                stream.write_all(&pkt[..1]).unwrap();
                stream.write_all(&pkt[1..2]).unwrap();
                stream.write_all(&pkt[2..]).unwrap();
            } else {
                stream.write_all(&pkt).unwrap();
            }
        }
        stream.flush().unwrap();

        let got = wait_for_count(&collected, msgs.len());
        assert_eq!(got, msgs, "server decoded a different message stream than the client sent");
        let _ = std::fs::remove_file(&path);
        // Server thread is intentionally left running; the test process
        // exits when the harness finishes.
    }

    /// End-to-end over a real Windows named pipe. Runs under `cargo test`
    /// on Windows; uses a self-test pipe name so it cannot collide with a
    /// production rSynth instance.
    #[cfg(windows)]
    #[test]
    fn e2e_named_pipe_roundtrip() {
        let pipe_name = format!("rsynth-midi-selftest-{}", std::process::id());
        let pipe_path = format!(r"\\.\pipe\{}", pipe_name);

        let collected: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
        let c2 = Arc::clone(&collected);
        let n2 = pipe_name.clone();
        let _server = thread::spawn(move || {
            let _ = server::run(&n2, move |msg| {
                if let Ok(mut v) = c2.lock() {
                    v.push(msg.to_vec());
                }
            });
        });

        let msgs = session_messages();
        // Same open Rabit uses: write-only. Retry until the server's pipe
        // instance exists.
        let mut file = None;
        for _ in 0..200 {
            if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&pipe_path) {
                file = Some(f);
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let mut file = file.expect("mock pipe server did not create an instance");
        for m in &msgs {
            // One write per packet, exactly like MidiEngine::send_raw.
            file.write_all(&encode_packet(m).unwrap()).unwrap();
        }
        file.flush().unwrap();

        let got = wait_for_count(&collected, msgs.len());
        assert_eq!(got, msgs, "pipe server decoded a different message stream than Rabit sent");
        drop(file);
    }
}