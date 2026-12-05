use std::borrow::Cow;
use std::fmt;

/// A value that the GUI writes.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    /// Always written as float 64.
    Float(f64),
    Str(String),
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>),
}

/// One msgpack value in bytes that `rpc::Decoder` holds, read only when asked (D54).
///
/// The slice starts at the value's header and may run past the value's end. Every value in it is
/// whole, since the decoder hands out only whole messages.
#[derive(Clone, Copy)]
pub struct ValueRef<'a>(pub(super) &'a [u8]);

impl ValueRef<'static> {
    /// A stand-in for a slot that holds no value yet.
    pub(crate) const NIL: ValueRef<'static> = ValueRef(&[0xc0]);
}

impl<'a> ValueRef<'a> {
    #[inline(always)]
    fn head(self) -> (Head, &'a [u8]) {
        let (head, len) = Head::read(self.0).expect("the decoder saw the whole message");
        (head, &self.0[len..])
    }

    #[inline]
    pub fn as_int<T: TryFrom<i64>>(self) -> Option<T> {
        match self.head().0 {
            Head::Int(n) => T::try_from(n).ok(),
            _ => None,
        }
    }

    pub fn as_bool(self) -> Option<bool> {
        match self.head().0 {
            Head::Bool(b) => Some(b),
            _ => None,
        }
    }

    /// The text, borrowed when it is UTF-8, and with U+FFFD for each invalid byte otherwise.
    pub fn as_str(self) -> Option<Cow<'a, str>> {
        match self.head() {
            (Head::Str(n), rest) => Some(match &rest[..n] {
                // Most cells are one ASCII byte, and the table saves their UTF-8 check.
                [b] if b.is_ascii() => Cow::Borrowed(ASCII[usize::from(*b)]),
                bytes => String::from_utf8_lossy(bytes),
            }),
            _ => None,
        }
    }

    #[inline]
    pub fn items(self) -> Option<Items<'a>> {
        match self.head() {
            (Head::Array(n), rest) => Some(Items::new(rest, n)),
            _ => None,
        }
    }

    pub fn entries(self) -> Option<Entries<'a>> {
        match self.head() {
            (Head::Map(n), rest) => Some(Entries(Items::new(rest, 2 * n))),
            _ => None,
        }
    }
}

/// Each ASCII character as a str.
static ASCII: [&str; 128] = {
    const ALL: &str = "\0\x01\x02\x03\x04\x05\x06\x07\x08\t\n\x0b\x0c\r\x0e\x0f\x10\x11\x12\x13\x14\x15\x16\x17\x18\x19\x1a\x1b\x1c\x1d\x1e\x1f !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~\x7f";
    let mut table = [""; 128];
    let mut i = 0;
    while i < 128 {
        table[i] = ALL.split_at(i).1.split_at(1).0;
        i += 1;
    }
    table
};

/// The value's own bytes in hex. Printing it as a tree would recurse (D32).
impl fmt::Debug for ValueRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut rest = self.0;
        skip(&mut rest, 1);
        let bytes = &self.0[..self.0.len() - rest.len()];
        f.debug_tuple("ValueRef")
            .field(&format_args!("{bytes:02x?}"))
            .finish()
    }
}

/// An array's items. Each step skips the item before it, so an item is found only when asked for.
pub struct Items<'a> {
    rest: &'a [u8],
    left: usize,
    started: bool,
}

impl<'a> Items<'a> {
    fn new(rest: &'a [u8], left: usize) -> Items<'a> {
        Items {
            rest,
            left,
            started: false,
        }
    }

    /// How many items are left.
    pub(super) fn len(&self) -> usize {
        self.left
    }
}

impl<'a> Iterator for Items<'a> {
    type Item = ValueRef<'a>;

    #[inline]
    fn next(&mut self) -> Option<ValueRef<'a>> {
        if self.left == 0 {
            return None;
        }
        if self.started {
            skip(&mut self.rest, 1);
        }
        self.started = true;
        self.left -= 1;
        Some(ValueRef(self.rest))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

/// A map's keys and values, read the way `Items` reads an array of twice the length.
pub struct Entries<'a>(Items<'a>);

impl<'a> Iterator for Entries<'a> {
    type Item = (ValueRef<'a>, ValueRef<'a>);

    fn next(&mut self) -> Option<(ValueRef<'a>, ValueRef<'a>)> {
        Some((self.0.next()?, self.0.next()?))
    }
}

/// The length of the value at the front of `bytes` without its items, and how many items it has,
/// with a map's keys and values each counted. None while part of its header is missing.
#[inline(always)]
pub(super) fn extent(bytes: &[u8]) -> Option<(usize, usize)> {
    let (head, len) = Head::read(bytes)?;
    Some(match head {
        Head::Str(n) | Head::Other(n) => (len + n, 0),
        Head::Array(n) => (len, n),
        Head::Map(n) => (len, 2 * n),
        Head::Nil | Head::Bool(_) | Head::Int(_) => (len, 0),
    })
}

/// Moves `input` past `values` whole values, with a loop instead of recursion (D32).
#[inline(always)]
fn skip(input: &mut &[u8], mut values: usize) {
    while values > 0 {
        let (len, items) = extent(input).expect("the decoder saw the whole message");
        *input = &input[len..];
        values = values - 1 + items;
    }
}

enum Head {
    Nil,
    Bool(bool),
    Int(i64),
    Str(usize),
    Array(usize),
    Map(usize),
    /// A float, bin or ext, which no accessor reads, with the length of its payload.
    Other(usize),
}

impl Head {
    /// The header at the front of `bytes` and its length, or None while part of it is missing.
    #[inline(always)]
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
                (Head::Other(size(n)?), 1 + n)
            }
            // The byte after the length is the ext's type.
            0xc7..=0xc9 => {
                let n = width(0xc7);
                (Head::Other(size(n)?), 2 + n)
            }
            0xca => (Head::Other(4), 1),
            0xcb => (Head::Other(8), 1),
            0xcc..=0xcf => {
                let n = width(0xcc);
                // nvim's Integer is an i64, so nvim never sends a larger uint64 (spec.md 「core の
                // 公開 API」).
                let int = i64::try_from(uint(n)?).map_or(Head::Nil, Head::Int);
                (int, 1 + n)
            }
            0xd0..=0xd3 => {
                let n = width(0xd0);
                let unused = 64 - 8 * n;
                (Head::Int((uint(n)? << unused) as i64 >> unused), 1 + n)
            }
            0xd4..=0xd8 => (Head::Other(width(0xd4)), 2),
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
            head(out, s.len(), (0xa0, 32), Some(0xd9), 0xda, 0xdb);
            out.extend(s.as_bytes());
        }
        Value::Array(items) => {
            head(out, items.len(), (0x90, 16), None, 0xdc, 0xdd);
            items.iter().for_each(|item| encode(item, out));
        }
        Value::Map(entries) => {
            head(out, entries.len(), (0x80, 16), None, 0xde, 0xdf);
            for (key, value) in entries {
                encode(key, out);
                encode(value, out);
            }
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
fn head(out: &mut Vec<u8>, n: usize, fix: (u8, usize), tag8: Option<u8>, tag16: u8, tag32: u8) {
    match tag8 {
        _ if n < fix.1 => out.push(fix.0 | n as u8),
        Some(tag) if n < 1 << 8 => out.extend([tag, n as u8]),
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
