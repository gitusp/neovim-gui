use std::mem;

use neovim_gui_core::image;
use neovim_gui_core::input::{Effect, Input};
use neovim_gui_core::keys::Mods;
use neovim_gui_core::mouse::{Button, Event, Pointer, Scroll};
use neovim_gui_core::rpc::{Decoder, Message, Request};
use neovim_gui_core::ui::{Ui, flushes};

use crate::image::{Images, Loaded, Loader};
use crate::nvim::Nvim;

/// The commit that built the .app. `tools/bundle.py` gives it to cargo, and `cargo build` alone
/// leaves it out (spec.md 「GUI のビルド」).
const COMMIT: Option<&str> = option_env!("NEOVIM_GUI_COMMIT");

/// What a button did: AppKit's `…Down:`, `…Dragged:`, or `…Up:` (spec.md 「ボタン」).
#[derive(Clone, Copy)]
pub enum Action {
    Press,
    Drag,
    Release,
}

pub struct Session {
    pub nvim: Nvim,
    decoder: Decoder,
    pub ui: Ui,
    /// Routes keys by the mode and cmdline type that `ui` holds after each message.
    pub input: Input,
    /// The msgid of `GetApiInfo` until its response arrives.
    api_info: Option<u32>,
    /// The msgid of the last `UiAttach` or `TryResize` until its response arrives (spec.md
    /// 「描く flush」).
    resize: Option<u32>,
    /// The size in the last `UiAttach` or `TryResize`, which the window and the font give.
    window: (u16, u16),
    /// Whether `follow_window` may send `window` again. It may once after each `UiAttach`,
    /// `TryResize` of a new window size, `Input`, `Mouse`, `Drop` and `SetFocus(true)` (spec.md
    /// R6.5, D30).
    may_resend: bool,
    flushed_size: Option<(u16, u16)>,
    /// Whether the last redraw notification ended with flush, so `ui` holds no half batch.
    at_flush: bool,
    sent_cell_points: (f64, f64),
    pub images: Images,
    pointer: Pointer,
    scroll: Scroll,
}

impl Session {
    /// Sends `SetClientInfo`, `UiAttach` and `GetApiInfo` (spec.md 「起動の順序」 step 2).
    pub fn start(
        mut nvim: Nvim,
        loader: Loader,
        (cols, rows): (u16, u16),
        cell: (f64, f64),
    ) -> Session {
        send_cell(&mut nvim, cell);
        let resize = Some(nvim.send(&Request::UiAttach { cols, rows }));
        let api_info = Some(nvim.send(&Request::GetApiInfo));
        Session {
            nvim,
            decoder: Decoder::new(),
            ui: Ui::new(),
            input: Input::new(),
            api_info,
            resize,
            window: (cols, rows),
            may_resend: true,
            flushed_size: None,
            at_flush: false,
            sent_cell_points: cell,
            images: Images::new(loader),
            pointer: Pointer::new(),
            scroll: Scroll::new(),
        }
    }

    pub fn loaded(&mut self, loaded: Loaded) {
        if let Some(reply) = self.images.loaded(loaded) {
            self.nvim.send(&reply);
        }
    }

    /// Sends `TryResize` when the window and the font give a new grid size (R6.1, R5.3), then
    /// `SetClientInfo` when the cell's size in points changes (R10.2). A plugin that places its
    /// images again on that `ChanInfo` then sees nvim at the new grid size (spec.md
    /// 「セルの大きさ」).
    pub fn fit(&mut self, window: (u16, u16), cell: (f64, f64)) {
        if window != self.window {
            self.window = window;
            self.may_resend = true;
            self.send_window();
        }
        if cell != self.sent_cell_points {
            self.sent_cell_points = cell;
            send_cell(&mut self.nvim, cell);
        }
    }

    /// Sends the keys and the text that `input` gives (spec.md 「キーイベントの受け方」). Each send
    /// lets `follow_window` send the window's size once more, so every command that the person
    /// types gets the window's size sent again (R6.5, D30).
    pub fn send_keys(&mut self, keys: String) {
        self.may_resend = true;
        self.nvim.send(&Request::Input(keys));
    }

    /// Sends the paths of the files dropped on the window (R8.5). A drop is the person's action,
    /// as a key is, so it also lets `follow_window` send the window's size once more (R6.5).
    pub fn send_dropped(&mut self, paths: Vec<String>) {
        self.may_resend = true;
        self.nvim.send(&Request::Drop(paths));
    }

    /// Sends what `Pointer` makes of a button's press, drag, or release over `cell`, by the
    /// `mouse_on` that nvim's last message left (spec.md 「送るとき」, 「ボタン」).
    pub fn button(&mut self, action: Action, button: Button, cell: (u16, u16), mods: Mods) {
        let event = match action {
            Action::Press => self.pointer.press(button, cell, self.ui.mouse()),
            Action::Drag => self.pointer.drag(button, cell),
            Action::Release => self.pointer.release(button, cell),
        };
        if let Some(event) = event {
            self.send_mouse(event, cell, mods);
        }
    }

    /// Sends a move over `cell` when nvim asks for moves (spec.md 「ポインタの移動」).
    pub fn moved(&mut self, cell: (u16, u16), mods: Mods) {
        let ui = &self.ui;
        if let Some(event) = self.pointer.moved(cell, ui.mouse(), ui.mousemoveevent()) {
            self.send_mouse(event, cell, mods);
        }
    }

    /// Sends the wheel events of one `scrollWheel:` over `cell` (spec.md 「ホイール」). A trackpad
    /// moves `dx` and `dy` points, which count in cells of the size that client info gave.
    /// Under `mouse_off` the amounts are dropped, not summed.
    pub fn wheel(
        &mut self,
        (dx, dy): (f64, f64),
        precise: bool,
        began: bool,
        cell: (u16, u16),
        mods: Mods,
    ) {
        if !self.ui.mouse() {
            return;
        }
        let (dx, dy) = if precise {
            (dx / self.sent_cell_points.0, dy / self.sent_cell_points.1)
        } else {
            (dx, dy)
        };
        let Some((wheel, count)) = self.scroll.wheel(dx, dy, precise, began) else {
            return;
        };
        for _ in 0..count {
            self.send_mouse(Event::Wheel(wheel), cell, mods.clone());
        }
    }

    /// Every mouse event is the person's action, as a key is, so it lets `follow_window` send the
    /// window's size once more (R6.5, D68).
    fn send_mouse(&mut self, event: Event, (row, col): (u16, u16), mods: Mods) {
        self.may_resend = true;
        self.nvim.send(&Request::Mouse {
            event,
            mods,
            row,
            col,
        });
    }

    /// Sends `SetFocus` when the window becomes key or stops being key (R6.2). Gaining focus lets
    /// `follow_window` send the window's size once more, so a file that nvim reads again on focus
    /// gets the window's size sent again however often the person comes back (R6.5, D30).
    pub fn set_focus(&mut self, gained: bool) {
        if gained {
            self.may_resend = true;
        }
        self.nvim.send(&Request::SetFocus(gained));
    }

    fn send_window(&mut self) {
        let (cols, rows) = self.window;
        self.resize = Some(self.nvim.send(&Request::TryResize { cols, rows }));
    }

    /// Runs at every flush, drawn or not (spec.md R6.5). nvim reports a `TryResize` size it will
    /// not take before its response (D15), so the flushes after the response see no change and
    /// send nothing. When a setting changes the size back after each response, this sends no
    /// more after one resend until the window's size changes, the GUI sends keys or the window
    /// gains focus (D30).
    fn follow_window(&mut self) {
        let size = self.ui.size();
        if self.resize.is_none()
            && Some(size) != self.flushed_size
            && size != self.window
            && self.may_resend
        {
            self.may_resend = false;
            self.send_window();
        }
        self.flushed_size = Some(size);
    }

    /// Whether `ui` holds a whole flush that may show, so a frame can be built from it now (spec.md
    /// 「描く flush」).
    pub fn drawable(&self) -> bool {
        self.at_flush && (self.ui.size() == self.window || self.resize.is_none())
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
        // The messages borrow the decoder, so it leaves `self` while they are handled.
        let mut decoder = mem::take(&mut self.decoder);
        let last = decoder.messages().rposition(|msg| flushes(&msg));
        let upto = last.map_or(decoder.messages().len(), |i| i + 1);
        for msg in decoder.messages().take(upto) {
            self.handle(&msg, effects);
        }
        decoder.release(upto);
        self.decoder = decoder;
        last.is_some()
    }

    fn handle(&mut self, msg: &Message<'_>, effects: &mut Vec<Effect>) {
        match *msg {
            Message::Response { id, result, .. } if Some(id) == self.api_info => {
                self.api_info = None;
                if let Some(channel) = result.items().and_then(|mut info| info.next()?.as_int()) {
                    self.nvim.send(&Request::InstallCmdtypeHook { channel });
                }
            }
            Message::Response { id, .. } if Some(id) == self.resize => self.resize = None,
            // spec.md 「スレッド」 step 3.
            Message::Request {
                id,
                ref method,
                params,
            } => self.nvim.reply(self.ui.reply(id, method, params)),
            _ => {
                if let Some(notification) = image::notification(msg) {
                    if let Some(reply) = self.images.handle(notification) {
                        self.nvim.send(&reply);
                    }
                    return;
                }
                let flushed = self.ui.handle(msg);
                if matches!(msg, Message::Notification { method, .. } if method == "redraw") {
                    self.at_flush = flushed;
                }
                // spec.md 「スレッド」 step 4.
                effects.extend(self.input.set_mode(self.ui.mode()));
                effects.extend(self.input.set_cmdtype(self.ui.cmdtype()));
                // spec.md 「スレッド」 step 5.
                if flushed {
                    self.follow_window();
                }
            }
        }
    }
}

fn send_cell(nvim: &mut Nvim, (cell_width, cell_height): (f64, f64)) {
    nvim.send(&Request::SetClientInfo {
        cell_width,
        cell_height,
        commit: COMMIT,
    });
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use neovim_gui_core::input::KeyDown;
    use neovim_gui_core::keys::{KeyEvent, Mods};

    use super::*;
    use crate::image::tests::{dir, red_png};
    use crate::nvim::{self, Output};

    const WAIT: Duration = Duration::from_secs(10);
    const CELL: (f64, f64) = (7.0, 14.0);

    /// Drops the Session, and with it the Nvim, when a check panics, so nvim never outlives a
    /// failing test.
    struct Harness {
        session: Session,
        output: Receiver<Output>,
        loaded: Receiver<Loaded>,
    }

    impl Harness {
        fn start(size: (u16, u16)) -> Harness {
            Harness::start_with(&[], size)
        }

        fn start_with(extra: &[&str], size: (u16, u16)) -> Harness {
            let (nvim, output) = nvim::spawn_clean(extra, Path::new(env!("CARGO_MANIFEST_DIR")));
            let (sender, loaded) = mpsc::channel();
            let loader = crate::image::spawn(move |result| {
                let _ = sender.send(result);
            });
            Harness {
                session: Session::start(nvim, loader, size, CELL),
                output,
                loaded,
            }
        }

        /// Sends `request` around `Session`, so even an Input sent this way does not give
        /// `follow_window` another resend (R6.5). `Session::send_keys` sends keys the way the GUI
        /// does.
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

        /// Handles flushes until one leaves the grid at `size` and may show. When `size` is not
        /// the window's, that flush sent no size request (spec.md 「描く flush」).
        fn settle_at(&mut self, what: &str, size: (u16, u16)) {
            let deadline = Instant::now() + WAIT;
            while self.next_flush(what, deadline).size() != size || !self.session.drawable() {}
        }

        /// Reads nvim's output without handling it until `done` holds for a message, the way main
        /// takes every byte that came while it was busy (spec.md 「スレッド」).
        fn push_until(&mut self, what: &str, mut done: impl FnMut(&Message) -> bool) {
            let deadline = Instant::now() + WAIT;
            let mut decoder = Decoder::new();
            let mut over = false;
            while !over {
                let Output::Bytes(bytes) = self.recv(what, deadline) else {
                    panic!("nvim exited while waiting for {what}");
                };
                decoder.push(&bytes);
                self.session.push(&bytes);
                for msg in decoder.messages() {
                    over |= done(&msg);
                }
                let len = decoder.messages().len();
                decoder.release(len);
            }
        }

        /// Pushes nvim's output until the response to the last size request and a flush after
        /// it have arrived.
        fn push_through_response(&mut self, what: &str) {
            let id = self
                .session
                .resize
                .expect("a size request waits for its response");
            let mut answered = false;
            self.push_until(what, |msg| {
                answered |= matches!(msg, Message::Response { id: got, .. } if *got == id);
                answered && flushes(msg)
            });
        }

        fn notify(&mut self, lua: &str, last: image::Notification) {
            self.send(Request::Command(format!(
                "lua local chan = vim.api.nvim_list_uis()[1].chan {lua}"
            )));
            self.push_until("the image notifications", |msg| {
                image::notification(msg).as_ref() == Some(&last)
            });
            while self.session.until_last_flush(&mut Vec::new()) {}
        }

        fn hand_loaded(&mut self, id: u16) {
            let loaded = self
                .loaded
                .recv_timeout(WAIT)
                .unwrap_or_else(|_| panic!("the image thread reads image {id} within {WAIT:?}"));
            assert_eq!(loaded.id, id);
            self.session.loaded(loaded);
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

        h.send(Request::Input(":set columns=30<CR>".to_owned()));
        h.flush_until("set columns=30", |ui| ui.size() == (30, 8));
        assert!(!h.session.drawable(), "follow_window sends 40x8 again");
        h.flush_until("the window's size again", |ui| ui.size() == (40, 8));

        // D15: nvim clamps 1x1 to 12x3 in a flush before its response, and flushes again after
        // it. Main may take all of them at once, and none of the flushes sends 1x1 again.
        h.session.fit((1, 1), CELL);
        h.push_through_response("12x3 and a flush after the TryResize response");
        assert!(h.session.until_last_flush(&mut Vec::new()));
        assert!(
            h.session.drawable(),
            "follow_window sends nothing after nvim clamps 1x1"
        );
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

    /// R6.5: from one Input or window size to the next, the GUI sends the window's size again at
    /// most once.
    #[test]
    fn sends_the_window_size_again_at_most_once_per_window_size() {
        let mut h = Harness::start((40, 8));
        h.next_flush("the first flush", Instant::now() + WAIT);

        // D30: the autocmd sets columns back to 200 after each size that the GUI sends again. The
        // person types the command that starts it.
        h.send(Request::Command(
            "au VimResized * lua vim.schedule(function() \
             if vim.o.columns < 200 then vim.o.columns = 200 end end)"
                .to_owned(),
        ));
        h.session.send_keys(":set columns=300<CR>".to_owned());
        h.settle_at("200x8 after the GUI sends 40x8 once", (200, 8));

        // nvim_command is not Input. It changes the size the way a timer in nvim does.
        h.send(Request::Command("au! VimResized".to_owned()));
        h.send(Request::Command("set columns=30".to_owned()));
        h.settle_at("30x8 that the GUI does not send 40x8 against", (30, 8));

        // A new window's size lets the GUI send it once more.
        h.session.fit((50, 8), CELL);
        h.flush_until("the new window's 50x8", |ui| ui.size() == (50, 8));
        h.send(Request::Command("set columns=30".to_owned()));
        h.flush_until("set columns=30 in the new window", |ui| {
            ui.size() == (30, 8)
        });
        assert!(!h.session.drawable(), "follow_window sends 50x8 again");
        h.flush_until("the new window's size again", |ui| ui.size() == (50, 8));
        h.send(Request::Command("set columns=30".to_owned()));
        h.settle_at("a second 30x8 that the GUI leaves", (30, 8));
    }

    /// R6.5: after the GUI has sent the window's size again at one window size, each command that
    /// the person types gets the window's size sent again.
    #[test]
    fn sends_the_window_size_again_after_each_typed_command() {
        let mut h = Harness::start((40, 8));
        h.next_flush("the first flush", Instant::now() + WAIT);

        h.send(Request::Command("set columns=30".to_owned()));
        h.flush_until("set columns=30", |ui| ui.size() == (30, 8));
        assert!(!h.session.drawable(), "follow_window sends 40x8 again");
        h.flush_until("the window's size again", |ui| ui.size() == (40, 8));
        h.send(Request::Command("set columns=30".to_owned()));
        h.settle_at("a second 30x8 that the GUI leaves", (30, 8));

        for _ in 0..3 {
            h.session.send_keys(":set columns=20<CR>".to_owned());
            h.flush_until("a typed set columns=20", |ui| ui.size() == (20, 8));
            assert!(
                !h.session.drawable(),
                "follow_window sends 40x8 again after the keys"
            );
            h.flush_until("the window's size again", |ui| ui.size() == (40, 8));
        }
    }

    /// R6.5: after the GUI has sent the window's size again at one window size, each time the
    /// window gains focus gets the window's size sent again. nvim may read a file again on focus
    /// gain, and the file's modeline may change the size (issue #47).
    #[test]
    fn sends_the_window_size_again_after_each_focus_gain() {
        let mut h = Harness::start((40, 8));
        h.next_flush("the first flush", Instant::now() + WAIT);

        h.send(Request::Command("set columns=30".to_owned()));
        h.flush_until("set columns=30", |ui| ui.size() == (30, 8));
        assert!(!h.session.drawable(), "follow_window sends 40x8 again");
        h.flush_until("the window's size again", |ui| ui.size() == (40, 8));
        h.send(Request::Command("set columns=30".to_owned()));
        h.settle_at("a second 30x8 that the GUI leaves", (30, 8));

        // Each round uses the resend, so a GUI that only the first focus gain let send again would
        // stop in the second round.
        for round in 1..=3 {
            h.session.set_focus(false);
            h.session.set_focus(true);
            h.send(Request::Command("set columns=20".to_owned()));
            h.flush_until("set columns=20 after focus", |ui| ui.size() == (20, 8));
            assert!(
                !h.session.drawable(),
                "follow_window sends 40x8 again after focus {round}"
            );
            h.flush_until("the window's size again", |ui| ui.size() == (40, 8));
        }
    }

    #[test]
    fn sends_the_cell_size_again_only_when_it_changes() {
        let mut h = Harness::start((40, 8));
        h.next_flush("the first flush", Instant::now() + WAIT);
        h.send(Request::Command(
            "au ChanInfo * lua local c = vim.v.event.info.client \
             local a = c.attributes \
             vim.api.nvim_buf_set_lines(0, -1, -1, false, { table.concat({ c.name, \
             a.neovim_gui_scale, a.neovim_gui_image, a.neovim_gui_cell_width, \
             a.neovim_gui_cell_height }, ' ') })"
                .to_owned(),
        ));
        // nvim queues each ChanInfo behind the request, and it reads the client info when it
        // runs. A line that vim.schedule adds runs after the ChanInfo of every earlier request.
        let mark = |h: &mut Harness, name: &str| {
            h.send(Request::Command(format!(
                "lua vim.schedule(function() \
                 vim.api.nvim_buf_set_lines(0, -1, -1, false, {{ '{name}' }}) end)"
            )));
            h.flush_until(name, |ui| (0..8).any(|r| row(ui, r).trim_end() == name));
        };
        h.session.fit((40, 8), CELL);
        h.session.fit((40, 8), (7.5, 15.0));
        mark(&mut h, "first");
        h.session.fit((40, 8), (7.5, 15.0));
        h.session.fit((40, 8), (8.0, 16.0));
        mark(&mut h, "second");
        let lines: Vec<String> = (1..8)
            .map(|r| row(&h.session.ui, r).trim_end().to_owned())
            .take_while(|line| !line.starts_with('~'))
            .collect();
        assert_eq!(
            lines,
            [
                "neovim-gui 1 1 7.5 15",
                "first",
                "neovim-gui 1 1 8 16",
                "second"
            ],
            "one ChanInfo for each size that changed"
        );
    }

    #[test]
    fn sends_the_cell_size_after_the_grid_size() {
        let mut h = Harness::start((40, 8));
        h.next_flush("the first flush", Instant::now() + WAIT);
        // nvim runs VimResized before it handles the next request, so the line shows the cell
        // width that nvim held when the TryResize arrived (D57).
        h.send(Request::Command(
            "au VimResized * lua local chan = vim.api.nvim_list_uis()[1].chan \
             local a = vim.api.nvim_get_chan_info(chan).client.attributes \
             vim.api.nvim_buf_set_lines(0, 0, 1, false, \
             { vim.o.columns .. ' ' .. a.neovim_gui_cell_width })"
                .to_owned(),
        ));
        h.session.fit((50, 8), (8.0, 16.0));
        h.flush_until("the VimResized line", |ui| row(ui, 0).starts_with("50 "));
        assert_eq!(
            row(&h.session.ui, 0).trim_end(),
            "50 7",
            "nvim takes the TryResize before the SetClientInfo"
        );
    }

    #[test]
    fn loads_and_unloads_images_through_the_image_thread() {
        let dir = dir("session");
        let png = dir.join("a.png");
        red_png(&png, (560, 336), Some(144));
        let png = png.to_str().unwrap().to_owned();
        let define = "lua vim.api.nvim_create_autocmd('User', { pattern = 'NeovimGuiImage', \
                      callback = function(ev) local d = ev.data \
                      vim.api.nvim_buf_set_lines(0, -1, -1, false, { d.error and d.id .. ' error' \
                      or string.format('%d %g %g', d.id, d.width, d.height) }) end })";
        let mut h = Harness::start_with(&["-c", define], (40, 8));
        h.next_flush("the first flush", Instant::now() + WAIT);
        let load = |id: u16, path: &str| image::Notification::Load {
            id,
            path: path.to_owned(),
        };
        let lua_load = |id: u16, path: &str| {
            format!("vim.rpcnotify(chan, 'neovim_gui_image_load', {id}, {path:?}) ")
        };

        h.notify(
            &(lua_load(1, &png) + &lua_load(2, "a.png")),
            load(2, "a.png"),
        );
        h.hand_loaded(1);
        h.notify(&lua_load(1, &png), load(1, &png));
        h.notify(
            &(lua_load(3, &png) + "vim.rpcnotify(chan, 'neovim_gui_image_unload', 3)"),
            image::Notification::Unload { id: 3 },
        );
        h.hand_loaded(3);
        h.notify(&lua_load(3, &png), load(3, &png));
        h.hand_loaded(3);
        h.notify(
            &("vim.rpcnotify(chan, 'neovim_gui_image_unload', 1) ".to_owned() + &lua_load(1, &png)),
            load(1, &png),
        );
        h.hand_loaded(1);

        let replies = ["2 error", "1 280 168", "1 error", "3 280 168", "1 280 168"];
        h.flush_until("a line for each reply", |ui| {
            !row(ui, 5).trim_end().is_empty() && !row(ui, 5).starts_with('~')
        });
        let lines: Vec<String> = (1..=replies.len() as u16)
            .map(|r| row(&h.session.ui, r).trim_end().to_owned())
            .collect();
        assert_eq!(lines, replies);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// D61.
    #[test]
    fn the_gui_autocmds_do_not_apply_the_modeline_again() {
        let dir = dir("modeline");
        let text = dir.join("a.txt");
        fs::write(&text, "vim: ts=3\n").unwrap();
        let png = dir.join("a.png");
        red_png(&png, (2, 2), None);
        let png = png.to_str().unwrap().to_owned();
        let define = "lua vim.api.nvim_create_autocmd('User', { pattern = { 'NeovimGuiOpen', \
                      'NeovimGuiImage' }, nested = true, callback = function(ev) \
                      if ev.match == 'NeovimGuiOpen' then \
                      vim.cmd.edit(ev.data.paths[1]) vim.bo.tabstop = 5 end end })";
        let mut h = Harness::start_with(&["-c", define], (40, 8));
        h.next_flush("the first flush", Instant::now() + WAIT);
        let tabstop = |h: &mut Harness, name: &str| {
            h.send(Request::Command(format!(
                "lua vim.api.nvim_buf_set_lines(0, 0, 0, false, {{ '{name} ' .. vim.bo.tabstop }})"
            )));
            h.flush_until(name, |ui| row(ui, 0).starts_with(name));
            row(&h.session.ui, 0).trim_end().to_owned()
        };

        h.send(Request::Open(vec![text.to_str().unwrap().to_owned()]));
        assert_eq!(tabstop(&mut h, "open"), "open 5");

        h.send(Request::Command("set tabstop=6".to_owned()));
        h.notify(
            &format!("vim.rpcnotify(chan, 'neovim_gui_image_load', 1, {png:?})"),
            image::Notification::Load { id: 1, path: png },
        );
        h.hand_loaded(1);
        assert_eq!(tabstop(&mut h, "image"), "image 6");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// R8.3, D42.
    #[test]
    fn open_at_launch_reaches_the_autocmd_that_init_defines_later() {
        let define = "lua vim.api.nvim_create_autocmd('User', { pattern = 'NeovimGuiOpen', \
                      callback = function(ev) \
                      vim.api.nvim_buf_set_lines(0, 0, -1, false, ev.data.paths) end })";
        let mut h = Harness::start_with(&["-c", define], (40, 8));
        let paths = ["/tmp/a b.txt", "/tmp/it's.txt"];
        h.send(Request::Open(paths.map(str::to_owned).to_vec()));
        h.flush_until("the autocmd makes rows 0 and 1 the paths", |ui| {
            row(ui, 0).trim_end() == paths[0] && row(ui, 1).trim_end() == paths[1]
        });
    }

    #[test]
    fn nvim_takes_input_after_a_plugin_sends_the_gui_a_request() {
        let mut h = Harness::start((40, 8));
        h.next_flush("the first flush", Instant::now() + WAIT);
        h.send(Request::Input("ihello<Esc>".to_owned()));
        h.flush_until("hello", |ui| row(ui, 0).starts_with("hello"));

        // The keys after <CR> wait in the typeahead until rpcrequest returns.
        let request = ":silent! call rpcrequest(nvim_list_uis()[0].chan, 'gui_query')<CR>";
        h.send(Request::Input(format!("{request}Abye<Esc>")));
        h.flush_until("hellobye after rpcrequest", |ui| {
            row(ui, 0).starts_with("hellobye")
        });
    }

    /// R11.9.
    #[test]
    fn neovim_gui_url_answers_the_url_of_the_cell_or_nil() {
        let mut h = Harness::start((40, 8));
        h.next_flush("the first flush", Instant::now() + WAIT);
        h.send(Request::Command(
            "lua vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'link text' }) \
             vim.api.nvim_buf_set_extmark(0, vim.api.nvim_create_namespace('link'), 0, 0, \
             { end_col = 4, url = 'https://example.com' })"
                .to_owned(),
        ));
        h.flush_until("link text", |ui| row(ui, 0).starts_with("link text"));

        let ask = |col: u16| {
            format!("string(rpcrequest(nvim_list_uis()[0].chan, 'neovim_gui_url', 0, {col}))")
        };
        h.send(Request::Command(format!(
            "call append(1, [{}, {}])",
            ask(1),
            ask(6)
        )));
        h.flush_until("the answers in rows 1 and 2", |ui| {
            row(ui, 1).trim_end() == "'https://example.com'" && row(ui, 2).trim_end() == "v:null"
        });
    }

    #[test]
    fn nvim_takes_input_after_two_nested_requests_to_the_gui() {
        let mut h = Harness::start((40, 8));
        h.next_flush("the first flush", Instant::now() + WAIT);

        // nvim runs the second command while it waits for the answer to the first request, so
        // the second request nests in the first (spec.md 「メッセージの形」).
        let call = |name: &str| {
            Request::Command(format!(
                "call rpcrequest(nvim_list_uis()[0].chan, '{name}')"
            ))
        };
        h.send(call("first"));
        h.send(call("second"));
        let mut requests = 0;
        h.push_until("two requests from nvim", |msg| {
            requests += usize::from(matches!(msg, Message::Request { .. }));
            requests == 2
        });

        // Session answers both requests in the order they came.
        h.send(Request::Input("ihello<Esc>".to_owned()));
        h.flush_until("hello after both answers", |ui| {
            row(ui, 0).starts_with("hello")
        });
    }
}
