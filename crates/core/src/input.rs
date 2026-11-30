#![allow(unused_variables)]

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
