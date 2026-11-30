#![allow(unused_variables)]

#[derive(Debug, Clone, PartialEq)]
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

pub fn encode(ev: &KeyEvent) -> Option<String> {
    todo!()
}

pub fn escape_text(s: &str) -> String {
    todo!()
}
