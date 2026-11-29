//! Pure-Rust port of MalodyOsuCounter (V1 hit windows + hold presence model,
//! speed-invariant windows, Const mod support, and end-of-recording hold release).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::Value;
use walkdir::WalkDir;

pub const MOD_FLIP: u32 = 1 << 2;
pub const MOD_CONST: u32 = 1 << 3;
pub const MOD_DASH: u32 = 1 << 4;
pub const MOD_RUSH: u32 = 1 << 5;
pub const MOD_SLOW: u32 = 1 << 8;
pub const MOD_DEATH: u32 = 1 << 9;
pub const MOD_SPEED_MASK: u32 = MOD_DASH | MOD_RUSH | MOD_SLOW;
pub const MOD_ALLOWED_MASK: u32 = MOD_FLIP | MOD_CONST | MOD_DEATH | MOD_SPEED_MASK;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grade {
    Pf = 0,
    Gr = 1,
    Gd = 2,
    Ok = 3,
    Bd = 4,
    Ms = 5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputEvent {
    pub time_ms: i64,
    pub column: usize,
    pub pressed: bool,
    pub sequence: u64,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub time_ms: i64,
    pub inputs: Vec<InputEvent>,
}

#[derive(Clone, Debug)]
pub struct Replay {
    pub chart_hash: String,
    pub title: String,
    pub artist: String,
    pub creator: String,
    pub version: String,
    pub player: String,
    pub timestamp: Option<i64>,
    pub frames: Vec<Frame>,
    pub mod_mask: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    pub start_ms: i64,
    pub column: usize,
    pub end_ms: Option<i64>,
}

impl Note {
    pub fn is_hold(&self) -> bool {
        self.end_ms.is_some()
    }
}

#[derive(Clone, Debug)]
pub struct Chart {
    pub columns: usize,
    pub notes: Vec<Note>,
}

impl Chart {
    /// Convert every hold note into a regular tap note at the same start time.
    pub fn without_lns(&self) -> Self {
        Self {
            columns: self.columns,
            notes: self
                .notes
                .iter()
                .map(|n| Note {
                    start_ms: n.start_ms,
                    column: n.column,
                    end_ms: None,
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct CountedReplay {
    pub replay: Replay,
    pub chart_path: PathBuf,
    pub chart_ext: String,
    pub chart: Chart,
    pub od: f64,
    /// `[PF, GR, GD, OK, BD, MS]` (matches `[MAX, 300, 200, 100, 50, MISS]`).
    pub counts: [u32; 6],
}

// ---------------------------------------------------------------------------
// Minimal RFC 1321 MD5 (no external crate needed)
// ---------------------------------------------------------------------------

pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    for chunk in padded.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            m[i] = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    let mut out = String::with_capacity(32);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

// ---------------------------------------------------------------------------
// Protobuf wire reader (port of wire.py)
// ---------------------------------------------------------------------------

enum WireValue<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

fn read_varint(data: &[u8], offset: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    for shift in (0..70).step_by(7) {
        if *offset >= data.len() {
            bail!("Truncated protobuf integer.");
        }
        let byte = data[*offset];
        *offset += 1;
        if shift == 63 && byte > 1 {
            bail!("Protobuf integer exceeds 64 bits.");
        }
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return Ok(value);
        }
    }
    bail!("Unterminated protobuf integer.")
}

fn wire_fields(data: &[u8]) -> Result<Vec<(u32, u8, WireValue<'_>)>> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < data.len() {
        let tag = read_varint(data, &mut offset)?;
        let number = tag >> 3;
        let wire = (tag & 7) as u8;
        if number == 0 || number >= (1 << 29) {
            bail!("Invalid protobuf field number.");
        }
        let val = match wire {
            0 => WireValue::Varint(read_varint(data, &mut offset)?),
            2 => {
                let size = usize::try_from(read_varint(data, &mut offset)?)
                    .map_err(|_| anyhow!("Truncated protobuf field."))?;
                let end = offset
                    .checked_add(size)
                    .filter(|&e| e <= data.len())
                    .ok_or_else(|| anyhow!("Truncated protobuf field."))?;
                let slice = &data[offset..end];
                offset = end;
                WireValue::Bytes(slice)
            }
            1 | 5 => {
                let size = if wire == 1 { 8 } else { 4 };
                let end = offset
                    .checked_add(size)
                    .filter(|&e| e <= data.len())
                    .ok_or_else(|| anyhow!("Truncated protobuf field."))?;
                let slice = &data[offset..end];
                offset = end;
                WireValue::Bytes(slice)
            }
            _ => bail!("Unsupported protobuf wire type: {wire}."),
        };
        out.push((number as u32, wire, val));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Mods (port of mods.py)
// ---------------------------------------------------------------------------

pub fn validate_mod(mask: u64) -> Result<u32> {
    let disallowed = mask & !u64::from(MOD_ALLOWED_MASK);
    if disallowed != 0 {
        bail!("Unsupported Mod bits: {disallowed:#x}.");
    }
    let mask = mask as u32;
    let speed = mask & MOD_SPEED_MASK;
    if !matches!(speed, 0 | MOD_DASH | MOD_RUSH | MOD_SLOW) {
        bail!("Slow, Dash and Rush are mutually exclusive.");
    }
    Ok(mask)
}

pub fn speed_factor(mask: u32) -> f64 {
    match mask & MOD_SPEED_MASK {
        MOD_DASH => 1.2,
        MOD_RUSH => 1.5,
        MOD_SLOW => 0.8,
        _ => 1.0,
    }
}

pub fn transform_chart(chart: &Chart, mask: u32) -> Result<Chart> {
    validate_mod(u64::from(mask))?;
    if mask & MOD_FLIP == 0 {
        return Ok(chart.clone());
    }
    let mut notes: Vec<Note> = chart
        .notes
        .iter()
        .map(|n| Note {
            start_ms: n.start_ms,
            column: chart.columns - 1 - n.column,
            end_ms: n.end_ms,
        })
        .collect();
    notes.sort_by_key(|n| (n.start_ms, n.column));
    Ok(Chart {
        columns: chart.columns,
        notes,
    })
}

// ---------------------------------------------------------------------------
// Replay reader (port of replay.py)
// ---------------------------------------------------------------------------

pub fn read_replay_bytes(data: &[u8]) -> Result<Replay> {
    let mut metadata: HashMap<u32, String> = HashMap::new();
    let mut frames: Vec<Frame> = Vec::new();
    let mut score_seen = false;
    let mut mode: u64 = 0;
    let mut mod_raw: u64 = 0;
    let mut sequence: u64 = 0;
    let mut keyboard_down: u64 = 0;
    let mut lane_events: u64 = 0;
    let mut top_timestamp: Option<i64> = None;
    let mut score_timestamp: Option<i64> = None;

    for (number, wire, value) in wire_fields(data)? {
        match (number, wire, value) {
            (1..=6, 2, WireValue::Bytes(bytes)) => {
                metadata.insert(number, String::from_utf8_lossy(bytes).into_owned());
            }
            (12, 0, WireValue::Varint(ts)) => {
                if ts > 0 {
                    top_timestamp = Some(ts as i64);
                }
            }
            (8, 2, WireValue::Bytes(bytes)) => {
                score_seen = true;
                for (sf, sw, sv) in wire_fields(bytes)? {
                    if sw == 0 {
                        if let WireValue::Varint(v) = sv {
                            match sf {
                                1 => mode = v,
                                2 => mod_raw = v,
                                12 if v > 0 => score_timestamp = Some(v as i64),
                                _ => {}
                            }
                        }
                    }
                }
            }
            (9, 2, WireValue::Bytes(bytes)) => {
                let frame_fields = wire_fields(bytes)?;
                let mut time_ms: i64 = 0;
                for (ff, fw, fv) in &frame_fields {
                    if *ff == 1 && *fw == 0 {
                        if let WireValue::Varint(v) = fv {
                            time_ms = *v as i64;
                            break;
                        }
                    }
                }
                let mut inputs = Vec::new();
                for (ff, fw, fv) in frame_fields {
                    if ff != 3 || fw != 2 {
                        continue;
                    }
                    let WireValue::Bytes(state_bytes) = fv else {
                        continue;
                    };
                    for (sf, sw, sv) in wire_fields(state_bytes)? {
                        if sw == 0 {
                            if let WireValue::Varint(v) = sv {
                                if sf == 1 || sf == 2 {
                                    let col = usize::try_from(v)
                                        .map_err(|_| anyhow!("Input lane out of range."))?;
                                    inputs.push(InputEvent {
                                        time_ms,
                                        column: col,
                                        pressed: sf == 1,
                                        sequence,
                                    });
                                    sequence += 1;
                                    lane_events += 1;
                                } else if sf == 11 {
                                    keyboard_down += 1;
                                }
                            }
                        }
                    }
                }
                frames.push(Frame { time_ms, inputs });
            }
            _ => {}
        }
    }

    if !score_seen || frames.is_empty() {
        bail!("Replay needs a score header and at least one frame.");
    }
    let digest = metadata
        .remove(&5)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if digest.len() != 32 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("Replay has no valid 32-character chart MD5.");
    }
    if mode != 0 {
        bail!("Only Key mode is supported.");
    }
    let mod_mask = validate_mod(mod_raw)?;
    if lane_events == 0 && keyboard_down > 0 {
        bail!("Keyboard events exist but lane events are missing.");
    }

    Ok(Replay {
        chart_hash: digest,
        title: metadata.remove(&1).unwrap_or_default(),
        artist: metadata.remove(&2).unwrap_or_default(),
        creator: metadata.remove(&3).unwrap_or_default(),
        version: metadata.remove(&4).unwrap_or_default(),
        player: metadata.remove(&6).unwrap_or_default(),
        timestamp: top_timestamp.or(score_timestamp),
        frames,
        mod_mask,
    })
}

pub fn read_replay(path: &Path) -> Result<Replay> {
    let data = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    read_replay_bytes(&data)
}

// ---------------------------------------------------------------------------
// Chart reader & OD resolution (port of charts.py)
// ---------------------------------------------------------------------------

pub fn normalize_od(value: f64) -> Result<f64> {
    ensure!(value.is_finite(), "OD must be a finite number.");
    Ok(value.clamp(0.0, 10.0))
}

fn parse_sections(text: &str) -> HashMap<String, Vec<String>> {
    let mut result: HashMap<String, Vec<String>> = HashMap::new();
    let mut section = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line.to_owned();
        } else {
            result.entry(section.clone()).or_default().push(line.to_owned());
        }
    }
    result
}

fn section_property<'a>(lines: Option<&'a [String]>, name: &str) -> Option<&'a str> {
    for line in lines? {
        if let Some((key, value)) = line.split_once(':') {
            if key.trim() == name {
                return Some(value.trim());
            }
        }
    }
    None
}

fn parse_columns_f64(number: f64) -> Result<usize> {
    if !number.is_finite() || number < 1.0 || number.trunc() != number {
        bail!("Column count must be a positive integer.");
    }
    Ok(number as usize)
}

fn make_note(start: f64, column: usize, end: Option<f64>) -> Result<Note> {
    if !start.is_finite() || end.is_some_and(|e| !e.is_finite() || e < start) {
        bail!("Note times must be finite; a hold cannot end before its head.");
    }
    Ok(Note {
        start_ms: start.round_ties_even() as i64,
        column,
        end_ms: end.map(|e| e.round_ties_even() as i64),
    })
}

fn validated_chart(columns: usize, mut notes: Vec<Note>) -> Result<Chart> {
    ensure!(!notes.is_empty(), "Chart has no playable notes.");
    notes.sort_by_key(|n| (n.start_ms, n.column));
    let mut previous: HashMap<usize, i64> = HashMap::new();
    for note in &notes {
        if previous.get(&note.column) == Some(&note.start_ms) {
            bail!("Multiple heads share the same lane and rounded millisecond.");
        }
        previous.insert(note.column, note.start_ms);
    }
    Ok(Chart { columns, notes })
}

fn read_osu_chart(text: &str) -> Result<Chart> {
    let sections = parse_sections(text);
    if section_property(sections.get("[General]").map(Vec::as_slice), "Mode") != Some("3") {
        bail!("An osu chart must explicitly declare mania Mode:3.");
    }
    let cs_str = section_property(sections.get("[Difficulty]").map(Vec::as_slice), "CircleSize")
        .ok_or_else(|| anyhow!("Missing CircleSize in osu chart."))?;
    let columns = parse_columns_f64(cs_str.parse::<f64>()?)?;
    let mut notes = Vec::new();
    if let Some(lines) = sections.get("[HitObjects]") {
        for line in lines {
            let parts: Vec<&str> = line.split(',').collect();
            if parts.len() < 5 {
                bail!("Malformed osu hit object.");
            }
            let kind: i64 = parts[3].parse()?;
            let x: i64 = parts[0].parse()?;
            if (kind & 129) == 0 || !(0..=512).contains(&x) {
                bail!("Unsupported osu object or lane coordinate.");
            }
            let end = if (kind & 128) != 0 {
                let tail_part = parts
                    .get(5)
                    .ok_or_else(|| anyhow!("Malformed osu hold object."))?;
                let first = tail_part.split(':').next().unwrap_or("");
                Some(first.parse::<f64>()?)
            } else {
                None
            };
            let start = parts[2].parse::<f64>()?;
            let col = ((x as usize) * columns / 512).min(columns - 1);
            notes.push(make_note(start, col, end)?);
        }
    }
    validated_chart(columns, notes)
}

fn json_number_as_f64(v: &Value) -> Result<f64> {
    match v {
        Value::Number(n) => n
            .as_f64()
            .filter(|x| x.is_finite())
            .ok_or_else(|| anyhow!("Non-finite numeric value.")),
        _ => bail!("Expected numeric value."),
    }
}

fn parse_beat(value: &Value) -> Result<f64> {
    let arr = value
        .as_array()
        .ok_or_else(|| anyhow!("Beat must be [whole, numerator, denominator]."))?;
    if arr.len() != 3 {
        bail!("Beat must be [whole, numerator, denominator].");
    }
    let whole = json_number_as_f64(&arr[0])?;
    let numerator = json_number_as_f64(&arr[1])?;
    let denominator = json_number_as_f64(&arr[2])?;
    if denominator <= 0.0 {
        bail!("Beat components must be finite with a positive denominator.");
    }
    let result = whole + numerator / denominator;
    ensure!(result.is_finite(), "Non-finite beat position.");
    Ok(result)
}

fn json_is_nonzero(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn read_mc_chart(text: &str) -> Result<Chart> {
    let data: Value = serde_json::from_str(text)?;
    let meta = data.get("meta");
    let mode_val = meta.and_then(|m| m.get("mode"));
    let mode_ok = match mode_val {
        None | Some(Value::Null) => true,
        Some(Value::Number(n)) => n.as_i64() == Some(0),
        _ => false,
    };
    ensure!(mode_ok, "MC chart is not Key mode.");

    let columns = match meta
        .and_then(|m| m.get("mode_ext"))
        .and_then(|e| e.get("column"))
    {
        None | Some(Value::Null) => 4usize,
        Some(v) => parse_columns_f64(json_number_as_f64(v)?)?,
    };

    let raw_timings = data
        .get("time")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Chart has no BPM timing."))?;
    ensure!(!raw_timings.is_empty(), "Chart has no BPM timing.");

    let mut timings: Vec<(f64, &Value)> = Vec::with_capacity(raw_timings.len());
    for item in raw_timings {
        let beat = item
            .get("beat")
            .ok_or_else(|| anyhow!("Missing timing beat."))?;
        timings.push((parse_beat(beat)?, item));
    }
    timings.sort_by(|a, b| a.0.total_cmp(&b.0));

    if timings.iter().any(|(_, item)| json_is_nonzero(item.get("stop"))) {
        bail!("MC stops are unsupported.");
    }
    let delay = match timings[0].1.get("delay") {
        None | Some(Value::Null) => 0.0,
        Some(v) => json_number_as_f64(v)?,
    };
    if delay != 0.0 && (timings.len() != 1 || delay < 0.0 || !delay.is_finite()) {
        bail!("Only a finite positive initial delay with one BPM is supported.");
    }
    if timings[1..]
        .iter()
        .any(|(_, item)| json_is_nonzero(item.get("delay")))
    {
        bail!("Multi-segment delays are unsupported.");
    }

    let starts: Vec<f64> = timings.iter().map(|(s, _)| *s).collect();
    let mut bpms = Vec::with_capacity(timings.len());
    for (_, item) in &timings {
        let bpm = json_number_as_f64(
            item.get("bpm")
                .ok_or_else(|| anyhow!("Missing BPM field."))?,
        )?;
        ensure!(bpm.is_finite() && bpm > 0.0, "BPM must be finite and positive, starting at beat 0.");
        bpms.push(bpm);
    }
    ensure!(starts[0] == 0.0, "BPM must be finite and positive, starting at beat 0.");

    let mut milliseconds = vec![0.0f64];
    for i in 1..starts.len() {
        let prev = *milliseconds.last().unwrap();
        milliseconds.push(prev + (starts[i] - starts[i - 1]) * 60000.0 / bpms[i - 1]);
    }

    let time_at = |beat: &Value| -> Result<f64> {
        let position = parse_beat(beat)?;
        let idx_plus_one = starts.partition_point(|&s| s <= position);
        if idx_plus_one == 0 {
            bail!("Note precedes the initial BPM.");
        }
        let i = idx_plus_one - 1;
        Ok(milliseconds[i] + (position - starts[i]) * 60000.0 / bpms[i] + 2.0 * delay)
    };

    let raw_notes = data
        .get("note")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Chart has no note array."))?;
    let mut notes = Vec::new();
    for item in raw_notes {
        if json_is_nonzero(item.get("stop")) || json_is_nonzero(item.get("delay")) {
            bail!("Stop/delay note events are unsupported.");
        }
        let Some(col_val) = item.get("column") else {
            continue;
        };
        let is_sound = item.get("type").and_then(Value::as_i64) == Some(1)
            && item.get("sound").is_some();
        if is_sound {
            continue;
        }
        let col_i64 = col_val
            .as_i64()
            .filter(|&c| c >= 0 && (c as usize) < columns)
            .ok_or_else(|| anyhow!("Playable MC note has an invalid column."))?;
        let beat = item
            .get("beat")
            .ok_or_else(|| anyhow!("Missing note beat."))?;
        let start = time_at(beat)?;
        let end = match item.get("endbeat") {
            Some(eb) => Some(time_at(eb)?),
            None => None,
        };
        notes.push(make_note(start, col_i64 as usize, end)?);
    }

    validated_chart(columns, notes)
}

pub fn read_chart(path: &Path, data: &[u8]) -> Result<Chart> {
    let text = std::str::from_utf8(data).context("Invalid UTF-8 in chart file.")?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "osu" => read_osu_chart(text),
        "mc" => read_mc_chart(text),
        _ => bail!("Only .osu and .mc chart files are supported."),
    }
}

fn sanitize_osu_filename(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    replaced.trim_matches(|c| c == '.' || c == ' ').to_owned()
}

pub fn resolve_od(
    path: &Path,
    replay: &Replay,
    fallback: f64,
    override_od: Option<f64>,
) -> Result<f64> {
    if let Some(od) = override_od {
        return normalize_od(od);
    }
    let expected_name = sanitize_osu_filename(&format!(
        "{} - {} ({}) [{}].osu",
        replay.artist, replay.title, replay.creator, replay.version
    ));
    let mut siblings: Vec<PathBuf> = path
        .parent()
        .and_then(|dir| fs::read_dir(dir).ok())
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("osu"))
                })
                .collect()
        })
        .unwrap_or_default();
    siblings.sort();

    let mut candidates = Vec::new();
    let is_osu = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("osu"));
    if is_osu {
        candidates.push(path.to_path_buf());
    }
    for p in &siblings {
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            if name.eq_ignore_ascii_case(&expected_name) && !candidates.contains(p) {
                candidates.push(p.clone());
            }
        }
    }
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
        for p in &siblings {
            if let Some(s) = p.file_stem().and_then(|s| s.to_str()) {
                if s.eq_ignore_ascii_case(stem) && !candidates.contains(p) {
                    candidates.push(p.clone());
                }
            }
        }
    }

    for candidate in candidates {
        let text = fs::read_to_string(&candidate)
            .with_context(|| format!("read {}", candidate.display()))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let sections = parse_sections(text);
        if let Some(raw) =
            section_property(sections.get("[Difficulty]").map(Vec::as_slice), "OverallDifficulty")
        {
            let value: f64 = raw.parse().map_err(|_| anyhow!("OD must be a finite number."))?;
            return normalize_od(value);
        }
    }
    normalize_od(fallback)
}

// ---------------------------------------------------------------------------
// Judgement state machine (port of engine.py)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HitWindows {
    pub perfect: i64,
    pub great: i64,
    pub good: i64,
    pub ok: i64,
    pub meh: i64,
    pub outer: i64,
}

impl HitWindows {
    pub fn for_od(od: f64, hold_head: bool) -> Self {
        let perfect: f64 = 16.0 * if hold_head { 1.2 } else { 1.0 };
        let great: f64 = (64.0 - 3.0 * od) * if hold_head { 1.1 } else { 1.0 };
        Self {
            perfect: perfect.floor() as i64,
            great: great.floor() as i64,
            good: (97.0 - 3.0 * od).floor() as i64,
            ok: (127.0 - 3.0 * od).floor() as i64,
            meh: (151.0 - 3.0 * od).floor() as i64,
            outer: (188.0 - 3.0 * od).floor() as i64,
        }
    }

    pub fn judge(&self, offset: i64) -> Option<Grade> {
        let absolute = offset.abs();
        if absolute > self.outer {
            return None;
        }
        if absolute <= self.perfect {
            return Some(Grade::Pf);
        }
        if absolute <= self.great {
            return Some(Grade::Gr);
        }
        if absolute <= self.good {
            return Some(Grade::Gd);
        }
        if absolute <= self.ok {
            return Some(Grade::Ok);
        }
        if offset > 0 {
            return Some(if absolute <= self.meh {
                Grade::Bd
            } else {
                Grade::Ms
            });
        }
        None
    }
}

#[derive(Clone, Copy, Debug)]
struct HeldSpan {
    start: i64,
    end: i64,
    press_sequence: u64,
}

#[derive(Clone, Debug, Default)]
struct ObjectState {
    head_grade: Option<Grade>,
    head_press_sequence: Option<u64>,
    finished: bool,
    forced_miss: bool,
    active: Option<InputEvent>,
    spans: Vec<HeldSpan>,
}

struct Engine<'a> {
    notes: &'a [Note],
    columns: usize,
    tap_windows: HitWindows,
    hold_windows: HitWindows,
    states: Vec<ObjectState>,
    lanes: Vec<Vec<usize>>,
    head_times: Vec<Vec<i64>>,
    first_unfinished: Vec<usize>,
    physically_held: BTreeSet<usize>,
    active_holds: Vec<BTreeSet<usize>>,
    deadlines: BinaryHeap<Reverse<(i64, u8, usize)>>,
    last_time: Option<i64>,
}

impl<'a> Engine<'a> {
    fn new(chart: &'a Chart, od: f64) -> Self {
        let tap_windows = HitWindows::for_od(od, false);
        let hold_windows = HitWindows::for_od(od, true);
        let mut lanes = vec![Vec::new(); chart.columns];
        let mut head_times = vec![Vec::new(); chart.columns];
        let mut deadlines = BinaryHeap::new();

        for (i, note) in chart.notes.iter().enumerate() {
            lanes[note.column].push(i);
            head_times[note.column].push(note.start_ms);
            deadlines.push(Reverse((note.start_ms + tap_windows.ok, 0, i)));
            if let Some(end_ms) = note.end_ms {
                deadlines.push(Reverse((end_ms + tap_windows.ok, 1, i)));
            }
        }

        Self {
            notes: &chart.notes,
            columns: chart.columns,
            tap_windows,
            hold_windows,
            states: vec![ObjectState::default(); chart.notes.len()],
            lanes,
            head_times,
            first_unfinished: vec![0; chart.columns],
            physically_held: BTreeSet::new(),
            active_holds: vec![BTreeSet::new(); chart.columns],
            deadlines,
            last_time: None,
        }
    }

    fn update_prefix(&mut self, column: usize) {
        let lane = &self.lanes[column];
        let mut pos = self.first_unfinished[column];
        while pos < lane.len() && self.states[lane[pos]].finished {
            pos += 1;
        }
        self.first_unfinished[column] = pos;
    }

    fn judge_head(&mut self, index: usize, grade: Grade, sequence: Option<u64>) {
        let state = &mut self.states[index];
        debug_assert!(state.head_grade.is_none());
        state.head_grade = Some(grade);
        state.head_press_sequence = sequence;
        if !self.notes[index].is_hold() {
            state.finished = true;
        }
        let col = self.notes[index].column;
        self.update_prefix(col);
    }

    fn close_span(&mut self, index: usize, time: i64) {
        let state = &mut self.states[index];
        let Some(press) = state.active.take() else {
            return;
        };
        state.spans.push(HeldSpan {
            start: press.time_ms,
            end: time,
            press_sequence: press.sequence,
        });
        let col = self.notes[index].column;
        self.active_holds[col].remove(&index);
    }

    fn finish_hold(&mut self, index: usize, time: i64, forced_miss: bool) {
        if self.states[index].finished {
            return;
        }
        if self.states[index].head_grade.is_none() {
            self.judge_head(index, Grade::Ms, None);
        }
        self.close_span(index, time);
        let state = &mut self.states[index];
        state.finished = true;
        state.forced_miss = forced_miss;
        let col = self.notes[index].column;
        self.update_prefix(col);
    }

    fn note_lock(&mut self, column: usize, target_position: usize, time: i64) {
        let target_start = self.notes[self.lanes[column][target_position]].start_ms;
        let start_pos = self.first_unfinished[column];
        for pos in start_pos..target_position {
            let index = self.lanes[column][pos];
            let note = self.notes[index];
            let end = note.end_ms.unwrap_or(note.start_ms);
            if end >= target_start {
                break;
            }
            if self.states[index].finished {
                continue;
            }
            if note.is_hold() {
                self.finish_hold(index, time, true);
            } else {
                self.judge_head(index, Grade::Ms, None);
            }
        }
    }

    fn advance(&mut self, time: i64) {
        if let Some(last) = self.last_time {
            if time < last {
                for column in 0..self.columns {
                    let indices: Vec<usize> = self.active_holds[column].iter().copied().collect();
                    for index in indices {
                        let sequence = self.states[index].active.unwrap().sequence;
                        self.close_span(index, last);
                        self.states[index].active = Some(InputEvent {
                            time_ms: time,
                            column,
                            pressed: true,
                            sequence,
                        });
                        self.active_holds[column].insert(index);
                    }
                }
            }
        }
        self.last_time = Some(time);
        while let Some(&Reverse((deadline, kind, index))) = self.deadlines.peek() {
            if deadline >= time {
                break;
            }
            self.deadlines.pop();
            if kind == 0 && self.states[index].head_grade.is_none() {
                self.judge_head(index, Grade::Ms, None);
            } else if kind == 1 && !self.states[index].finished {
                self.finish_hold(index, deadline + 1, false);
            }
        }
    }

    fn release(&mut self, event: InputEvent) {
        self.physically_held.remove(&event.column);
        let indices: Vec<usize> = self.active_holds[event.column].iter().copied().collect();
        for index in indices {
            self.close_span(index, event.time_ms);
            let tail = self.notes[index].end_ms.expect("active hold has end_ms");
            if event.time_ms >= tail - self.tap_windows.meh
                && event.time_ms <= tail + self.tap_windows.ok
            {
                self.finish_hold(index, event.time_ms, false);
            }
        }
    }

    fn press(&mut self, event: InputEvent) {
        if self.physically_held.contains(&event.column) {
            return;
        }
        self.physically_held.insert(event.column);
        let lane_len = self.lanes[event.column].len();
        if lane_len == 0 {
            return;
        }
        let start = self.head_times[event.column]
            .partition_point(|&t| t <= event.time_ms)
            .saturating_sub(1);
        for pos in start..lane_len {
            let index = self.lanes[event.column][pos];
            if self.states[index].finished {
                continue;
            }
            let note = self.notes[index];
            let offset = note.start_ms - event.time_ms;
            let windows = if note.is_hold() {
                self.hold_windows
            } else {
                self.tap_windows
            };
            if note.is_hold() {
                if offset > windows.outer {
                    break;
                }
                self.states[index].active = Some(event);
                self.active_holds[event.column].insert(index);
                if self.states[index].head_grade.is_some() {
                    continue;
                }
            }
            let Some(grade) = windows.judge(offset) else {
                break;
            };
            self.judge_head(index, grade, Some(event.sequence));
            if grade != Grade::Ms {
                self.note_lock(event.column, pos, event.time_ms);
            }
            break;
        }
    }

    fn process(&mut self, frame: &Frame) -> Result<()> {
        self.advance(frame.time_ms);
        for &event in &frame.inputs {
            if event.column >= self.columns {
                bail!("Input lane is outside the chart's column count.");
            }
            if event.pressed {
                self.press(event);
            } else {
                self.release(event);
            }
        }
        Ok(())
    }

    fn finalize(&mut self) {
        if let Some(end_time) = self.last_time {
            let held: Vec<usize> = self.physically_held.iter().copied().collect();
            for column in held {
                self.release(InputEvent {
                    time_ms: end_time,
                    column,
                    pressed: false,
                    sequence: u64::MAX,
                });
            }
        }
        let fallback_time = self.last_time.unwrap_or(0);
        for index in 0..self.notes.len() {
            if self.states[index].finished {
                continue;
            }
            if self.notes[index].is_hold() {
                self.finish_hold(index, fallback_time, false);
            } else {
                self.judge_head(index, Grade::Ms, None);
            }
        }
    }

    fn final_grade(&self, note: &Note, state: &ObjectState) -> Grade {
        let head_grade = state.head_grade.expect("finalized note has head_grade");
        let Some(end_ms) = note.end_ms else {
            return head_grade;
        };
        if state.forced_miss {
            return Grade::Ms;
        }
        let left = end_ms - self.tap_windows.meh;
        let right = end_ms + self.tap_windows.ok;
        let contact = state
            .spans
            .iter()
            .find(|span| span.end >= left && span.start <= right);
        let Some(contact) = contact else {
            return Grade::Ms;
        };
        if head_grade == Grade::Ms || Some(contact.press_sequence) != state.head_press_sequence {
            return Grade::Bd;
        }
        head_grade
    }

    fn counts(&self) -> [u32; 6] {
        let mut out = [0u32; 6];
        for (note, state) in self.notes.iter().zip(&self.states) {
            out[self.final_grade(note, state) as usize] += 1;
        }
        out
    }
}

pub fn count_frames(chart: &Chart, frames: &[Frame], od: f64) -> Result<[u32; 6]> {
    let mut engine = Engine::new(chart, od);
    for frame in frames {
        engine.process(frame)?;
    }
    engine.finalize();
    Ok(engine.counts())
}

// ---------------------------------------------------------------------------
// High-level ReplayCounter (port of api.py)
// ---------------------------------------------------------------------------

pub struct ReplayCounter {
    chart_root: Option<PathBuf>,
    fallback_od: f64,
    index: Option<BTreeMap<String, PathBuf>>,
    charts: HashMap<(PathBuf, String), Chart>,
}

impl ReplayCounter {
    pub fn new(chart_root: Option<PathBuf>, fallback_od: f64) -> Result<Self> {
        Ok(Self {
            chart_root,
            fallback_od: normalize_od(fallback_od)?,
            index: None,
            charts: HashMap::new(),
        })
    }

    pub fn build_index(&mut self) -> Result<()> {
        let Some(root) = &self.chart_root else {
            bail!("Provide chart_path or construct ReplayCounter with chart_root.");
        };
        if !root.is_dir() {
            bail!("Chart directory does not exist: {}", root.display());
        }
        let mut files: Vec<PathBuf> = WalkDir::new(root)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .map(|e| e.into_path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("osu") || e.eq_ignore_ascii_case("mc"))
            })
            .collect();
        files.sort();
        let mut index = BTreeMap::new();
        for path in files {
            if let Ok(bytes) = fs::read(&path) {
                let digest = md5_hex(&bytes);
                index.entry(digest).or_insert(path);
            }
        }
        self.index = Some(index);
        Ok(())
    }

    fn find_chart(&mut self, chart_hash: &str) -> Result<PathBuf> {
        if self.index.is_none() {
            self.build_index()?;
        }
        self.index
            .as_ref()
            .and_then(|idx| idx.get(chart_hash).cloned())
            .ok_or_else(|| anyhow!("No chart matches replay MD5 {chart_hash}."))
    }

    pub fn count(
        &mut self,
        replay_path: &Path,
        chart_path: Option<&Path>,
        od: Option<f64>,
    ) -> Result<CountedReplay> {
        self.count_with_options(replay_path, chart_path, od, false)
    }

    pub fn count_without_lns(
        &mut self,
        replay_path: &Path,
        chart_path: Option<&Path>,
        od: Option<f64>,
    ) -> Result<CountedReplay> {
        self.count_with_options(replay_path, chart_path, od, true)
    }

    fn count_with_options(
        &mut self,
        replay_path: &Path,
        chart_path: Option<&Path>,
        od: Option<f64>,
        strip_lns: bool,
    ) -> Result<CountedReplay> {
        let od = match od {
            Some(v) => Some(normalize_od(v)?),
            None => None,
        };
        let replay = read_replay(replay_path)?;
        let path = match chart_path {
            Some(p) => p.to_path_buf(),
            None => self.find_chart(&replay.chart_hash)?,
        };
        let data = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        let digest = md5_hex(&data);
        if digest != replay.chart_hash {
            bail!("The supplied chart's bytes do not match the replay MD5.");
        }
        let key = (path.clone(), digest);
        if !self.charts.contains_key(&key) {
            let parsed = read_chart(&path, &data)?;
            self.charts.insert(key.clone(), parsed);
        }
        let base_chart = self.charts.get(&key).unwrap();
        let effective_chart = if strip_lns {
            base_chart.without_lns()
        } else {
            base_chart.clone()
        };
        let actual_od = resolve_od(&path, &replay, self.fallback_od, od)?;
        let transformed = transform_chart(&effective_chart, replay.mod_mask)?;
        let counts = count_frames(&transformed, &replay.frames, actual_od)?;
        let chart_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{}", e.to_ascii_lowercase()))
            .unwrap_or_default();
        Ok(CountedReplay {
            replay,
            chart_path: path,
            chart_ext,
            chart: effective_chart,
            od: actual_od,
            counts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simulate(notes: &[Note], events: &[(i64, Option<(bool, usize)>)], end: i64, od: f64) -> [u32; 6] {
        let mut frames = Vec::new();
        let mut seq = 0u64;
        for &(time, act) in events {
            let inputs = match act {
                Some((pressed, col)) => {
                    let ev = InputEvent {
                        time_ms: time,
                        column: col,
                        pressed,
                        sequence: seq,
                    };
                    seq += 1;
                    vec![ev]
                }
                None => Vec::new(),
            };
            frames.push(Frame {
                time_ms: time,
                inputs,
            });
        }
        frames.push(Frame {
            time_ms: end,
            inputs: Vec::new(),
        });
        let chart = Chart {
            columns: 4,
            notes: notes.to_vec(),
        };
        count_frames(&chart, &frames, od).unwrap()
    }

    #[test]
    fn md5_rfc1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
    }

    #[test]
    fn demo_replay_matches_python_golden_model() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("MalodyOsuCounter/examples");
        let mut counter = ReplayCounter::new(None, 8.0).unwrap();
        let res = counter
            .count(&root.join("demo.mrv"), Some(&root.join("demo.osu")), None)
            .unwrap();
        assert_eq!(res.counts, [1, 1, 1, 1, 1, 1]);
        assert_eq!(res.chart_ext, ".osu");
    }

    #[test]
    fn all_401_tap_offsets_od8() {
        let note = [Note {
            start_ms: 1000,
            column: 0,
            end_ms: None,
        }];
        for offset in -200_i64..=200 {
            let expected = if offset.abs() <= 16 {
                [1, 0, 0, 0, 0, 0]
            } else if offset.abs() <= 40 {
                [0, 1, 0, 0, 0, 0]
            } else if offset.abs() <= 73 {
                [0, 0, 1, 0, 0, 0]
            } else if offset.abs() <= 103 {
                [0, 0, 0, 1, 0, 0]
            } else if (104..=127).contains(&offset) {
                [0, 0, 0, 0, 1, 0]
            } else {
                [0, 0, 0, 0, 0, 1]
            };
            let got = simulate(&note, &[(1000 - offset, Some((true, 0)))], 4000, 8.0);
            assert_eq!(got, expected, "offset={offset}");
        }
    }

    #[test]
    fn hold_rules_rewind_and_early_end() {
        let hold = [Note {
            start_ms: 1000,
            column: 0,
            end_ms: Some(2000),
        }];
        // Rewind does not break hold
        assert_eq!(
            simulate(
                &hold,
                &[
                    (1000, Some((true, 0))),
                    (1500, None),
                    (900, None),
                    (1900, Some((false, 0))),
                ],
                4000,
                8.0
            ),
            [1, 0, 0, 0, 0, 0]
        );
        // Recording ends while holding inside tail window -> PF
        for end in [1873, 2000, 2103] {
            assert_eq!(
                simulate(&hold, &[(1000, Some((true, 0)))], end, 8.0),
                [1, 0, 0, 0, 0, 0]
            );
        }
        // Recording ends while holding before tail window -> MS
        assert_eq!(
            simulate(&hold, &[(1000, Some((true, 0)))], 1872, 8.0),
            [0, 0, 0, 0, 0, 1]
        );
        // Missed head regrip held until end inside tail window -> BD
        assert_eq!(
            simulate(&hold, &[(1800, Some((true, 0)))], 1900, 8.0),
            [0, 0, 0, 0, 1, 0]
        );
        // Remaining unpressed objects -> MS
        let multi = [
            Note {
                start_ms: 1000,
                column: 0,
                end_ms: Some(2000),
            },
            Note {
                start_ms: 2500,
                column: 1,
                end_ms: None,
            },
        ];
        assert_eq!(
            simulate(&multi, &[(1000, Some((true, 0)))], 1950, 8.0),
            [1, 0, 0, 0, 0, 1]
        );
    }

    #[test]
    fn without_lns_judges_holds_as_regular_taps() {
        let chart = Chart {
            columns: 4,
            notes: vec![Note {
                start_ms: 1000,
                column: 0,
                end_ms: Some(2000),
            }],
        }
        .without_lns();
        assert!(!chart.notes[0].is_hold());
        // Pressing at 1000 and releasing at 1200 would miss a hold tail, but as a tap it is PF.
        let frames_early_release = vec![
            Frame {
                time_ms: 1000,
                inputs: vec![InputEvent {
                    time_ms: 1000,
                    column: 0,
                    pressed: true,
                    sequence: 0,
                }],
            },
            Frame {
                time_ms: 1200,
                inputs: vec![InputEvent {
                    time_ms: 1200,
                    column: 0,
                    pressed: false,
                    sequence: 1,
                }],
            },
            Frame {
                time_ms: 3000,
                inputs: Vec::new(),
            },
        ];
        assert_eq!(
            count_frames(&chart, &frames_early_release, 8.0).unwrap(),
            [1, 0, 0, 0, 0, 0]
        );
        // Offset 19ms at OD8 would be PF for a hold head (16*1.2=19), but GR for a regular tap (PF<=16).
        let frames_19ms = vec![
            Frame {
                time_ms: 981,
                inputs: vec![InputEvent {
                    time_ms: 981,
                    column: 0,
                    pressed: true,
                    sequence: 0,
                }],
            },
            Frame {
                time_ms: 3000,
                inputs: Vec::new(),
            },
        ];
        assert_eq!(
            count_frames(&chart, &frames_19ms, 8.0).unwrap(),
            [0, 1, 0, 0, 0, 0]
        );
    }

    #[test]
    fn mod_validation_includes_const_and_rejects_luck() {
        for rate in [0, MOD_DASH, MOD_RUSH, MOD_SLOW] {
            for death in [0, MOD_DEATH] {
                for flip in [0, MOD_FLIP] {
                    for kconst in [0, MOD_CONST] {
                        let mask = rate | death | flip | kconst;
                        assert_eq!(validate_mod(u64::from(mask)).unwrap(), mask);
                    }
                }
            }
        }
        assert!(validate_mod(2).is_err()); // Luck
        assert!(validate_mod(u64::from(MOD_DASH | MOD_RUSH)).is_err());
    }

    #[test]
    fn golden_model_cross_check_with_python() {
        use std::process::Command;

        let py_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("MalodyOsuCounter");
        let demo_mrv = py_root.join("examples/demo.mrv");
        let demo_osu = py_root.join("examples/demo.osu");
        let mut rust_counter = ReplayCounter::new(None, 8.0).unwrap();
        let rust_demo = rust_counter.count(&demo_mrv, Some(&demo_osu), None).unwrap();

        let py_out = Command::new("python")
            .args(["-m", "malody_osu"])
            .arg(&demo_mrv)
            .arg("--chart")
            .arg(&demo_osu)
            .env("PYTHONPATH", &py_root)
            .output();
        let Ok(py_out) = py_out else {
            return; // Python unavailable on this machine
        };
        assert!(py_out.status.success(), "python demo failed: {:?}", py_out);
        let py_json: Value = serde_json::from_slice(&py_out.stdout).unwrap();
        let py_counts = [
            py_json["PF"].as_u64().unwrap() as u32,
            py_json["GR"].as_u64().unwrap() as u32,
            py_json["GD"].as_u64().unwrap() as u32,
            py_json["OK"].as_u64().unwrap() as u32,
            py_json["BD"].as_u64().unwrap() as u32,
            py_json["MS"].as_u64().unwrap() as u32,
        ];
        assert_eq!(rust_demo.counts, py_counts);

        // Also cross-check all real MalodyV replays if installed at default Steam path
        let malody_dir = Path::new(r"D:\SteamLibrary\steamapps\common\MalodyV");
        let replay_dir = malody_dir.join("replay");
        let chart_dir = malody_dir.join("chart");
        if !replay_dir.is_dir() || !chart_dir.is_dir() {
            return;
        }
        let mut rc = ReplayCounter::new(Some(chart_dir.clone()), 8.0).unwrap();
        let mut mrvs: Vec<PathBuf> = WalkDir::new(&replay_dir)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .map(|e| e.into_path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("mrv"))
            })
            .collect();
        mrvs.sort();

        let py_script = r#"
import json, sys
from pathlib import Path
from malody_osu import ReplayCounter
counter = ReplayCounter(Path(sys.argv[2]))
out = {}
for mrv in sorted(Path(sys.argv[1]).rglob("*.mrv")):
    c = counter.count(mrv)
    out[str(mrv)] = [c["PF"], c["GR"], c["GD"], c["OK"], c["BD"], c["MS"]]
print(json.dumps(out))
"#;
        let py_batch = Command::new("python")
            .args(["-c", py_script])
            .arg(&replay_dir)
            .arg(&chart_dir)
            .env("PYTHONPATH", &py_root)
            .output()
            .unwrap();
        assert!(
            py_batch.status.success(),
            "python batch failed: {}",
            String::from_utf8_lossy(&py_batch.stderr)
        );
        let py_map: HashMap<String, Vec<u32>> = serde_json::from_slice(&py_batch.stdout).unwrap();
        assert_eq!(mrvs.len(), py_map.len());
        for mrv in mrvs {
            let rust_res = rc.count(&mrv, None, None).unwrap();
            let py_res = &py_map[&mrv.to_string_lossy().into_owned()];
            assert_eq!(
                rust_res.counts.as_slice(),
                py_res.as_slice(),
                "mismatch on {}",
                mrv.display()
            );
            println!(
                "MATCH {} -> {:?} (od={}, mod={})",
                mrv.file_name().unwrap().to_string_lossy(),
                rust_res.counts,
                rust_res.od,
                rust_res.replay.mod_mask
            );
        }
    }
}
