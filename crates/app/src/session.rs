use neovim_gui_core::input::{Effect, Input};
use neovim_gui_core::rpc::{Decoder, Message, Request, Value};
use neovim_gui_core::ui::{Ui, flushes};

use crate::nvim::Nvim;

pub struct Session {
    pub nvim: Nvim,
    decoder: Decoder,
    unhandled: Vec<Message>,
    pub ui: Ui,
    /// Routes keys by the mode and cmdline type that `ui` holds after each message.
    pub input: Input,
    /// The msgid of `GetApiInfo` until its response arrives.
    api_info: Option<u32>,
    /// The msgid of the last `UiAttach` or `TryResize` until its response arrives (spec.md
    /// 「描く flush」).
    resize: Option<u32>,
    /// Whether the last redraw notification ended with flush, so `ui` holds no half batch.
    at_flush: bool,
}

impl Session {
    /// Sends `UiAttach` and `GetApiInfo` (spec.md 「起動の順序」 step 2).
    pub fn start(mut nvim: Nvim, (cols, rows): (u16, u16)) -> Session {
        let resize = Some(nvim.send(&Request::UiAttach { cols, rows }));
        let api_info = Some(nvim.send(&Request::GetApiInfo));
        Session {
            nvim,
            decoder: Decoder::new(),
            unhandled: Vec::new(),
            ui: Ui::new(),
            input: Input::new(),
            api_info,
            resize,
            at_flush: false,
        }
    }

    pub fn resize(&mut self, (cols, rows): (u16, u16)) {
        self.resize = Some(self.nvim.send(&Request::TryResize { cols, rows }));
    }

    /// True until nvim answers the last `UiAttach` or `TryResize`.
    pub fn resizing(&self) -> bool {
        self.resize.is_some()
    }

    pub fn at_flush(&self) -> bool {
        self.at_flush
    }

    /// Whether nvim has answered `GetApiInfo`, which shows that nvim started (spec.md
    /// 「起動できないとき」).
    pub fn answered(&self) -> bool {
        self.api_info.is_none()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.decoder.push(bytes);
    }

    /// Handles the decoded messages in order up to the last one that flushes, and returns true
    /// then, so the caller draws the state as of that flush (R2.2, spec.md 「スレッド」). Returns
    /// false after handling every message when none of them flushes. Input's effects from the
    /// mode and cmdline type go to `effects`, for the caller to run.
    pub fn until_last_flush(&mut self, effects: &mut Vec<Effect>) -> bool {
        self.unhandled.extend(self.decoder.by_ref());
        let last = self.unhandled.iter().rposition(flushes);
        let upto = last.map_or(self.unhandled.len(), |i| i + 1);
        let msgs: Vec<Message> = self.unhandled.drain(..upto).collect();
        for msg in msgs {
            self.handle(msg, effects);
        }
        last.is_some()
    }

    fn handle(&mut self, msg: Message, effects: &mut Vec<Effect>) {
        match msg {
            Message::Response { id, result, .. } if Some(id) == self.api_info => {
                self.api_info = None;
                if let Value::Array(info) = result
                    && let Some(&Value::Int(channel)) = info.first()
                {
                    self.nvim.send(&Request::InstallCmdtypeHook { channel });
                }
            }
            Message::Response { id, .. } if Some(id) == self.resize => self.resize = None,
            msg => {
                let flushed = self.ui.handle(&msg);
                if matches!(&msg, Message::Notification { method, .. } if method == "redraw") {
                    self.at_flush = flushed;
                }
                // spec.md 「スレッド」 step 4.
                effects.extend(self.input.set_mode(self.ui.mode()));
                effects.extend(self.input.set_cmdtype(self.ui.cmdtype()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use neovim_gui_core::input::KeyDown;
    use neovim_gui_core::keys::{KeyEvent, Mods};

    use super::*;
    use crate::nvim::{self, Output};

    const WAIT: Duration = Duration::from_secs(10);

    /// Drops the Session, and with it the Nvim, when a check panics, so nvim never outlives a
    /// failing test.
    struct Harness {
        session: Session,
        output: Receiver<Output>,
    }

    impl Harness {
        fn start(size: (u16, u16)) -> Harness {
            let (tx, output) = mpsc::channel();
            let args = ["--clean", "-n", "-i", "NONE"].map(OsString::from);
            let nvim = nvim::spawn(&args, Path::new(env!("CARGO_MANIFEST_DIR")), move |out| {
                let _ = tx.send(out);
            })
            .expect("spawn nvim through $SHELL -lc");
            Harness {
                session: Session::start(nvim, size),
                output,
            }
        }

        fn send(&mut self, request: Request) {
            self.session.nvim.send(&request);
        }

        fn next_flush(&mut self, what: &str, deadline: Instant) -> &Ui {
            let mut effects = Vec::new();
            while !self.session.until_last_flush(&mut effects) {
                match self.recv(what, deadline) {
                    Output::Bytes(bytes) => self.session.push(&bytes),
                    Output::Exited(_) => panic!("nvim exited while waiting for {what}"),
                }
            }
            assert_eq!(effects, [], "Input has no preedit to discard");
            &self.session.ui
        }

        /// What Input does with an unmodified `j` in the mode that the last message left.
        fn j(&mut self) -> KeyDown {
            let mods = Mods {
                shift: false,
                ctrl: false,
                alt: false,
                cmd: false,
            };
            self.session.input.key_down(&KeyEvent {
                keycode: 0x26,
                chars: "j".to_owned(),
                chars_ignoring_mods: "j".to_owned(),
                mods,
            })
        }

        fn flush_until(&mut self, what: &str, done: impl Fn(&Ui) -> bool) {
            let deadline = Instant::now() + WAIT;
            while !done(self.next_flush(what, deadline)) {}
        }

        fn recv(&self, what: &str, deadline: Instant) -> Output {
            let left = deadline.saturating_duration_since(Instant::now());
            self.output
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no {what} within {WAIT:?}"))
        }
    }

    fn row(ui: &Ui, row: u16) -> String {
        (0..ui.size().0).map(|col| ui.cell(row, col)).collect()
    }

    #[test]
    fn drives_a_real_nvim_through_the_login_shell() {
        let mut h = Harness::start((40, 8));

        let ui = h.next_flush("the first flush", Instant::now() + WAIT);
        assert_eq!(ui.size(), (40, 8));
        assert!(row(ui, 1).starts_with('~'), "row 1: {:?}", row(ui, 1));

        // Input follows the mode and the cmdline type that each message leaves (spec.md
        // 「スレッド」 step 4).
        h.send(Request::Input("i".to_owned()));
        h.flush_until("insert mode", |ui| ui.mode() == "insert");
        assert_eq!(h.j(), KeyDown::AskIme);
        h.send(Request::Input("hello<Esc>".to_owned()));
        h.flush_until("hello in normal mode", |ui| {
            row(ui, 0).starts_with("hello") && ui.mode() == "normal"
        });
        assert_eq!(h.j(), KeyDown::Done(vec![Effect::Send("j".to_owned())]));

        h.send(Request::Input(":".to_owned()));
        h.flush_until("cmdtype :", |ui| ui.cmdtype() == ":");
        assert_eq!(h.j(), KeyDown::Done(vec![Effect::Send("j".to_owned())]));
        h.send(Request::Input("<Esc>/".to_owned()));
        h.flush_until("cmdtype /", |ui| ui.cmdtype() == "/");
        assert_eq!(h.j(), KeyDown::AskIme);
        h.send(Request::Input("<Esc>".to_owned()));

        // D15: nvim clamps 1x1 to 12x3, and a flush after its answer shows that size.
        h.session.resize((1, 1));
        assert!(h.session.resizing());
        let deadline = Instant::now() + WAIT;
        while h.session.resizing() {
            h.next_flush("a flush after the TryResize response", deadline);
        }
        assert!(h.session.at_flush());
        assert_eq!(h.session.ui.size(), (12, 3));

        h.send(Request::Command("qa!".to_owned()));
        let deadline = Instant::now() + WAIT;
        while !matches!(h.recv("Exited after qa!", deadline), Output::Exited(_)) {}
        assert_eq!(
            h.output.recv_timeout(Duration::from_secs(1)).err(),
            Some(RecvTimeoutError::Disconnected),
            "nothing follows Exited"
        );
    }
}
