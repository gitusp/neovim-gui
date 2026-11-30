use neovim_gui_core::rpc::{Decoder, Message, Request, Value};
use neovim_gui_core::ui::Ui;

use crate::nvim::Nvim;

pub struct Session {
    pub nvim: Nvim,
    decoder: Decoder,
    pub ui: Ui,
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
            ui: Ui::new(),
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

    pub fn push(&mut self, bytes: &[u8]) {
        self.decoder.push(bytes);
    }

    /// Handles decoded messages in order until one flushes, and returns true then, so the caller
    /// sees the state as of that flush (R2.2). Returns false once the decoder runs dry.
    pub fn until_flush(&mut self) -> bool {
        for msg in self.decoder.by_ref() {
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
                    // Step 4 passes ui.mode() and ui.cmdtype() to Input here and runs its
                    // effects (spec.md 「スレッド」 step 4).
                    if flushed {
                        return true;
                    }
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};
    use std::time::{Duration, Instant};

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
            let args = ["--clean", "-n", "-i", "NONE"].map(String::from);
            let nvim = nvim::spawn(&args, move |out| {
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
            while !self.session.until_flush() {
                match self.recv(what, deadline) {
                    Output::Bytes(bytes) => self.session.push(&bytes),
                    Output::Exited => panic!("nvim exited while waiting for {what}"),
                }
            }
            &self.session.ui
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

        h.send(Request::Input("ihello<Esc>".to_owned()));
        h.flush_until("hello in normal mode", |ui| {
            row(ui, 0).starts_with("hello") && ui.mode() == "normal"
        });

        h.send(Request::Input(":".to_owned()));
        h.flush_until("cmdtype :", |ui| ui.cmdtype() == ":");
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
        while !matches!(h.recv("Exited after qa!", deadline), Output::Exited) {}
    }
}
