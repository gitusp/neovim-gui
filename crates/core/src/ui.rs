#![allow(unused_variables)]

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
