#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub cmd: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyEvent {
    pub keycode: u16,
    pub chars: String,
    pub chars_ignoring_mods: String,
    pub mods: Mods,
}

const SPECIAL_KEYS: &[(u16, &str)] = &[
    (0x24, "CR"),
    (0x4C, "CR"),
    (0x30, "Tab"),
    (0x31, "Space"),
    (0x33, "BS"),
    (0x35, "Esc"),
    (0x75, "Del"),
    (0x72, "Help"),
    (0x7B, "Left"),
    (0x7C, "Right"),
    (0x7D, "Down"),
    (0x7E, "Up"),
    (0x73, "Home"),
    (0x77, "End"),
    (0x74, "PageUp"),
    (0x79, "PageDown"),
    (0x7A, "F1"),
    (0x78, "F2"),
    (0x63, "F3"),
    (0x76, "F4"),
    (0x60, "F5"),
    (0x61, "F6"),
    (0x62, "F7"),
    (0x64, "F8"),
    (0x65, "F9"),
    (0x6D, "F10"),
    (0x67, "F11"),
    (0x6F, "F12"),
    (0x69, "F13"),
    (0x6B, "F14"),
    (0x71, "F15"),
    (0x6A, "F16"),
    (0x40, "F17"),
    (0x4F, "F18"),
    (0x50, "F19"),
    (0x5A, "F20"),
];

pub fn encode(ev: &KeyEvent) -> Option<String> {
    let m = &ev.mods;
    if let Some(&(_, name)) = SPECIAL_KEYS.iter().find(|(code, _)| *code == ev.keycode) {
        return Some(notation(m, m.shift, name));
    }
    if !(m.ctrl || m.alt || m.cmd) {
        let chars = printable(&ev.chars)?;
        return Some(match name(chars) {
            Some(name) => format!("<{name}>"),
            None => escape_text(chars),
        });
    }
    let base = printable(&ev.chars_ignoring_mods)?;
    if m.ctrl
        && let [letter] = base.as_bytes()
        && letter.is_ascii_alphabetic()
    {
        return Some(notation(m, m.shift, &base.to_ascii_uppercase()));
    }
    Some(notation(m, false, name(base).unwrap_or(base)))
}

fn name(s: &str) -> Option<&'static str> {
    match s {
        "<" => Some("lt"),
        "\\" => Some("Bslash"),
        "|" => Some("Bar"),
        _ => None,
    }
}

fn printable(s: &str) -> Option<&str> {
    let unconvertible = |c: char| c.is_control() || ('\u{F700}'..='\u{F8FF}').contains(&c);
    (!s.is_empty() && !s.chars().any(unconvertible)).then_some(s)
}

fn notation(m: &Mods, shift: bool, name: &str) -> String {
    let prefix = prefix(&Mods { shift, ..m.clone() });
    format!("<{prefix}{name}>")
}

/// The modifiers as nvim writes them in a key, `M-C-S-D-` in that order (spec.md 「生のキーの記法」,
/// 「修飾キー」).
pub(crate) fn prefix(m: &Mods) -> String {
    [
        (m.alt, "M-"),
        (m.ctrl, "C-"),
        (m.shift, "S-"),
        (m.cmd, "D-"),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, p)| *p)
    .collect()
}

pub fn escape_text(s: &str) -> String {
    s.replace('<', "<lt>")
}
