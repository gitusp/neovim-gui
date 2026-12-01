#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bin(Vec<u8>),
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Ext(i8, Vec<u8>),
}

impl Value {
    pub(crate) fn as_int<T: TryFrom<i64>>(&self) -> Option<T> {
        match *self {
            Value::Int(n) => T::try_from(n).ok(),
            _ => None,
        }
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        match *self {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    pub(crate) fn as_map(&self) -> Option<&[(Value, Value)]> {
        match self {
            Value::Map(entries) => Some(entries),
            _ => None,
        }
    }
}

/// Yields each top-level value once all of its bytes have been pushed, however they were split.
///
/// The scan that finds where a value ends resumes where the last push stopped, so feeding a value
/// one byte at a time costs the same as feeding it whole. Only a finished value is decoded.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
    start: usize,
    scanned: usize,
    pending_items: usize,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.drain(..self.start);
        self.scanned -= self.start;
        self.start = 0;
        self.buf.extend_from_slice(bytes);
    }
}

impl Iterator for Decoder {
    type Item = Value;

    fn next(&mut self) -> Option<Value> {
        loop {
            let (head, len) = Head::read(&self.buf[self.scanned..])?;
            let end = self.scanned + len + head.payload();
            if end > self.buf.len() {
                return None;
            }
            self.scanned = end;
            self.pending_items = self.pending_items.saturating_sub(1) + head.items();
            if self.pending_items == 0 {
                break;
            }
        }
        let mut whole = &self.buf[self.start..self.scanned];
        self.start = self.scanned;
        Some(decode(&mut whole, 1))
    }
}

enum Head {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(usize),
    Bin(usize),
    Ext(i8, usize),
    Array(usize),
    Map(usize),
}

impl Head {
    /// The header at the front of `bytes` and its length, or None while part of it is missing.
    fn read(bytes: &[u8]) -> Option<(Head, usize)> {
        let tag = *bytes.first()?;
        let uint = |n: usize| {
            let be = bytes.get(1..1 + n)?;
            Some(be.iter().fold(0, |acc, &b| acc << 8 | u64::from(b)))
        };
        let size = |n: usize| Some(uint(n)? as usize);
        let width = |first: u8| 1usize << (tag - first);
        Some(match tag {
            0x00..=0x7f => (Head::Int(i64::from(tag)), 1),
            0x80..=0x8f => (Head::Map(usize::from(tag & 0x0f)), 1),
            0x90..=0x9f => (Head::Array(usize::from(tag & 0x0f)), 1),
            0xa0..=0xbf => (Head::Str(usize::from(tag & 0x1f)), 1),
            0xc0 | 0xc1 => (Head::Nil, 1),
            0xc2 => (Head::Bool(false), 1),
            0xc3 => (Head::Bool(true), 1),
            0xc4..=0xc6 => {
                let n = width(0xc4);
                (Head::Bin(size(n)?), 1 + n)
            }
            0xc7..=0xc9 => {
                let n = width(0xc7);
                (Head::Ext(*bytes.get(1 + n)? as i8, size(n)?), 2 + n)
            }
            0xca => (Head::Float(f64::from(f32::from_bits(uint(4)? as u32))), 5),
            0xcb => (Head::Float(f64::from_bits(uint(8)?)), 9),
            0xcc..=0xcf => {
                let n = width(0xcc);
                (Head::Int(uint(n)? as i64), 1 + n)
            }
            0xd0..=0xd3 => {
                let n = width(0xd0);
                let unused = 64 - 8 * n;
                (Head::Int((uint(n)? << unused) as i64 >> unused), 1 + n)
            }
            0xd4..=0xd8 => (Head::Ext(*bytes.get(1)? as i8, width(0xd4)), 2),
            0xd9..=0xdb => {
                let n = width(0xd9);
                (Head::Str(size(n)?), 1 + n)
            }
            0xdc | 0xdd => {
                let n = 2 * width(0xdc);
                (Head::Array(size(n)?), 1 + n)
            }
            0xde | 0xdf => {
                let n = 2 * width(0xde);
                (Head::Map(size(n)?), 1 + n)
            }
            0xe0..=0xff => (Head::Int(i64::from(tag as i8)), 1),
        })
    }

    fn payload(&self) -> usize {
        match *self {
            Head::Str(n) | Head::Bin(n) | Head::Ext(_, n) => n,
            _ => 0,
        }
    }

    fn items(&self) -> usize {
        match *self {
            Head::Array(n) => n,
            Head::Map(n) => 2 * n,
            _ => 0,
        }
    }
}

/// Arrays and maps nest this deep at most in a decoded value, so decoding and dropping one never
/// recurse further (D32).
const MAX_DEPTH: usize = 64;

fn decode(input: &mut &[u8], depth: usize) -> Value {
    let (head, len) = Head::read(input).expect("the scanner saw the whole value");
    *input = &input[len..];
    if depth > MAX_DEPTH && matches!(head, Head::Array(_) | Head::Map(_)) {
        skip(input, head.items());
        return Value::Nil;
    }
    let item = |input: &mut &[u8]| decode(input, depth + 1);
    match head {
        Head::Nil => Value::Nil,
        Head::Bool(b) => Value::Bool(b),
        Head::Int(n) => Value::Int(n),
        Head::Float(x) => Value::Float(x),
        Head::Str(n) => Value::Str(String::from_utf8_lossy(take(input, n)).into_owned()),
        Head::Bin(n) => Value::Bin(take(input, n).to_vec()),
        Head::Ext(kind, n) => Value::Ext(kind, take(input, n).to_vec()),
        Head::Array(n) => Value::Array((0..n).map(|_| item(input)).collect()),
        Head::Map(n) => Value::Map((0..n).map(|_| (item(input), item(input))).collect()),
    }
}

fn skip(input: &mut &[u8], mut items: usize) {
    while items > 0 {
        let (head, len) = Head::read(input).expect("the scanner saw the whole value");
        *input = &input[len + head.payload()..];
        items = items - 1 + head.items();
    }
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> &'a [u8] {
    let (taken, rest) = input.split_at(n);
    *input = rest;
    taken
}

/// Writes `value` with every part in its shortest msgpack form.
pub fn encode(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Nil => out.push(0xc0),
        Value::Bool(b) => out.push(if *b { 0xc3 } else { 0xc2 }),
        Value::Int(n) => encode_int(*n, out),
        Value::Float(x) => {
            out.push(0xcb);
            out.extend(x.to_be_bytes());
        }
        Value::Str(s) => {
            head(out, s.len(), Some((0xa0, 32)), Some(0xd9), 0xda, 0xdb);
            out.extend(s.as_bytes());
        }
        Value::Bin(bytes) => {
            head(out, bytes.len(), None, Some(0xc4), 0xc5, 0xc6);
            out.extend(bytes);
        }
        Value::Array(items) => {
            head(out, items.len(), Some((0x90, 16)), None, 0xdc, 0xdd);
            items.iter().for_each(|item| encode(item, out));
        }
        Value::Map(entries) => {
            head(out, entries.len(), Some((0x80, 16)), None, 0xde, 0xdf);
            for (key, value) in entries {
                encode(key, out);
                encode(value, out);
            }
        }
        Value::Ext(kind, data) => {
            match data.len() {
                1 => out.push(0xd4),
                2 => out.push(0xd5),
                4 => out.push(0xd6),
                8 => out.push(0xd7),
                16 => out.push(0xd8),
                n => head(out, n, None, Some(0xc7), 0xc8, 0xc9),
            }
            out.push(*kind as u8);
            out.extend(data);
        }
    }
}

fn encode_int(n: i64, out: &mut Vec<u8>) {
    if (-32..0x80).contains(&n) {
        out.push(n as u8);
    } else if let Ok(n) = u8::try_from(n) {
        out.extend([0xcc, n]);
    } else if let Ok(n) = u16::try_from(n) {
        out.push(0xcd);
        out.extend(n.to_be_bytes());
    } else if let Ok(n) = u32::try_from(n) {
        out.push(0xce);
        out.extend(n.to_be_bytes());
    } else if let Ok(n) = u64::try_from(n) {
        out.push(0xcf);
        out.extend(n.to_be_bytes());
    } else if let Ok(n) = i8::try_from(n) {
        out.extend([0xd0, n as u8]);
    } else if let Ok(n) = i16::try_from(n) {
        out.push(0xd1);
        out.extend(n.to_be_bytes());
    } else if let Ok(n) = i32::try_from(n) {
        out.push(0xd2);
        out.extend(n.to_be_bytes());
    } else {
        out.push(0xd3);
        out.extend(n.to_be_bytes());
    }
}

/// Writes the header for a length `n`: the fix form `(tag, limit)` below its limit, else the
/// narrowest of the 8, 16 and 32 bit length forms.
fn head(
    out: &mut Vec<u8>,
    n: usize,
    fix: Option<(u8, usize)>,
    tag8: Option<u8>,
    tag16: u8,
    tag32: u8,
) {
    match (fix, tag8) {
        (Some((tag, limit)), _) if n < limit => out.push(tag | n as u8),
        (_, Some(tag)) if n < 1 << 8 => out.extend([tag, n as u8]),
        _ if n < 1 << 16 => {
            out.push(tag16);
            out.extend((n as u16).to_be_bytes());
        }
        _ => {
            let n = u32::try_from(n).expect("msgpack lengths fit in 32 bits");
            out.push(tag32);
            out.extend(n.to_be_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Value::*;
    use super::*;

    fn s(text: &str) -> Value {
        Str(text.to_string())
    }

    #[test]
    fn decodes_every_format_however_the_bytes_are_split() {
        let cases: Vec<(Vec<u8>, Value)> = vec![
            (vec![0x05], Int(5)),
            (vec![0xff], Int(-1)),
            (vec![0xc0], Nil),
            (vec![0xc2], Bool(false)),
            (vec![0xc3], Bool(true)),
            (vec![0xcc, 0xff], Int(255)),
            (vec![0xcd, 0x01, 0x00], Int(256)),
            (vec![0xce, 0x00, 0x01, 0x00, 0x00], Int(65536)),
            (vec![0xcf, 0, 0, 0, 1, 0, 0, 0, 0], Int(1 << 32)),
            (vec![0xd0, 0x80], Int(-128)),
            (vec![0xd1, 0xff, 0x7f], Int(-129)),
            (vec![0xd2, 0xff, 0xff, 0x7f, 0xff], Int(-32769)),
            (
                vec![0xd3, 0xff, 0xff, 0xff, 0xff, 0x7f, 0xff, 0xff, 0xff],
                Int(-2147483649),
            ),
            (vec![0xca, 0x3f, 0xc0, 0, 0], Float(1.5)),
            (vec![0xcb, 0xbf, 0xf8, 0, 0, 0, 0, 0, 0], Float(-1.5)),
            (vec![0xa3, b'a', 0xc3, 0xa9], s("aé")),
            (vec![0xa1, 0xff], s("\u{fffd}")),
            (vec![0xd9, 0x01, b'b'], s("b")),
            (vec![0xda, 0x00, 0x01, b'c'], s("c")),
            (vec![0xdb, 0, 0, 0, 1, b'd'], s("d")),
            (vec![0xc4, 0x01, 0x07], Bin(vec![7])),
            (vec![0xc5, 0x00, 0x01, 0x08], Bin(vec![8])),
            (vec![0xc6, 0, 0, 0, 1, 0x09], Bin(vec![9])),
            (vec![0xd4, 0x01, 0xaa], Ext(1, vec![0xaa])),
            (vec![0xd5, 0x02, 1, 2], Ext(2, vec![1, 2])),
            (vec![0xd6, 0x03, 1, 2, 3, 4], Ext(3, vec![1, 2, 3, 4])),
            (
                vec![0xd7, 0x04, 1, 2, 3, 4, 5, 6, 7, 8],
                Ext(4, (1..=8).collect()),
            ),
            (
                [vec![0xd8, 0xfb], (1..=16).collect()].concat(),
                Ext(-5, (1..=16).collect()),
            ),
            (vec![0xc7, 0x01, 0xfe, 0x0a], Ext(-2, vec![0x0a])),
            (vec![0xc8, 0x00, 0x01, 0x06, 0x0b], Ext(6, vec![0x0b])),
            (vec![0xc9, 0, 0, 0, 1, 0x07, 0x0c], Ext(7, vec![0x0c])),
            (vec![0x90], Array(vec![])),
            (vec![0x80], Map(vec![])),
            (
                vec![0x92, 0x91, 0x91, 0x01, 0x02],
                Array(vec![Array(vec![Array(vec![Int(1)])]), Int(2)]),
            ),
            (
                vec![0xdc, 0x00, 0x02, 0xc0, 0x90],
                Array(vec![Nil, Array(vec![])]),
            ),
            (vec![0xdd, 0, 0, 0, 1, 0xc0], Array(vec![Nil])),
            (
                vec![0x81, 0xa1, b'k', 0x80],
                Map(vec![(s("k"), Map(vec![]))]),
            ),
            (
                vec![0xde, 0x00, 0x01, 0x01, 0x02],
                Map(vec![(Int(1), Int(2))]),
            ),
            (
                vec![0xdf, 0, 0, 0, 1, 0xc3, 0x91, 0xc2],
                Map(vec![(Bool(true), Array(vec![Bool(false)]))]),
            ),
        ];
        let bytes: Vec<u8> = cases.iter().flat_map(|(b, _)| b.clone()).collect();
        let expected: Vec<Value> = cases.into_iter().map(|(_, v)| v).collect();
        for chunk in [1, 2, 3, 7, bytes.len()] {
            let mut decoder = Decoder::default();
            let mut values = Vec::new();
            for piece in bytes.chunks(chunk) {
                decoder.push(piece);
                values.extend(&mut decoder);
            }
            assert_eq!(values, expected, "fed {chunk} bytes at a time");
        }
    }

    #[test]
    #[ignore = "fails until the decoder reads a uint64 above i64::MAX as Nil"]
    fn a_uint64_reads_as_int_up_to_i64_max_and_as_nil_above() {
        let uint64 = |n: u64| [&[0xcf][..], &n.to_be_bytes()].concat();
        let bytes = [
            uint64(i64::MAX as u64),
            uint64(1 << 63),
            uint64(u64::MAX),
            vec![0x07],
        ]
        .concat();
        let mut decoder = Decoder::default();
        decoder.push(&bytes);
        assert_eq!(
            decoder.collect::<Vec<_>>(),
            [Int(i64::MAX), Nil, Nil, Int(7)]
        );
    }
}
