#![allow(unused_variables)]

pub mod ui {
    pub const CMDTYPE_HOOK_LUA: &str = include_str!("cmdtype_hook.lua");

    #[derive(Debug, Clone, PartialEq)]
    pub struct HlAttr {
        pub foreground: Option<u32>,
        pub background: Option<u32>,
        pub special: Option<u32>,
        pub bold: bool,
        pub italic: bool,
        pub underline: bool,
        pub undercurl: bool,
        pub strikethrough: bool,
        pub reverse: bool,
    }

    pub struct Ui {
        _private: (),
    }

    impl Ui {
        pub fn new() -> Ui {
            todo!()
        }

        pub fn feed(&mut self, bytes: &[u8]) {
            todo!()
        }

        pub fn size(&self) -> (u16, u16) {
            todo!()
        }

        pub fn cell(&self, row: u16, col: u16) -> &str {
            todo!()
        }

        pub fn hl(&self, row: u16, col: u16) -> &HlAttr {
            todo!()
        }

        pub fn default_colors(&self) -> (u32, u32, u32) {
            todo!()
        }

        pub fn cursor(&self) -> (u16, u16) {
            todo!()
        }

        pub fn mode(&self) -> &str {
            todo!()
        }

        pub fn cmdtype(&self) -> &str {
            todo!()
        }

        pub fn guifont(&self) -> &str {
            todo!()
        }

        pub fn linespace(&self) -> i64 {
            todo!()
        }

        pub fn title(&self) -> &str {
            todo!()
        }
    }
}

pub mod keys {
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
}

pub mod input {
    use crate::keys::{KeyEvent, Mods};

    #[derive(Debug, Clone, PartialEq)]
    pub enum Route {
        Ime,
        Raw,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub enum Effect {
        Send(String),
        Preedit { text: String, cursor_utf16: usize },
        ClearPreedit,
        DiscardMarkedText,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub enum KeyDown {
        Done(Vec<Effect>),
        AskIme,
    }

    pub fn route(mode: &str, cmdtype: &str, mods: &Mods) -> Route {
        todo!()
    }

    pub struct Input {
        _private: (),
    }

    impl Input {
        pub fn new() -> Input {
            todo!()
        }

        pub fn set_mode(&mut self, mode: &str) -> Vec<Effect> {
            todo!()
        }

        pub fn set_cmdtype(&mut self, cmdtype: &str) -> Vec<Effect> {
            todo!()
        }

        pub fn key_down(&mut self, ev: &KeyEvent) -> KeyDown {
            todo!()
        }

        pub fn insert_text(&mut self, s: &str) -> Vec<Effect> {
            todo!()
        }

        pub fn set_marked_text(&mut self, s: &str, selected_location_utf16: usize) -> Vec<Effect> {
            todo!()
        }

        pub fn unmark_text(&mut self) -> Vec<Effect> {
            todo!()
        }

        pub fn do_command(&mut self, selector: &str) {
            todo!()
        }

        pub fn finish_ime(&mut self, ev: &KeyEvent) -> Vec<Effect> {
            todo!()
        }
    }
}

pub mod font {
    #[derive(Debug, Clone, PartialEq)]
    pub struct FontSpec {
        pub name: String,
        pub height: Option<f64>,
        pub width: Option<f64>,
    }

    pub fn parse_guifont(s: &str) -> Vec<FontSpec> {
        todo!()
    }

    pub fn grid_size(window: (f64, f64), cell: (f64, f64)) -> (u16, u16) {
        todo!()
    }
}
