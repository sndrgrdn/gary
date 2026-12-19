//! Dependency-free deterministic JSON codec and atomic file persistence for [`FrecencyStore`].

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_types::InvariantViolation;

use crate::ranker::FrecencyRecord;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Error returned when loading, parsing, or atomically persisting a [`super::FrecencyStore`].
#[derive(Debug)]
pub enum FrecencyIoError {
    /// Filesystem I/O failure.
    Io(std::io::Error),
    /// Malformed or unexpected JSON structure.
    Parse(String),
    /// Parsed data violated [`super::FrecencyStore::check_invariants`].
    Invariant(InvariantViolation),
}

impl fmt::Display for FrecencyIoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "frecency I/O error: {err}"),
            Self::Parse(msg) => write!(f, "frecency JSON parse error: {msg}"),
            Self::Invariant(err) => write!(f, "frecency invariant violation: {err}"),
        }
    }
}

impl Error for FrecencyIoError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Invariant(err) => Some(err),
            Self::Parse(_) => None,
        }
    }
}

impl From<std::io::Error> for FrecencyIoError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<InvariantViolation> for FrecencyIoError {
    fn from(err: InvariantViolation) -> Self {
        Self::Invariant(err)
    }
}

pub(crate) fn read_file(path: &Path) -> Result<String, FrecencyIoError> {
    Ok(fs::read_to_string(path)?)
}

pub(crate) fn write_atomic(path: &Path, contents: &str) -> Result<(), FrecencyIoError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("launcher-frecency.json");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{file_name}.tmp.{}.{seq}", std::process::id());
    let tmp_path = path.with_file_name(tmp_name);

    let write_res = (|| -> Result<(), std::io::Error> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        drop(fs::remove_file(&tmp_path));
        return Err(FrecencyIoError::Io(err));
    }
    Ok(())
}

pub(crate) fn encode_store(
    half_life_secs: u64,
    records: &BTreeMap<String, FrecencyRecord>,
) -> String {
    let mut out = String::with_capacity(64 + records.len() * 96);
    out.push_str("{\"halfLifeSecs\":");
    out.push_str(&half_life_secs.to_string());
    out.push_str(",\"records\":{");
    for (idx, (id, rec)) in records.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        push_json_string(&mut out, id);
        out.push_str(":{\"launches\":");
        out.push_str(&rec.launches.to_string());
        out.push_str(",\"lastUsedSecs\":");
        out.push_str(&rec.last_used_secs.to_string());
        out.push_str(",\"weight\":");
        out.push_str(&rec.weight.to_string());
        out.push('}');
    }
    out.push_str("}}");
    out
}

fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub(crate) fn decode_store(
    raw: &str,
) -> Result<(u64, BTreeMap<String, FrecencyRecord>), FrecencyIoError> {
    let mut parser = JsonParser::new(raw);
    parser.expect_byte(b'{')?;
    let mut half_life_secs: Option<u64> = None;
    let mut records: Option<BTreeMap<String, FrecencyRecord>> = None;

    parser.skip_ws();
    if !parser.consume_if(b'}') {
        loop {
            let key = parser.parse_string()?;
            parser.expect_byte(b':')?;
            match key.as_str() {
                "halfLifeSecs" => {
                    half_life_secs = Some(parser.parse_u64()?);
                }
                "records" => {
                    records = Some(parser.parse_records()?);
                }
                other => {
                    return Err(FrecencyIoError::Parse(format!("unexpected key: {other}")));
                }
            }
            parser.skip_ws();
            if parser.consume_if(b',') {
                continue;
            }
            parser.expect_byte(b'}')?;
            break;
        }
    }

    parser.skip_ws();
    if !parser.is_eof() {
        return Err(FrecencyIoError::Parse("trailing characters".to_owned()));
    }

    let half_life = half_life_secs
        .ok_or_else(|| FrecencyIoError::Parse("missing halfLifeSecs field".to_owned()))?;
    let records =
        records.ok_or_else(|| FrecencyIoError::Parse("missing records field".to_owned()))?;
    Ok((half_life, records))
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    const fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    const fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next_byte(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.pos += 1;
        }
    }

    fn consume_if(&mut self, expected: u8) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), FrecencyIoError> {
        self.skip_ws();
        match self.next_byte() {
            Some(b) if b == expected => Ok(()),
            Some(b) => Err(FrecencyIoError::Parse(format!(
                "expected '{}' at byte {}, found '{}'",
                expected as char, self.pos, b as char
            ))),
            None => Err(FrecencyIoError::Parse(format!(
                "unexpected EOF waiting for '{}'",
                expected as char
            ))),
        }
    }

    fn parse_records(&mut self) -> Result<BTreeMap<String, FrecencyRecord>, FrecencyIoError> {
        self.expect_byte(b'{')?;
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.consume_if(b'}') {
            return Ok(map);
        }
        loop {
            let id = self.parse_string()?;
            self.expect_byte(b':')?;
            let rec = self.parse_record()?;
            map.insert(id, rec);
            self.skip_ws();
            if self.consume_if(b',') {
                continue;
            }
            self.expect_byte(b'}')?;
            break;
        }
        Ok(map)
    }

    fn parse_record(&mut self) -> Result<FrecencyRecord, FrecencyIoError> {
        self.expect_byte(b'{')?;
        let mut launches: Option<u32> = None;
        let mut last_used_secs: Option<u64> = None;
        let mut weight: Option<f64> = None;

        self.skip_ws();
        if !self.consume_if(b'}') {
            loop {
                let key = self.parse_string()?;
                self.expect_byte(b':')?;
                match key.as_str() {
                    "launches" => {
                        let v = self.parse_u64()?;
                        launches = Some(u32::try_from(v).map_err(|_| {
                            FrecencyIoError::Parse(format!("launches overflow: {v}"))
                        })?);
                    }
                    "lastUsedSecs" => {
                        last_used_secs = Some(self.parse_u64()?);
                    }
                    "weight" => {
                        weight = Some(self.parse_f64()?);
                    }
                    other => {
                        return Err(FrecencyIoError::Parse(format!(
                            "unexpected record key: {other}"
                        )));
                    }
                }
                self.skip_ws();
                if self.consume_if(b',') {
                    continue;
                }
                self.expect_byte(b'}')?;
                break;
            }
        }

        Ok(FrecencyRecord {
            launches: launches
                .ok_or_else(|| FrecencyIoError::Parse("missing launches field".to_owned()))?,
            last_used_secs: last_used_secs
                .ok_or_else(|| FrecencyIoError::Parse("missing lastUsedSecs field".to_owned()))?,
            weight: weight
                .ok_or_else(|| FrecencyIoError::Parse("missing weight field".to_owned()))?,
        })
    }

    fn parse_string(&mut self) -> Result<String, FrecencyIoError> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while let Some(b) = self.next_byte() {
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = self.next_byte().ok_or_else(|| {
                        FrecencyIoError::Parse("unterminated escape sequence".to_owned())
                    })?;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            let ch = if (0xD800..=0xDBFF).contains(&code) {
                                if !self.consume_if(b'\\') || !self.consume_if(b'u') {
                                    return Err(FrecencyIoError::Parse(
                                        "missing low surrogate".to_owned(),
                                    ));
                                }
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(FrecencyIoError::Parse(
                                        "invalid low surrogate".to_owned(),
                                    ));
                                }
                                let scalar = 0x10000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                char::from_u32(scalar).ok_or_else(|| {
                                    FrecencyIoError::Parse("invalid surrogate scalar".to_owned())
                                })?
                            } else {
                                char::from_u32(u32::from(code)).ok_or_else(|| {
                                    FrecencyIoError::Parse("invalid unicode escape".to_owned())
                                })?
                            };
                            out.push(ch);
                        }
                        other => {
                            return Err(FrecencyIoError::Parse(format!(
                                "invalid escape '\\{}'",
                                other as char
                            )));
                        }
                    }
                }
                c if c < 0x20 => {
                    return Err(FrecencyIoError::Parse(
                        "unescaped control character in string".to_owned(),
                    ));
                }
                c if c < 0x80 => out.push(c as char),
                _ => {
                    let start = self.pos - 1;
                    while let Some(next) = self.peek() {
                        if next < 0x80 {
                            break;
                        }
                        self.pos += 1;
                    }
                    let slice = self
                        .bytes
                        .get(start..self.pos)
                        .ok_or_else(|| FrecencyIoError::Parse("invalid UTF-8 slice".to_owned()))?;
                    let text = std::str::from_utf8(slice)
                        .map_err(|_| FrecencyIoError::Parse("invalid UTF-8 bytes".to_owned()))?;
                    out.push_str(text);
                }
            }
        }
        Err(FrecencyIoError::Parse("unterminated string".to_owned()))
    }

    fn parse_hex4(&mut self) -> Result<u16, FrecencyIoError> {
        let mut value: u16 = 0;
        for _ in 0..4 {
            let b = self
                .next_byte()
                .ok_or_else(|| FrecencyIoError::Parse("short \\u escape".to_owned()))?;
            let digit = match b {
                b'0'..=b'9' => u16::from(b - b'0'),
                b'a'..=b'f' => u16::from(b - b'a' + 10),
                b'A'..=b'F' => u16::from(b - b'A' + 10),
                _ => {
                    return Err(FrecencyIoError::Parse(
                        "non-hex digit in \\u escape".to_owned(),
                    ));
                }
            };
            value = (value << 4) | digit;
        }
        Ok(value)
    }

    fn parse_raw_number(&mut self) -> Result<&'a str, FrecencyIoError> {
        self.skip_ws();
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E') {
                self.pos += 1;
            } else {
                break;
            }
        }
        let slice = self
            .bytes
            .get(start..self.pos)
            .ok_or_else(|| FrecencyIoError::Parse("invalid number slice".to_owned()))?;
        if slice.is_empty() {
            return Err(FrecencyIoError::Parse(format!(
                "expected number at byte {}",
                self.pos
            )));
        }
        std::str::from_utf8(slice)
            .map_err(|_| FrecencyIoError::Parse("invalid number bytes".to_owned()))
    }

    fn parse_u64(&mut self) -> Result<u64, FrecencyIoError> {
        let raw = self.parse_raw_number()?;
        raw.parse::<u64>()
            .map_err(|_| FrecencyIoError::Parse(format!("invalid integer: {raw}")))
    }

    fn parse_f64(&mut self) -> Result<f64, FrecencyIoError> {
        let raw = self.parse_raw_number()?;
        let val = raw
            .parse::<f64>()
            .map_err(|_| FrecencyIoError::Parse(format!("invalid float: {raw}")))?;
        if !val.is_finite() {
            return Err(FrecencyIoError::Parse(format!("non-finite float: {raw}")));
        }
        Ok(val)
    }
}
