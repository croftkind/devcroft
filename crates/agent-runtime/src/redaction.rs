//! Sanitize copies for diagnostics, streaming events, traces, and persistence.
//! Never rewrite tool inputs that the provider still needs to execute or authorize.
use serde_json::Value;

const OMITTED: &str = "[image omitted]";
const DATA_URI_PREFIX: &str = "data:image/";
const RASTER_MAGIC: &[&str] = &["iVBORw0KGgo", "/9j/", "R0lGOD", "UklGR"];
const UNCONDITIONAL_IMAGE_KEYS: &[&str] = &[
    "content_base64",
    "contentbase64",
    "image_base64",
    "imagebase64",
    "base64",
];
const MAX_BRACE_DEPTH: usize = 64;
const MAX_TOKEN_LEN: usize = 64;
const ESCAPE_RUN: usize = 32;
const MAX_WRAP_LOOKAHEAD: usize = 1024;
const STREAM_MAX_HOLD: usize = 8192;
// A small, already closed data field may precede a long diagnostic note.
// Give its MIME declaration room without buffering large open payloads.
const MAX_HINT_LOOKAHEAD: usize = 64 * 1024;

pub fn metadata(mut value: Value) -> String {
    scrub(&mut value, 0, false);
    value.to_string()
}

// Structured metadata can be inspected before serialization, including arrays,
// non-string fields and JSON stored inside individual diagnostic strings.
fn scrub(value: &mut Value, depth: usize, image: bool) {
    if depth > 32 {
        *value = Value::String(OMITTED.into());
        return;
    }
    match value {
        Value::Object(map) => {
            let mut context = Frame::default();
            for (key, field) in map.iter() {
                if let Some(token) = field.as_str() {
                    context.hint(Key::parse(key), token);
                }
            }
            let image = context.image || (image && !context.non_image);
            for (name, field) in map {
                let key = Key::parse(name);
                if matches!(key, Key::Always)
                    || (matches!(key, Key::Data)
                        && (image || field.as_str().is_some_and(has_raster_magic)))
                {
                    *field = Value::String(OMITTED.into());
                } else {
                    scrub(field, depth + 1, key.inherits_image(image));
                }
            }
        }
        Value::Array(items) => {
            for field in items {
                scrub(field, depth + 1, image);
            }
        }
        Value::String(s) => {
            let mut scanner = StreamSanitizer::new();
            if image {
                for fields in &mut scanner.layers {
                    // A serialized source inherits context at its root only.
                    fields.state = State::Value(Key::Schema);
                }
            }
            let mut clean = scanner.push(s);
            clean.push_str(&scanner.finish());
            *s = clean;
        }
        _ => {}
    }
}

fn has_raster_magic(data: &str) -> bool {
    let bytes = data.bytes().filter(|b| !b.is_ascii_whitespace());
    RASTER_MAGIC
        .iter()
        .any(|magic| bytes.clone().take(magic.len()).eq(magic.bytes()))
}

fn is_base64_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'_' | b'-')
}

pub fn text(input: String) -> String {
    let mut sanitizer = StreamSanitizer::new();
    let mut out = sanitizer.push(&input);
    out.push_str(&sanitizer.finish());
    out
}

pub(crate) fn bounded(input: &str, max: usize) -> String {
    text(input.to_owned()).chars().take(max).collect()
}

/// Return one logical character and its original byte width. Incomplete escapes
/// stay in the input buffer. Never re-encode the source when forwarding prose.
fn decode(s: &str, finishing: bool) -> Option<(char, usize)> {
    let c = s.chars().next()?;
    if c != '\\' {
        return Some((c, c.len_utf8()));
    }
    let bytes = s.as_bytes();
    // Serialized diagnostics can escape both the backslash and the slash
    // (e.g. \\\/), or spell a backslash as \u005c. Consume the whole escape
    // as one unit, retaining the original spelling for output and quote depth.
    // Bound lookahead even on an unterminated run of backslashes.
    let mut i = 1;
    while i <= ESCAPE_RUN {
        match bytes.get(i) {
            None if !finishing => return None,
            Some(b'\\') if i < ESCAPE_RUN => i += 1,
            Some(b'/') => return Some(('/', i + 1)),
            Some(b'n') => return Some(('\n', i + 1)),
            Some(b'r') => return Some(('\r', i + 1)),
            Some(b't') => return Some(('\t', i + 1)),
            Some(b'"') if i % 2 == 1 => return Some(('"', i + 1)),
            Some(b'u') => {
                if bytes.len() < i + 5 && !finishing {
                    return None;
                }
                let Some(c) = s
                    .get(i + 1..i + 5)
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .and_then(char::from_u32)
                else {
                    break;
                };
                if c != '\\' {
                    return Some((c, i + 5));
                }
                i += 5;
            }
            _ => break,
        }
    }
    Some(('\\', i))
}

enum Header {
    Match(usize),
    Incomplete,
    No,
}

// Look ahead only through the bounded header and the first payload byte.
// The payload itself is consumed incrementally, including split JSON escapes.
fn uri_header(s: &str, finishing: bool) -> Header {
    let mut pos = 0;
    for expected in DATA_URI_PREFIX.chars() {
        let Some((c, n)) = decode(&s[pos..], finishing) else {
            return Header::Incomplete;
        };
        if !c.eq_ignore_ascii_case(&expected) {
            return Header::No;
        }
        pos += n;
    }
    let mut parameter = String::new();
    let mut subtype = true;
    for _ in 0..128 {
        let Some((c, n)) = decode(&s[pos..], finishing) else {
            return Header::Incomplete;
        };
        pos += n;
        match c {
            ';' if !parameter.is_empty() => {
                subtype = false;
                parameter.clear();
            }
            ',' if !subtype && parameter.eq_ignore_ascii_case("base64") => {
                return match decode(&s[pos..], finishing) {
                    Some((c, _)) if c.is_ascii_whitespace() => {
                        continuation(&s[pos..], finishing, pos, Payload::None)
                    }
                    Some((c, _)) if c.is_ascii() && is_base64_byte(c as u8) => Header::Match(pos),
                    None if !finishing => Header::Incomplete,
                    _ => Header::No,
                };
            }
            c if c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-' | '_' | '=') => {
                parameter.push(c)
            }
            _ => return Header::No,
        }
    }
    Header::No
}

// Whitespace alone isn't proof of a line wrap. Look through a bounded run
// before consuming the separator so " after", media links and prose survive.
// Keep the payload itself for the normal scanner (including its padding).
fn continuation(s: &str, finishing: bool, offset: usize, payload: Payload) -> Header {
    let mut pos = 0;
    let mut start = None;
    let mut symbols = 0;
    let mut upper = 0;
    let mut word = 0;
    while pos < MAX_WRAP_LOOKAHEAD {
        let Some((c, n)) = decode(&s[pos..], finishing) else {
            if !finishing {
                return Header::Incomplete;
            }
            break;
        };
        if matches!(payload, Payload::Padding) && !c.is_ascii_whitespace() {
            return if c == '=' {
                Header::Match(pos)
            } else {
                Header::No
            };
        }
        if c.is_ascii_whitespace() {
            word = 0;
        } else {
            if !c.is_ascii() || !is_base64_byte(c as u8) {
                break;
            }
            let first = *start.get_or_insert(pos);
            symbols += 1;
            word += 1;
            upper += usize::from(c.is_ascii_uppercase());
            if matches!(c, '=' | '/' | '+' | '_' | '-')
                || c.is_ascii_digit()
                || upper >= 2
                || word >= 24
            {
                return Header::Match(offset + first);
            }
        }
        pos += n;
    }
    // An alphabetic tail can finish a split quartet. Don't consume a
    // separate short word after a complete unpadded payload.
    let tail = matches!(payload, Payload::Data(n) if n != 0 && n + symbols == 4);
    if tail || (pos >= MAX_WRAP_LOOKAHEAD && !matches!(payload, Payload::Padding)) {
        return Header::Match(offset + start.unwrap_or(pos));
    }
    Header::No
}

// Outside an image field require a raster signature, not just a base64-like
// word. In particular RIFF is also used for audio and video.
fn raster_header(s: &str, finishing: bool) -> Header {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut prefix = [0; 16];
    let mut len = 0;
    let mut pos = 0;
    while pos < MAX_WRAP_LOOKAHEAD {
        let Some((c, n)) = decode(&s[pos..], finishing) else {
            return Header::Incomplete;
        };
        pos += n;
        if c.is_ascii_whitespace() {
            continue;
        }
        if !c.is_ascii() || !is_base64_byte(c as u8) {
            return Header::No;
        }
        prefix[len] = c as u8;
        len += 1;
        let bytes = &prefix[..len];
        if bytes == b"iVBORw0KGgo" || bytes == b"R0lGODlh" || bytes == b"R0lGODdh" {
            return Header::Match(0);
        }
        if len == prefix.len() {
            return if STANDARD
                .decode(bytes)
                .is_ok_and(|data| crate::image_codec::looks_like_image(&data))
            {
                Header::Match(0)
            } else {
                Header::No
            };
        }
        if !RASTER_MAGIC
            .iter()
            .any(|magic| magic.as_bytes().starts_with(bytes) || bytes.starts_with(magic.as_bytes()))
        {
            return Header::No;
        }
    }
    Header::No
}

#[derive(Debug, Default, Clone, Copy)]
enum Payload {
    #[default]
    None,
    Data(usize),
    Padding,
}

/// Each serialization depth has its own JSON state. Keep one unused layer
/// tracking braces so an escaped key can arrive long after its opening brace.
#[derive(Debug)]
pub struct StreamSanitizer {
    buf: String,
    payload: Payload,
    layers: Vec<Fields>,
}

impl Default for StreamSanitizer {
    fn default() -> Self {
        Self {
            buf: String::new(),
            payload: Payload::None,
            layers: vec![Fields::default(), Fields::default()],
        }
    }
}

impl StreamSanitizer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, mut chunk: &str) -> String {
        let mut out = String::new();
        while !chunk.is_empty() {
            let n = chunk.floor_char_boundary(STREAM_MAX_HOLD / 2);
            self.buf.push_str(&chunk[..n]);
            chunk = &chunk[n..];
            self.drain(&mut out, false);
        }
        out
    }

    pub fn finish(&mut self) -> String {
        let mut out = String::new();
        self.drain(&mut out, true);
        *self = Self::default();
        out
    }

    fn drain(&mut self, out: &mut String, finishing: bool) {
        let mut plain = String::new();
        let mut i = 0;
        while let Some((c, n)) = decode(&self.buf[i..], finishing) {
            match self.payload {
                Payload::Padding if c == '=' => {
                    self.payload = Payload::None;
                    i += n;
                    continue;
                }
                Payload::Data(count) if c.is_ascii() && is_base64_byte(c as u8) => {
                    self.payload = if c == '=' {
                        Payload::Padding
                    } else {
                        Payload::Data((count + 1) % 4)
                    };
                    i += n;
                    continue;
                }
                Payload::Data(_) | Payload::Padding if c.is_ascii_whitespace() => {
                    match continuation(&self.buf[i..], finishing, 0, self.payload) {
                        Header::Incomplete => break,
                        Header::Match(end) => {
                            i += end;
                            continue;
                        }
                        Header::No => {}
                    }
                }
                _ => {}
            }
            self.payload = Payload::None;
            let header = match c {
                'd' | 'D' => uri_header(&self.buf[i..], finishing),
                'i' | '/' | 'R' | 'U' => raster_header(&self.buf[i..], finishing),
                _ => Header::No,
            };
            match header {
                Header::Incomplete if !finishing => break,
                Header::Match(end) => {
                    self.layers[0].consume('[', OMITTED, false, &mut plain);
                    self.payload = Payload::Data(0);
                    i += end;
                    continue;
                }
                _ => {}
            }
            let raw = &self.buf[i..i + n];
            let depth = self.layers[0].quote_depth(c, raw);
            if let Some(depth) = depth {
                while self.layers.len() <= depth + 1 {
                    let spare = self.layers.last().unwrap().clone();
                    self.layers.push(spare);
                }
            }
            self.layers[0].consume(c, raw, depth == Some(0), &mut plain);
            i += n;
        }
        self.buf.drain(..i);
        if finishing {
            self.layers[0].flush(&mut plain, false);
        }
        let mut next = String::new();
        for (depth, fields) in self.layers.iter_mut().enumerate().skip(1) {
            let mut rest = plain.as_str();
            while let Some((c, n)) = decode(rest, true) {
                let raw = &rest[..n];
                let quote = fields.quote_depth(c, raw) == Some(depth);
                fields.consume(c, raw, quote, &mut next);
                rest = &rest[n..];
            }
            if finishing {
                fields.flush(&mut next, false);
            }
            std::mem::swap(&mut plain, &mut next);
            next.clear();
        }
        out.push_str(&plain);
    }
}

#[derive(Debug, Default, Clone, Copy)]
enum Key {
    #[default]
    Other,
    Data,
    Always,
    Schema,
    Source,
    Mime,
    Type,
}

impl Key {
    fn parse(token: &str) -> Self {
        match token.to_ascii_lowercase().as_str() {
            "data" => Self::Data,
            "source" => Self::Source,
            "image" | "inline_data" | "inlinedata" => Self::Schema,
            "media_type" | "mediatype" | "mime_type" | "mimetype" => Self::Mime,
            "type" => Self::Type,
            key if UNCONDITIONAL_IMAGE_KEYS.contains(&key) => Self::Always,
            _ => Self::Other,
        }
    }

    fn inherits_image(self, parent_image: bool) -> bool {
        matches!(self, Self::Schema) || (parent_image && matches!(self, Self::Source))
    }
}

#[derive(Debug, Default, Clone)]
struct Frame {
    image: bool,
    non_image: bool,
    container: Key,
    first_pending: usize,
}

impl Frame {
    fn hint(&mut self, key: Key, token: &str) {
        if !matches!(key, Key::Mime | Key::Type) {
            return;
        }
        if matches!(key, Key::Type)
            && (token.eq_ignore_ascii_case("image") || token.eq_ignore_ascii_case("input_image"))
        {
            self.image = true;
            return;
        }
        let mime = token.split(';').next().unwrap_or_default().trim();
        let Some((kind, subtype)) = mime.split_once('/') else {
            return;
        };
        let valid = |part: &str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
        };
        if valid(kind) && valid(subtype) {
            if kind.eq_ignore_ascii_case("image") {
                self.image = true;
            } else {
                self.non_image = true;
            }
        }
    }

    // Only a source object can still acquire an image hint from its parent.
    // A local MIME declaration resolves inherited context in either key order.
    fn resolve(&self, pending: &mut [Pending], at_limit: bool) {
        for candidate in &mut pending[self.first_pending..] {
            if candidate.redact.is_some() {
                continue;
            }
            candidate.redact = if self.image {
                Some(true)
            } else if self.non_image {
                Some(false)
            } else {
                match self.container {
                    Key::Schema => Some(true),
                    Key::Source => None,
                    _ => Some(at_limit && candidate.possible_payload),
                }
            };
        }
    }
}

#[derive(Debug, Clone)]
struct Pending {
    range: std::ops::Range<usize>,
    redact: Option<bool>,
    possible_payload: bool,
}

impl Pending {
    fn should_redact(&self, at_limit: bool) -> bool {
        self.redact.unwrap_or(at_limit && self.possible_payload)
    }
}

#[derive(Debug, Default, Clone)]
enum State {
    #[default]
    Normal,
    Colon(Key),
    Value(Key),
    Quoted(Option<Key>),
    Drop,
}

/// Only unresolved data and the suffix needed to maintain output order are
/// held. Frames remember which candidates a later hint can affect. Each
/// candidate is visited at most once per enclosing frame (depth capped).
#[derive(Debug, Default, Clone)]
struct Fields {
    slashes: usize,
    frames: Vec<Frame>,
    overflow: usize,
    state: State,
    token: String,
    held: String,
    pending: Vec<Pending>,
}

impl Fields {
    // A quote serialized d times has 2^d - 1 leading backslashes. Extra
    // literal backslashes occur in multiples of 2^d. Count across bounded
    // decode runs, including when the final escape spells the quote as Unicode.
    fn quote_depth(&mut self, c: char, raw: &str) -> Option<usize> {
        if c == '\\' {
            self.slashes += raw.len();
            return None;
        }
        let preceding = std::mem::take(&mut self.slashes);
        if c != '"' {
            return None;
        }
        let run = preceding + raw.len();
        let depth = if raw.ends_with("u0022") {
            (run - 5).trailing_zeros() + 1
        } else {
            run.trailing_zeros()
        };
        Some(depth as usize)
    }

    fn flush(&mut self, out: &mut String, at_limit: bool) {
        // Resolve inside out so an enclosing hint cannot rewrite a sibling.
        for frame in self.frames.iter_mut().rev() {
            frame.resolve(&mut self.pending, at_limit);
            frame.first_pending = 0;
        }
        if matches!(self.state, State::Quoted(Some(Key::Data))) {
            self.state = if self.pending.last().unwrap().should_redact(at_limit) {
                State::Drop
            } else {
                State::Quoted(Some(Key::Other))
            };
        }
        let mut cursor = 0;
        for candidate in self.pending.drain(..) {
            if candidate.should_redact(at_limit) {
                out.push_str(&self.held[cursor..candidate.range.start]);
                out.push_str(OMITTED);
                cursor = candidate.range.end;
            }
        }
        out.push_str(&self.held[cursor..]);
        self.held.clear();
    }

    fn emit(&mut self, raw: &str, out: &mut String) {
        if self.pending.is_empty() {
            out.push_str(raw);
        } else {
            self.held.push_str(raw);
        }
    }

    fn consume(&mut self, c: char, raw: &str, quote: bool, out: &mut String) {
        if self.held.len() >= MAX_HINT_LOOKAHEAD
            || self
                .pending
                .last()
                .is_some_and(|p| p.range.len() >= STREAM_MAX_HOLD)
        {
            // A late hint can still arrive. Fail closed for unresolved payloads
            // and keep skipping the open string without retaining its bytes.
            self.flush(out, true);
        }
        // A long delimiter may span several decode runs. Its leading
        // backslashes are syntax, not part of the field token or value.
        if c == '\\' && raw.len() == ESCAPE_RUN {
            self.emit(raw, out);
            return;
        }
        match self.state {
            State::Drop => {
                if quote {
                    self.state = State::Normal;
                    self.emit(raw, out);
                }
                return;
            }
            State::Quoted(key) => {
                if quote {
                    self.state = match key {
                        None => State::Colon(Key::parse(&self.token)),
                        Some(Key::Data) => {
                            // A short word, number or sentence cannot hold a
                            // complete raster. At the lookahead limit require
                            // evidence of encoding. Explicit hints still win.
                            if self.token.len() < 32
                                && (self.token.bytes().all(|b| b.is_ascii_digit())
                                    || (self.token.bytes().all(|b| b.is_ascii_alphabetic())
                                        && self
                                            .token
                                            .bytes()
                                            .filter(u8::is_ascii_uppercase)
                                            .count()
                                            < 2))
                            {
                                self.pending.last_mut().unwrap().possible_payload = false;
                            }
                            State::Normal
                        }
                        Some(key) => {
                            if let Some(frame) = self.frames.last_mut() {
                                frame.hint(key, &self.token);
                            }
                            State::Normal
                        }
                    };
                    self.emit(raw, out);
                    if self.frames.is_empty() && !self.pending.is_empty() {
                        self.flush(out, false);
                    }
                    return;
                }
                if self.token.len() < MAX_TOKEN_LEN
                    && !(matches!(key, Some(Key::Data)) && c.is_ascii_whitespace())
                {
                    self.token.push(c);
                }
                self.emit(raw, out);
                if matches!(key, Some(Key::Data)) {
                    let candidate = self.pending.last_mut().unwrap();
                    candidate.range.end = self.held.len();
                    if RASTER_MAGIC.contains(&self.token.as_str()) {
                        candidate.redact = Some(true);
                        self.state = State::Drop;
                    } else if !c.is_ascii_whitespace()
                        && (!c.is_ascii() || !is_base64_byte(c as u8))
                    {
                        candidate.possible_payload = false;
                    }
                }
                return;
            }
            _ => {}
        }
        self.emit(raw, out);
        if c.is_ascii_whitespace() {
            return;
        }
        let previous = std::mem::take(&mut self.state);
        if quote {
            self.token.clear();
            let key = if let State::Value(key) = previous {
                Some(key)
            } else {
                None
            };
            self.state = State::Quoted(key);
            let image = self.overflow > 0 || self.frames.last().is_some_and(|f| f.image);
            if matches!(key, Some(Key::Always)) || (image && matches!(key, Some(Key::Data))) {
                self.emit(OMITTED, out);
                self.state = State::Drop;
            } else if matches!(key, Some(Key::Data)) {
                let start = self.held.len();
                self.pending.push(Pending {
                    range: start..start,
                    redact: None,
                    possible_payload: true,
                });
            }
        } else if c == ':' {
            if let State::Colon(key) = previous {
                self.state = State::Value(key);
            }
        } else if c == '{' {
            if self.frames.len() == MAX_BRACE_DEPTH {
                self.overflow += 1;
            } else {
                self.frames.push(Frame {
                    container: match previous {
                        State::Value(key) => key,
                        _ => Key::Other,
                    },
                    first_pending: self.pending.len(),
                    ..Default::default()
                });
            }
        } else if c == '}' {
            if self.overflow > 0 {
                self.overflow -= 1;
            } else if let Some(frame) = self.frames.pop() {
                frame.resolve(&mut self.pending, false);
            }
            if self.frames.is_empty() && !self.pending.is_empty() {
                self.flush(out, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn assert_parity(input: &str, expected: &str) {
        assert_eq!(text(input.to_owned()), expected);
        let sizes =
            (1..=input.len().min(128)).chain([1024, 4095, 4096, 8191, 8192, 8193, input.len()]);
        for size in sizes {
            let mut scanner = StreamSanitizer::new();
            let mut result = String::new();
            for chunk in input.as_bytes().chunks(size) {
                result.push_str(&scanner.push(std::str::from_utf8(chunk).unwrap()));
                assert!(scanner.buf.len() <= STREAM_MAX_HOLD);
                for fields in &scanner.layers {
                    assert!(fields.held.len() <= MAX_HINT_LOOKAHEAD + 32);
                }
            }
            result.push_str(&scanner.finish());
            assert_eq!(result, expected, "chunk size {size}");
        }
    }

    #[test]
    fn nested_json_tracks_each_quote_depth_even_without_raster_magic() {
        for payload in ["U0VOVElORUw=", "iVBORw0KGgoU0VOVElORUw="] {
            let mut diagnostic = json!({"type":"image","data":payload}).to_string();
            for _ in 0..7 {
                let expected = diagnostic.replace(payload, OMITTED);
                assert_parity(&diagnostic, &expected);
                assert_eq!(metadata(json!(diagnostic)), json!(expected).to_string());
                diagnostic = json!({"diagnostic":diagnostic,"data":"ordinary"}).to_string();
            }
        }
        let unicode = r#"{"diagnostic":"{\\u0022type\\u0022:\\u0022image\\u0022,\\u0022data\\u0022:\\u0022SECRET\\u0022}"}"#;
        assert_parity(unicode, &unicode.replace("SECRET", OMITTED));
    }

    #[test]
    fn bare_rasters_and_wrapped_uris_keep_following_text() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use image::{DynamicImage, ImageFormat};
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Gif,
            ImageFormat::WebP,
        ] {
            let mut file = std::io::Cursor::new(Vec::new());
            DynamicImage::new_rgb8(1, 1)
                .write_to(&mut file, format)
                .unwrap();
            let data = STANDARD.encode(file.into_inner());
            assert_parity(
                &format!("result: {data}\nNext paragraph."),
                "result: [image omitted]\nNext paragraph.",
            );
            for width in [1, 4, 7, 16, 76] {
                let wrapped = data
                    .as_bytes()
                    .chunks(width)
                    .map(|v| std::str::from_utf8(v).unwrap())
                    .collect::<Vec<_>>()
                    .join(" ");
                assert_parity(&wrapped, OMITTED);
            }
        }
        for space in [" ", r"\u0020", r"\\u0020", "\n  ", r"\t"] {
            let image = format!("data:image/png;base64,{space}iVBORw0KGgoA{space}U0VOVElORUw=");
            for next in [
                "Next paragraph.",
                "devcroft:media/med-0123456789abcdef0123456789abcdef",
            ] {
                assert_parity(&format!("{image}\n{next}"), &format!("{OMITTED}\n{next}"));
            }
        }
        assert_parity(
            "data:image/png;base64,iVBORw0KGgoA next",
            "[image omitted] next",
        );
        for plain in [
            "RIFF audio UklGRiQAAABXQVZFZm10IA==",
            "R0lGOD isn't a complete GIF signature",
            "/9j/ is short",
        ] {
            assert_parity(plain, plain);
        }
    }

    #[test]
    fn escaped_uri_separators_and_payloads() {
        for slash in ["/", r"\/", r"\u002f", r"\u002F"] {
            let payload = format!(
                r"{}\/SECRET\u002F{}\u003d",
                "A".repeat(16384),
                "B".repeat(16384)
            );
            let input =
                format!(r#"{{"nested":{{"url":"data:image{slash}png;base64,{payload}"}}}}"#);
            assert_parity(&input, r#"{"nested":{"url":"[image omitted]"}}"#);
        }
        assert_parity(
            r"before \u0064ata\u003aimage\/png\u003bbase64\u002c\/9j\/SECRET after",
            "before [image omitted] after",
        );
    }

    #[test]
    fn nested_escapes_and_line_wrapping_preserve_payload_boundaries() {
        for (slash, wrap) in [
            (r"\\\/", r"\\\/"),
            (r"\/", r"\n"),
            (r"\\u002F", r"\\r\\n  "),
            (r"\u005c/", r"\u000a"),
            ("/", "\r\n"),
        ] {
            let input = format!(
                r#"{{"diagnostic":"{{\"url\":\"data:image{slash}png;base64,iVBORw0KGgoA{wrap}U0VOVElORUw=\"}}"}}"#
            );
            assert_parity(&input, r#"{"diagnostic":"{\"url\":\"[image omitted]\"}"}"#);
        }
        assert_parity(
            r#"{"url":"data:image/png;base64,\r\n  U0VOVElORUw="}"#,
            r#"{"url":"[image omitted]"}"#,
        );
        for whitespace in [r"\n ", r"\r\n\t", r"\u000A", r"\\n"] {
            let input = format!(
                r#"{{"diagnostic":"{{\"type\":\"image\",\"data\"{whitespace}:{whitespace}\"SECRET\"}}"}}"#
            );
            assert_parity(&input, &input.replace("SECRET", OMITTED));
        }
        let raster = json!({"data": "iVBO\nRw0KGgoSECRET"});
        assert_eq!(metadata(raster.clone()), r#"{"data":"[image omitted]"}"#);
        assert_parity(&raster.to_string(), r#"{"data":"[image omitted]"}"#);
        let wrapped = r"QUJD\n REVG\tR0g=";
        let input = format!(
            r#"{{"data":"{wrapped}",{}"type":"image"}}"#,
            " ".repeat(9000)
        );
        assert_parity(&input, &input.replace(wrapped, OMITTED));
    }

    #[test]
    fn image_context_is_local_to_payload_objects() {
        for input in [
            r#"{"type":"image","metadata":{"mimeType":"text/plain","data":"See devcroft:media/med-0123456789abcdef0123456789abcdef"}}"#,
            r#"{"metadata":{"data":"hello"},"type":"image"}"#,
            r#"{"type":"image","source":{"data":"hello","mimeType":"text/plain"}}"#,
            r#"{"source":{"mimeType":"application/json","data":"hello"},"type":"image"}"#,
        ] {
            assert_parity(input, input);
            let value: Value = serde_json::from_str(input).unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&metadata(value.clone())).unwrap(),
                value
            );
        }
        for data in [
            "hello",
            "test",
            "The quick brown fox",
            "ordinary prose",
            "1234",
        ] {
            let late_mime = format!(
                r#"{{"data":"{data}","note":"{}","mimeType":"text/plain"}}"#,
                "x".repeat(9000)
            );
            assert_parity(&late_mime, &late_mime);
        }
        let very_late = format!(
            r#"{{"data":"The quick brown fox","note":"{}","mimeType":"text/plain"}}"#,
            "x".repeat(MAX_HINT_LOOKAHEAD + 1)
        );
        assert_eq!(text(very_late.clone()), very_late);
        for fields in [
            r#""data":"hello","mimeType":"text/plain""#,
            r#""mimeType":"text/plain","data":"hello""#,
            r#""data":"hello","type":"text/plain""#,
            r#""metadata":{"data":"hello"},"type":"image""#,
        ] {
            let input = format!(r#"{{{fields},"unrelated":"{}"}}"#, "A".repeat(9000));
            assert_parity(&input, &input);
        }
    }

    #[test]
    fn structured_payloads_wait_for_whitespace_and_enclosing_hints() {
        let spaces = " ".repeat(32);
        for data in ["iVBORw0KGgoSECRET", r"\/9j\/SECRET"] {
            let input = format!(r#"{{"data"{spaces}:{spaces}"{data}"}}"#);
            assert_parity(&input, &input.replace(data, OMITTED));
        }
        for hint in [
            r#""mimeType":"ImAgE\/pNg""#,
            r#""media_type":"image\u002Fpng""#,
            r#""type":"image""#,
        ] {
            let input = format!(r#"{{"source":{{"data":"SECRET"}},"note":"}}",{hint}}}"#);
            assert_parity(&input, &input.replace("SECRET", OMITTED));
        }
        let payload = "QUJD".repeat(8192);
        let spaces = " ".repeat(9000);
        for input in [
            format!(r#"{{"source":{{"data":{spaces}"{payload}"}},"type":"image"}}"#),
            format!(r#"{{"mimeType":"image\/png","data":"{payload}"}}"#),
            format!(r#"{{"data":"{payload}",{spaces}"mimeType":"image/png"}}"#),
            format!(r#"{{"data":"SECRET",{spaces}"mimeType":"image/png"}}"#),
        ] {
            assert_parity(
                &input,
                &input.replace(&payload, OMITTED).replace("SECRET", OMITTED),
            );
        }
    }

    #[test]
    fn non_image_mime_and_unrelated_siblings_keep_text_and_media() {
        let long = format!(
            r#"{{"mimeType":"text/plain","data":"{}"}}"#,
            "A".repeat(16384)
        );
        assert_parity(&long, &long);
        for input in [
            r#"{"mimeType":"text/plain","data":"See devcroft:media/med-0123456789abcdef0123456789abcdef"}"#,
            r#"{"media_type":"application\/json","data":"ordinary prose"}"#,
            r#"{"data":"ordinary","mimeType":"text\u002fplain","label":"image"}"#,
            r#"{"source":{"data":"ordinary"},"other":{"type":"image"}}"#,
            r#"{"mimeType":"image/","data":"ordinary"}"#,
            r#"{"type":"base64","mimeType":"text/plain","data":"ordinary"}"#,
        ] {
            assert_parity(input, input);
            let value: Value = serde_json::from_str(input).unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&metadata(value.clone())).unwrap(),
                value
            );
        }
    }

    #[test]
    fn nested_fields_are_redacted_before_truncation() {
        let prose = "Use content_base64 for this command";
        let wrapped = json!({"prose":prose,"payload":[json!({"content_base64":"SECRET"}).to_string(),{"source":{"media_type":"image/png","data":"SECRET"}}]});
        let safe = metadata(wrapped);
        let serialized = json!({"type":"image","source":json!({"data":"SECRET","metadata":{"data":"prose"}}).to_string()});
        let clean = metadata(serialized);
        assert!(!clean.contains("SECRET") && clean.contains("prose"));
        let nested = json!({"type":"image","source":{"data":"SECRET"},"label":prose});
        let safe_nested = text(nested.to_string());
        assert!(!safe_nested.contains("SECRET") && safe_nested.contains(prose));
        assert!(safe.contains(prose) && !safe.contains("SECRET"));
        assert_eq!(text(prose.into()), prose);
        let diag = bounded(r#"error: {\"content_base64\":\"SECRET\"}"#, 200);
        assert!(!diag.contains("SECRET") && diag.starts_with("error: "));
    }

    #[test]
    fn explanatory_prose_and_media_refs_are_preserved() {
        let prose = "When using data:image/png;base64, include the comma";
        assert_eq!(text(prose.into()), prose);

        let placeholder = "Format is data:image/png;base64,<bytes> or devcroft:media/med-0123456789abcdef0123456789abcdef";
        assert_eq!(text(placeholder.into()), placeholder);

        let inline = "Before data:image/png;base64,iVBORw0KGgoAAAANSUhEUg== after";
        assert_eq!(text(inline.into()), "Before [image omitted] after");

        let prefixed = r#"failed with {"type":"image","mimeType":"image/png","data":"U0VOVElORUw="} at step 2"#;
        let clean = text(prefixed.into());
        assert!(clean.starts_with("failed with "));
        assert!(clean.ends_with(" at step 2"));
        assert!(!clean.contains("U0VOVElORUw="));
        assert!(clean.contains("[image omitted]"));

        // Out-of-order keys where image hint follows `data`.
        let reversed = r#"{"source":{"data":"SECRET"},"type":"image"}"#;
        let clean_rev = text(reversed.into());
        assert!(!clean_rev.contains("SECRET"));
        assert!(clean_rev.contains("[image omitted]"));
    }

    #[test]
    fn stream_sanitizer_redacts_across_arbitrary_splits_and_bounds_memory() {
        // 1. Structured MCP image block split across two deltas.
        let mut s = StreamSanitizer::new();
        let a = s.push(r#"Result: {"type":"image","mimeType":"image/png","da"#);
        let b = s.push(r#"ta":"U0VOVElORUxfUEFZTE9BRA=="} devcroft:media/med-0123456789abcdef0123456789abcdef"#);
        let c = s.finish();
        let combined = format!("{a}{b}{c}");
        assert!(combined.starts_with("Result: "));
        assert!(!combined.contains("U0VOVElORUxfUEFZTE9BRA=="));
        assert!(combined.contains("[image omitted]"));
        assert!(combined.contains("devcroft:media/med-0123456789abcdef0123456789abcdef"));

        // 2. Data URI split mid-prefix and mid-payload.
        let mut s = StreamSanitizer::new();
        let mut out = String::new();
        for piece in [
            "See da",
            "ta:image/pn",
            "g;base64,iVBORw0K",
            "GgoAAAA==",
            " done.",
        ] {
            out.push_str(&s.push(piece));
        }
        out.push_str(&s.finish());
        assert_eq!(out, "See [image omitted] done.");

        // 3. Explanatory prose split across `;base64,` stays intact.
        let mut s = StreamSanitizer::new();
        let mut out = String::new();
        for piece in ["When using data:image/png;base64,", " include the comma"] {
            out.push_str(&s.push(piece));
        }
        out.push_str(&s.finish());
        assert_eq!(out, "When using data:image/png;base64, include the comma");

        // 4. Huge multi-megabyte JSON image payload streams with O(1) held buffer.
        let mut s = StreamSanitizer::new();
        let mut out = String::new();
        out.push_str(&s.push(r#"{"type":"image","data":"iVBORw0KGgo"#));
        for _ in 0..256 {
            out.push_str(&s.push(&"A".repeat(4096)));
            assert!(s.buf.len() <= STREAM_MAX_HOLD + 256);
        }
        out.push_str(&s.push(r#"=="} ok"#));
        out.push_str(&s.finish());
        assert!(!out.contains("AAAA"));
        assert!(out.contains("[image omitted]"));
        assert!(out.ends_with(" ok"));
    }

    #[test]
    fn stream_sanitizer_redacts_large_nested_data_uris_across_chunk_sizes() {
        let sentinel = "U0VOVElORUxfUEFZTE9BRF9NQVJLRVI";
        let payload = format!(
            "iVBORw0KGgo{}{sentinel}{}",
            "A".repeat(24_000),
            "B".repeat(24_000)
        );
        let input = format!(
            r#"{{"type":"tool_result","nested":{{"url":"data:image/png;base64,{payload}"}}}}"#
        );
        let expected = r#"{"type":"tool_result","nested":{"url":"[image omitted]"}}"#;

        assert_eq!(text(input.clone()), expected);

        for chunk_size in [1, 7, 64, 1024, 4096, 8192, input.len()] {
            let mut s = StreamSanitizer::new();
            let mut out = String::new();
            for chunk in input.as_bytes().chunks(chunk_size) {
                out.push_str(&s.push(std::str::from_utf8(chunk).unwrap()));
                assert!(s.buf.len() <= STREAM_MAX_HOLD + 256);
            }
            out.push_str(&s.finish());
            assert_eq!(out, expected, "mismatch at chunk_size={chunk_size}");
            assert!(!out.contains(sentinel));
            assert!(!out.contains("AAAA"));
            assert!(!out.contains("BBBB"));
        }
    }

    #[test]
    fn stream_sanitizer_preserves_media_refs_across_all_three_chunk_escaped_json_splits() {
        let media_ref = "devcroft:media/med-0123456789abcdef0123456789abcdef";
        let input =
            format!(r#"prefix {{\"type\":\"image\",\"data\":\"U0VOVElORUw=\"}} prose {media_ref}"#);
        let expected = format!(
            r#"prefix {{\"type\":\"image\",\"data\":\"[image omitted]\"}} prose {media_ref}"#
        );
        assert_eq!(text(input.clone()), expected);

        let bytes = input.as_bytes();
        for i in 1..bytes.len() {
            for j in (i + 1)..bytes.len() {
                let mut s = StreamSanitizer::new();
                let mut out = String::new();
                out.push_str(&s.push(&input[..i]));
                out.push_str(&s.push(&input[i..j]));
                out.push_str(&s.push(&input[j..]));
                out.push_str(&s.finish());
                assert_eq!(out, expected, "failed 3-chunk split at ({i}, {j})");
                assert!(!out.contains("U0VOVElORUw="));
                assert!(out.contains(media_ref));
            }
        }
    }

    #[test]
    fn redaction_stays_linear_on_large_malformed_brace_inputs() {
        let malformed = "{".repeat(32_000);
        let started = std::time::Instant::now();
        let cleaned = text(malformed.clone());
        let elapsed = started.elapsed();
        assert_eq!(cleaned.len(), malformed.len());
        assert!(
            elapsed < std::time::Duration::from_millis(250),
            "malformed brace input took too long: {elapsed:?}"
        );

        let mut s = StreamSanitizer::new();
        let started = std::time::Instant::now();
        let mut streamed = s.push(&malformed);
        streamed.push_str(&s.finish());
        let stream_elapsed = started.elapsed();
        assert_eq!(streamed.len(), malformed.len());
        assert!(
            stream_elapsed < std::time::Duration::from_millis(250),
            "streamed malformed brace input took too long: {stream_elapsed:?}"
        );
    }
}
