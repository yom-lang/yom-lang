//! Private JSON value engine (P5.15, ADR-030, D-A4-3).
//!
//! A [`JsonValue`] owns the compact serialized UTF-8 bytes of one JSON
//! value plus a flat preorder table of node rows. Each row records the
//! node's span in those bytes, the optional quoted key span of an
//! object member, and the exclusive end of its subtree in the table.
//! Direct children are found by starting at the row after a container
//! and jumping to each child's subtree end, so lookups never reparse
//! text and never recurse. Extraction copies only the selected
//! subtree's bytes and rows, rebasing offsets and clearing the
//! subtree root's incoming key, so an extracted value stays valid
//! after its parent is dropped. Dropping a value frees the byte
//! vector and the row vector once, without recursion.
//!
//! The free functions below are the interpreter-side counterparts of
//! the proposed Yom operations `json.parse`, `json.serialize`,
//! `json.field`, `json.at`, `json.as_string`, `json.as_int`,
//! `json.as_bool` and `json.is_null`. Wrong container or scalar kind
//! yields [`JsonError::WrongKind`]; a missing key or a negative or
//! past-end index on the right container yields absence (`None`); a
//! present JSON null is a value. Member order and exact numeric
//! tokens are preserved. Strings are stored in the canonical
//! `quote_string` escaping (short escapes, lowercase `\u00xx` for the
//! remaining controls, raw UTF-8 otherwise) with no whitespace
//! outside strings, so the compact form is never longer than the
//! input text it was parsed from.
//!
//! Error precedence, following D-A4-3: an input longer than
//! [`MAX_INPUT_BYTES`] is rejected at offset [`MAX_INPUT_BYTES`]
//! before any other check. Otherwise parsing proceeds left to right.
//! At each value position, whitespace is skipped, then end of input
//! or an illegal value start is `InvalidSyntax`, then the
//! value-count limit, then the open-container depth limit, all
//! before the token or container contents are validated. A
//! duplicate key is reported as soon as the second key has been
//! decoded, before its colon or value. Decoded NUL (`\u0000`, in keys
//! included) is `InvalidText` at the backslash; a raw control byte in
//! a string, bad escape byte and bad hex digit are `InvalidSyntax`
//! at that byte; a truncated token is `InvalidSyntax` at end of
//! input. A high-surrogate escape not immediately followed by a
//! low-surrogate escape, and any lone low-surrogate escape, is
//! `InvalidUnicode` at the unpaired escape's backslash. All offsets
//! are zero-based byte offsets in the original input; end of input
//! is the input length. During parsing each object keeps a
//! `BTreeSet` of decoded keys for duplicate detection, and all
//! scratch storage is dropped on every exit path.

use std::collections::BTreeSet;

/// Maximum accepted input length in bytes (D-A4-3): longer inputs are
/// rejected at this offset before parsing begins.
pub(super) const MAX_INPUT_BYTES: usize = 8_388_608;

/// Maximum number of simultaneously open containers. The 65th open
/// container is rejected at its delimiter.
pub(super) const MAX_OPEN_CONTAINERS: usize = 64;

/// Maximum number of values, counting the root and every scalar and
/// container but excluding keys. The 262,145th value is rejected at
/// its first byte.
pub(super) const MAX_VALUES: usize = 262_144;

/// Sentinel key span for a node that is not an object member (or for
/// the root of an extracted subtree).
const NO_KEY: u32 = u32::MAX;

/// A recoverable JSON failure, mirroring the canonical Copy
/// `JsonError` layout: a `u32` tag plus an optional `i64` payload
/// holding the byte offset for the first six variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JsonError {
    /// Tag 0: unexpected byte, bad escape, initial BOM, or end of
    /// input where more was required. Payload is the byte offset.
    InvalidSyntax(i64),
    /// Tag 1: first non-whitespace byte after the root value.
    /// Payload is its byte offset.
    TrailingData(i64),
    /// Tag 2: opening quote of the second occurrence of a decoded
    /// object key. Payload is its byte offset.
    DuplicateKey(i64),
    /// Tag 3: unpaired surrogate escape. Payload is the offset of
    /// the unpaired escape's backslash.
    InvalidUnicode(i64),
    /// Tag 4: first excess byte, container delimiter, or value.
    /// Payload is its byte offset.
    LimitExceeded(i64),
    /// Tag 5: decoded NUL (`\u0000`), in keys included. Payload is
    /// the offset of the escape's backslash.
    InvalidText(i64),
    /// Tag 6: `field`, `at` or an `as_*` read on the wrong kind.
    WrongKind,
    /// Tag 7: `as_int` on a number token with a fraction or exponent.
    NotInteger,
    /// Tag 8: `as_int` on an integer outside the signed 64-bit range.
    OutOfRange,
}

impl JsonError {
    /// The canonical tag: `InvalidSyntax` 0, `TrailingData` 1,
    /// `DuplicateKey` 2, `InvalidUnicode` 3, `LimitExceeded` 4,
    /// `InvalidText` 5, `WrongKind` 6, `NotInteger` 7, `OutOfRange` 8.
    pub(super) const fn tag(self) -> u32 {
        match self {
            Self::InvalidSyntax(_) => 0,
            Self::TrailingData(_) => 1,
            Self::DuplicateKey(_) => 2,
            Self::InvalidUnicode(_) => 3,
            Self::LimitExceeded(_) => 4,
            Self::InvalidText(_) => 5,
            Self::WrongKind => 6,
            Self::NotInteger => 7,
            Self::OutOfRange => 8,
        }
    }

    /// The payload offset for the first six variants, or `None` for
    /// `WrongKind`, `NotInteger` and `OutOfRange`.
    pub(super) const fn offset(self) -> Option<i64> {
        match self {
            Self::InvalidSyntax(offset)
            | Self::TrailingData(offset)
            | Self::DuplicateKey(offset)
            | Self::InvalidUnicode(offset)
            | Self::LimitExceeded(offset)
            | Self::InvalidText(offset) => Some(offset),
            Self::WrongKind | Self::NotInteger | Self::OutOfRange => None,
        }
    }

    /// The canonical `JsonError` variant spelling of this error, in
    /// the same tag order as [`Self::tag`].
    pub(super) const fn variant_name(self) -> &'static str {
        match self {
            Self::InvalidSyntax(_) => "InvalidSyntax",
            Self::TrailingData(_) => "TrailingData",
            Self::DuplicateKey(_) => "DuplicateKey",
            Self::InvalidUnicode(_) => "InvalidUnicode",
            Self::LimitExceeded(_) => "LimitExceeded",
            Self::InvalidText(_) => "InvalidText",
            Self::WrongKind => "WrongKind",
            Self::NotInteger => "NotInteger",
            Self::OutOfRange => "OutOfRange",
        }
    }
}

/// The kind of one JSON value, as recorded in its node row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JsonKind {
    Null,
    Bool,
    Number,
    Text,
    Array,
    Object,
}

/// One row of the preorder value table. Spans are byte offsets into
/// the value's compact bytes; `key_start`/`key_end` span the quoted member
/// key in those bytes, or are [`NO_KEY`] for a non-member.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JsonNode {
    kind: JsonKind,
    start: u32,
    end: u32,
    /// Exclusive index of the first row after this subtree.
    subtree_end: u32,
    key_start: u32,
    key_end: u32,
}

/// An owned JSON value: compact serialized bytes plus the preorder
/// node table indexing them. The root is always row 0 and carries no
/// key. Clone deep-copies both vectors; the two are only ever built
/// by the parser and by subtree extraction in this module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct JsonValue {
    bytes: Vec<u8>,
    nodes: Vec<JsonNode>,
}

impl JsonValue {
    /// The root row. Parser and extraction construction guarantee at
    /// least one row, with the value itself at row 0.
    fn root(&self) -> JsonNode {
        self.nodes[0]
    }

    /// Length of the compact serialized form in bytes. This is the
    /// exact output of [`serialize`], measured in UTF-8 bytes.
    #[allow(dead_code)]
    pub(super) fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    /// Number of value rows in the preorder table, counting this
    /// value's root and every descendant but excluding keys.
    #[allow(dead_code)]
    pub(super) fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Copies the subtree rooted at row `child` into an independent
    /// value: only that subtree's bytes and rows are copied, offsets
    /// are rebased to the copied bytes, row indices are rebased to
    /// the copied table, and the new root's incoming key is cleared.
    fn extract(&self, child: usize) -> JsonValue {
        let root = self.nodes[child];
        let start = root.start;
        let subtree_end = root.subtree_end as usize;
        let bytes = self.bytes[start as usize..root.end as usize].to_vec();
        let nodes: Vec<JsonNode> = self.nodes[child..subtree_end]
            .iter()
            .enumerate()
            .map(|(offset, node)| JsonNode {
                kind: node.kind,
                start: node.start - start,
                end: node.end - start,
                subtree_end: node.subtree_end - child as u32,
                key_start: if offset == 0 || node.key_start == NO_KEY {
                    NO_KEY
                } else {
                    node.key_start - start
                },
                key_end: if offset == 0 || node.key_end == NO_KEY {
                    NO_KEY
                } else {
                    node.key_end - start
                },
            })
            .collect();
        debug_assert!(!nodes.is_empty());
        JsonValue { bytes, nodes }
    }

    /// Whether the member key spanning `node.key_start..node.key_end`
    /// in the compact bytes decodes to exactly `query`. Keys without
    /// escapes compare as a direct byte slice comparison; escaped
    /// keys are decoded and compared byte for byte, with no Unicode
    /// normalization.
    fn key_matches(&self, node: &JsonNode, query: &[u8]) -> bool {
        if node.key_start == NO_KEY {
            return false;
        }
        let token = &self.bytes[node.key_start as usize..node.key_end as usize];
        let inner = &token[1..token.len() - 1];
        if !inner.contains(&b'\\') {
            return inner == query;
        }
        decode_canonical_inner(inner) == query
    }
}

/// Parses `text` as one complete JSON value per D-A4-3: RFC 8259
/// grammar, at most [`MAX_INPUT_BYTES`] bytes, at most
/// [`MAX_OPEN_CONTAINERS`] simultaneously open containers and at most
/// [`MAX_VALUES`] values. A leading byte-order mark is rejected as
/// `InvalidSyntax` at its offset (0 when it is the first byte).
pub(super) fn parse(text: &str) -> Result<JsonValue, JsonError> {
    if text.len() > MAX_INPUT_BYTES {
        return Err(JsonError::LimitExceeded(MAX_INPUT_BYTES as i64));
    }
    let mut parser = Parser {
        input: text.as_bytes(),
        pos: 0,
        out: Vec::new(),
        nodes: Vec::new(),
    };
    parser.parse_root()
}

/// Returns the compact serialized form of `value`: the stored bytes
/// copied out as text, with no whitespace outside strings.
pub(super) fn serialize(value: &JsonValue) -> String {
    std::str::from_utf8(&value.bytes)
        .expect("compact JSON bytes are valid UTF-8 by construction")
        .to_owned()
}

/// Returns the member `key` of an object `value` as an independent
/// subtree, or `Ok(None)` when the object has no such member.
/// `Err(WrongKind)` when `value` is not an object. The key is
/// compared against decoded member keys byte for byte, without
/// normalization; a member whose value is JSON null is `Some`.
pub(super) fn field(value: &JsonValue, key: &str) -> Result<Option<JsonValue>, JsonError> {
    let root = value.root();
    if root.kind != JsonKind::Object {
        return Err(JsonError::WrongKind);
    }
    let mut child = 1usize;
    while child < root.subtree_end as usize {
        let node = value.nodes[child];
        if value.key_matches(&node, key.as_bytes()) {
            return Ok(Some(value.extract(child)));
        }
        child = node.subtree_end as usize;
    }
    Ok(None)
}

/// Returns the element at `index` of an array `value` as an
/// independent subtree, or `Ok(None)` for a negative or past-end
/// index. `Err(WrongKind)` when `value` is not an array.
pub(super) fn at(value: &JsonValue, index: i64) -> Result<Option<JsonValue>, JsonError> {
    let root = value.root();
    if root.kind != JsonKind::Array {
        return Err(JsonError::WrongKind);
    }
    if index < 0 {
        return Ok(None);
    }
    let wanted = index as u64;
    let mut child = 1usize;
    let mut ordinal = 0u64;
    while child < root.subtree_end as usize {
        if ordinal == wanted {
            return Ok(Some(value.extract(child)));
        }
        ordinal += 1;
        child = value.nodes[child].subtree_end as usize;
    }
    Ok(None)
}

/// Returns the decoded text of a string `value`.
/// `Err(WrongKind)` when `value` is not a string.
pub(super) fn as_string(value: &JsonValue) -> Result<String, JsonError> {
    let root = value.root();
    if root.kind != JsonKind::Text {
        return Err(JsonError::WrongKind);
    }
    let token = &value.bytes[root.start as usize..root.end as usize];
    let decoded = decode_canonical_inner(&token[1..token.len() - 1]);
    Ok(String::from_utf8(decoded).expect("decoded JSON strings are valid UTF-8"))
}

/// Returns the integer value of a number `value` whose token is a
/// plain integer. `Err(WrongKind)` when `value` is not a number,
/// `Err(NotInteger)` when its token has a fraction or exponent
/// (including `1.0` and `1e0`), and `Err(OutOfRange)` when the
/// integer lies outside the signed 64-bit range.
pub(super) fn as_int(value: &JsonValue) -> Result<i64, JsonError> {
    let root = value.root();
    if root.kind != JsonKind::Number {
        return Err(JsonError::WrongKind);
    }
    let token = &value.bytes[root.start as usize..root.end as usize];
    if token.iter().any(|byte| matches!(byte, b'.' | b'e' | b'E')) {
        return Err(JsonError::NotInteger);
    }
    // The token passed the RFC 8259 number grammar, so the only way
    // parsing can fail is a magnitude outside the i64 range.
    std::str::from_utf8(token)
        .expect("number tokens are ASCII")
        .parse::<i64>()
        .map_err(|_| JsonError::OutOfRange)
}

/// Returns the boolean value of a `value` that is JSON true or false.
/// `Err(WrongKind)` for every other kind.
pub(super) fn as_bool(value: &JsonValue) -> Result<bool, JsonError> {
    let root = value.root();
    if root.kind != JsonKind::Bool {
        return Err(JsonError::WrongKind);
    }
    let token = &value.bytes[root.start as usize..root.end as usize];
    Ok(token == b"true")
}

/// Returns whether `value` is JSON null.
pub(super) fn is_null(value: &JsonValue) -> bool {
    value.root().kind == JsonKind::Null
}

/// Appends the canonical quoted form of `decoded` (the unescaped
/// string bytes) to `out`: short escapes for `"` `\` and the five
/// named controls, lowercase `\u00xx` for the remaining bytes below
/// 0x20, and every other byte (including DEL and raw UTF-8 bytes)
/// unchanged.
fn append_quoted(out: &mut Vec<u8>, decoded: &[u8]) {
    out.push(b'"');
    for &byte in decoded {
        match byte {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0C => out.extend_from_slice(b"\\f"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0x00..=0x1F => {
                out.extend_from_slice(b"\\u00");
                out.push(hex_lower(byte >> 4));
                out.push(hex_lower(byte & 0x0F));
            }
            _ => out.push(byte),
        }
    }
    out.push(b'"');
}

/// The lowercase hex digit for a value's low nibble; inputs above
/// 0x0F cannot occur from the call sites above.
fn hex_lower(nibble: u8) -> u8 {
    match nibble {
        0..=9 => b'0' + nibble,
        10..=15 => b'a' + nibble - 10,
        _ => b'0',
    }
}

/// The value of a single hex digit byte, or `None` for any other byte.
fn hex_digit(byte: u8) -> Option<u32> {
    match byte {
        b'0'..=b'9' => Some(u32::from(byte - b'0')),
        b'a'..=b'f' => Some(u32::from(byte - b'a' + 10)),
        b'A'..=b'F' => Some(u32::from(byte - b'A' + 10)),
        _ => None,
    }
}

/// Encodes a Unicode scalar value as UTF-8 and appends it. Callers
/// only pass verified scalar values (non-surrogate BMP values and
/// combined surrogate pairs), so the `char` conversion always works.
fn push_codepoint(decoded: &mut Vec<u8>, codepoint: u32) {
    if let Some(character) = char::from_u32(codepoint) {
        let mut buffer = [0u8; 4];
        decoded.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
    }
}

/// Decodes the inside of a canonical quoted string (as written by
/// [`append_quoted`]) back to the plain string bytes. Canonical
/// tokens are always well formed; incomplete trailing escapes simply
/// stop the decode rather than panicking.
fn decode_canonical_inner(inner: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::with_capacity(inner.len());
    let mut index = 0usize;
    while index < inner.len() {
        let byte = inner[index];
        index += 1;
        if byte != b'\\' {
            decoded.push(byte);
            continue;
        }
        let Some(&escaped) = inner.get(index) else {
            break;
        };
        index += 1;
        match escaped {
            b'"' | b'\\' | b'/' => decoded.push(escaped),
            b'b' => decoded.push(0x08),
            b'f' => decoded.push(0x0C),
            b'n' => decoded.push(b'\n'),
            b'r' => decoded.push(b'\r'),
            b't' => decoded.push(b'\t'),
            b'u' => {
                let mut value = 0u32;
                let mut complete = true;
                for _ in 0..4 {
                    match inner.get(index).and_then(|digit| hex_digit(*digit)) {
                        Some(digit) => {
                            value = value * 16 + digit;
                            index += 1;
                        }
                        None => {
                            complete = false;
                            break;
                        }
                    }
                }
                if complete {
                    push_codepoint(&mut decoded, value);
                }
            }
            _ => decoded.push(escaped),
        }
    }
    decoded
}

/// Recursive-descent parser over the original input bytes, building
/// the compact output bytes and preorder table in one pass. Error
/// offsets name positions in the original input (`pos`); node spans
/// name positions in `out`. Recursion depth is bounded by
/// [`MAX_OPEN_CONTAINERS`] because the depth limit is checked before
/// descending into a container.
struct Parser<'a> {
    input: &'a [u8],
    pos: usize,
    out: Vec<u8>,
    nodes: Vec<JsonNode>,
}

impl Parser<'_> {
    /// Parses the root value and requires only whitespace after it.
    fn parse_root(&mut self) -> Result<JsonValue, JsonError> {
        self.parse_value(0)?;
        self.skip_ws();
        if self.pos < self.input.len() {
            return Err(JsonError::TrailingData(self.pos as i64));
        }
        debug_assert!(!self.nodes.is_empty());
        Ok(JsonValue {
            bytes: std::mem::take(&mut self.out),
            nodes: std::mem::take(&mut self.nodes),
        })
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    /// Skips the four RFC 8259 whitespace bytes.
    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    /// The error for a byte expected but not found at the current
    /// position: `InvalidSyntax` at that byte, or at the input
    /// length when the position is exactly end of input.
    fn expected(&self) -> JsonError {
        JsonError::InvalidSyntax(self.pos as i64)
    }

    /// Parses one value whose enclosing containers number `depth`.
    /// Returns the new node's preorder index. Legal-start and limit
    /// checks run before any token or container content is read.
    fn parse_value(&mut self, depth: usize) -> Result<usize, JsonError> {
        self.skip_ws();
        let start = self.pos;
        let Some(byte) = self.peek() else {
            return Err(self.expected());
        };
        if !matches!(
            byte,
            b'{' | b'[' | b'"' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n'
        ) {
            return Err(JsonError::InvalidSyntax(start as i64));
        }
        if self.nodes.len() >= MAX_VALUES {
            return Err(JsonError::LimitExceeded(start as i64));
        }
        match byte {
            b'{' | b'[' if depth >= MAX_OPEN_CONTAINERS => {
                Err(JsonError::LimitExceeded(start as i64))
            }
            b'{' => self.parse_object(depth),
            b'[' => self.parse_array(depth),
            b'"' => {
                let decoded = self.parse_string()?;
                let mut token = Vec::new();
                append_quoted(&mut token, &decoded);
                Ok(self.push_scalar(JsonKind::Text, &token))
            }
            b'-' | b'0'..=b'9' => {
                let token_start = self.pos;
                self.parse_number()?;
                let token = self.input[token_start..self.pos].to_vec();
                Ok(self.push_scalar(JsonKind::Number, &token))
            }
            b't' => {
                self.parse_literal(b"true")?;
                Ok(self.push_scalar(JsonKind::Bool, b"true"))
            }
            b'f' => {
                self.parse_literal(b"false")?;
                Ok(self.push_scalar(JsonKind::Bool, b"false"))
            }
            b'n' => {
                self.parse_literal(b"null")?;
                Ok(self.push_scalar(JsonKind::Null, b"null"))
            }
            _ => Err(JsonError::InvalidSyntax(start as i64)),
        }
    }

    /// Appends an already validated scalar token to the compact
    /// bytes and records its node row.
    fn push_scalar(&mut self, kind: JsonKind, token: &[u8]) -> usize {
        let index = self.nodes.len();
        let start = self.out.len() as u32;
        self.out.extend_from_slice(token);
        self.nodes.push(JsonNode {
            kind,
            start,
            end: self.out.len() as u32,
            subtree_end: (index + 1) as u32,
            key_start: NO_KEY,
            key_end: NO_KEY,
        });
        index
    }

    /// Opens a container row whose span and subtree end are patched
    /// by [`Self::finish_container`] when the closing delimiter is
    /// consumed.
    fn open_container(&mut self, kind: JsonKind) -> usize {
        let index = self.nodes.len();
        let start = self.out.len() as u32;
        self.nodes.push(JsonNode {
            kind,
            start,
            end: start,
            subtree_end: (index + 1) as u32,
            key_start: NO_KEY,
            key_end: NO_KEY,
        });
        index
    }

    fn finish_container(&mut self, index: usize) {
        let end = self.out.len() as u32;
        let subtree_end = self.nodes.len() as u32;
        self.nodes[index].end = end;
        self.nodes[index].subtree_end = subtree_end;
    }

    fn parse_array(&mut self, depth: usize) -> Result<usize, JsonError> {
        let index = self.open_container(JsonKind::Array);
        self.out.push(b'[');
        self.pos += 1;
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.out.push(b']');
            self.finish_container(index);
            return Ok(index);
        }
        loop {
            self.parse_value(depth + 1)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.out.push(b',');
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    self.out.push(b']');
                    self.finish_container(index);
                    return Ok(index);
                }
                _ => return Err(self.expected()),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<usize, JsonError> {
        let index = self.open_container(JsonKind::Object);
        self.out.push(b'{');
        self.pos += 1;
        // Per-object duplicate detection over decoded key bytes.
        // The set is scratch storage and is dropped on every exit.
        let mut seen: BTreeSet<Vec<u8>> = BTreeSet::new();
        let mut first = true;
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.out.push(b'}');
            self.finish_container(index);
            return Ok(index);
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(self.expected());
            }
            let key_quote = self.pos;
            let decoded_key = self.parse_string()?;
            if !seen.insert(decoded_key.clone()) {
                return Err(JsonError::DuplicateKey(key_quote as i64));
            }
            if !first {
                self.out.push(b',');
            }
            first = false;
            let key_start = self.out.len() as u32;
            append_quoted(&mut self.out, &decoded_key);
            let key_end = self.out.len() as u32;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(self.expected());
            }
            self.pos += 1;
            self.out.push(b':');
            let child = self.parse_value(depth + 1)?;
            self.nodes[child].key_start = key_start;
            self.nodes[child].key_end = key_end;
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    self.out.push(b'}');
                    self.finish_container(index);
                    return Ok(index);
                }
                _ => return Err(self.expected()),
            }
        }
    }

    /// Parses a string token starting at the opening quote and
    /// returns its decoded bytes: escapes resolved, surrogate pairs
    /// combined, raw UTF-8 bytes passed through. The decoded bytes
    /// never contain NUL.
    fn parse_string(&mut self) -> Result<Vec<u8>, JsonError> {
        debug_assert_eq!(self.peek(), Some(b'"'));
        self.pos += 1;
        let mut decoded = Vec::new();
        loop {
            let Some(byte) = self.peek() else {
                return Err(self.expected());
            };
            match byte {
                b'"' => {
                    self.pos += 1;
                    return Ok(decoded);
                }
                b'\\' => {
                    let escape_start = self.pos;
                    self.pos += 1;
                    let Some(escaped) = self.peek() else {
                        return Err(self.expected());
                    };
                    match escaped {
                        b'"' | b'\\' | b'/' => {
                            decoded.push(escaped);
                            self.pos += 1;
                        }
                        b'b' => {
                            decoded.push(0x08);
                            self.pos += 1;
                        }
                        b'f' => {
                            decoded.push(0x0C);
                            self.pos += 1;
                        }
                        b'n' => {
                            decoded.push(b'\n');
                            self.pos += 1;
                        }
                        b'r' => {
                            decoded.push(b'\r');
                            self.pos += 1;
                        }
                        b't' => {
                            decoded.push(b'\t');
                            self.pos += 1;
                        }
                        b'u' => {
                            self.pos += 1;
                            let unit = self.parse_hex4()?;
                            match unit {
                                0xD800..=0xDBFF => {
                                    let Some(low) = self.take_low_surrogate() else {
                                        return Err(JsonError::InvalidUnicode(escape_start as i64));
                                    };
                                    let codepoint =
                                        0x1_0000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                                    push_codepoint(&mut decoded, codepoint);
                                }
                                0xDC00..=0xDFFF => {
                                    return Err(JsonError::InvalidUnicode(escape_start as i64));
                                }
                                0 => {
                                    return Err(JsonError::InvalidText(escape_start as i64));
                                }
                                _ => push_codepoint(&mut decoded, unit),
                            }
                        }
                        _ => return Err(JsonError::InvalidSyntax(self.pos as i64)),
                    }
                }
                0x00..=0x1F => return Err(JsonError::InvalidSyntax(self.pos as i64)),
                _ => {
                    decoded.push(byte);
                    self.pos += 1;
                }
            }
        }
    }

    /// Parses exactly four hex digits. A non-hex byte is reported at
    /// its own offset; end of input is reported at the input length.
    fn parse_hex4(&mut self) -> Result<u32, JsonError> {
        let mut value = 0u32;
        for _ in 0..4 {
            let Some(byte) = self.peek() else {
                return Err(self.expected());
            };
            let Some(digit) = hex_digit(byte) else {
                return Err(JsonError::InvalidSyntax(self.pos as i64));
            };
            value = value * 16 + digit;
            self.pos += 1;
        }
        Ok(value)
    }

    /// Consumes a following `\uXXXX` low-surrogate escape when one is
    /// present and returns its value. Anything else leaves the input
    /// position untouched and returns `None`; malformed following
    /// escapes therefore count as "not a low surrogate" and are
    /// reported by the caller at the high surrogate's backslash.
    fn take_low_surrogate(&mut self) -> Option<u32> {
        if self.input.get(self.pos) != Some(&b'\\') || self.input.get(self.pos + 1) != Some(&b'u') {
            return None;
        }
        let mut value = 0u32;
        for offset in 0..4 {
            let byte = *self.input.get(self.pos + 2 + offset)?;
            let digit = hex_digit(byte)?;
            value = value * 16 + digit;
        }
        if (0xDC00..=0xDFFF).contains(&value) {
            self.pos += 6;
            Some(value)
        } else {
            None
        }
    }

    /// Consumes one RFC 8259 number: `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`.
    /// The exact input slice becomes the stored token.
    fn parse_number(&mut self) -> Result<(), JsonError> {
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.expected()),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.expected());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.expected());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        Ok(())
    }

    /// Consumes one exact literal (`true`, `false` or `null`). The
    /// first mismatching byte, or end of input, is the error offset.
    fn parse_literal(&mut self, expected: &[u8]) -> Result<(), JsonError> {
        for &byte in expected {
            if self.peek() != Some(byte) {
                return Err(self.expected());
            }
            self.pos += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(text: &str) -> JsonValue {
        parse(text).expect("valid JSON")
    }

    fn some_value(result: Result<Option<JsonValue>, JsonError>) -> JsonValue {
        result.expect("successful lookup").expect("present value")
    }

    #[test]
    fn error_tags_and_payloads_match_the_canonical_layout() {
        let cases = [
            (JsonError::InvalidSyntax(3), 0, Some(3)),
            (JsonError::TrailingData(4), 1, Some(4)),
            (JsonError::DuplicateKey(5), 2, Some(5)),
            (JsonError::InvalidUnicode(6), 3, Some(6)),
            (JsonError::LimitExceeded(7), 4, Some(7)),
            (JsonError::InvalidText(8), 5, Some(8)),
            (JsonError::WrongKind, 6, None),
            (JsonError::NotInteger, 7, None),
            (JsonError::OutOfRange, 8, None),
        ];
        for (error, tag, offset) in cases {
            assert_eq!(error.tag(), tag);
            assert_eq!(error.offset(), offset);
        }
    }

    #[test]
    fn round_trips_the_d_a4_3_example_by_value() {
        let text = "{\"name\":\"雪\",\"items\":[null,true,{\"n\":1.20e+3}]}";
        let value = parse_ok(text);
        assert_eq!(serialize(&value), text);
        assert_eq!(value.byte_len(), text.len());
        assert_eq!(as_string(&some_value(field(&value, "name"))).unwrap(), "雪");
        let items = some_value(field(&value, "items"));
        assert!(is_null(&some_value(at(&items, 0))));
        assert!(as_bool(&some_value(at(&items, 1))).unwrap());
        let third = some_value(at(&items, 2));
        let number = some_value(field(&third, "n"));
        // The exact numeric token survives the round trip.
        assert_eq!(serialize(&number), "1.20e+3");
        assert_eq!(as_int(&number), Err(JsonError::NotInteger));
    }

    #[test]
    fn compacts_whitespace_and_preserves_order_and_number_tokens() {
        let value = parse_ok(" { \"b\" : [ 1.20e+3 , -0 , 0.0E-0 ] , \"a\" : { } } ");
        assert_eq!(serialize(&value), "{\"b\":[1.20e+3,-0,0.0E-0],\"a\":{}}");
        assert_eq!(value.node_count(), 6);
        let big = parse_ok("[123456789012345678901234567890]");
        assert_eq!(serialize(&big), "[123456789012345678901234567890]");
        assert_eq!(as_int(&some_value(at(&big, 0))), Err(JsonError::OutOfRange));
    }

    #[test]
    fn canonicalizes_string_escapes_and_decodes_them_back() {
        let value = parse_ok("\"a\\/b\\u0041\\n\\\\\\\"\\u00e9\"");
        assert_eq!(serialize(&value), "\"a/bA\\n\\\\\\\"é\"");
        assert_eq!(as_string(&value).unwrap(), "a/bA\n\\\"é");

        let pair = parse_ok("\"\\uD83D\\uDE00\"");
        assert_eq!(serialize(&pair), "\"😀\"");
        assert_eq!(as_string(&pair).unwrap(), "😀");

        let controls = parse_ok("\"\\u0001\\u001F\"");
        assert_eq!(serialize(&controls), "\"\\u0001\\u001f\"");
        assert_eq!(as_string(&controls).unwrap(), "\u{1}\u{1f}");

        let shorts = parse_ok(r#""\n\r\t\b\f\\\"""#);
        assert_eq!(serialize(&shorts), "\"\\n\\r\\t\\b\\f\\\\\\\"\"");
        assert_eq!(as_string(&shorts).unwrap(), "\n\r\t\u{8}\u{c}\\\"");

        let del = parse_ok("\"\u{7f}\"");
        assert_eq!(serialize(&del), "\"\u{7f}\"");
        assert_eq!(as_string(&del).unwrap(), "\u{7f}");
    }

    #[test]
    fn serialized_output_is_never_longer_than_the_input() {
        let inputs = [
            " { \"a\" : [ 1 , 2 ] } ",
            "\"\\u0041\\u00e9\\/\"",
            "\"\\uD83D\\uDE00\"",
            "{\"雪\":[true,null]}",
        ];
        for input in inputs {
            let value = parse_ok(input);
            assert!(serialize(&value).len() <= input.len());
        }
    }

    #[test]
    fn compares_decoded_keys_without_normalization() {
        // "\u00e9" decodes to the same bytes as the literal é key.
        let value = parse_ok("{\"\\u00e9\":1,\"e\\u0301\":2}");
        assert_eq!(as_int(&some_value(field(&value, "é"))).unwrap(), 1);
        // e + combining acute differs from precomposed é.
        assert_eq!(as_int(&some_value(field(&value, "e\u{301}"))).unwrap(), 2);
        let combining_only = parse_ok("{\"e\\u0301\":2}");
        assert_eq!(field(&combining_only, "é"), Ok(None));
        assert_eq!(
            as_int(&some_value(field(&combining_only, "e\u{301}"))).unwrap(),
            2
        );
    }

    #[test]
    fn distinguishes_absence_from_present_null() {
        let value = parse_ok("{\"a\":null,\"b\":[null]}");
        let present = some_value(field(&value, "a"));
        assert!(is_null(&present));
        assert_eq!(field(&value, "missing"), Ok(None));
        let items = some_value(field(&value, "b"));
        assert!(is_null(&some_value(at(&items, 0))));
        assert_eq!(at(&items, 1), Ok(None));
        assert_eq!(at(&items, -1), Ok(None));
        assert_eq!(at(&items, i64::MIN), Ok(None));
        // No member can decode to a NUL key, so this is absence.
        assert_eq!(field(&value, "\u{0}"), Ok(None));
    }

    #[test]
    fn empty_key_is_a_valid_member() {
        let value = parse_ok("{\"\":7}");
        assert_eq!(as_int(&some_value(field(&value, ""))).unwrap(), 7);
    }

    #[test]
    fn wrong_kind_for_every_mismatched_read() {
        assert_eq!(field(&parse_ok("[]"), "a"), Err(JsonError::WrongKind));
        assert_eq!(field(&parse_ok("null"), "a"), Err(JsonError::WrongKind));
        assert_eq!(at(&parse_ok("{}"), 0), Err(JsonError::WrongKind));
        assert_eq!(at(&parse_ok("\"x\""), 0), Err(JsonError::WrongKind));
        assert_eq!(as_string(&parse_ok("1")), Err(JsonError::WrongKind));
        assert_eq!(as_string(&parse_ok("null")), Err(JsonError::WrongKind));
        assert_eq!(as_int(&parse_ok("\"1\"")), Err(JsonError::WrongKind));
        assert_eq!(as_int(&parse_ok("true")), Err(JsonError::WrongKind));
        assert_eq!(as_bool(&parse_ok("null")), Err(JsonError::WrongKind));
        assert_eq!(as_bool(&parse_ok("0")), Err(JsonError::WrongKind));
        // Kind is checked before index sign and key absence.
        assert_eq!(at(&parse_ok("{}"), -1), Err(JsonError::WrongKind));
    }

    #[test]
    fn reads_scalar_roots() {
        assert_eq!(as_string(&parse_ok("\"hi\"")).unwrap(), "hi");
        assert!(as_bool(&parse_ok("true")).unwrap());
        assert!(!as_bool(&parse_ok("false")).unwrap());
        assert!(is_null(&parse_ok("null")));
        assert!(!is_null(&parse_ok("false")));
        assert_eq!(serialize(&parse_ok("[]")), "[]");
        assert_eq!(serialize(&parse_ok("{}")), "{}");
    }

    #[test]
    fn as_int_boundaries_and_token_classes() {
        let valid = [
            ("0", 0),
            ("-0", 0),
            ("42", 42),
            ("9223372036854775807", i64::MAX),
            ("-9223372036854775808", i64::MIN),
        ];
        for (text, expected) in valid {
            assert_eq!(as_int(&parse_ok(text)).unwrap(), expected);
        }
        for text in ["1.0", "1e0", "1E3", "0.5", "-9223372036854775808.0"] {
            assert_eq!(
                as_int(&parse_ok(text)),
                Err(JsonError::NotInteger),
                "{text}"
            );
        }
        for text in [
            "9223372036854775808",
            "-9223372036854775809",
            "9999999999999999999999999999999",
        ] {
            assert_eq!(
                as_int(&parse_ok(text)),
                Err(JsonError::OutOfRange),
                "{text}"
            );
        }
    }

    #[test]
    fn extraction_skips_descendants_and_stays_valid_after_parent_drop() {
        let parent = parse_ok("{\"a\":[1,[2,3],4],\"b\":5}");
        // Sibling lookup must skip the whole nested array subtree.
        assert_eq!(as_int(&some_value(field(&parent, "b"))).unwrap(), 5);
        let items = some_value(field(&parent, "a"));
        assert_eq!(as_int(&some_value(at(&items, 2))).unwrap(), 4);
        let nested = some_value(at(&items, 1));
        assert_eq!(serialize(&nested), "[2,3]");
        // Repeated extraction from the same parent agrees.
        assert_eq!(serialize(&some_value(at(&items, 1))), "[2,3]");

        let extracted = {
            let owner = parse_ok("[[{\"k\":[10,20]}]]");
            let level = some_value(at(&owner, 0));
            some_value(at(&level, 0))
        };
        let list = some_value(field(&extracted, "k"));
        assert_eq!(as_int(&some_value(at(&list, 1))).unwrap(), 20);
        assert_eq!(serialize(&extracted), "{\"k\":[10,20]}");
    }

    #[test]
    fn clone_is_independent_of_the_original() {
        let value = parse_ok("{\"a\":[1,2]}");
        let cloned = value.clone();
        drop(value);
        assert_eq!(serialize(&cloned), "{\"a\":[1,2]}");
        assert_eq!(
            as_int(&some_value(at(&some_value(field(&cloned, "a")), 1))).unwrap(),
            2
        );
    }

    #[test]
    fn maximal_common_prefix_key_set_lookups() {
        let mut text = String::from("{");
        let mut key = String::new();
        let mut last_quote = 0;
        loop {
            let member = format!("\"{key}\":{}", key.len());
            let separator = usize::from(!key.is_empty());
            if text.len() + separator + member.len() + 1 > MAX_INPUT_BYTES {
                break;
            }
            if separator != 0 {
                text.push(',');
            }
            last_quote = text.len();
            text.push_str(&member);
            key.push('a');
        }
        assert!(text.len() > MAX_INPUT_BYTES - 5000);
        text.push('}');
        let value = parse_ok(&text);
        assert_eq!(as_int(&some_value(field(&value, ""))).unwrap(), 0);
        assert_eq!(field(&value, &key), Ok(None));
        key.pop();
        assert_eq!(
            as_int(&some_value(field(&value, &key))).unwrap(),
            key.len() as i64
        );
        text.remove(last_quote + 1);
        assert_eq!(
            parse(&text).unwrap_err(),
            JsonError::DuplicateKey(last_quote as i64)
        );
    }

    #[test]
    fn malformed_inputs_report_exact_offsets() {
        let cases: &[(&str, JsonError)] = &[
            ("", JsonError::InvalidSyntax(0)),
            ("   ", JsonError::InvalidSyntax(3)),
            ("\u{feff}{}", JsonError::InvalidSyntax(0)),
            ("{}x", JsonError::TrailingData(2)),
            ("{} x", JsonError::TrailingData(3)),
            ("1 2", JsonError::TrailingData(2)),
            ("truex", JsonError::TrailingData(4)),
            ("01", JsonError::TrailingData(1)),
            ("[1,]", JsonError::InvalidSyntax(3)),
            ("{\"雪\":}", JsonError::InvalidSyntax(7)),
            ("{", JsonError::InvalidSyntax(1)),
            ("[", JsonError::InvalidSyntax(1)),
            ("\"abc", JsonError::InvalidSyntax(4)),
            ("\"a\\x\"", JsonError::InvalidSyntax(3)),
            ("\"a\nb\"", JsonError::InvalidSyntax(2)),
            ("\"a\u{0}b\"", JsonError::InvalidSyntax(2)),
            ("\"\\u00G0\"", JsonError::InvalidSyntax(5)),
            ("\"\\u01", JsonError::InvalidSyntax(5)),
            ("[1 2]", JsonError::InvalidSyntax(3)),
            ("{\"a\" 1}", JsonError::InvalidSyntax(5)),
            ("{\"a\":}", JsonError::InvalidSyntax(5)),
            ("{\"a\":1,}", JsonError::InvalidSyntax(7)),
            ("{\"a\":1 \"b\":2}", JsonError::InvalidSyntax(7)),
            ("tru", JsonError::InvalidSyntax(3)),
            ("trux", JsonError::InvalidSyntax(3)),
            ("nulL", JsonError::InvalidSyntax(3)),
            ("-", JsonError::InvalidSyntax(1)),
            ("-x", JsonError::InvalidSyntax(1)),
            ("[01]", JsonError::InvalidSyntax(2)),
            ("1.", JsonError::InvalidSyntax(2)),
            ("[1.]", JsonError::InvalidSyntax(3)),
            ("1e", JsonError::InvalidSyntax(2)),
            ("[1e+]", JsonError::InvalidSyntax(4)),
            ("+1", JsonError::InvalidSyntax(0)),
            (".5", JsonError::InvalidSyntax(0)),
            ("NaN", JsonError::InvalidSyntax(0)),
            ("{]", JsonError::InvalidSyntax(1)),
            ("[}", JsonError::InvalidSyntax(1)),
            ("{\"a\":1,\"a\":2}", JsonError::DuplicateKey(7)),
            ("{\"a\":1,\"\\u0061\":2}", JsonError::DuplicateKey(7)),
            ("{\"a\":1,\"a\"}", JsonError::DuplicateKey(7)),
            ("\"\\uD800\"", JsonError::InvalidUnicode(1)),
            ("\"\\uDC00\"", JsonError::InvalidUnicode(1)),
            ("\"\\uD800\\u0041\"", JsonError::InvalidUnicode(1)),
            ("\"a\\uDFFF\"", JsonError::InvalidUnicode(2)),
            ("\"\\u0000\"", JsonError::InvalidText(1)),
            ("{\"\\u0000\":1}", JsonError::InvalidText(2)),
        ];
        for (input, expected) in cases {
            assert_eq!(parse(input), Err(*expected), "{input:?}");
        }
    }

    #[test]
    fn failed_parse_leaves_no_partial_value_and_next_parse_works() {
        assert!(parse("{\"a\":[1,").is_err());
        let value = parse_ok("{\"a\":[1]}");
        assert_eq!(serialize(&value), "{\"a\":[1]}");
    }

    #[test]
    fn depth_limit_is_64_open_containers() {
        let at_limit = format!("{}{}", "[".repeat(64), "]".repeat(64));
        assert_eq!(serialize(&parse_ok(&at_limit)), at_limit);
        let scalar_inside = format!("{}1{}", "[".repeat(64), "]".repeat(64));
        assert!(parse(&scalar_inside).is_ok());

        let over_limit = format!("{}{}", "[".repeat(65), "]".repeat(65));
        // The 65th '[' is the byte at offset 64.
        assert_eq!(parse(&over_limit), Err(JsonError::LimitExceeded(64)));

        let objects = format!("{}1{}", "{\"a\":".repeat(64), "}".repeat(64));
        assert!(parse(&objects).is_ok());
        let objects_over = format!("{}1{}", "{\"a\":".repeat(65), "}".repeat(65));
        // The 65th '{' starts after 64 repetitions of `{"a":` (5 bytes).
        assert_eq!(parse(&objects_over), Err(JsonError::LimitExceeded(64 * 5)));
    }

    #[test]
    fn value_count_limit_is_262144_values() {
        let exact = format!("[{}]", vec!["0"; MAX_VALUES - 1].join(","));
        let value = parse_ok(&exact);
        assert_eq!(value.node_count(), MAX_VALUES);
        assert!(serialize(&value) == exact);

        let over = format!("[{}]", vec!["0"; MAX_VALUES].join(","));
        // Root array plus 262,143 elements precede the excess value;
        // its first byte is at 1 + 2 * 262143.
        assert_eq!(parse(&over), Err(JsonError::LimitExceeded(524_287)));
    }

    #[test]
    fn input_length_limit_is_checked_first() {
        let exact = format!("\"{}\"", "a".repeat(MAX_INPUT_BYTES - 2));
        assert_eq!(exact.len(), MAX_INPUT_BYTES);
        let value = parse_ok(&exact);
        assert_eq!(value.byte_len(), MAX_INPUT_BYTES);
        assert_eq!(as_string(&value).unwrap().len(), MAX_INPUT_BYTES - 2);

        let over = format!("\"{}\"", "a".repeat(MAX_INPUT_BYTES - 1));
        assert_eq!(over.len(), MAX_INPUT_BYTES + 1);
        assert_eq!(
            parse(&over),
            Err(JsonError::LimitExceeded(MAX_INPUT_BYTES as i64))
        );

        // Length wins over every syntax error, BOM included.
        let over_invalid = "\u{feff}".repeat(MAX_INPUT_BYTES + 1);
        assert_eq!(
            parse(&over_invalid),
            Err(JsonError::LimitExceeded(MAX_INPUT_BYTES as i64))
        );
    }
}
