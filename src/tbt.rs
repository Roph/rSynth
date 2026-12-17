use flate2::read::ZlibDecoder;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;

const TBT_TICKS_PER_BEAT: i128 = 192; // 0xC0
const TBT_TICKS_PER_SPACE: i128 = 48; // 192 / 4
const MICROS_PER_SECOND: i128 = 1_000_000;
const MICROS_PER_MINUTE: i128 = 60_000_000;
const MICROS_PER_64TH_NUM: i128 = 1_000_000;
const MICROS_PER_64TH_DEN: i128 = 64;

const HAS_ALTERNATE_TIME_REGIONS_MASK: u8 = 0b0001_0000;
const OPEN_REPEAT_MASK_GE70: u8 = 0b0000_0010;
const CLOSE_REPEAT_MASK_GE70: u8 = 0b0000_0100;

const BAR_CLOSE_LE6F: u8 = 2;
const BAR_OPEN_LE6F: u8 = 3;

const MUTED: u8 = 0x11;
const STOPPED: u8 = 0x12;

const M_TRACKNAME: u8 = 0x03;
const M_ENDOFTRACK: u8 = 0x2F;
const M_SETTEMPO: u8 = 0x51;
const M_TIMESIGNATURE: u8 = 0x58;

const C_BANKSELECT_MSB: u8 = 0x00;
const C_MODULATION: u8 = 0x01;
const C_DATAENTRY_MSB: u8 = 0x06;
const C_VOLUME: u8 = 0x07;
const C_PAN: u8 = 0x0A;
const C_DATAENTRY_LSB: u8 = 0x26;
const C_REVERB: u8 = 0x5B;
const C_CHORUS: u8 = 0x5D;
const C_RPNPARAM_LSB: u8 = 0x64;
const C_RPNPARAM_MSB: u8 = 0x65;

const TE_TEMPO: u16 = 3;
const TE_INSTRUMENT: u16 = 4;
const TE_VOLUME: u16 = 5;
const TE_PAN: u16 = 6;
const TE_CHORUS: u16 = 7;
const TE_REVERB: u16 = 8;
const TE_MODULATION: u16 = 9;
const TE_PITCH_BEND: u16 = 10;

const OPEN_STRING_TO_MIDI_NOTE: [i16; 8] = [0x28, 0x2D, 0x32, 0x37, 0x3B, 0x40, 0x00, 0x00];
const OPEN_STRING_TO_MIDI_NOTE_LE6A: [i16; 6] = [0x40, 0x3B, 0x37, 0x32, 0x2D, 0x28];

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct TbtMetadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub transcribed_by: String,
    pub comment: String,
}

#[derive(Clone, Debug, Default)]
pub struct ConvertedTbt {
    pub midi_bytes: Vec<u8>,
    pub metadata: TbtMetadata,
}

/// Loads a TabIt (.tbt) file from `path` and converts it natively to MIDI bytes + metadata.
pub fn load_tbt_as_midi_bytes<P: AsRef<Path>>(path: P) -> Result<ConvertedTbt, String> {
    let p = path.as_ref();
    let data = fs::read(p)
        .map_err(|e| format!("Failed to read .tbt file '{}': {}", p.display(), e))?;
    tbt_to_converted(&data)
}

/// Converts a TabIt (.tbt) file byte slice natively into a Standard MIDI File byte vector.
pub fn tbt_to_midi_bytes(data: &[u8]) -> Result<Vec<u8>, String> {
    tbt_to_converted(data).map(|c| c.midi_bytes)
}

/// Parses a TabIt (.tbt) byte slice natively and converts it to MIDI bytes + metadata.
pub fn tbt_to_converted(data: &[u8]) -> Result<ConvertedTbt, String> {
    let (hdr, file_slice, tracks, metadata, body_offset) = parse_tbt_header_and_metadata(data)?;

    let body_buf = if hdr.version_number >= 0x6e {
        inflate_zlib(&file_slice[body_offset..], "body")?
    } else {
        file_slice[body_offset..].to_vec()
    };

    let body = parse_body(&body_buf, &hdr, &tracks)?;
    let midi_bytes = convert_to_midi(&hdr, &tracks, &body)?;

    Ok(ConvertedTbt {
        midi_bytes,
        metadata,
    })
}

fn parse_tbt_header_and_metadata(
    data: &[u8],
) -> Result<(TbtHeader, &[u8], Vec<TrackMeta>, TbtMetadata, usize), String> {
    if data.len() < 64 {
        return Err(format!(
            "Invalid .tbt file: header requires 64 bytes, got {}",
            data.len()
        ));
    }

    let hdr = parse_header(&data[..64])?;
    let expected_total = hdr.total_byte_count as usize;
    let file_slice = if hdr.version_number >= 0x68 && expected_total > 0 {
        if expected_total > data.len() || expected_total < 64 {
            return Err(format!(
                "Truncated or invalid .tbt file: header totalByteCount is {} but file has {} bytes",
                expected_total,
                data.len()
            ));
        }
        &data[..expected_total]
    } else {
        data
    };

    if hdr.version_number >= 0x68 {
        let actual_hdr_crc = crc32_ieee(&file_slice[..60]);
        if actual_hdr_crc != hdr.crc32_header {
            return Err(format!(
                "Corrupted .tbt header: CRC-32 mismatch (expected 0x{:08X}, got 0x{:08X})",
                hdr.crc32_header, actual_hdr_crc
            ));
        }
        let actual_body_crc = crc32_ieee(&file_slice[64..]);
        if actual_body_crc != hdr.crc32_body {
            return Err(format!(
                "Corrupted .tbt payload: CRC-32 mismatch (expected 0x{:08X}, got 0x{:08X})",
                hdr.crc32_body, actual_body_crc
            ));
        }
    }

    let (tracks, metadata, body_offset) = if hdr.version_number >= 0x6e {
        let meta_start = 64usize;
        let meta_len = hdr.compressed_metadata_len as usize;
        let meta_end = meta_start
            .checked_add(meta_len)
            .ok_or_else(|| "Overflow computing compressed metadata end offset".to_string())?;
        if meta_end > file_slice.len() {
            return Err(format!(
                "Invalid metadata length: offset {} + {} exceeds file length {}",
                meta_start,
                meta_len,
                file_slice.len()
            ));
        }
        let meta_buf = inflate_zlib(&file_slice[meta_start..meta_end], "metadata")?;
        let (t, m, _) = parse_metadata(&meta_buf, &hdr)?;
        (t, m, meta_end)
    } else {
        let (t, m, consumed) = parse_metadata(&file_slice[64..], &hdr)?;
        (t, m, 64usize + consumed)
    };

    Ok((hdr, file_slice, tracks, metadata, body_offset))
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

// ============================================================================
// EXACT RATIONAL ARITHMETIC (matching tbt-parser rational.h)
// ============================================================================
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rational {
    n: i128,
    d: i128,
}

impl Rational {
    const fn new_int(v: i128) -> Self {
        Self { n: v, d: 1 }
    }

    fn from_ratio(n: i128, d: i128) -> Self {
        if d == 0 {
            return Self { n: 0, d: 1 };
        }
        let mut num = n;
        let mut den = d;
        if den < 0 {
            num = -num;
            den = -den;
        }
        if num == 0 {
            return Self { n: 0, d: 1 };
        }
        let g = gcd_i128(num.abs(), den.abs());
        Self {
            n: num / g,
            d: den / g,
        }
    }

    fn floor_int(self) -> i128 {
        self.n.div_euclid(self.d)
    }

    fn round_int(self) -> i128 {
        if self.n >= 0 {
            let two_n = self.n.saturating_mul(2).saturating_add(self.d);
            two_n.div_euclid(self.d.saturating_mul(2))
        } else {
            let abs_n = self.n.abs();
            let two_n = abs_n.saturating_mul(2).saturating_add(self.d);
            -(two_n.div_euclid(self.d.saturating_mul(2)))
        }
    }

    fn is_positive(self) -> bool {
        self.n > 0
    }
}

impl Default for Rational {
    fn default() -> Self {
        Self::new_int(0)
    }
}

impl PartialOrd for Rational {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Rational {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let lhs = self.n.saturating_mul(other.d);
        let rhs = other.n.saturating_mul(self.d);
        lhs.cmp(&rhs)
    }
}

impl std::ops::Add for Rational {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::from_ratio(
            self.n
                .saturating_mul(rhs.d)
                .saturating_add(rhs.n.saturating_mul(self.d)),
            self.d.saturating_mul(rhs.d),
        )
    }
}

impl std::ops::AddAssign for Rational {
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

impl std::ops::Sub for Rational {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::from_ratio(
            self.n
                .saturating_mul(rhs.d)
                .saturating_sub(rhs.n.saturating_mul(self.d)),
            self.d.saturating_mul(rhs.d),
        )
    }
}

impl std::ops::SubAssign for Rational {
    fn sub_assign(&mut self, rhs: Self) {
        *self = *self - rhs;
    }
}

impl std::ops::Mul for Rational {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        Self::from_ratio(self.n.saturating_mul(rhs.n), self.d.saturating_mul(rhs.d))
    }
}

impl std::ops::Div for Rational {
    type Output = Self;
    fn div(self, rhs: Self) -> Self {
        if rhs.n == 0 {
            return Self::new_int(0);
        }
        Self::from_ratio(self.n.saturating_mul(rhs.d), self.d.saturating_mul(rhs.n))
    }
}

fn gcd_i128(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    if a == 0 {
        1
    } else {
        a
    }
}

// ============================================================================
// TBT HEADER, METADATA & BODY PARSING
// ============================================================================
#[derive(Debug, Clone)]
struct TbtHeader {
    version_number: u8,
    tempo1: u8,
    track_count: usize,
    _version_string: String,
    feature_bitfield: u8,
    bar_count_hdr: u16,
    space_count_hdr: u16,
    _last_non_empty_space: u16,
    tempo2: u16,
    compressed_metadata_len: u32,
    crc32_body: u32,
    total_byte_count: u32,
    crc32_header: u32,
}

fn parse_header(hdr: &[u8]) -> Result<TbtHeader, String> {
    if hdr.len() < 64 {
        return Err(format!(
            "Unexpected end of .tbt header (needed 64 bytes, got {})",
            hdr.len()
        ));
    }
    if &hdr[0..3] != b"TBT" {
        return Err(format!(
            "Invalid .tbt magic bytes: {:02X} {:02X} {:02X}",
            hdr[0], hdr[1], hdr[2]
        ));
    }

    let version_number = hdr[0x03];
    let tempo1 = hdr[0x04];
    let track_count = hdr[0x05] as usize;

    let ver_len = hdr[0x06] as usize;
    let ver_end = 0x07usize.saturating_add(ver_len).min(0x0B);
    let version_string = String::from_utf8_lossy(&hdr[0x07..ver_end])
        .trim_end_matches('\0')
        .to_string();

    let feature_bitfield = hdr[0x0B];
    let bar_count_hdr = u16::from_le_bytes([hdr[0x28], hdr[0x29]]);
    let space_count_hdr = u16::from_le_bytes([hdr[0x2A], hdr[0x2B]]);
    let last_non_empty_space = u16::from_le_bytes([hdr[0x2C], hdr[0x2D]]);
    let tempo2 = u16::from_le_bytes([hdr[0x2E], hdr[0x2F]]);
    let compressed_metadata_len = u32::from_le_bytes([hdr[0x30], hdr[0x31], hdr[0x32], hdr[0x33]]);
    let crc32_body = u32::from_le_bytes([hdr[0x34], hdr[0x35], hdr[0x36], hdr[0x37]]);
    let total_byte_count = u32::from_le_bytes([hdr[0x38], hdr[0x39], hdr[0x3A], hdr[0x3B]]);
    let crc32_header = u32::from_le_bytes([hdr[0x3C], hdr[0x3D], hdr[0x3E], hdr[0x3F]]);

    Ok(TbtHeader {
        version_number,
        tempo1,
        track_count,
        _version_string: version_string,
        feature_bitfield,
        bar_count_hdr,
        space_count_hdr,
        _last_non_empty_space: last_non_empty_space,
        tempo2,
        compressed_metadata_len,
        crc32_body,
        total_byte_count,
        crc32_header,
    })
}

#[derive(Debug, Clone)]
struct TrackMeta {
    space_count: usize,
    string_count: u8,
    dont_let_ring: bool,
    clean_program: u8,
    _muted_program: u8,
    volume: u8,
    modulation: u8,
    pitch_bend: i16,
    transpose_half_steps: i8,
    midi_bank: u8,
    reverb: u8,
    chorus: u8,
    pan: u8,
    _highest_note: u8,
    _display_midi_notes: u8,
    midi_channel_cfg: i8,
    _top_line_text: u8,
    _bottom_line_text: u8,
    tuning: [i8; 8],
    is_drum: bool,
}

fn parse_metadata(
    buf: &[u8],
    hdr: &TbtHeader,
) -> Result<(Vec<TrackMeta>, TbtMetadata, usize), String> {
    let n = hdr.track_count;
    let ver = hdr.version_number;
    let mut r = Cursor::new(buf, "metadata");

    const MAX_TBT_SPACES: usize = 500_000;

    let space_counts: Vec<usize> = if ver >= 0x70 {
        let raw = r.read_bytes(4 * n)?;
        let mut counts = Vec::with_capacity(n);
        for i in 0..n {
            let sc =
                u32::from_le_bytes([raw[i * 4], raw[i * 4 + 1], raw[i * 4 + 2], raw[i * 4 + 3]])
                    as usize;
            if sc > MAX_TBT_SPACES {
                return Err(format!(
                    ".tbt track {} space_count {} exceeds safety limit ({})",
                    i, sc, MAX_TBT_SPACES
                ));
            }
            counts.push(sc);
        }
        counts
    } else if ver == 0x6f {
        vec![hdr.space_count_hdr as usize; n]
    } else {
        vec![4000usize; n]
    };

    let string_count_blk = r.read_bytes(n)?.to_vec();
    let clean_guitar_blk = r.read_bytes(n)?.to_vec();
    let muted_guitar_blk = r.read_bytes(n)?.to_vec();
    let volume_blk = r.read_bytes(n)?.to_vec();

    let (modulation_blk, pitch_bend_blk) = if ver >= 0x71 {
        let mod_b = r.read_bytes(n)?.to_vec();
        let pb_raw = r.read_bytes(2 * n)?;
        let pb_v: Vec<i16> = (0..n)
            .map(|i| i16::from_le_bytes([pb_raw[i * 2], pb_raw[i * 2 + 1]]))
            .collect();
        (mod_b, pb_v)
    } else {
        (vec![0u8; n], vec![0i16; n])
    };

    let (transpose_blk, midi_bank_blk, reverb_blk, chorus_blk) = if ver >= 0x6e {
        (
            r.read_bytes(n)?.to_vec(),
            r.read_bytes(n)?.to_vec(),
            r.read_bytes(n)?.to_vec(),
            r.read_bytes(n)?.to_vec(),
        )
    } else {
        (vec![0u8; n], vec![0u8; n], vec![0u8; n], vec![0u8; n])
    };

    let (pan_blk, highest_note_blk) = if ver >= 0x6b {
        (r.read_bytes(n)?.to_vec(), r.read_bytes(n)?.to_vec())
    } else {
        (vec![0x40u8; n], vec![0u8; n])
    };

    let (disp_midi_blk, midi_chan_blk) = if ver >= 0x6a {
        (r.read_bytes(n)?.to_vec(), r.read_bytes(n)?.to_vec())
    } else {
        (vec![0u8; n], vec![0xFFu8; n]) // -1
    };

    let top_line_blk = r.read_bytes(n)?.to_vec();
    let bottom_line_blk = r.read_bytes(n)?.to_vec();

    let tuning_slots = if ver >= 0x6b { 8usize } else { 6usize };
    let tuning_raw = r.read_bytes(tuning_slots * n)?;
    let drum_blk = r.read_bytes(n)?.to_vec();

    let mut tracks = Vec::with_capacity(n);
    for i in 0..n {
        let mut tuning = [0i8; 8];
        for s in 0..tuning_slots {
            tuning[s] = tuning_raw[i * tuning_slots + s] as i8;
        }
        let cg = clean_guitar_blk[i];
        tracks.push(TrackMeta {
            space_count: space_counts[i],
            string_count: string_count_blk[i].clamp(1, 8),
            dont_let_ring: (cg & 0b1000_0000) != 0,
            clean_program: cg & 0b0111_1111,
            _muted_program: muted_guitar_blk[i] & 0b0111_1111,
            volume: volume_blk[i],
            modulation: modulation_blk[i],
            pitch_bend: pitch_bend_blk[i],
            transpose_half_steps: transpose_blk[i] as i8,
            midi_bank: midi_bank_blk[i],
            reverb: reverb_blk[i],
            chorus: chorus_blk[i],
            pan: pan_blk[i],
            _highest_note: highest_note_blk[i],
            _display_midi_notes: disp_midi_blk[i],
            midi_channel_cfg: midi_chan_blk[i] as i8,
            _top_line_text: top_line_blk[i],
            _bottom_line_text: bottom_line_blk[i],
            tuning,
            is_drum: drum_blk[i] != 0,
        });
    }

    let (title, artist, album, transcribed_by, comment) = if ver >= 0x6e {
        (
            r.read_pascal2_string().unwrap_or_default(),
            r.read_pascal2_string().unwrap_or_default(),
            r.read_pascal2_string().unwrap_or_default(),
            r.read_pascal2_string().unwrap_or_default(),
            r.read_pascal2_string().unwrap_or_default(),
        )
    } else {
        (
            r.read_pascal1_string().unwrap_or_default(),
            r.read_pascal1_string().unwrap_or_default(),
            String::new(),
            String::new(),
            r.read_pascal1_string().unwrap_or_default(),
        )
    };

    Ok((
        tracks,
        TbtMetadata {
            title,
            artist,
            album,
            transcribed_by,
            comment,
        },
        r.pos,
    ))
}

#[derive(Debug, Clone)]
struct ParsedBody {
    bar_lines_space_count: usize,
    bar_lines_ge70: BTreeMap<usize, (u8, u8)>,
    bar_lines_le6f: Vec<u8>,
    slots_per_space: usize,
    track_notes: Vec<Vec<u8>>,
    track_atr: Vec<Option<Vec<u8>>>,
    track_effect_changes: Vec<BTreeMap<usize, BTreeMap<u16, u16>>>,
}

fn parse_body(buf: &[u8], hdr: &TbtHeader, tracks: &[TrackMeta]) -> Result<ParsedBody, String> {
    let mut r = Cursor::new(buf, "body");
    let ver = hdr.version_number;

    let mut bar_lines_ge70: BTreeMap<usize, (u8, u8)> = BTreeMap::new();
    let mut bar_lines_le6f: Vec<u8> = Vec::new();
    let bar_lines_space_count: usize;

    if ver >= 0x70 {
        const MAX_TBT_SPACES: usize = 500_000;
        let bar_line_count = hdr.bar_count_hdr as usize;
        let bar_bytes = r.read_bytes(bar_line_count.saturating_mul(6))?;
        let mut spaces = 0usize;
        for rec in bar_bytes.chunks_exact(6) {
            let inc = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]) as usize;
            bar_lines_ge70.insert(spaces, (rec[4], rec[5]));
            spaces = spaces
                .checked_add(inc)
                .filter(|&s| s <= MAX_TBT_SPACES)
                .ok_or_else(|| {
                    format!(
                        ".tbt bar_lines_space_count exceeds safety limit ({})",
                        MAX_TBT_SPACES
                    )
                })?;
        }
        bar_lines_space_count = spaces;
    } else {
        let target_sq = if ver == 0x6f {
            hdr.space_count_hdr as usize
        } else {
            4000usize
        };
        if target_sq > 0 {
            bar_lines_le6f = read_delta_list_expanded(&mut r, target_sq, 0)?;
        }
        bar_lines_space_count = target_sq;
    }

    let strings_per_track: usize = if ver >= 0x6b { 8 } else { 6 };
    let slots_per_space: usize = strings_per_track * 2 + 4;

    let mut track_notes = Vec::with_capacity(hdr.track_count);
    for t_meta in tracks.iter() {
        let spaces_for_track = t_meta.space_count;
        let target_vsq = spaces_for_track.saturating_mul(slots_per_space);
        let raw_stream = read_delta_list_expanded(&mut r, target_vsq, 0)?;
        track_notes.push(raw_stream);
    }

    let has_atr = ver >= 0x70 && (hdr.feature_bitfield & HAS_ALTERNATE_TIME_REGIONS_MASK) != 0;
    let mut track_atr = Vec::with_capacity(hdr.track_count);
    if has_atr {
        for t_meta in tracks.iter() {
            let spaces_for_track = t_meta.space_count;
            let target_dsq = spaces_for_track.saturating_mul(2);
            // Alternate Time Regions default to 1 (1/1 normal timing), NOT 0!
            let dsq_stream = read_delta_list_expanded(&mut r, target_dsq, 1)?;
            track_atr.push(Some(dsq_stream));
        }
    } else {
        track_atr.resize(hdr.track_count, None);
    }

    let mut track_effect_changes: Vec<BTreeMap<usize, BTreeMap<u16, u16>>> =
        Vec::with_capacity(hdr.track_count);
    if ver >= 0x71 {
        for _ in 0..hdr.track_count {
            if r.remaining() < 4 {
                track_effect_changes.push(BTreeMap::new());
                continue;
            }
            let chunk4_len = r.read_u32_le()? as usize;
            let chunk_bytes = r.read_bytes(chunk4_len)?;
            let mut by_space: BTreeMap<usize, BTreeMap<u16, u16>> = BTreeMap::new();
            let mut cur_sp = 0usize;
            for rec in chunk_bytes.chunks_exact(8) {
                let space_inc = u16::from_le_bytes([rec[0], rec[1]]) as usize;
                let effect_id = u16::from_le_bytes([rec[2], rec[3]]);
                let _reserved = u16::from_le_bytes([rec[4], rec[5]]);
                let value = u16::from_le_bytes([rec[6], rec[7]]);
                cur_sp = cur_sp.saturating_add(space_inc);
                by_space
                    .entry(cur_sp)
                    .or_default()
                    .insert(effect_id, value);
            }
            track_effect_changes.push(by_space);
        }
    } else {
        track_effect_changes.resize_with(hdr.track_count, BTreeMap::new);
    }

    Ok(ParsedBody {
        bar_lines_space_count,
        bar_lines_ge70,
        bar_lines_le6f,
        slots_per_space,
        track_notes,
        track_atr,
        track_effect_changes,
    })
}

fn read_delta_list_expanded(
    r: &mut Cursor<'_>,
    target_units: usize,
    default_val: u8,
) -> Result<Vec<u8>, String> {
    if target_units == 0 {
        return Ok(Vec::new());
    }

    let mut acc: Vec<u8> = Vec::new();
    let mut unit_count: usize = 0;
    let mut scan_pos: usize = 0;

    while unit_count < target_units && r.remaining() >= 2 {
        let pair_count = r.read_u16_le()? as usize;
        let chunk = r.read_bytes(pair_count.saturating_mul(2))?;
        acc.extend_from_slice(chunk);

        while scan_pos < acc.len() {
            if acc[scan_pos] != 0 {
                if scan_pos + 2 > acc.len() {
                    break;
                }
                unit_count = unit_count.saturating_add(acc[scan_pos] as usize);
                scan_pos += 2;
            } else {
                if scan_pos + 4 > acc.len() {
                    break;
                }
                let inc = u16::from_le_bytes([acc[scan_pos + 1], acc[scan_pos + 2]]) as usize;
                unit_count = unit_count.saturating_add(inc);
                scan_pos += 4;
            }
        }
    }

    const MAX_DELTA_UNITS: usize = 10_000_000;
    if target_units > MAX_DELTA_UNITS {
        return Err(format!(
            ".tbt DeltaList target_units {} exceeds safety limit ({})",
            target_units, MAX_DELTA_UNITS
        ));
    }
    let mut out = vec![default_val; target_units];
    let mut unit: usize = 0;
    let mut i: usize = 0;
    while i < acc.len() {
        let (inc, payload) = if acc[i] != 0 {
            if i + 2 > acc.len() {
                return Err(format!("Truncated 2-byte DeltaList entry at byte {}", i));
            }
            let inc = acc[i] as usize;
            let payload = acc[i + 1];
            i += 2;
            (inc, payload)
        } else {
            if i + 4 > acc.len() {
                return Err(format!("Truncated 4-byte DeltaList entry at byte {}", i));
            }
            let inc = u16::from_le_bytes([acc[i + 1], acc[i + 2]]) as usize;
            let payload = acc[i + 3];
            i += 4;
            (inc, payload)
        };

        if inc > 0 && unit < target_units {
            let end = unit.saturating_add(inc).min(target_units);
            out[unit..end].fill(payload);
        }
        unit = unit.saturating_add(inc);
    }

    Ok(out)
}

#[derive(Clone, Copy)]
struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
    label: &'a str,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8], label: &'a str) -> Self {
        Self {
            buf,
            pos: 0,
            label,
        }
    }

    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, count: usize) -> Result<&'a [u8], String> {
        let rem = self.remaining();
        if rem < count {
            return Err(format!(
                "Unexpected end of .tbt [{}] at offset {} (needed {} bytes, {} remaining)",
                self.label, self.pos, count, rem
            ));
        }
        let start = self.pos;
        self.pos += count;
        Ok(&self.buf[start..self.pos])
    }

    fn read_u16_le(&mut self) -> Result<u16, String> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32_le(&mut self) -> Result<u32, String> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_pascal1_string(&mut self) -> Result<String, String> {
        let len_b = self.read_bytes(1)?[0] as usize;
        let raw = self.read_bytes(len_b)?;
        Ok(String::from_utf8_lossy(raw)
            .trim_end_matches('\0')
            .to_string())
    }

    fn read_pascal2_string(&mut self) -> Result<String, String> {
        let len = self.read_u16_le()? as usize;
        let raw = self.read_bytes(len)?;
        Ok(String::from_utf8_lossy(raw)
            .trim_end_matches('\0')
            .to_string())
    }
}

fn inflate_zlib(slice: &[u8], section_name: &str) -> Result<Vec<u8>, String> {
    const MAX_TBT_INFLATE_BYTES: usize = 64 * 1024 * 1024;
    let decoder = ZlibDecoder::new(slice);
    let mut out = Vec::new();
    decoder
        .take((MAX_TBT_INFLATE_BYTES + 1) as u64)
        .read_to_end(&mut out)
        .map_err(|e| format!("Failed to decompress .tbt {} zlib stream: {}", section_name, e))?;
    if out.len() > MAX_TBT_INFLATE_BYTES {
        return Err(format!(
            ".tbt {} decompressed size exceeds {} bytes safety limit",
            section_name, MAX_TBT_INFLATE_BYTES
        ));
    }
    Ok(out)
}

// ============================================================================
// MIDI CONVERSION (SMF Format 1 matching bostick/tbt-parser midi.cpp)
// ============================================================================
#[derive(Clone, Debug)]
struct RepeatCloseStruct {
    open: usize,
    repeats: u8,
    data_start: usize,
    data_end: usize,
    jump: u8,
}

#[derive(Clone, Copy, Debug)]
struct RepeatOpenStruct {
    actual_space: Rational,
    space: usize,
}

fn atr_for_space(body: &ParsedBody, t_idx: usize, sp: usize, has_atr: bool) -> Rational {
    if !has_atr {
        return Rational::new_int(1);
    }
    let Some(Some(atr)) = body.track_atr.get(t_idx) else {
        return Rational::new_int(1);
    };
    let s0 = atr.get(sp * 2).copied().unwrap_or(1);
    let s1 = atr.get(sp * 2 + 1).copied().unwrap_or(1);
    if s0 > 0 && s1 > 0 {
        Rational::from_ratio(s0 as i128, s1 as i128)
    } else {
        Rational::new_int(1)
    }
}

fn compute_channel_map(hdr: &TbtHeader, tracks: &[TrackMeta]) -> Vec<u8> {
    let mut available: Vec<u8> = vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15];
    let mut channel_map = vec![0u8; hdr.track_count];

    if hdr.version_number >= 0x6a {
        for (idx, t) in tracks.iter().enumerate() {
            if t.midi_channel_cfg >= 0 && t.midi_channel_cfg <= 15 {
                let ch = t.midi_channel_cfg as u8;
                available.retain(|&c| c != ch);
                channel_map[idx] = ch;
            }
        }
    }

    for (idx, t) in tracks.iter().enumerate() {
        if hdr.version_number >= 0x6a && t.midi_channel_cfg >= 0 && t.midi_channel_cfg <= 15 {
            continue;
        }
        if t.is_drum {
            channel_map[idx] = 9;
        } else if !available.is_empty() {
            channel_map[idx] = available.remove(0);
        } else {
            channel_map[idx] = 0;
        }
    }

    channel_map
}

fn compute_tempo_map(
    hdr: &TbtHeader,
    tracks: &[TrackMeta],
    body: &ParsedBody,
    has_atr: bool,
) -> BTreeMap<usize, BTreeMap<Rational, u16>> {
    let mut tempo_map: BTreeMap<usize, BTreeMap<Rational, u16>> = BTreeMap::new();
    let slots = body.slots_per_space;

    for (t_idx, t_meta) in tracks.iter().enumerate() {
        let mut actual_space = Rational::new_int(0);
        let vsq_buf = body.track_notes.get(t_idx).map(|v| v.as_slice()).unwrap_or(&[]);

        for sp in 0..t_meta.space_count {
            if hdr.version_number == 0x72 {
                if let Some(by_space) = body.track_effect_changes.get(t_idx) {
                    if let Some(changes) = by_space.get(&sp) {
                        if let Some(&new_tempo) = changes.get(&TE_TEMPO) {
                            let floored_i = actual_space.floor_int().max(0) as usize;
                            tempo_map
                                .entry(floored_i)
                                .or_default()
                                .insert(actual_space, new_tempo);
                        }
                    }
                }
            } else {
                let off = sp * slots;
                if off + slots <= vsq_buf.len() {
                    let fx = vsq_buf[off + slots - 4];
                    let fx_val = vsq_buf[off + slots - 1];
                    let tempo_opt = match fx {
                        b'T' => Some(fx_val as u16),
                        b't' => Some((fx_val as u16) + 250),
                        _ => None,
                    };
                    if let Some(new_tempo) = tempo_opt {
                        let floored_i = actual_space.floor_int().max(0) as usize;
                        tempo_map
                            .entry(floored_i)
                            .or_default()
                            .insert(actual_space, new_tempo);
                    }
                }
            }

            let step = atr_for_space(body, t_idx, sp, has_atr);
            if has_atr {
                actual_space += step;
            } else {
                actual_space = Rational::new_int((sp + 1) as i128);
            }
        }
    }

    tempo_map
}

fn compute_repeats(
    hdr: &TbtHeader,
    body: &ParsedBody,
) -> (
    Vec<BTreeSet<usize>>,
    Vec<BTreeMap<usize, RepeatCloseStruct>>,
) {
    let total_tracks = hdr.track_count + 1;
    let mut open_space_sets = vec![BTreeSet::new(); total_tracks];
    let mut repeat_close_maps = vec![BTreeMap::new(); total_tracks];

    let mut last_open_space: usize = 0;
    let mut saved_close = false;
    let mut saved_repeats: u8 = 0;

    for space in 0..body.bar_lines_space_count {
        if hdr.version_number >= 0x70 {
            if let Some(&(c, v)) = body.bar_lines_ge70.get(&space) {
                if saved_close {
                    for tr in 0..total_tracks {
                        open_space_sets[tr].insert(last_open_space);
                        repeat_close_maps[tr].insert(
                            space,
                            RepeatCloseStruct {
                                open: last_open_space,
                                repeats: saved_repeats,
                                data_start: 0,
                                data_end: 0,
                                jump: 0,
                            },
                        );
                    }
                    saved_close = false;
                    last_open_space = space;
                }

                if (c & CLOSE_REPEAT_MASK_GE70) != 0 {
                    saved_close = true;
                    saved_repeats = v;
                }
                if (c & OPEN_REPEAT_MASK_GE70) != 0 {
                    last_open_space = space;
                    for tr in 0..total_tracks {
                        open_space_sets[tr].insert(last_open_space);
                    }
                }
            }
        } else {
            let b = body.bar_lines_le6f.get(space).copied().unwrap_or(0);
            if b != 0 {
                let change = b & 0x0F;
                let repeats = (b & 0xF0) >> 4;
                match change {
                    BAR_CLOSE_LE6F => {
                        for tr in 0..total_tracks {
                            open_space_sets[tr].insert(last_open_space);
                            repeat_close_maps[tr].insert(
                                space + 1,
                                RepeatCloseStruct {
                                    open: last_open_space,
                                    repeats,
                                    data_start: 0,
                                    data_end: 0,
                                    jump: 0,
                                },
                            );
                        }
                        last_open_space = space + 1;
                        for tr in 0..total_tracks {
                            open_space_sets[tr].insert(last_open_space);
                        }
                    }
                    BAR_OPEN_LE6F => {
                        last_open_space = space;
                        for tr in 0..total_tracks {
                            open_space_sets[tr].insert(last_open_space);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    if hdr.version_number >= 0x70 && saved_close {
        for tr in 0..total_tracks {
            open_space_sets[tr].insert(last_open_space);
            repeat_close_maps[tr].insert(
                body.bar_lines_space_count,
                RepeatCloseStruct {
                    open: last_open_space,
                    repeats: saved_repeats,
                    data_start: 0,
                    data_end: 0,
                    jump: 0,
                },
            );
        }
    }

    (open_space_sets, repeat_close_maps)
}

fn push_meta_ev(events: &mut Vec<Vec<u8>>, delta: i128, meta_type: u8, payload: &[u8]) {
    let mut raw = Vec::with_capacity(8 + payload.len());
    write_vlq(&mut raw, delta.max(0) as u32);
    raw.push(0xFF);
    raw.push(meta_type);
    write_vlq(&mut raw, payload.len() as u32);
    raw.extend_from_slice(payload);
    events.push(raw);
}

fn push_msg_ev(events: &mut Vec<Vec<u8>>, delta: i128, bytes: &[u8]) {
    let mut raw = Vec::with_capacity(4 + bytes.len());
    write_vlq(&mut raw, delta.max(0) as u32);
    raw.extend_from_slice(bytes);
    events.push(raw);
}

fn tempo_payload_bytes(tempo_bpm: u16) -> [u8; 3] {
    let bpm = (tempo_bpm as i128).max(1);
    let micros_per_beat = (MICROS_PER_MINUTE / bpm) as u32;
    [
        ((micros_per_beat >> 16) & 0xFF) as u8,
        ((micros_per_beat >> 8) & 0xFF) as u8,
        (micros_per_beat & 0xFF) as u8,
    ]
}

fn convert_to_midi(
    hdr: &TbtHeader,
    tracks: &[TrackMeta],
    body: &ParsedBody,
) -> Result<Vec<u8>, String> {
    const DIVISION: u16 = 192;
    let tps = Rational::new_int(TBT_TICKS_PER_SPACE);
    let has_atr =
        hdr.version_number >= 0x70 && (hdr.feature_bitfield & HAS_ALTERNATE_TIME_REGIONS_MASK) != 0;

    let tempo_map = compute_tempo_map(hdr, tracks, body, has_atr);
    let channel_map = compute_channel_map(hdr, tracks);
    let (mut open_space_sets, mut repeat_close_maps) = compute_repeats(hdr, body);

    let mut encoded_tracks: Vec<Vec<u8>> = Vec::with_capacity(hdr.track_count + 1);

    // ------------------------------------------------------------------------
    // Track 0: Tempo & Time Signature track
    // ------------------------------------------------------------------------
    {
        let mut evs: Vec<Vec<u8>> = Vec::new();
        let mut tick = Rational::new_int(0);
        let mut rounded_tick: i128 = 0;
        let mut last_event_tick: i128 = 0;

        push_meta_ev(
            &mut evs,
            rounded_tick - last_event_tick,
            M_TRACKNAME,
            b"tbt-parser MIDI - Track 0",
        );
        last_event_tick = rounded_tick;

        push_meta_ev(
            &mut evs,
            rounded_tick - last_event_tick,
            M_TIMESIGNATURE,
            &[4, 2, 24, 8],
        );
        last_event_tick = rounded_tick;

        let initial_tempo: u16 = if hdr.version_number >= 0x6e {
            if hdr.tempo2 > 0 {
                hdr.tempo2
            } else {
                120
            }
        } else if hdr.tempo1 > 0 {
            hdr.tempo1 as u16
        } else {
            120
        };
        let init_tempo_bytes = tempo_payload_bytes(initial_tempo);
        push_meta_ev(
            &mut evs,
            rounded_tick - last_event_tick,
            M_SETTEMPO,
            &init_tempo_bytes,
        );
        last_event_tick = rounded_tick;

        let repeat_close_map = &mut repeat_close_maps[0];
        let mut sp: usize = 0;
        let max_sp = body.bar_lines_space_count + 1;
        while sp < max_sp {
            if let Some(r) = repeat_close_map.get_mut(&sp) {
                if r.repeats > 0 {
                    if r.jump < 3 {
                        sp = r.open;
                        if r.jump == 1 {
                            r.data_start = evs.len();
                        } else if r.jump == 2 {
                            r.data_end = evs.len();
                        }
                        r.repeats -= 1;
                        r.jump += 1;
                        continue;
                    }
                    if r.data_start <= r.data_end && r.data_end <= evs.len() {
                        let section = evs[r.data_start..r.data_end].to_vec();
                        for _ in 0..r.repeats {
                            evs.extend(section.iter().cloned());
                        }
                    }
                    r.repeats = 0;
                }
            }

            if let Some(m) = tempo_map.get(&sp) {
                for (&act_sp, &bpm) in m {
                    let sp_i = Rational::new_int(sp as i128);
                    let space_diff = act_sp - sp_i;
                    let old_tick = tick;
                    let old_rounded = rounded_tick;

                    tick += space_diff * tps;
                    rounded_tick = tick.round_int();

                    let delta = (rounded_tick - last_event_tick).max(0);
                    let tb = tempo_payload_bytes(bpm);
                    push_meta_ev(&mut evs, delta, M_SETTEMPO, &tb);
                    last_event_tick = last_event_tick.max(rounded_tick);

                    tick = old_tick;
                    rounded_tick = old_rounded;
                }
            }

            tick += tps;
            rounded_tick = tick.round_int();
            sp += 1;
        }

        tick -= tps;
        rounded_tick = tick.round_int();
        push_meta_ev(
            &mut evs,
            (rounded_tick - last_event_tick).max(0),
            M_ENDOFTRACK,
            &[],
        );

        let mut track_bytes = Vec::new();
        for ev in evs {
            track_bytes.extend_from_slice(&ev);
        }
        encoded_tracks.push(track_bytes);
    }

    // ------------------------------------------------------------------------
    // Tracks 1..=track_count: Instrument / Drum tracks
    // ------------------------------------------------------------------------
    let muted_tick_diff: i128 = {
        let mpb = Rational::new_int(MICROS_PER_MINUTE / 120);
        let mpt = mpb / Rational::new_int(TBT_TICKS_PER_BEAT);
        let m64 = Rational::from_ratio(MICROS_PER_64TH_NUM, MICROS_PER_64TH_DEN);
        (m64 / mpt).round_int().max(1)
    };

    for (t_idx, t_meta) in tracks.iter().enumerate() {
        let ch = channel_map[t_idx];
        let mut dont_let_ring = t_meta.dont_let_ring;
        let str_limit = (t_meta.string_count as usize).min(8);

        let mut midi_note_offset = [0i16; 8];
        for s in 0..str_limit {
            let mut off: i16 = -0x80;
            off += t_meta.tuning[s] as i16;
            if hdr.version_number >= 0x6e {
                off += t_meta.transpose_half_steps as i16;
            }
            if hdr.version_number >= 0x6b {
                off += OPEN_STRING_TO_MIDI_NOTE[s];
            } else if s < 6 {
                off += OPEN_STRING_TO_MIDI_NOTE_LE6A[s];
            }
            midi_note_offset[s] = off;
        }

        let mut evs: Vec<Vec<u8>> = Vec::new();
        let mut tick = Rational::new_int(0);
        let mut prev_rounded_tick: i128 = 0;
        let mut rounded_tick: i128 = 0;
        let mut actual_space = Rational::new_int(0);
        let mut floored_actual_space = Rational::new_int(0);
        let mut floored_actual_space_i: usize = 0;
        let mut last_event_tick: i128 = 0;

        let track_name = format!("tbt-parser MIDI - Track {}", t_idx + 1);
        push_meta_ev(
            &mut evs,
            rounded_tick - last_event_tick,
            M_TRACKNAME,
            track_name.as_bytes(),
        );
        last_event_tick = rounded_tick;

        let midi_bank = if hdr.version_number >= 0x6e {
            t_meta.midi_bank
        } else {
            0
        };
        if midi_bank != 0 {
            push_msg_ev(
                &mut evs,
                rounded_tick - last_event_tick,
                &[0xB0 | ch, C_BANKSELECT_MSB, midi_bank & 0x7F],
            );
            last_event_tick = rounded_tick;
        }

        push_msg_ev(
            &mut evs,
            rounded_tick - last_event_tick,
            &[0xC0 | ch, t_meta.clean_program & 0x7F],
        );
        last_event_tick = rounded_tick;

        let pan = if hdr.version_number >= 0x6b {
            t_meta.pan.min(127)
        } else {
            0x40
        };
        let (reverb, chorus) = if hdr.version_number >= 0x6e {
            (t_meta.reverb.min(127), t_meta.chorus.min(127))
        } else {
            (0, 0)
        };
        let (modulation, pb_u16) = if hdr.version_number >= 0x71 {
            let pb = ((Rational::new_int(t_meta.pitch_bend as i128) + Rational::new_int(2400))
                * Rational::new_int(0x3FFF)
                / Rational::new_int(4800))
            .round_int()
            .clamp(0, 16383) as u16;
            (t_meta.modulation.min(127), pb)
        } else {
            (0, 8192u16)
        };

        for &(cc, val) in &[
            (C_VOLUME, t_meta.volume.min(127)),
            (C_PAN, pan),
            (C_REVERB, reverb),
            (C_CHORUS, chorus),
            (C_MODULATION, modulation),
            // RPN 0: Pitch bend range = +/- 24 semitones (matching TabIt's +/- 2400 cents)
            (C_RPNPARAM_MSB, 0),
            (C_RPNPARAM_LSB, 0),
            (C_DATAENTRY_MSB, 24),
            (C_DATAENTRY_LSB, 0),
        ] {
            push_msg_ev(
                &mut evs,
                rounded_tick - last_event_tick,
                &[0xB0 | ch, cc, val],
            );
            last_event_tick = rounded_tick;
        }

        push_msg_ev(
            &mut evs,
            rounded_tick - last_event_tick,
            &[0xE0 | ch, (pb_u16 & 0x7F) as u8, ((pb_u16 >> 7) & 0x7F) as u8],
        );
        last_event_tick = rounded_tick;

        let slots = body.slots_per_space;
        let vsq_buf = body.track_notes.get(t_idx).map(|v| v.as_slice()).unwrap_or(&[]);
        let mut currently_playing: [u8; 8] = [0; 8];
        let mut repeat_open_map: BTreeMap<usize, RepeatOpenStruct> = BTreeMap::new();
        let open_space_set = &mut open_space_sets[t_idx + 1];
        let repeat_close_map = &mut repeat_close_maps[t_idx + 1];

        let mut sp: usize = 0;
        let spaces_count = t_meta.space_count;
        while sp < spaces_count + 1 {
            // Handle any repeat close at floored_actual_space_i
            if let Some(r) = repeat_close_map.get_mut(&floored_actual_space_i) {
                if r.repeats > 0 {
                    if r.jump < 3 {
                        if let Some(&open_struct) = repeat_open_map.get(&r.open) {
                            let space_diff = actual_space - floored_actual_space;
                            if space_diff.is_positive() {
                                tick -= space_diff * tps;
                                rounded_tick = tick.round_int();
                            }

                            sp = open_struct.space;
                            actual_space = open_struct.actual_space;
                            floored_actual_space = Rational::new_int(actual_space.floor_int());
                            floored_actual_space_i = floored_actual_space.n.max(0) as usize;

                            let open_i = Rational::new_int(r.open as i128);
                            let space_diff_open = actual_space - open_i;
                            if space_diff_open.is_positive() {
                                tick += space_diff_open * tps;
                                rounded_tick = tick.round_int();
                            }

                            if r.jump == 1 {
                                r.data_start = evs.len();
                            } else if r.jump == 2 {
                                r.data_end = evs.len();
                            }

                            r.repeats -= 1;
                            r.jump += 1;
                            continue;
                        } else {
                            r.repeats = 0;
                        }
                    } else {
                        if r.data_start <= r.data_end && r.data_end <= evs.len() {
                            let section = evs[r.data_start..r.data_end].to_vec();
                            for _ in 0..r.repeats {
                                evs.extend(section.iter().cloned());
                            }
                        }
                        r.repeats = 0;
                    }
                }
            }

            if open_space_set.remove(&floored_actual_space_i) {
                repeat_open_map.insert(
                    floored_actual_space_i,
                    RepeatOpenStruct {
                        actual_space,
                        space: sp,
                    },
                );
            }

            // 1. Emit Note Offs for any previous MUTED strings (1/64s or until next space)
            for s in 0..str_limit {
                if currently_playing[s] != MUTED {
                    continue;
                }
                currently_playing[s] = 0;
                let midi_note = (0x80_i16 + midi_note_offset[s]).clamp(0, 127) as u8;
                let muted_tick = (prev_rounded_tick + muted_tick_diff).min(rounded_tick);
                let delta = (muted_tick - last_event_tick).max(0);
                push_msg_ev(&mut evs, delta, &[0x80 | ch, midi_note, 0x00]);
                last_event_tick = last_event_tick.max(muted_tick);
            }

            // 2. Compute & emit Note Offs for strings turning off at this space
            let base_off = sp * slots;
            let has_vsq = sp < spaces_count && base_off + slots <= vsq_buf.len();

            if has_vsq {
                let mut any_turning_off = false;
                let mut off_vsqs = [0u8; 8];

                if dont_let_ring {
                    let any_events = (0..str_limit).any(|s| vsq_buf[base_off + s] != 0);
                    if any_events {
                        off_vsqs = currently_playing;
                        any_turning_off = true;
                        for s in 0..str_limit {
                            let on = vsq_buf[base_off + s];
                            if on >= 0x80 || on == MUTED {
                                currently_playing[s] = on;
                            } else {
                                currently_playing[s] = 0;
                            }
                        }
                    }
                } else {
                    for s in 0..str_limit {
                        let on = vsq_buf[base_off + s];
                        if on == 0 {
                            continue;
                        }
                        let cur = currently_playing[s];
                        if cur == 0 {
                            if on >= 0x80 || on == MUTED {
                                currently_playing[s] = on;
                            }
                        } else {
                            off_vsqs[s] = cur;
                            any_turning_off = true;
                            if on >= 0x80 || on == MUTED {
                                currently_playing[s] = on;
                            } else {
                                currently_playing[s] = 0;
                            }
                        }
                    }
                }

                if any_turning_off {
                    for s in 0..str_limit {
                        let off = off_vsqs[s];
                        if off == 0 {
                            continue;
                        }
                        let off_byte = if off == MUTED { 0x80 } else { off };
                        let midi_note =
                            (off_byte as i16 + midi_note_offset[s]).clamp(0, 127) as u8;
                        let delta = (rounded_tick - last_event_tick).max(0);
                        push_msg_ev(&mut evs, delta, &[0x80 | ch, midi_note, 0x00]);
                        last_event_tick = last_event_tick.max(rounded_tick);
                    }
                }
            }

            // 3. Emit Track Effects
            if hdr.version_number == 0x72 {
                if let Some(by_space) = body.track_effect_changes.get(t_idx) {
                    if let Some(changes) = by_space.get(&sp) {
                        for (&effect_id, &value) in changes {
                            let v0 = (value & 0x00FF) as u8;
                            match effect_id {
                                TE_INSTRUMENT => {
                                    let bank_flag = (value & 0b1000_0000_0000_0000) != 0;
                                    let bank = ((value & 0b0111_1111_0000_0000) >> 8) as u8;
                                    dont_let_ring = (value & 0b0000_0000_1000_0000) != 0;
                                    let prog = (value & 0b0000_0000_0111_1111) as u8;
                                    if bank_flag {
                                        let delta = (rounded_tick - last_event_tick).max(0);
                                        push_msg_ev(
                                            &mut evs,
                                            delta,
                                            &[0xB0 | ch, C_BANKSELECT_MSB, bank & 0x7F],
                                        );
                                        last_event_tick = last_event_tick.max(rounded_tick);
                                    }
                                    let delta = (rounded_tick - last_event_tick).max(0);
                                    push_msg_ev(&mut evs, delta, &[0xC0 | ch, prog & 0x7F]);
                                    last_event_tick = last_event_tick.max(rounded_tick);
                                }
                                TE_VOLUME => {
                                    let delta = (rounded_tick - last_event_tick).max(0);
                                    push_msg_ev(
                                        &mut evs,
                                        delta,
                                        &[0xB0 | ch, C_VOLUME, v0.min(127)],
                                    );
                                    last_event_tick = last_event_tick.max(rounded_tick);
                                }
                                TE_PAN => {
                                    let delta = (rounded_tick - last_event_tick).max(0);
                                    push_msg_ev(
                                        &mut evs,
                                        delta,
                                        &[0xB0 | ch, C_PAN, v0.min(127)],
                                    );
                                    last_event_tick = last_event_tick.max(rounded_tick);
                                }
                                TE_CHORUS => {
                                    let delta = (rounded_tick - last_event_tick).max(0);
                                    push_msg_ev(
                                        &mut evs,
                                        delta,
                                        &[0xB0 | ch, C_CHORUS, v0.min(127)],
                                    );
                                    last_event_tick = last_event_tick.max(rounded_tick);
                                }
                                TE_REVERB => {
                                    let delta = (rounded_tick - last_event_tick).max(0);
                                    push_msg_ev(
                                        &mut evs,
                                        delta,
                                        &[0xB0 | ch, C_REVERB, v0.min(127)],
                                    );
                                    last_event_tick = last_event_tick.max(rounded_tick);
                                }
                                TE_MODULATION => {
                                    let delta = (rounded_tick - last_event_tick).max(0);
                                    push_msg_ev(
                                        &mut evs,
                                        delta,
                                        &[0xB0 | ch, C_MODULATION, v0.min(127)],
                                    );
                                    last_event_tick = last_event_tick.max(rounded_tick);
                                }
                                TE_PITCH_BEND => {
                                    let pb_u16 = ((Rational::new_int(value as i16 as i128)
                                        + Rational::new_int(2400))
                                        * Rational::new_int(0x3FFF)
                                        / Rational::new_int(4800))
                                    .round_int()
                                    .clamp(0, 16383)
                                        as u16;
                                    let delta = (rounded_tick - last_event_tick).max(0);
                                    push_msg_ev(
                                        &mut evs,
                                        delta,
                                        &[
                                            0xE0 | ch,
                                            (pb_u16 & 0x7F) as u8,
                                            ((pb_u16 >> 7) & 0x7F) as u8,
                                        ],
                                    );
                                    last_event_tick = last_event_tick.max(rounded_tick);
                                }
                                _ => {}
                            }
                        }
                    }
                }
            } else if has_vsq {
                let fx = vsq_buf[base_off + slots - 4];
                let fx_val = vsq_buf[base_off + slots - 1];
                match fx {
                    b'I' => {
                        dont_let_ring = (fx_val & 0b1000_0000) != 0;
                        let delta = (rounded_tick - last_event_tick).max(0);
                        push_msg_ev(&mut evs, delta, &[0xC0 | ch, fx_val & 0x7F]);
                        last_event_tick = last_event_tick.max(rounded_tick);
                    }
                    b'V' => {
                        let delta = (rounded_tick - last_event_tick).max(0);
                        push_msg_ev(&mut evs, delta, &[0xB0 | ch, C_VOLUME, fx_val.min(127)]);
                        last_event_tick = last_event_tick.max(rounded_tick);
                    }
                    b'P' => {
                        let delta = (rounded_tick - last_event_tick).max(0);
                        push_msg_ev(&mut evs, delta, &[0xB0 | ch, C_PAN, fx_val.min(127)]);
                        last_event_tick = last_event_tick.max(rounded_tick);
                    }
                    b'C' => {
                        let delta = (rounded_tick - last_event_tick).max(0);
                        push_msg_ev(&mut evs, delta, &[0xB0 | ch, C_CHORUS, fx_val.min(127)]);
                        last_event_tick = last_event_tick.max(rounded_tick);
                    }
                    b'R' => {
                        let delta = (rounded_tick - last_event_tick).max(0);
                        push_msg_ev(&mut evs, delta, &[0xB0 | ch, C_REVERB, fx_val.min(127)]);
                        last_event_tick = last_event_tick.max(rounded_tick);
                    }
                    _ => {}
                }
            }

            // 4. Emit Note Ons
            if has_vsq {
                for s in 0..str_limit {
                    let mut on = vsq_buf[base_off + s];
                    if on == 0 || on == STOPPED {
                        continue;
                    }
                    if on == MUTED {
                        on = 0x80;
                    }
                    let midi_note = (on as i16 + midi_note_offset[s]).clamp(0, 127) as u8;
                    let delta = (rounded_tick - last_event_tick).max(0);
                    push_msg_ev(&mut evs, delta, &[0x90 | ch, midi_note, 0x40]);
                    last_event_tick = last_event_tick.max(rounded_tick);
                }
            }

            // 5. Advance tick & actualSpace (accounting for ATR)
            if has_atr && sp < spaces_count {
                let atr = atr_for_space(body, t_idx, sp, true);
                tick += atr * tps;
                prev_rounded_tick = rounded_tick;
                rounded_tick = tick.round_int();
                sp += 1;
                actual_space += atr;
                floored_actual_space = Rational::new_int(actual_space.floor_int());
                floored_actual_space_i = floored_actual_space.n.max(0) as usize;
            } else {
                tick += tps;
                prev_rounded_tick = rounded_tick;
                rounded_tick = tick.round_int();
                sp += 1;
                actual_space = Rational::new_int(sp as i128);
                floored_actual_space = actual_space;
                floored_actual_space_i = sp;
            }
        }

        // Back up 1 space after the +1 sentinel iteration
        tick -= tps;
        rounded_tick = tick.round_int();

        for s in 0..str_limit {
            let off = currently_playing[s];
            if off == 0 {
                continue;
            }
            let off_byte = if off == MUTED { 0x80 } else { off };
            let midi_note = (off_byte as i16 + midi_note_offset[s]).clamp(0, 127) as u8;
            let delta = (rounded_tick - last_event_tick).max(0);
            push_msg_ev(&mut evs, delta, &[0x80 | ch, midi_note, 0x00]);
            last_event_tick = last_event_tick.max(rounded_tick);
        }

        push_meta_ev(
            &mut evs,
            (rounded_tick - last_event_tick).max(0),
            M_ENDOFTRACK,
            &[],
        );

        let mut track_bytes = Vec::new();
        for ev in evs {
            track_bytes.extend_from_slice(&ev);
        }
        encoded_tracks.push(track_bytes);
    }

    // ------------------------------------------------------------------------
    // Assemble SMF Format 1 file
    // ------------------------------------------------------------------------
    let total_trk_bytes: usize = encoded_tracks.iter().map(|t| 8 + t.len()).sum();
    let mut smf = Vec::with_capacity(14 + total_trk_bytes);
    smf.extend_from_slice(b"MThd");
    smf.extend_from_slice(&6u32.to_be_bytes());
    smf.extend_from_slice(&1u16.to_be_bytes());
    smf.extend_from_slice(&(encoded_tracks.len() as u16).to_be_bytes());
    smf.extend_from_slice(&DIVISION.to_be_bytes());

    for trk in encoded_tracks {
        smf.extend_from_slice(b"MTrk");
        smf.extend_from_slice(&(trk.len() as u32).to_be_bytes());
        smf.extend_from_slice(&trk);
    }

    Ok(smf)
}

fn write_vlq(out: &mut Vec<u8>, mut val: u32) {
    let mut buf = [0u8; 5];
    let mut idx = 4usize;
    buf[idx] = (val & 0x7F) as u8;
    val >>= 7;
    while val > 0 && idx > 0 {
        idx -= 1;
        buf[idx] = ((val & 0x7F) as u8) | 0x80;
        val >>= 7;
    }
    out.extend_from_slice(&buf[idx..]);
}