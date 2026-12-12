mod msgpack;

use std::borrow::Cow;
use std::slice;

pub use msgpack::{Entries, Items, Value, ValueRef};

use crate::keys::{self, Mods};
use crate::mouse::{Button, Event, Wheel};

const CMDTYPE_HOOK_LUA: &str = include_str!("cmdtype_hook.lua");
const OPEN_LUA: &str = include_str!("open.lua");
const SCALE_CONTRACT_VERSION: &str = "1";
const IMAGE_CONTRACT_VERSION: &str = "1";

#[derive(Debug)]
pub enum Message<'a> {
    Request {
        id: u32,
        method: Cow<'a, str>,
        params: ValueRef<'a>,
    },
    Response {
        id: u32,
        error: ValueRef<'a>,
        result: ValueRef<'a>,
    },
    Notification {
        method: Cow<'a, str>,
        params: ValueRef<'a>,
    },
}

impl<'a> Message<'a> {
    /// The message that `value` holds, or None when it has none of the three shapes.
    fn read(value: ValueRef<'a>) -> Option<Message<'a>> {
        let mut items = value.items()?;
        let is_array = |value: &ValueRef| value.items().is_some();
        let message = match (items.len(), items.next()?.as_int::<i64>()?) {
            (4, 0) => Message::Request {
                id: items.next()?.as_int()?,
                method: items.next()?.as_str()?,
                params: items.next().filter(is_array)?,
            },
            (4, 1) => Message::Response {
                id: items.next()?.as_int()?,
                error: items.next()?,
                result: items.next()?,
            },
            (3, 2) => Message::Notification {
                method: items.next()?.as_str()?,
                params: items.next().filter(is_array)?,
            },
            _ => return None,
        };
        Some(message)
    }
}

/// Keeps the pushed bytes until their messages are released, and hands out each whole message as
/// a view over them (D54). Values of any other shape are dropped.
///
/// The scan resumes where the last push stopped, so feeding a message one byte at a time costs
/// the same as feeding it whole.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
    /// Where the top-level value that the scan is in begins.
    value: usize,
    scanned: usize,
    /// How many values the top-level value still holds past `scanned`.
    pending: usize,
    /// Where each message that is not released begins.
    begins: Vec<usize>,
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
        self.scan();
    }

    fn scan(&mut self) {
        // In locals, the loop keeps them out of memory.
        let (mut scanned, mut pending) = (self.scanned, self.pending);
        while let Some((len, items)) = msgpack::extent(&self.buf[scanned..]) {
            let end = scanned + len;
            if end > self.buf.len() {
                break;
            }
            scanned = end;
            pending = pending.saturating_sub(1) + items;
            if pending == 0 {
                if Message::read(ValueRef(&self.buf[self.value..])).is_some() {
                    self.begins.push(self.value);
                }
                self.value = end;
            }
        }
        (self.scanned, self.pending) = (scanned, pending);
    }

    /// The whole messages that are not released, in the order they came.
    pub fn messages(&self) -> Messages<'_> {
        Messages {
            buf: &self.buf,
            begins: self.begins.iter(),
        }
    }

    /// Drops the first `n` messages, or all of them when fewer are left.
    pub fn release(&mut self, n: usize) {
        let n = n.min(self.begins.len());
        let start = self.begins.get(n).copied().unwrap_or(self.value);
        self.buf.drain(..start);
        self.value -= start;
        self.scanned -= start;
        self.begins.drain(..n);
        self.begins.iter_mut().for_each(|begin| *begin -= start);
    }
}

pub struct Messages<'a> {
    buf: &'a [u8],
    begins: slice::Iter<'a, usize>,
}

impl<'a> Messages<'a> {
    fn read(&self, begin: usize) -> Message<'a> {
        Message::read(ValueRef(&self.buf[begin..])).expect("push keeps only messages")
    }
}

impl<'a> Iterator for Messages<'a> {
    type Item = Message<'a>;

    fn next(&mut self) -> Option<Message<'a>> {
        let &begin = self.begins.next()?;
        Some(self.read(begin))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.begins.size_hint()
    }
}

impl DoubleEndedIterator for Messages<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        let &begin = self.begins.next_back()?;
        Some(self.read(begin))
    }
}

impl ExactSizeIterator for Messages<'_> {}

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    SetClientInfo {
        cell_width: f64,
        cell_height: f64,
        commit: Option<&'static str>,
    },
    UiAttach {
        cols: u16,
        rows: u16,
    },
    GetApiInfo,
    InstallCmdtypeHook {
        channel: i64,
    },
    TryResize {
        cols: u16,
        rows: u16,
    },
    Input(String),
    Command(String),
    SetFocus(bool),
    Open(Vec<String>),
    Drop(Vec<String>),
    Mouse {
        event: Event,
        mods: Mods,
        row: u16,
        col: u16,
    },
    ImageLoaded {
        id: u16,
        width: f64,
        height: f64,
    },
    ImageFailed {
        id: u16,
        error: String,
    },
}

pub fn encode(id: u32, request: &Request) -> Vec<u8> {
    let str = |s: &str| Value::Str(s.to_owned());
    let size = |n: u16| Value::Int(i64::from(n));
    let image = |data: Vec<(Value, Value)>| {
        let opts = vec![
            (str("pattern"), str("NeovimGuiImage")),
            (str("data"), Value::Map(data)),
            (str("modeline"), Value::Bool(false)),
        ];
        ("nvim_exec_autocmds", vec![str("User"), Value::Map(opts)])
    };
    let open = |pattern: &str, paths: &[String]| {
        let paths = Value::Array(paths.iter().map(|p| str(p)).collect());
        (
            "nvim_exec_lua",
            vec![str(OPEN_LUA), Value::Array(vec![str(pattern), paths])],
        )
    };
    let (method, params) = match request {
        // nvim takes answers from a "msgpack-rpc" channel in any order (spec.md 「メッセージの形」).
        Request::SetClientInfo {
            cell_width,
            cell_height,
            commit,
        } => (
            "nvim_set_client_info",
            vec![
                str("neovim-gui"),
                Value::Map(
                    commit
                        .map(|c| (str("commit"), str(c)))
                        .into_iter()
                        .collect(),
                ),
                str("msgpack-rpc"),
                Value::Map(vec![]),
                Value::Map(vec![
                    (str("neovim_gui_scale"), str(SCALE_CONTRACT_VERSION)),
                    (str("neovim_gui_image"), str(IMAGE_CONTRACT_VERSION)),
                    (str("neovim_gui_cell_width"), str(&cell_width.to_string())),
                    (str("neovim_gui_cell_height"), str(&cell_height.to_string())),
                ]),
            ],
        ),
        Request::UiAttach { cols, rows } => (
            "nvim_ui_attach",
            vec![
                size(*cols),
                size(*rows),
                Value::Map(vec![
                    (str("ext_linegrid"), Value::Bool(true)),
                    (str("ext_hlstate"), Value::Bool(true)),
                    (str("rgb"), Value::Bool(true)),
                ]),
            ],
        ),
        Request::GetApiInfo => ("nvim_get_api_info", vec![]),
        Request::InstallCmdtypeHook { channel } => (
            "nvim_exec_lua",
            vec![
                str(CMDTYPE_HOOK_LUA),
                Value::Array(vec![Value::Int(*channel)]),
            ],
        ),
        Request::TryResize { cols, rows } => ("nvim_ui_try_resize", vec![size(*cols), size(*rows)]),
        Request::Input(keys) => ("nvim_input", vec![str(keys)]),
        Request::Command(command) => ("nvim_command", vec![str(command)]),
        Request::SetFocus(gained) => ("nvim_ui_set_focus", vec![Value::Bool(*gained)]),
        Request::Open(paths) => open("NeovimGuiOpen", paths),
        Request::Drop(paths) => open("NeovimGuiDrop", paths),
        Request::Mouse {
            event,
            mods,
            row,
            col,
        } => {
            let (button, action) = mouse_input(*event);
            let modifier = keys::prefix(mods);
            let at = [Value::Int(0), size(*row), size(*col)];
            let args = [str(button), str(action), str(&modifier)]
                .into_iter()
                .chain(at);
            ("nvim_input_mouse", args.collect())
        }
        Request::ImageLoaded { id, width, height } => image(vec![
            (str("id"), size(*id)),
            (str("width"), Value::Float(*width)),
            (str("height"), Value::Float(*height)),
        ]),
        Request::ImageFailed { id, error } => {
            image(vec![(str("id"), size(*id)), (str("error"), str(error))])
        }
    };
    let message = Value::Array(vec![
        Value::Int(0),
        Value::Int(i64::from(id)),
        str(method),
        Value::Array(params),
    ]);
    encode_value(&message)
}

/// The button and action of `nvim_input_mouse` for `event` (spec.md 「core の公開 API」).
fn mouse_input(event: Event) -> (&'static str, &'static str) {
    let name = |button| match button {
        Button::Left => "left",
        Button::Right => "right",
        Button::Middle => "middle",
        Button::X1 => "x1",
        Button::X2 => "x2",
    };
    match event {
        Event::Press(button) => (name(button), "press"),
        Event::Drag(button) => (name(button), "drag"),
        Event::Release(button) => (name(button), "release"),
        Event::Wheel(Wheel::Up) => ("wheel", "up"),
        Event::Wheel(Wheel::Down) => ("wheel", "down"),
        Event::Wheel(Wheel::Left) => ("wheel", "left"),
        Event::Wheel(Wheel::Right) => ("wheel", "right"),
        Event::Move => ("move", ""),
    }
}

/// The error answer `[1, id, message, nil]` to nvim's request `id`.
pub fn encode_error(id: u32, message: &str) -> Vec<u8> {
    let answer = Value::Array(vec![
        Value::Int(1),
        Value::Int(i64::from(id)),
        Value::Str(message.to_owned()),
        Value::Nil,
    ]);
    encode_value(&answer)
}

/// `value` with every part in its shortest msgpack form, as `encode` writes a request.
pub fn encode_value(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    msgpack::encode(value, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    /// A message with its values read into `Value`s, so a test can compare it.
    #[derive(Debug, PartialEq)]
    enum Read {
        Request(u32, String, Value),
        Response(u32, Value, Value),
        Notification(String, Value),
    }

    impl From<Message<'_>> for Read {
        fn from(message: Message<'_>) -> Read {
            match message {
                Message::Request { id, method, params } => {
                    Read::Request(id, method.into_owned(), read(params))
                }
                Message::Response { id, error, result } => {
                    Read::Response(id, read(error), read(result))
                }
                Message::Notification { method, params } => {
                    Read::Notification(method.into_owned(), read(params))
                }
            }
        }
    }

    /// What `value`'s accessors read, with Nil for a value that none of them reads.
    fn read(value: ValueRef) -> Value {
        if let Some(n) = value.as_int() {
            Value::Int(n)
        } else if let Some(b) = value.as_bool() {
            Value::Bool(b)
        } else if let Some(s) = value.as_str() {
            Value::Str(s.into_owned())
        } else if let Some(items) = value.items() {
            Value::Array(items.map(read).collect())
        } else if let Some(entries) = value.entries() {
            Value::Map(entries.map(|(k, v)| (read(k), read(v))).collect())
        } else {
            Value::Nil
        }
    }

    /// Pushes each piece, and reads and releases the messages that are whole after it.
    fn read_pieces<'b>(pieces: impl IntoIterator<Item = &'b [u8]>) -> Vec<Read> {
        let mut decoder = Decoder::new();
        let mut messages = Vec::new();
        for piece in pieces {
            decoder.push(piece);
            messages.extend(decoder.messages().map(Read::from));
            decoder.release(decoder.messages().len());
        }
        messages
    }

    fn s(text: &str) -> Value {
        Value::Str(text.to_owned())
    }

    /// The reading runs on a thread with a stack far too small for a recursion 100,000 deep. An
    /// overflow aborts the test binary and names the thread.
    #[test]
    fn values_nested_100_000_deep_read_without_overflowing_the_stack() {
        // D32's probe: a list wrapped 100,000 times, here around {k: v}.
        let deep = [&[0x91; 100_000][..], &[0x81, 0xa1, b'k', 0xa1, b'v']].concat();
        let e_with_deep_and_seven = [&[0x93, 0x02, 0xa1, b'e', 0x92][..], &deep, &[0x07]].concat();
        let request_5_with_deep = [&[0x94, 0x00, 0x05, 0xa1, b'r', 0x91][..], &deep].concat();
        let bytes = [e_with_deep_and_seven, request_5_with_deep].concat();
        let decode = move || {
            let mut decoder = Decoder::new();
            decoder.push(&bytes);
            let mut messages = decoder.messages();
            assert_eq!(messages.len(), 2);
            let Some(Message::Notification { method, params }) = messages.next() else {
                panic!("the first message is not a notification");
            };
            assert_eq!(method, "e");
            let mut params = params.items().unwrap();
            let mut inner = params.next().unwrap();
            for _ in 0..100_000 {
                inner = inner.items().unwrap().next().unwrap();
            }
            let (k, v) = inner.entries().unwrap().next().unwrap();
            assert_eq!(
                (k.as_str().unwrap(), v.as_str().unwrap()),
                ("k".into(), "v".into())
            );
            assert_eq!(params.next().unwrap().as_int(), Some(7));
            let Some(Message::Request { id, method, params }) = messages.next() else {
                panic!("the second message is not a request");
            };
            assert_eq!((id, &*method), (5, "r"));
            assert!(params.items().unwrap().next().unwrap().items().is_some());
        };
        thread::Builder::new()
            .name("values_nested_100_000_deep".to_owned())
            .stack_size(64 << 10)
            .spawn(decode)
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn yields_only_the_three_message_shapes_however_the_bytes_are_split() {
        let bytes = [
            &[0x91, 0x03][..],
            &[
                0x93, 0x02, 0xa6, b'r', b'e', b'd', b'r', b'a', b'w', 0x91, 0x91, 0xa5,
            ],
            b"flush",
            &[0x07],
            &[0x94, 0x00, 0xa1, b'x', 0xa1, b'm', 0x90],
            &[0x94, 0x01, 0x01, 0xc0, 0x92, 0x01, 0x80],
            &[0x94, 0x01, 0xff, 0xc0, 0xc0],
            &[0x93, 0x02, 0xa1, b'm', 0x01],
            &[0x94, 0x00, 0x05, 0xa1, b'm', 0x90],
        ]
        .concat();
        let expected = [
            Read::Notification(
                "redraw".to_owned(),
                Value::Array(vec![Value::Array(vec![s("flush")])]),
            ),
            Read::Response(
                1,
                Value::Nil,
                Value::Array(vec![Value::Int(1), Value::Map(vec![])]),
            ),
            Read::Request(5, "m".to_owned(), Value::Array(vec![])),
        ];
        for chunk in [1, 2, 7, bytes.len()] {
            assert_eq!(
                read_pieces(bytes.chunks(chunk)),
                expected,
                "fed {chunk} bytes at a time"
            );
        }
    }

    #[test]
    fn a_message_split_between_two_pushes_at_any_byte_reads_the_same() {
        let messages = [
            Value::Array(vec![
                Value::Int(2),
                s("redraw"),
                Value::Array(vec![Value::Array(vec![
                    s("grid_line"),
                    Value::Array(vec![
                        Value::Int(1),
                        Value::Int(0),
                        Value::Int(300),
                        Value::Array(vec![Value::Array(vec![s("é"), Value::Int(70_000)])]),
                    ]),
                ])]),
            ]),
            Value::Array(vec![
                Value::Int(1),
                Value::Int(2),
                Value::Nil,
                Value::Map(vec![(s("k"), Value::Bool(true))]),
            ]),
        ];
        let bytes: Vec<u8> = messages.iter().flat_map(encode_value).collect();
        let whole = read_pieces([&bytes[..]]);
        assert_eq!(whole.len(), 2);
        for at in 0..=bytes.len() {
            let (front, back) = bytes.split_at(at);
            assert_eq!(read_pieces([front, back]), whole, "split at byte {at}");
        }
    }

    #[test]
    fn release_drops_the_first_n_messages_and_messages_keeps_the_rest_in_order() {
        let message = |n: i64| {
            encode_value(&Value::Array(vec![
                Value::Int(2),
                s("m"),
                Value::Array(vec![Value::Int(n)]),
            ]))
        };
        let param = |message: Message| match message {
            Message::Notification { params, .. } => params.items()?.next()?.as_int::<i64>(),
            _ => None,
        };
        let params =
            |decoder: &Decoder| -> Vec<Option<i64>> { decoder.messages().map(param).collect() };
        let mut decoder = Decoder::new();
        decoder.push(&[message(1), message(2), message(3)].concat());
        decoder.release(0);
        assert_eq!(params(&decoder), [Some(1), Some(2), Some(3)]);
        let back: Vec<_> = decoder.messages().rev().map(param).collect();
        assert_eq!(back, [Some(3), Some(2), Some(1)]);
        decoder.release(1);
        let fourth = message(4);
        let (front, rest) = fourth.split_at(2);
        decoder.push(front);
        assert_eq!(params(&decoder), [Some(2), Some(3)]);
        decoder.release(5);
        assert_eq!(params(&decoder), []);
        decoder.push(rest);
        assert_eq!(params(&decoder), [Some(4)]);
    }

    #[test]
    fn reads_every_format_however_the_bytes_are_split() {
        // Nil stands for a value that no accessor reads.
        let cases: Vec<(Vec<u8>, Value)> = vec![
            (vec![0x05], Value::Int(5)),
            (vec![0xff], Value::Int(-1)),
            (vec![0xc0], Value::Nil),
            (vec![0xc2], Value::Bool(false)),
            (vec![0xc3], Value::Bool(true)),
            (vec![0xcc, 0xff], Value::Int(255)),
            (vec![0xcd, 0x01, 0x00], Value::Int(256)),
            (vec![0xce, 0x00, 0x01, 0x00, 0x00], Value::Int(65536)),
            (vec![0xcf, 0, 0, 0, 1, 0, 0, 0, 0], Value::Int(1 << 32)),
            (vec![0xd0, 0x80], Value::Int(-128)),
            (vec![0xd1, 0xff, 0x7f], Value::Int(-129)),
            (vec![0xd2, 0xff, 0xff, 0x7f, 0xff], Value::Int(-32769)),
            (
                vec![0xd3, 0xff, 0xff, 0xff, 0xff, 0x7f, 0xff, 0xff, 0xff],
                Value::Int(-2147483649),
            ),
            (vec![0xca, 0x3f, 0xc0, 0, 0], Value::Nil),
            (vec![0xcb, 0xbf, 0xf8, 0, 0, 0, 0, 0, 0], Value::Nil),
            (vec![0xa3, b'a', 0xc3, 0xa9], s("aé")),
            (vec![0xa1, 0xff], s("\u{fffd}")),
            (vec![0xd9, 0x01, b'b'], s("b")),
            (vec![0xda, 0x00, 0x01, b'c'], s("c")),
            (vec![0xdb, 0, 0, 0, 1, b'd'], s("d")),
            (vec![0xc4, 0x01, 0x07], Value::Nil),
            (vec![0xc5, 0x00, 0x01, 0x08], Value::Nil),
            (vec![0xc6, 0, 0, 0, 1, 0x09], Value::Nil),
            (vec![0xd4, 0x01, 0xaa], Value::Nil),
            (vec![0xd5, 0x02, 1, 2], Value::Nil),
            (vec![0xd6, 0x03, 1, 2, 3, 4], Value::Nil),
            (vec![0xd7, 0x04, 1, 2, 3, 4, 5, 6, 7, 8], Value::Nil),
            ([vec![0xd8, 0xfb], (1..=16).collect()].concat(), Value::Nil),
            (vec![0xc7, 0x01, 0xfe, 0x0a], Value::Nil),
            (vec![0xc8, 0x00, 0x01, 0x06, 0x0b], Value::Nil),
            (vec![0xc9, 0, 0, 0, 1, 0x07, 0x0c], Value::Nil),
            (vec![0x90], Value::Array(vec![])),
            (vec![0x80], Value::Map(vec![])),
            (
                vec![0x92, 0x91, 0x91, 0x01, 0x02],
                Value::Array(vec![
                    Value::Array(vec![Value::Array(vec![Value::Int(1)])]),
                    Value::Int(2),
                ]),
            ),
            (
                vec![0xdc, 0x00, 0x02, 0xc0, 0x90],
                Value::Array(vec![Value::Nil, Value::Array(vec![])]),
            ),
            (vec![0xdd, 0, 0, 0, 1, 0xc0], Value::Array(vec![Value::Nil])),
            (
                vec![0x81, 0xa1, b'k', 0x80],
                Value::Map(vec![(s("k"), Value::Map(vec![]))]),
            ),
            (
                vec![0xde, 0x00, 0x01, 0x01, 0x02],
                Value::Map(vec![(Value::Int(1), Value::Int(2))]),
            ),
            (
                vec![0xdf, 0, 0, 0, 1, 0xc3, 0x91, 0xc2],
                Value::Map(vec![(
                    Value::Bool(true),
                    Value::Array(vec![Value::Bool(false)]),
                )]),
            ),
        ];
        // The cases are the params of one notification, so each is found by skipping the ones
        // before it.
        let count = u16::try_from(cases.len()).unwrap().to_be_bytes();
        let head = [0x93, 0x02, 0xa1, b'm', 0xdc, count[0], count[1]];
        let bytes: Vec<u8> = head
            .into_iter()
            .chain(cases.iter().flat_map(|(b, _)| b.clone()))
            .collect();
        let params = Value::Array(cases.into_iter().map(|(_, v)| v).collect());
        let expected = [Read::Notification("m".to_owned(), params)];
        for chunk in [1, 2, 3, 7, bytes.len()] {
            assert_eq!(
                read_pieces(bytes.chunks(chunk)),
                expected,
                "fed {chunk} bytes at a time"
            );
        }
    }

    #[test]
    fn a_str_of_one_ascii_byte_reads_as_that_character() {
        let chars: Vec<Value> = (0..128u8).map(|b| s(&char::from(b).to_string())).collect();
        let message = Value::Array(vec![Value::Int(2), s("m"), Value::Array(chars.clone())]);
        let read = read_pieces([&encode_value(&message)[..]]);
        assert_eq!(
            read,
            [Read::Notification("m".to_owned(), Value::Array(chars))]
        );
    }

    #[test]
    fn a_uint64_reads_as_int_up_to_i64_max_and_not_above() {
        let uint64 = |n: u64| [&[0xcf][..], &n.to_be_bytes()].concat();
        let bytes = [
            &[0x93, 0x02, 0xa1, b'm', 0x94][..],
            &uint64(i64::MAX as u64),
            &uint64(1 << 63),
            &uint64(u64::MAX),
            &[0x07],
        ]
        .concat();
        let mut decoder = Decoder::new();
        decoder.push(&bytes);
        let Some(Message::Notification { params, .. }) = decoder.messages().next() else {
            panic!("no notification");
        };
        let ints: Vec<Option<i64>> = params.items().unwrap().map(ValueRef::as_int).collect();
        assert_eq!(ints, [Some(i64::MAX), None, None, Some(7)]);
    }

    #[test]
    fn encode_error_answers_with_the_request_msgid_and_no_result() {
        assert_eq!(
            encode_error(300, "no"),
            [0x94, 0x01, 0xcd, 0x01, 0x2c, 0xa2, b'n', b'o', 0xc0]
        );
    }

    #[test]
    fn set_focus_calls_nvim_ui_set_focus() {
        let call = |gained: u8| {
            [
                &[0x94, 0x00, 0x07, 0xb1][..],
                b"nvim_ui_set_focus",
                &[0x91, gained],
            ]
            .concat()
        };
        assert_eq!(encode(7, &Request::SetFocus(true)), call(0xc3));
        assert_eq!(encode(7, &Request::SetFocus(false)), call(0xc2));
    }

    #[test]
    fn mouse_calls_nvim_input_mouse_on_grid_0_with_the_names_of_the_spec() {
        let cases = [
            (Event::Press(Button::Left), "left", "press"),
            (Event::Drag(Button::Right), "right", "drag"),
            (Event::Release(Button::Middle), "middle", "release"),
            (Event::Press(Button::X1), "x1", "press"),
            (Event::Release(Button::X2), "x2", "release"),
            (Event::Wheel(Wheel::Up), "wheel", "up"),
            (Event::Wheel(Wheel::Down), "wheel", "down"),
            (Event::Wheel(Wheel::Left), "wheel", "left"),
            (Event::Wheel(Wheel::Right), "wheel", "right"),
            (Event::Move, "move", ""),
        ];
        let all = Mods {
            shift: true,
            ctrl: true,
            alt: true,
            cmd: true,
        };
        for (event, button, action) in cases {
            let request = Request::Mouse {
                event,
                mods: all.clone(),
                row: 3,
                col: 300,
            };
            let params = [s(button), s(action), s("M-C-S-D-"), Value::Int(0)];
            let params = params.into_iter().chain([Value::Int(3), Value::Int(300)]);
            assert_eq!(
                read_pieces([&encode(9, &request)[..]]),
                [Read::Request(
                    9,
                    "nvim_input_mouse".to_owned(),
                    Value::Array(params.collect())
                )],
                "{event:?}"
            );
        }
        let shift_cmd = Mods {
            shift: true,
            cmd: true,
            ..Mods::default()
        };
        let request = Request::Mouse {
            event: Event::Move,
            mods: shift_cmd,
            row: 0,
            col: 0,
        };
        let [Read::Request(_, _, Value::Array(params))] =
            &read_pieces([&encode(1, &request)[..]])[..]
        else {
            panic!("one request");
        };
        assert_eq!(params[2], s("S-D-"));
    }

    #[test]
    fn a_float_is_written_as_float_64_even_when_it_is_whole() {
        assert_eq!(
            encode_value(&Value::Float(168.0)),
            [0xcb, 0x40, 0x65, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            encode_value(&Value::Float(1.5)),
            [0xcb, 0x3f, 0xf8, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn set_client_info_writes_the_cell_size_in_points_as_decimal_strings() {
        let request = Request::SetClientInfo {
            cell_width: 7.5,
            cell_height: 14.0,
            commit: None,
        };
        let attributes = Value::Map(vec![
            (s("neovim_gui_scale"), s("1")),
            (s("neovim_gui_image"), s("1")),
            (s("neovim_gui_cell_width"), s("7.5")),
            (s("neovim_gui_cell_height"), s("14")),
        ]);
        let params = vec![
            s("neovim-gui"),
            Value::Map(vec![]),
            s("msgpack-rpc"),
            Value::Map(vec![]),
            attributes,
        ];
        assert_eq!(
            read_pieces([&encode(1, &request)[..]]),
            [Read::Request(
                1,
                "nvim_set_client_info".to_owned(),
                Value::Array(params)
            )]
        );
    }

    #[test]
    fn set_client_info_puts_the_commit_in_the_version() {
        let version = |commit| {
            let request = Request::SetClientInfo {
                cell_width: 7.0,
                cell_height: 14.0,
                commit,
            };
            let [Read::Request(_, _, Value::Array(params))] =
                &read_pieces([&encode(1, &request)[..]])[..]
            else {
                panic!("encode wrote something other than one request");
            };
            params[1].clone()
        };
        assert_eq!(version(None), Value::Map(vec![]));
        assert_eq!(
            version(Some("v0.1.0-3-g34f193e-dirty")),
            Value::Map(vec![(s("commit"), s("v0.1.0-3-g34f193e-dirty"))])
        );
    }
}
