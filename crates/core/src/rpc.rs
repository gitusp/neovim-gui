mod msgpack;

pub use msgpack::Value;

const CMDTYPE_HOOK_LUA: &str = include_str!("cmdtype_hook.lua");
const OPEN_LUA: &str = include_str!("open.lua");

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Request {
        id: u32,
        method: String,
        params: Vec<Value>,
    },
    Response {
        id: u32,
        error: Value,
        result: Value,
    },
    Notification {
        method: String,
        params: Vec<Value>,
    },
}

impl Message {
    fn parse(value: Value) -> Option<Message> {
        let Value::Array(items) = value else {
            return None;
        };
        let message = match <[Value; 4]>::try_from(items) {
            Ok([Value::Int(0), id, Value::Str(method), Value::Array(params)]) => Message::Request {
                id: id.as_int()?,
                method,
                params,
            },
            Ok([Value::Int(1), id, error, result]) => Message::Response {
                id: id.as_int()?,
                error,
                result,
            },
            Ok(_) => return None,
            Err(items) => match <[Value; 3]>::try_from(items) {
                Ok([Value::Int(2), Value::Str(method), Value::Array(params)]) => {
                    Message::Notification { method, params }
                }
                _ => return None,
            },
        };
        Some(message)
    }
}

/// Yields each message once all of its bytes have been pushed, and drops values of any other shape.
#[derive(Default)]
pub struct Decoder {
    values: msgpack::Decoder,
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.values.push(bytes);
    }
}

impl Iterator for Decoder {
    type Item = Message;

    fn next(&mut self) -> Option<Message> {
        self.values.find_map(Message::parse)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    SetClientInfo,
    UiAttach { cols: u16, rows: u16 },
    GetApiInfo,
    InstallCmdtypeHook { channel: i64 },
    TryResize { cols: u16, rows: u16 },
    Input(String),
    Command(String),
    SetFocus(bool),
    Open(Vec<String>),
}

pub fn encode(id: u32, request: &Request) -> Vec<u8> {
    let str = |s: &str| Value::Str(s.to_owned());
    let size = |n: u16| Value::Int(i64::from(n));
    let (method, params) = match request {
        // nvim takes answers from a "msgpack-rpc" channel in any order (spec.md 「メッセージの形」).
        // The attribute tells plugins which version of the scale contract the GUI follows
        // (spec.md 「約束を知らせる」).
        Request::SetClientInfo => (
            "nvim_set_client_info",
            vec![
                str("neovim-gui"),
                Value::Map(vec![]),
                str("msgpack-rpc"),
                Value::Map(vec![]),
                Value::Map(vec![(str("neovim_gui_scale"), str("1"))]),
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
        Request::Open(paths) => (
            "nvim_exec_lua",
            vec![
                str(OPEN_LUA),
                Value::Array(vec![Value::Array(paths.iter().map(|p| str(p)).collect())]),
            ],
        ),
    };
    let message = Value::Array(vec![
        Value::Int(0),
        Value::Int(i64::from(id)),
        str(method),
        Value::Array(params),
    ]);
    let mut out = Vec::new();
    msgpack::encode(&message, &mut out);
    out
}

/// The error answer `[1, id, message, nil]` to nvim's request `id`.
pub fn encode_error(id: u32, message: &str) -> Vec<u8> {
    let answer = Value::Array(vec![
        Value::Int(1),
        Value::Int(i64::from(id)),
        Value::Str(message.to_owned()),
        Value::Nil,
    ]);
    let mut out = Vec::new();
    msgpack::encode(&answer, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::{env, thread};

    use super::*;

    const CHILD: &str = "NEOVIM_GUI_CORE_TEST_CHILD";

    /// A stack overflow aborts the whole test binary, so the decoding runs in a child process of
    /// it, on a thread with the 8 MiB stack of the GUI's main thread.
    #[test]
    fn a_value_past_64_levels_ends_in_nil_and_leaves_the_stack_alone() {
        if env::var_os(CHILD).is_none() {
            let name = "rpc::tests::a_value_past_64_levels_ends_in_nil_and_leaves_the_stack_alone";
            let child = Command::new(env::current_exe().unwrap())
                .args([name, "--exact"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&child.stdout);
            assert!(
                child.status.success() && stdout.contains("1 passed"),
                "{}\n{stdout}{}",
                child.status,
                String::from_utf8_lossy(&child.stderr)
            );
            return;
        }
        let e_with_two_params = [0x93, 0x02, 0xa1, b'e', 0x92];
        let arrays_of_one = vec![0x91; 100_000];
        let map_k_to_v = [0x81, 0xa1, b'k', 0xa1, b'v'];
        let seven = [0x07];
        let g_with_one_param = [0x93, 0x02, 0xa1, b'g', 0x91];
        let empty_array_in_62 = [&[0x91; 62][..], &[0x90]].concat();
        let bytes = [
            &e_with_two_params[..],
            &arrays_of_one,
            &map_k_to_v,
            &seven,
            &g_with_one_param,
            &empty_array_in_62,
        ]
        .concat();
        let decode = move || {
            let mut decoder = Decoder::new();
            decoder.push(&bytes);
            let messages: Vec<Message> = decoder.collect();
            // The notification and its params are levels 1 and 2, so 62 arrays stay.
            let kept = (0..62).fold(Value::Nil, |inner, _| Value::Array(vec![inner]));
            let notification = |method: &str, params| Message::Notification {
                method: method.to_owned(),
                params,
            };
            assert_eq!(
                messages,
                [
                    notification("e", vec![kept.clone(), Value::Int(7)]),
                    notification("g", vec![kept])
                ]
            );
        };
        thread::Builder::new()
            .stack_size(8 << 20)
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
        let expected = vec![
            Message::Notification {
                method: "redraw".to_owned(),
                params: vec![Value::Array(vec![Value::Str("flush".to_owned())])],
            },
            Message::Response {
                id: 1,
                error: Value::Nil,
                result: Value::Array(vec![Value::Int(1), Value::Map(vec![])]),
            },
            Message::Request {
                id: 5,
                method: "m".to_owned(),
                params: vec![],
            },
        ];
        for chunk in [1, 2, 7, bytes.len()] {
            let mut decoder = Decoder::new();
            let mut messages = Vec::new();
            for piece in bytes.chunks(chunk) {
                decoder.push(piece);
                messages.extend(&mut decoder);
            }
            assert_eq!(messages, expected, "fed {chunk} bytes at a time");
        }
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
}
