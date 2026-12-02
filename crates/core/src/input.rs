use crate::keys::{self, KeyEvent, Mods};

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
    ClearPreeditAtFlush,
    DiscardMarkedText,
}

#[derive(Debug, Clone, PartialEq)]
pub enum KeyDown {
    Done(Vec<Effect>),
    AskIme,
}

/// kVK_Escape.
const ESCAPE: u16 = 0x35;

const NO_MODS: Mods = Mods {
    shift: false,
    ctrl: false,
    alt: false,
    cmd: false,
};

pub fn route(mode: &str, cmdtype: &str, mods: &Mods) -> Route {
    if mods.alt || mods.cmd {
        return Route::Raw;
    }
    match mode {
        "insert" | "showmatch" | "terminal" => Route::Ime,
        "cmdline_normal" | "cmdline_insert" | "cmdline_replace" => match cmdtype {
            "/" | "?" | "@" => Route::Ime,
            _ => Route::Raw,
        },
        _ => Route::Raw,
    }
}

enum Disposition {
    Untouched,
    Acted,
    Continue,
}

pub struct Input {
    mode: String,
    cmdtype: String,
    preedit: bool,
    disposition: Disposition,
}

impl Default for Input {
    fn default() -> Input {
        Input::new()
    }
}

impl Input {
    pub fn new() -> Input {
        Input {
            mode: "normal".to_string(),
            cmdtype: String::new(),
            preedit: false,
            disposition: Disposition::Untouched,
        }
    }

    pub fn set_mode(&mut self, mode: &str) -> Vec<Effect> {
        self.reroute(|input| mode.clone_into(&mut input.mode))
    }

    pub fn set_cmdtype(&mut self, cmdtype: &str) -> Vec<Effect> {
        self.reroute(|input| cmdtype.clone_into(&mut input.cmdtype))
    }

    fn reroute(&mut self, update: impl FnOnce(&mut Input)) -> Vec<Effect> {
        let before = route(&self.mode, &self.cmdtype, &NO_MODS);
        update(self);
        let after = route(&self.mode, &self.cmdtype, &NO_MODS);
        if before == Route::Ime && after == Route::Raw && self.preedit {
            self.preedit = false;
            // nvim flushes after it changes the mode or the cmdline type, so the preedit stays on
            // screen until then (D36).
            return vec![Effect::DiscardMarkedText, Effect::ClearPreeditAtFlush];
        }
        Vec::new()
    }

    pub fn key_down(&mut self, ev: &KeyEvent) -> KeyDown {
        let route = match route(&self.mode, &self.cmdtype, &ev.mods) {
            // The ESC that macSKK commits with insertText never reaches the view, so an Esc with
            // no preedit to cancel skips the IME (D22).
            Route::Ime if ev.keycode == ESCAPE && !self.preedit => Route::Raw,
            route => route,
        };
        match route {
            Route::Raw => KeyDown::Done(send_key(ev)),
            Route::Ime => {
                self.disposition = Disposition::Untouched;
                KeyDown::AskIme
            }
        }
    }

    pub fn insert_text(&mut self, s: &str) -> Vec<Effect> {
        self.disposition = Disposition::Acted;
        if s.is_empty() {
            return self.clear_preedit();
        }
        // s reaches the grid at nvim's next flush, so the preedit stays on screen until then (D24).
        let mut effects = Vec::new();
        if std::mem::take(&mut self.preedit) {
            effects.push(Effect::ClearPreeditAtFlush);
        }
        effects.push(Effect::Send(keys::escape_text(s)));
        effects
    }

    pub fn set_marked_text(
        &mut self,
        s: &str,
        selected_location_utf16: usize,
        selected_length_utf16: usize,
    ) -> Vec<Effect> {
        self.disposition = Disposition::Acted;
        let text = strip_control(s);
        if text.is_empty() {
            return self.clear_preedit();
        }
        self.preedit = true;
        // The cursor ends the selection, so it follows a converted word instead of starting it (D23).
        let end = selected_location_utf16.saturating_add(selected_length_utf16);
        let head: Vec<u16> = s.encode_utf16().take(end).collect();
        let cursor_utf16 = strip_control(&String::from_utf16_lossy(&head))
            .encode_utf16()
            .count();
        vec![Effect::Preedit { text, cursor_utf16 }]
    }

    pub fn unmark_text(&mut self) -> Vec<Effect> {
        self.disposition = Disposition::Acted;
        self.clear_preedit()
    }

    pub fn do_command(&mut self) {
        self.disposition = Disposition::Continue;
    }

    pub fn finish_ime(&mut self, ev: &KeyEvent) -> Vec<Effect> {
        match self.disposition {
            Disposition::Continue => send_key(ev),
            Disposition::Untouched | Disposition::Acted => Vec::new(),
        }
    }

    fn clear_preedit(&mut self) -> Vec<Effect> {
        if !std::mem::take(&mut self.preedit) {
            return Vec::new();
        }
        vec![Effect::ClearPreedit]
    }
}

fn send_key(ev: &KeyEvent) -> Vec<Effect> {
    keys::encode(ev).map(Effect::Send).into_iter().collect()
}

fn strip_control(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}
