//! Golden tests. The fixtures live in golden/ and docs/testing.md defines them.
//! Each test prints `category: X/Y passed` and the first five failures.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Once;

use neovim_gui_core::font::{self, FontSpec};
use neovim_gui_core::image::{self, Notification, Piece};
use neovim_gui_core::input::{self, Effect, Input, KeyDown, Route};
use neovim_gui_core::keys::{self, KeyEvent, Mods};
use neovim_gui_core::mouse::{self, Button, Event, Pointer, Scroll, Wheel};
use neovim_gui_core::rpc::{self, Decoder, Message, Request};
use neovim_gui_core::scale::{self, Role};
use neovim_gui_core::ui::{CursorShape, Scale, Ui};
use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use unicode_width::UnicodeWidthChar;

// ---------------------------------------------------------------- runner

struct Case {
    name: String,
    expected: String,
    actual: Box<dyn FnOnce() -> String>,
}

fn case(
    name: impl Into<String>,
    expected: String,
    actual: impl FnOnce() -> String + 'static,
) -> Case {
    Case {
        name: name.into(),
        expected,
        actual: Box::new(actual),
    }
}

thread_local! {
    static IN_CASE: Cell<bool> = const { Cell::new(false) };
}

fn silence_case_panics() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let default = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !IN_CASE.get() {
                default(info);
            }
        }));
    });
}

fn run(category: &str, cases: Vec<Case>) {
    silence_case_panics();
    let total = cases.len();
    let mut failures = Vec::new();
    for Case {
        name,
        expected,
        actual,
    } in cases
    {
        IN_CASE.set(true);
        let result = panic::catch_unwind(AssertUnwindSafe(actual));
        IN_CASE.set(false);
        let actual = match result {
            Ok(actual) if actual == expected => continue,
            Ok(actual) => actual,
            Err(payload) => {
                let message = payload
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                format!("panicked: {message}")
            }
        };
        failures.push((name, expected, actual));
    }
    println!("{category}: {}/{total} passed", total - failures.len());
    for (name, expected, actual) in failures.iter().take(5) {
        println!(
            "\n--- {name}\nexpected:\n{}\nactual:\n{}",
            indent(expected),
            indent(actual)
        );
    }
    assert!(
        failures.is_empty(),
        "{category}: {} of {total} cases failed",
        failures.len()
    );
}

fn indent(text: &str) -> String {
    text.lines()
        .map(|line| format!("    {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------- fixtures

fn golden() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../golden")
}

fn load<T: DeserializeOwned>(path: &Path) -> T {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    toml::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn mods(names: &[String]) -> Mods {
    for name in names {
        assert!(
            ["shift", "ctrl", "alt", "cmd"].contains(&name.as_str()),
            "unknown modifier {name:?}"
        );
    }
    let has = |m: &str| names.iter().any(|n| n == m);
    Mods {
        shift: has("shift"),
        ctrl: has("ctrl"),
        alt: has("alt"),
        cmd: has("cmd"),
    }
}

#[derive(Deserialize)]
struct KeySpec {
    keycode: u16,
    chars: String,
    chars_ignoring_mods: String,
    #[serde(default)]
    mods: Vec<String>,
}

impl KeySpec {
    fn event(&self) -> KeyEvent {
        KeyEvent {
            keycode: self.keycode,
            chars: self.chars.clone(),
            chars_ignoring_mods: self.chars_ignoring_mods.clone(),
            mods: mods(&self.mods),
        }
    }
}

// ---------------------------------------------------------------- redraw

#[derive(Deserialize)]
struct Scenario {
    size: [u16; 2],
    #[serde(default)]
    step: Vec<ScenarioStep>,
    #[serde(default)]
    probe: Vec<Probe>,
    #[serde(default)]
    notification: Vec<NotificationSpec>,
}

/// A `[[step]]` table holds exactly one of these keys.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ScenarioStep {
    Input(String),
    Command(String),
    Lua(IgnoredAny),
    Resize([u16; 2]),
    Open(Vec<String>),
    Drop(Vec<String>),
    Mouse {
        button: String,
        action: String,
        modifier: String,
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

impl ScenarioStep {
    /// The request the GUI sends for this step, or None for lua, which the GUI never sends.
    fn request(&self) -> Option<Request> {
        match self {
            ScenarioStep::Input(keys) => Some(Request::Input(keys.clone())),
            ScenarioStep::Command(command) => Some(Request::Command(command.clone())),
            ScenarioStep::Lua(_) => None,
            ScenarioStep::Resize([cols, rows]) => Some(Request::TryResize {
                cols: *cols,
                rows: *rows,
            }),
            ScenarioStep::Open(paths) => Some(Request::Open(paths.clone())),
            ScenarioStep::Drop(paths) => Some(Request::Drop(paths.clone())),
            ScenarioStep::Mouse {
                button,
                action,
                modifier,
                row,
                col,
            } => Some(Request::Mouse {
                event: mouse_event(button, action),
                mods: modifier_mods(modifier),
                row: *row,
                col: *col,
            }),
            ScenarioStep::ImageLoaded { id, width, height } => Some(Request::ImageLoaded {
                id: *id,
                width: *width,
                height: *height,
            }),
            ScenarioStep::ImageFailed { id, error } => Some(Request::ImageFailed {
                id: *id,
                error: error.clone(),
            }),
        }
    }
}

/// The event that a `mouse` step names with the button and the action of spec.md's table
/// (testing.md 「scenario.toml」).
fn mouse_event(button_name: &str, action: &str) -> Event {
    let wheels = [Wheel::Up, Wheel::Down, Wheel::Left, Wheel::Right];
    match (button_name, action) {
        ("wheel", _) => {
            let wheel = wheels.into_iter().find(|&w| wheel_name(w) == action);
            Event::Wheel(wheel.unwrap_or_else(|| panic!("unknown wheel action {action:?}")))
        }
        ("move", "") => Event::Move,
        (name, "press") => Event::Press(button(name)),
        (name, "drag") => Event::Drag(button(name)),
        (name, "release") => Event::Release(button(name)),
        _ => panic!("unknown mouse step {button_name:?} {action:?}"),
    }
}

/// The modifiers of a `mouse` step, such as `S-D-` (testing.md 「NN.sent.msgpack」).
fn modifier_mods(modifier: &str) -> Mods {
    let mut rest = modifier;
    let mut take = |prefix: &str| match rest.strip_prefix(prefix) {
        Some(after) => {
            rest = after;
            true
        }
        None => false,
    };
    let mods = Mods {
        alt: take("M-"),
        ctrl: take("C-"),
        shift: take("S-"),
        cmd: take("D-"),
    };
    assert!(rest.is_empty(), "unknown modifier {modifier:?}");
    mods
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotificationSpec {
    step: usize,
    expect: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    step: usize,
    row: Option<u16>,
    col: Option<u16>,
    foreground: Option<OrNone<u32>>,
    background: Option<OrNone<u32>>,
    special: Option<OrNone<u32>>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    undercurl: Option<bool>,
    strikethrough: Option<bool>,
    reverse: Option<bool>,
    dim: Option<bool>,
    conceal: Option<bool>,
    overline: Option<bool>,
    title: Option<String>,
    default_colors: Option<[u32; 3]>,
    cursor_shape: Option<String>,
    cursor_blend: Option<OrNone<u8>>,
    scale: Option<ScaleProbe>,
    image: Option<bool>,
    piece: Option<OrNone<[u16; 4]>>,
    mouse: Option<bool>,
    mousemoveevent: Option<bool>,
    /// The cell's url, or "none" for a cell without one.
    url: Option<String>,
}

/// The scale times 100 for an enlarge or shrink marker, "pad", or "none" (testing.md
/// 「scenario.toml」).
#[derive(Deserialize)]
#[serde(untagged)]
enum ScaleProbe {
    Percent(u16),
    Name(String),
}

impl ScaleProbe {
    fn text(&self) -> String {
        match self {
            ScaleProbe::Percent(n) => n.to_string(),
            ScaleProbe::Name(name) if name == "pad" || name == "none" => name.clone(),
            ScaleProbe::Name(name) => {
                panic!("scale must be an integer, \"pad\", or \"none\", got {name:?}")
            }
        }
    }
}

fn scale_text(scale: Scale) -> String {
    match scale {
        Scale::Enlarge(n) | Scale::Shrink(n) => n.to_string(),
        Scale::Pad => "pad".to_string(),
        Scale::None => "none".to_string(),
    }
}

/// A value, or "none": for a color the hl_attr_define did not set, for a cursor_blend when
/// Ui::cursor_hl is None, and for a cell text that image::piece does not read.
#[derive(Deserialize)]
#[serde(untagged)]
enum OrNone<T> {
    Some(T),
    Name(String),
}

impl<T: Copy> OrNone<T> {
    fn value(&self) -> Option<T> {
        match self {
            OrNone::Some(n) => Some(*n),
            OrNone::Name(name) if name == "none" => None,
            OrNone::Name(name) => panic!("expected a value or \"none\", got {name:?}"),
        }
    }
}

#[derive(PartialEq)]
enum Value {
    Color(Option<u32>),
    Flag(bool),
    Text(String),
    Colors(u32, u32, u32),
    Blend(Option<u8>),
    Scale(String),
    Piece(Option<[u16; 4]>),
    Url(Option<String>),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let hex = |c: u32| format!("{c:#08x}");
        match self {
            Value::Color(c) => write!(f, "{}", c.map_or("none".to_string(), hex)),
            Value::Flag(b) => write!(f, "{b}"),
            Value::Text(t) => write!(f, "{t:?}"),
            Value::Colors(fg, bg, sp) => write!(f, "{} {} {}", hex(*fg), hex(*bg), hex(*sp)),
            Value::Blend(b) => write!(f, "{}", b.map_or("none".to_string(), |b| b.to_string())),
            Value::Scale(s) => write!(f, "{s}"),
            Value::Piece(p) => write!(f, "{}", p.map_or("none".to_string(), |p| format!("{p:?}"))),
            Value::Url(u) => write!(
                f,
                "{}",
                u.as_ref().map_or("none".to_string(), |u| format!("{u:?}"))
            ),
        }
    }
}

impl Probe {
    /// The fields this probe names, with the values written in the probe.
    fn wanted(&self) -> Vec<(&'static str, Value)> {
        let colors = [
            ("foreground", &self.foreground),
            ("background", &self.background),
            ("special", &self.special),
        ];
        let flags = [
            ("bold", self.bold),
            ("italic", self.italic),
            ("underline", self.underline),
            ("undercurl", self.undercurl),
            ("strikethrough", self.strikethrough),
            ("reverse", self.reverse),
            ("dim", self.dim),
            ("conceal", self.conceal),
            ("overline", self.overline),
            ("image", self.image),
            ("mouse", self.mouse),
            ("mousemoveevent", self.mousemoveevent),
        ];
        let mut out = Vec::new();
        out.extend(
            colors
                .into_iter()
                .filter_map(|(field, c)| Some((field, Value::Color(c.as_ref()?.value())))),
        );
        out.extend(
            flags
                .into_iter()
                .filter_map(|(field, b)| Some((field, Value::Flag(b?)))),
        );
        out.extend(self.title.clone().map(|t| ("title", Value::Text(t))));
        out.extend(
            self.default_colors
                .map(|[fg, bg, sp]| ("default_colors", Value::Colors(fg, bg, sp))),
        );
        out.extend(
            self.cursor_shape
                .clone()
                .map(|s| ("cursor_shape", Value::Text(s))),
        );
        out.extend(
            self.cursor_blend
                .as_ref()
                .map(|b| ("cursor_blend", Value::Blend(b.value()))),
        );
        out.extend(
            self.scale
                .as_ref()
                .map(|s| ("scale", Value::Scale(s.text()))),
        );
        out.extend(
            self.piece
                .as_ref()
                .map(|p| ("piece", Value::Piece(p.value()))),
        );
        out.extend(
            self.url
                .as_ref()
                .map(|u| ("url", Value::Url((u != "none").then(|| u.clone())))),
        );
        out
    }

    /// The same field read back through the public API.
    fn observed(&self, field: &str, ui: &Ui) -> Value {
        let at = || {
            (
                self.row.expect("probe needs row"),
                self.col.expect("probe needs col"),
            )
        };
        let hl = || {
            let (row, col) = at();
            ui.hl(row, col)
        };
        match field {
            "foreground" => Value::Color(hl().foreground),
            "background" => Value::Color(hl().background),
            "special" => Value::Color(hl().special),
            "bold" => Value::Flag(hl().bold),
            "italic" => Value::Flag(hl().italic),
            "underline" => Value::Flag(hl().underline),
            "undercurl" => Value::Flag(hl().undercurl),
            "strikethrough" => Value::Flag(hl().strikethrough),
            "reverse" => Value::Flag(hl().reverse),
            "dim" => Value::Flag(hl().dim),
            "conceal" => Value::Flag(hl().conceal),
            "overline" => Value::Flag(hl().overline),
            "image" => Value::Flag(hl().image),
            "mouse" => Value::Flag(ui.mouse()),
            "mousemoveevent" => Value::Flag(ui.mousemoveevent()),
            "title" => Value::Text(ui.title().to_string()),
            "cursor_shape" => Value::Text(match ui.cursor_shape() {
                CursorShape::Block => "block".to_string(),
                CursorShape::Horizontal(n) => format!("horizontal {n}"),
                CursorShape::Vertical(n) => format!("vertical {n}"),
            }),
            "cursor_blend" => Value::Blend(ui.cursor_hl().map(|hl| hl.blend)),
            "scale" => Value::Scale(scale_text(hl().scale)),
            "piece" => {
                let (row, col) = at();
                Value::Piece(numbers(image::piece(ui.cell(row, col))))
            }
            "url" => Value::Url(hl().url.clone()),
            _ => {
                let (fg, bg, sp) = ui.default_colors();
                Value::Colors(fg, bg, sp)
            }
        }
    }
}

fn numbers(piece: Option<Piece>) -> Option<[u16; 4]> {
    piece.map(|p| [p.id, p.row, p.col, p.cols])
}

fn fields(values: impl Iterator<Item = (&'static str, Value)>) -> String {
    values
        .map(|(field, value)| format!("{field}={value}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn screen(ui: &Ui) -> String {
    let (cols, rows) = ui.size();
    let (row, col) = ui.cursor();
    let mut out = format!(
        "size {cols}x{rows}\ncursor {row} {col}\nmode {}\ncmdtype {}\nguifont {}\nlinespace {}\n--\n",
        ui.mode(),
        ui.cmdtype(),
        ui.guifont(),
        ui.linespace()
    );
    for r in 0..rows {
        out.push('|');
        for c in 0..cols {
            out.push_str(ui.cell(r, c));
        }
        out.push_str("|\n");
    }
    out
}

fn recorded(dir: &Path) -> Vec<Vec<u8>> {
    let mut steps = Vec::new();
    while let Ok(bytes) = fs::read(dir.join(format!("{:02}.msgpack", steps.len()))) {
        steps.push(bytes);
    }
    let name = dir.file_name().unwrap().to_string_lossy();
    assert!(
        !steps.is_empty(),
        "{name}: no recordings. Run python3 tools/golden/golden.py record {name}"
    );
    steps
}

fn scenario_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(golden().join("redraw"))
        .expect("golden/redraw")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("scenario.toml").is_file())
        .collect();
    dirs.sort();
    dirs
}

/// A fresh Ui handed every message of steps 0..=last, each step pushed to one Decoder in chunks
/// of `chunk` bytes.
fn replay(steps: &[Vec<u8>], last: usize, chunk: Option<usize>) -> Ui {
    let mut decoder = Decoder::new();
    let mut ui = Ui::new();
    let mut feed = |bytes: &[u8]| {
        decoder.push(bytes);
        for msg in decoder.messages() {
            ui.handle(&msg);
        }
        let len = decoder.messages().len();
        decoder.release(len);
    };
    for bytes in &steps[..=last] {
        match chunk {
            Some(n) => bytes.chunks(n).for_each(&mut feed),
            None => feed(bytes),
        }
    }
    ui
}

#[test]
fn redraw() {
    let mut cases = Vec::new();
    for dir in scenario_dirs() {
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let scenario: Scenario = load(&dir.join("scenario.toml"));
        let steps = Rc::new(recorded(&dir));
        let screens = (0..steps.len()).map(|step| {
            let path = dir.join(format!("{step:02}.screen"));
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        });
        for (step, expected) in screens.enumerate() {
            for (label, chunk) in [("1 byte", Some(1)), ("7 bytes", Some(7)), ("whole", None)] {
                let steps = steps.clone();
                cases.push(case(
                    format!("{name} {step:02} fed {label} at a time"),
                    expected.clone(),
                    move || screen(&replay(&steps, step, chunk)),
                ));
            }
        }
        for (i, probe) in scenario.probe.into_iter().enumerate() {
            assert!(
                probe.step < steps.len(),
                "{name}: probe {i} names step {} that was not recorded",
                probe.step
            );
            let steps = steps.clone();
            let expected = fields(probe.wanted().into_iter());
            cases.push(case(
                format!("{name} probe {i} at step {:02}", probe.step),
                expected,
                move || {
                    let ui = replay(&steps, probe.step, None);
                    fields(
                        probe
                            .wanted()
                            .into_iter()
                            .map(|(field, _)| (field, probe.observed(field, &ui))),
                    )
                },
            ));
        }
    }
    run("redraw", cases);
}

// ---------------------------------------------------------------- notification

fn notification_text(notification: Notification) -> String {
    match notification {
        Notification::Load { id, path } => format!("load {id} {path}"),
        Notification::Unload { id } => format!("unload {id}"),
    }
}

#[test]
fn notification() {
    let mut cases = Vec::new();
    for dir in scenario_dirs() {
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let scenario: Scenario = load(&dir.join("scenario.toml"));
        let steps = recorded(&dir);
        let mut expected = vec![Vec::new(); steps.len()];
        for (i, spec) in scenario.notification.into_iter().enumerate() {
            assert!(
                spec.step < steps.len(),
                "{name}: notification {i} names step {} that was not recorded",
                spec.step
            );
            expected[spec.step].extend(spec.expect);
        }
        for (step, (bytes, expected)) in steps.into_iter().zip(expected).enumerate() {
            cases.push(case(
                format!("{name} {step:02}"),
                expected.join("\n"),
                move || {
                    let read: Vec<String> = decoder(&bytes)
                        .messages()
                        .filter_map(|msg| image::notification(&msg))
                        .map(notification_text)
                        .collect();
                    read.join("\n")
                },
            ));
        }
    }
    run("notification", cases);
}

// ---------------------------------------------------------------- requests

const CELL: (f64, f64) = (7.0, 14.0);

fn read(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// A decoder that holds every message of `bytes`.
fn decoder(bytes: &[u8]) -> Decoder {
    let mut decoder = Decoder::new();
    decoder.push(bytes);
    decoder
}

fn request_ids(bytes: &[u8]) -> Vec<u32> {
    decoder(bytes)
        .messages()
        .filter_map(|message| match message {
            Message::Request { id, .. } => Some(id),
            _ => None,
        })
        .collect()
}

/// The channel number: the first element of the result of the response to `id`.
fn channel(replies: &[u8], id: u32) -> i64 {
    decoder(replies)
        .messages()
        .find_map(|message| match message {
            Message::Response {
                id: reply, result, ..
            } if reply == id => result.items()?.next()?.as_int(),
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!("no response to request {id} whose result starts with an integer")
        })
}

/// The messages decoded from `bytes`, one per line, then the bytes in hex, 16 to a line.
fn dump(bytes: &[u8]) -> String {
    let mut out: String = decoder(bytes)
        .messages()
        .map(|message| format!("{message:?}\n"))
        .collect();
    for (line, chunk) in bytes.chunks(16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
        out += &format!("{:04x}  {}\n", line * 16, hex.join(" "));
    }
    out
}

#[test]
fn requests() {
    let mut cases = Vec::new();
    for dir in scenario_dirs() {
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let scenario: Scenario = load(&dir.join("scenario.toml"));
        let sent = read(&dir.join("00.sent.msgpack"));
        let replies = read(&dir.join("00.msgpack"));
        let [cols, rows] = scenario.size;
        cases.push(case(format!("{name} 00"), dump(&sent), move || {
            let ids = request_ids(&sent);
            let [client_info, attach, api_info, hook] = ids[..] else {
                panic!("step 0 sent {} requests, not 4", ids.len());
            };
            let channel = channel(&replies, api_info);
            dump(
                &[
                    rpc::encode(
                        client_info,
                        &Request::SetClientInfo {
                            cell_width: CELL.0,
                            cell_height: CELL.1,
                            commit: Some("golden"),
                        },
                    ),
                    rpc::encode(attach, &Request::UiAttach { cols, rows }),
                    rpc::encode(api_info, &Request::GetApiInfo),
                    rpc::encode(hook, &Request::InstallCmdtypeHook { channel }),
                ]
                .concat(),
            )
        }));
        for (index, step) in scenario.step.iter().enumerate() {
            let Some(request) = step.request() else {
                continue;
            };
            let step = index + 1;
            let sent = read(&dir.join(format!("{step:02}.sent.msgpack")));
            cases.push(case(format!("{name} {step:02}"), dump(&sent), move || {
                let ids = request_ids(&sent);
                let [id] = ids[..] else {
                    panic!("step {step} sent {} requests, not 1", ids.len());
                };
                dump(&rpc::encode(id, &request))
            }));
        }
    }
    run("requests", cases);
}

// ---------------------------------------------------------------- keys and text

#[derive(Deserialize)]
struct KeysFile {
    key: Vec<KeyCase>,
    text: Vec<TextCase>,
}

#[derive(Deserialize)]
struct KeyCase {
    name: String,
    #[serde(flatten)]
    key: KeySpec,
    expect: Option<String>,
    #[serde(default)]
    expect_none: bool,
}

#[derive(Deserialize)]
struct TextCase {
    name: String,
    input: String,
    expect: String,
}

#[test]
fn keys() {
    let file: KeysFile = load(&golden().join("keys.toml"));
    let cases = file
        .key
        .into_iter()
        .map(|k| {
            assert!(
                k.expect.is_some() != k.expect_none,
                "{}: needs exactly one of expect and expect_none",
                k.name
            );
            let event = k.key.event();
            case(k.name, format!("{:?}", k.expect), move || {
                format!("{:?}", keys::encode(&event))
            })
        })
        .collect();
    run("keys", cases);
}

#[test]
fn text() {
    let file: KeysFile = load(&golden().join("keys.toml"));
    let cases = file
        .text
        .into_iter()
        .map(|t| {
            case(t.name, format!("{:?}", t.expect), move || {
                format!("{:?}", keys::escape_text(&t.input))
            })
        })
        .collect();
    run("text", cases);
}

// ---------------------------------------------------------------- route and input

#[derive(Deserialize)]
struct InputFile {
    route: Vec<RouteCase>,
    case: Vec<InputCase>,
}

#[derive(Deserialize)]
struct RouteCase {
    mode: String,
    #[serde(default)]
    cmdtype: String,
    mods: Vec<String>,
    expect: String,
}

#[derive(Deserialize)]
struct InputCase {
    name: String,
    step: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    mode: Option<String>,
    cmdtype: Option<String>,
    key: Option<KeySpec>,
    route: Option<String>,
    #[serde(default)]
    ime: Vec<Ime>,
    expect: Vec<EffectSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ime {
    insert_text: Option<String>,
    set_marked_text: Option<String>,
    selected: Option<usize>,
    selected_length: Option<usize>,
    unmark_text: Option<bool>,
    do_command: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EffectSpec {
    send_key: Option<String>,
    send_text: Option<String>,
    preedit: Option<String>,
    selected: Option<usize>,
    selected_length: Option<usize>,
    clear_preedit: Option<bool>,
    clear_preedit_at_flush: Option<bool>,
    discard_marked_text: Option<bool>,
}

impl EffectSpec {
    fn effect(&self) -> Effect {
        let named = [
            self.send_key.is_some(),
            self.send_text.is_some(),
            self.preedit.is_some(),
            self.clear_preedit.is_some(),
            self.clear_preedit_at_flush.is_some(),
            self.discard_marked_text.is_some(),
        ];
        assert_eq!(
            named.iter().filter(|n| **n).count(),
            1,
            "an expect element names exactly one effect"
        );
        match self {
            EffectSpec {
                send_key: Some(s), ..
            }
            | EffectSpec {
                send_text: Some(s), ..
            } => Effect::Send(s.clone()),
            EffectSpec {
                preedit: Some(text),
                selected: Some(start),
                selected_length,
                ..
            } => Effect::Preedit {
                text: text.clone(),
                selected_utf16: *start..start + selected_length.unwrap_or(0),
            },
            EffectSpec {
                clear_preedit: Some(true),
                ..
            } => Effect::ClearPreedit,
            EffectSpec {
                clear_preedit_at_flush: Some(true),
                ..
            } => Effect::ClearPreeditAtFlush,
            EffectSpec {
                discard_marked_text: Some(true),
                ..
            } => Effect::DiscardMarkedText,
            _ => panic!("preedit needs selected, and the other effects must be true"),
        }
    }
}

fn route_name(name: &str) -> Route {
    match name {
        "ime" => Route::Ime,
        "raw" => Route::Raw,
        _ => panic!("route must be \"ime\" or \"raw\", got {name:?}"),
    }
}

#[test]
fn route() {
    let file: InputFile = load(&golden().join("input.toml"));
    let cases = file
        .route
        .into_iter()
        .map(|r| {
            let name = format!("route {} {:?} [{}]", r.mode, r.cmdtype, r.mods.join(", "));
            let expected = format!("{:?}", route_name(&r.expect));
            let m = mods(&r.mods);
            case(name, expected, move || {
                format!("{:?}", input::route(&r.mode, &r.cmdtype, &m))
            })
        })
        .collect();
    run("route", cases);
}

/// One line per step: what was done, the route a key took, and the effects in order.
fn step_line(index: usize, step: &Step, route: Option<&Route>, effects: &[Effect]) -> String {
    let what = match (&step.mode, &step.cmdtype, &step.key) {
        (Some(mode), None, None) => format!("set_mode({mode:?})"),
        (None, Some(cmdtype), None) => format!("set_cmdtype({cmdtype:?})"),
        (None, None, Some(key)) => {
            format!(
                "key 0x{:02X} {:?} {:?} route {:?}",
                key.keycode,
                key.chars_ignoring_mods,
                key.mods,
                route.unwrap()
            )
        }
        _ => panic!("step {index} needs exactly one of mode, cmdtype and key"),
    };
    format!("step {index} {what} -> {effects:?}")
}

fn run_input(steps: &[Step]) -> String {
    let mut input = Input::new();
    let mut lines = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        if let Some(mode) = &step.mode {
            lines.push(step_line(index, step, None, &input.set_mode(mode)));
            continue;
        }
        if let Some(cmdtype) = &step.cmdtype {
            lines.push(step_line(index, step, None, &input.set_cmdtype(cmdtype)));
            continue;
        }
        let ev = step
            .key
            .as_ref()
            .map(KeySpec::event)
            .expect("step needs mode, cmdtype or key");
        let (route, effects) = match input.key_down(&ev) {
            KeyDown::Done(effects) => (Route::Raw, effects),
            KeyDown::AskIme => {
                let mut effects = Vec::new();
                for call in &step.ime {
                    match call {
                        Ime {
                            insert_text: Some(s),
                            ..
                        } => effects.extend(input.insert_text(s)),
                        Ime {
                            set_marked_text: Some(s),
                            selected: Some(n),
                            selected_length,
                            ..
                        } => effects.extend(input.set_marked_text(
                            s,
                            *n,
                            selected_length.unwrap_or(0),
                        )),
                        Ime {
                            unmark_text: Some(true),
                            ..
                        } => effects.extend(input.unmark_text()),
                        Ime {
                            do_command: Some(_),
                            ..
                        } => input.do_command(),
                        _ => panic!("step {index}: unknown ime call"),
                    }
                }
                effects.extend(input.finish_ime(&ev));
                (Route::Ime, effects)
            }
        };
        lines.push(step_line(index, step, Some(&route), &effects));
    }
    lines.join("\n")
}

#[test]
fn input() {
    let file: InputFile = load(&golden().join("input.toml"));
    let cases = file
        .case
        .into_iter()
        .map(|c| {
            let expected = c
                .step
                .iter()
                .enumerate()
                .map(|(index, step)| {
                    let effects: Vec<Effect> = step.expect.iter().map(EffectSpec::effect).collect();
                    let route = step.route.as_deref().map(route_name);
                    assert_eq!(
                        route.is_some(),
                        step.key.is_some(),
                        "{}: step {index} needs route exactly when it has key",
                        c.name
                    );
                    step_line(index, step, route.as_ref(), &effects)
                })
                .collect::<Vec<_>>()
                .join("\n");
            let steps = c.step;
            case(c.name, expected, move || run_input(&steps))
        })
        .collect();
    run("input", cases);
}

// ---------------------------------------------------------------- guifont and layout

#[derive(Deserialize)]
struct GuifontFile {
    case: Vec<GuifontCase>,
}

#[derive(Deserialize)]
struct GuifontCase {
    name: String,
    input: String,
    expect: Vec<FontExpect>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FontExpect {
    name: String,
    height: Option<f64>,
    width: Option<f64>,
}

#[test]
fn guifont() {
    let file: GuifontFile = load(&golden().join("guifont.toml"));
    let cases = file
        .case
        .into_iter()
        .map(|c| {
            let expected: Vec<FontSpec> = c
                .expect
                .into_iter()
                .map(|f| FontSpec {
                    name: f.name,
                    height: f.height,
                    width: f.width,
                })
                .collect();
            case(c.name, format!("{expected:?}"), move || {
                format!("{:?}", font::parse_guifont(&c.input))
            })
        })
        .collect();
    run("guifont", cases);
}

#[derive(Deserialize)]
struct LayoutFile {
    case: Vec<LayoutCase>,
}

#[derive(Deserialize)]
struct LayoutCase {
    name: String,
    window: (f64, f64),
    cell: (f64, f64),
    expect: (u16, u16),
}

#[test]
fn layout() {
    let file: LayoutFile = load(&golden().join("layout.toml"));
    let cases = file
        .case
        .into_iter()
        .map(|c| {
            case(c.name, format!("{:?}", c.expect), move || {
                format!("{:?}", font::grid_size(c.window, c.cell))
            })
        })
        .collect();
    run("layout", cases);
}

// ---------------------------------------------------------------- scale

#[derive(Deserialize)]
struct ScaleFile {
    case: Vec<ScaleCase>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScaleCase {
    name: String,
    #[serde(rename = "req")]
    _req: IgnoredAny,
    cell_width: u32,
    #[serde(default)]
    scales: BTreeMap<String, u16>,
    rows: Vec<String>,
    marks: Vec<String>,
    cursor: [u16; 2],
    roles: Vec<String>,
    #[serde(default)]
    run: Vec<RunSpec>,
    cursor_span: Option<CursorSpanSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunSpec {
    row: u16,
    col: u16,
    end: u16,
    percent: u16,
    reserved: bool,
    /// col, width, left, and right of each char.
    chars: Vec<[u32; 4]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CursorSpanSpec {
    run: usize,
    char: Option<usize>,
    left: u32,
    right: u32,
}

fn run_line(
    row: u16,
    col: u16,
    end: u16,
    percent: u16,
    reserved: bool,
    chars: &[[u32; 4]],
) -> String {
    format!(
        "run row {row} col {col} end {end} percent {percent} reserved {reserved} chars {chars:?}"
    )
}

fn cursor_line(span: Option<(usize, Option<usize>, u32, u32)>) -> String {
    match span {
        Some((run, char, left, right)) => {
            format!("cursor_span run {run} char {char:?} left {left} right {right}")
        }
        None => "cursor_span none".to_string(),
    }
}

impl ScaleCase {
    fn expected(&self) -> String {
        let mut lines = vec!["roles".to_string()];
        lines.extend(self.roles.iter().cloned());
        lines.extend(
            self.run
                .iter()
                .map(|r| run_line(r.row, r.col, r.end, r.percent, r.reserved, &r.chars)),
        );
        let span = self
            .cursor_span
            .as_ref()
            .map(|s| (s.run, s.char, s.left, s.right));
        lines.push(cursor_line(span));
        lines.join("\n")
    }
}

/// The Ui that a redraw leaves with `rows` and `marks` on the grid and the cursor at `cursor`:
/// each mark letter is one hl whose info names its group (testing.md 「scale.toml」).
fn marked_grid(
    rows: &[String],
    marks: &[String],
    scales: &BTreeMap<String, u16>,
    cursor: [u16; 2],
) -> Ui {
    let str = |s: &str| rpc::Value::Str(s.to_owned());
    let int = |n: i64| rpc::Value::Int(n);
    let mut letters: Vec<char> = marks.iter().flat_map(|m| m.chars()).collect();
    letters.sort_unstable();
    letters.dedup();
    letters.retain(|&letter| letter != '.');
    let id = |letter: char| match letter {
        '.' => 0,
        _ => 1 + letters.iter().position(|&l| l == letter).unwrap() as i64,
    };
    let group = |letter: char| match letter {
        'p' => "NeovimGuiScalePad".to_string(),
        _ => {
            let percent = scales
                .get(&letter.to_string())
                .unwrap_or_else(|| panic!("mark {letter:?} is neither p nor in scales"));
            format!("NeovimGuiScale{percent:03}")
        }
    };
    let mut events = Vec::new();
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            row.chars()
                .flat_map(|c| match c.width() {
                    Some(2) => vec![c.to_string(), String::new()],
                    _ => vec![c.to_string()],
                })
                .collect()
        })
        .collect();
    let cols = rows[0].len();
    events.push((
        "grid_resize",
        vec![int(1), int(cols as i64), int(rows.len() as i64)],
    ));
    for &letter in &letters {
        let info = rpc::Value::Array(vec![rpc::Value::Map(vec![
            (str("kind"), str("syntax")),
            (str("hi_name"), str(&group(letter))),
        ])]);
        let empty = rpc::Value::Map(vec![]);
        events.push((
            "hl_attr_define",
            vec![int(id(letter)), empty.clone(), empty, info],
        ));
    }
    for (r, (cells, marks)) in rows.iter().zip(marks).enumerate() {
        let marks: Vec<char> = marks.chars().collect();
        assert_eq!(
            cells.len(),
            cols,
            "row {r} has {} cells, not {cols}",
            cells.len()
        );
        assert_eq!(
            marks.len(),
            cols,
            "marks of row {r} have {} cells, not {cols}",
            marks.len()
        );
        let cells = cells
            .iter()
            .zip(marks)
            .map(|(text, mark)| rpc::Value::Array(vec![str(text), int(id(mark))]))
            .collect();
        let line = vec![
            int(1),
            int(r as i64),
            int(0),
            rpc::Value::Array(cells),
            rpc::Value::Bool(false),
        ];
        events.push(("grid_line", line));
    }
    let [row, col] = cursor;
    events.push((
        "grid_cursor_goto",
        vec![int(1), int(row.into()), int(col.into())],
    ));
    events.push(("flush", vec![]));
    let params = events
        .into_iter()
        .map(|(name, args)| rpc::Value::Array(vec![str(name), rpc::Value::Array(args)]))
        .collect();
    let redraw = rpc::Value::Array(vec![int(2), str("redraw"), rpc::Value::Array(params)]);
    let mut ui = Ui::new();
    for msg in decoder(&rpc::encode_value(&redraw)).messages() {
        ui.handle(&msg);
    }
    ui
}

/// The layout in the form `ScaleCase::expected` writes.
fn layout_text(ui: &Ui, cell_width: u32) -> String {
    let layout = scale::layout(ui, cell_width);
    let (cols, rows) = ui.size();
    let mut lines = vec!["roles".to_string()];
    for row in 0..rows {
        let roles = (0..cols).map(|col| match layout.role(row, col) {
            Role::Plain => '.',
            Role::Run => 'r',
            Role::Over => 'o',
        });
        lines.push(roles.collect());
    }
    for run in &layout.runs {
        let chars: Vec<[u32; 4]> = run
            .chars
            .iter()
            .map(|c| [c.col.into(), c.width.into(), c.left, c.right])
            .collect();
        lines.push(run_line(
            run.row,
            run.col,
            run.end,
            run.percent,
            run.reserved,
            &chars,
        ));
    }
    let span = layout.cursor.map(|s| (s.run, s.char, s.left, s.right));
    lines.push(cursor_line(span));
    lines.join("\n")
}

#[test]
fn scale() {
    let file: ScaleFile = load(&golden().join("scale.toml"));
    let cases = file
        .case
        .into_iter()
        .map(|c| {
            let expected = c.expected();
            case(c.name.clone(), expected, move || {
                let ui = marked_grid(&c.rows, &c.marks, &c.scales, c.cursor);
                layout_text(&ui, c.cell_width)
            })
        })
        .collect();
    run("scale", cases);
}

// ---------------------------------------------------------------- image

#[derive(Deserialize)]
struct ImageFile {
    case: Vec<ImageCase>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageCase {
    name: String,
    #[serde(rename = "req")]
    _req: IgnoredAny,
    text: String,
    expect: OrNone<[u16; 4]>,
}

#[test]
fn image() {
    let file: ImageFile = load(&golden().join("image.toml"));
    let cases = file
        .case
        .into_iter()
        .map(|c| {
            let expected = Value::Piece(c.expect.value()).to_string();
            case(c.name, expected, move || {
                Value::Piece(numbers(image::piece(&c.text))).to_string()
            })
        })
        .collect();
    run("image", cases);
}

// ---------------------------------------------------------------- mouse

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MouseFile {
    cell: Vec<CellCase>,
    pointer: Vec<PointerCase>,
    scroll: Vec<ScrollCase>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CellCase {
    name: String,
    #[serde(rename = "req")]
    _req: IgnoredAny,
    cell_size: [u32; 2],
    #[serde(default)]
    scales: BTreeMap<String, u16>,
    rows: Vec<String>,
    marks: Vec<String>,
    points: Vec<PointSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PointSpec {
    at: [i64; 2],
    expect: [u16; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PointerCase {
    name: String,
    #[serde(rename = "req")]
    _req: IgnoredAny,
    calls: Vec<PointerCall>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PointerCall {
    call: String,
    cell: [u16; 2],
    #[serde(default)]
    mouse: bool,
    #[serde(default)]
    mousemoveevent: bool,
    expect: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScrollCase {
    name: String,
    #[serde(rename = "req")]
    _req: IgnoredAny,
    events: Vec<ScrollSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScrollSpec {
    #[serde(default)]
    dx: f64,
    #[serde(default)]
    dy: f64,
    #[serde(default)]
    precise: bool,
    #[serde(default)]
    began: bool,
    expect: String,
}

const BUTTONS: [(&str, Button); 5] = [
    ("left", Button::Left),
    ("right", Button::Right),
    ("middle", Button::Middle),
    ("x1", Button::X1),
    ("x2", Button::X2),
];

fn button(name: &str) -> Button {
    let found = BUTTONS.iter().find(|(n, _)| *n == name);
    found.unwrap_or_else(|| panic!("unknown button {name:?}")).1
}

fn button_name(button: Button) -> &'static str {
    BUTTONS.iter().find(|(_, b)| *b == button).unwrap().0
}

fn wheel_name(wheel: Wheel) -> &'static str {
    match wheel {
        Wheel::Up => "up",
        Wheel::Down => "down",
        Wheel::Left => "left",
        Wheel::Right => "right",
    }
}

/// An event in the form that a `[[pointer]]` call writes it (testing.md 「mouse.toml」).
fn pointer_text(event: Option<Event>) -> String {
    match event {
        None => "none".to_string(),
        Some(Event::Press(b)) => format!("press {}", button_name(b)),
        Some(Event::Drag(b)) => format!("drag {}", button_name(b)),
        Some(Event::Release(b)) => format!("release {}", button_name(b)),
        Some(Event::Move) => "move".to_string(),
        Some(Event::Wheel(w)) => format!("wheel {}", wheel_name(w)),
    }
}

fn wheel_text(wheel: Option<(Wheel, u32)>) -> String {
    wheel.map_or("none".to_string(), |(w, n)| {
        format!("{} {n}", wheel_name(w))
    })
}

fn call_line(call: &PointerCall, got: &str) -> String {
    format!("{} {:?} -> {got}", call.call, call.cell)
}

fn scroll_line(spec: &ScrollSpec, got: &str) -> String {
    let ScrollSpec {
        dx,
        dy,
        precise,
        began,
        ..
    } = spec;
    format!("dx {dx} dy {dy} precise {precise} began {began} -> {got}")
}

#[test]
fn mouse() {
    let file: MouseFile = load(&golden().join("mouse.toml"));
    let mut cases = Vec::new();
    for c in file.cell {
        let line = |at: [i64; 2], cell: [u16; 2]| format!("at {at:?} -> {cell:?}");
        let expected: Vec<String> = c.points.iter().map(|p| line(p.at, p.expect)).collect();
        cases.push(case(c.name.clone(), expected.join("\n"), move || {
            let ui = marked_grid(&c.rows, &c.marks, &c.scales, [0, 0]);
            let [width, height] = c.cell_size;
            let layout = scale::layout(&ui, width);
            let lines: Vec<String> = c
                .points
                .iter()
                .map(|p| {
                    let [x, y] = p.at;
                    let (row, col) = mouse::cell(&layout, ui.size(), (width, height), x, y);
                    line(p.at, [row, col])
                })
                .collect();
            lines.join("\n")
        }));
    }
    for c in file.pointer {
        let expected: Vec<String> = c.calls.iter().map(|k| call_line(k, &k.expect)).collect();
        cases.push(case(c.name.clone(), expected.join("\n"), move || {
            let mut pointer = Pointer::new();
            let lines: Vec<String> = c
                .calls
                .iter()
                .map(|k| {
                    let cell = (k.cell[0], k.cell[1]);
                    let event = match k.call.split_once(' ') {
                        Some(("press", b)) => Event::Press(button(b)),
                        Some(("drag", b)) => Event::Drag(button(b)),
                        Some(("release", b)) => Event::Release(button(b)),
                        None if k.call == "moved" => Event::Move,
                        _ => panic!("unknown call {:?}", k.call),
                    };
                    let sent = pointer.sends(event, cell, k.mouse, k.mousemoveevent);
                    call_line(k, &pointer_text(sent.then_some(event)))
                })
                .collect();
            lines.join("\n")
        }));
    }
    for c in file.scroll {
        let expected: Vec<String> = c.events.iter().map(|e| scroll_line(e, &e.expect)).collect();
        cases.push(case(c.name.clone(), expected.join("\n"), move || {
            let mut scroll = Scroll::new();
            let lines: Vec<String> = c
                .events
                .iter()
                .map(|e| {
                    let got = scroll.wheel(e.dx, e.dy, e.precise, e.began);
                    scroll_line(e, &wheel_text(got))
                })
                .collect();
            lines.join("\n")
        }));
    }
    run("mouse", cases);
}
