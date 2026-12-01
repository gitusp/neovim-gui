mod atlas;
mod font;
mod frame;
mod nvim;
mod preedit;
mod renderer;
mod session;
mod view;

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::{env, mem, process, thread};

use dispatch2::DispatchQueue;
use neovim_gui_core::font::grid_size;
use neovim_gui_core::input::Effect;
use neovim_gui_core::rpc::Request;
use neovim_gui_core::ui::Ui;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAlert, NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSApplicationTerminateReply, NSBackingStoreType, NSWindow, NSWindowButton, NSWindowDelegate,
    NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{
    NSDictionary, NSNotification, NSNumber, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize,
    NSString, NSUserDefaults,
};

use crate::font::{Font, PADDING, STARTUP_GUIFONT};
use crate::frame::Cell;
use crate::nvim::Output;
use crate::preedit::Preedit;
use crate::renderer::{Gpu, Renderer};
use crate::session::Session;
use crate::view::GridView;

/// The state of the GUI. Only the main thread touches it.
struct App {
    session: Session,
    font: Font,
    /// The `guifont` and `linespace` that built `font`.
    font_source: (String, i64),
    /// The grid size last sent to nvim in `UiAttach` or `TryResize`.
    size: (u16, u16),
    window: Retained<NSWindow>,
    view: Retained<GridView>,
    drawing: Drawing,
    shown: bool,
    /// The input method's marked text, drawn over the last frame (R4.3).
    preedit: Option<Preedit>,
    /// Set when nvim's process ends. From then on the GUI may quit (R1.4).
    nvim_exited: bool,
    /// Whether the first frame brings the app to the front. Only `run_inactive` clears it.
    activate: bool,
}

/// The renderer exists from the first frame on. Until then the GPU thread may still be making
/// the Metal objects it needs (spec.md 「起動の順序」 step 3).
enum Drawing {
    Starting(Receiver<Gpu>),
    Ready(Box<Renderer>),
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Lends the App for one short step. AppKit calls that can call back into our classes, such as
/// showing the window, interpretKeyEvents:, and discardMarkedText, run outside this borrow.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with_borrow_mut(|app| {
        f(app
            .as_mut()
            .expect("main sets APP before NSApplication runs"))
    })
}

/// Lends the screen state for one short step on the main thread. The AppKit test reads nvim's
/// state through it.
pub fn with_ui<R>(f: impl FnOnce(&Ui) -> R) -> R {
    with_app(|app| f(&app.session.ui))
}

impl App {
    /// Follows a flush: loads the font that nvim asks for, sets the title, and draws if the flush
    /// may show. Returns true for the first frame to show (spec.md 「起動の順序」 steps 4 and 5).
    fn flushed(&mut self) -> bool {
        let ui = &self.session.ui;
        if (ui.guifont(), ui.linespace()) != (self.font_source.0.as_str(), self.font_source.1) {
            self.font_source = (ui.guifont().to_owned(), ui.linespace());
            self.font = Font::load(&self.font_source.0, self.font_source.1);
            if let Drawing::Ready(renderer) = &mut self.drawing {
                renderer.set_font(&self.font);
            }
            self.fit();
        }
        let title = self.session.ui.title();
        if self.window.title().to_string() != title {
            self.window.setTitle(&NSString::from_str(title));
        }
        let frame = self.drawable();
        if frame {
            self.draw();
        }
        let first = frame && !self.shown;
        self.shown |= frame;
        first
    }

    /// Whether the last flush may show (spec.md 「描く flush」).
    fn drawable(&self) -> bool {
        self.session.ui.size() == self.size || !self.session.resizing()
    }

    fn draw(&mut self) {
        if let Drawing::Starting(gpu) = &self.drawing {
            let gpu = gpu.recv().expect("the GPU thread sends its Metal objects");
            let scale = self.window.backingScaleFactor();
            let renderer = Renderer::new(gpu, self.view.metal_layer(), &self.font, scale);
            self.drawing = Drawing::Ready(Box::new(renderer));
        }
        if let Drawing::Ready(renderer) = &mut self.drawing {
            renderer.draw(&self.session.ui, self.preedit.as_ref());
        }
    }

    /// Rebuilds the atlas for a display with another backing scale (R5.6). The frame is drawn
    /// again now only if `ui` holds a whole flush that may show. Otherwise the next one will.
    fn rescale(&mut self) {
        let redraw = self.session.at_flush() && self.drawable();
        let scale = self.window.backingScaleFactor();
        if let Drawing::Ready(renderer) = &mut self.drawing
            && renderer.set_scale(&self.font, scale)
            && redraw
        {
            renderer.draw(&self.session.ui, self.preedit.as_ref());
        }
    }

    /// Draws the last frame again with the new preedit (spec.md 「preedit」).
    fn set_preedit(&mut self, preedit: Option<Preedit>) {
        self.preedit = preedit;
        if let Drawing::Ready(renderer) = &mut self.drawing {
            renderer.show(self.preedit.as_ref());
        }
    }

    /// The cell where the preedit starts, in the view's coordinates (spec.md 「NSTextInputClient」).
    fn preedit_rect(&self) -> NSRect {
        let start = match &self.drawing {
            Drawing::Ready(renderer) => renderer.preedit_start(),
            Drawing::Starting(_) => None,
        };
        let (row, col) = start.unwrap_or_else(|| self.session.ui.cursor());
        let scale = self.window.backingScaleFactor();
        let [x, y, width, height] = Cell::at(&self.font.metrics(scale), row, col)
            .rect(false)
            .map(|n| f64::from(n) / scale);
        // The cell's y is from the top, and the view's y axis points up.
        let bottom = self.view.bounds().size.height - y - height;
        NSRect::new(NSPoint::new(x, bottom), NSSize::new(width, height))
    }

    /// Closing the window and quitting both run `confirm qa`, so nvim asks about unsaved changes
    /// and decides whether to exit (R6.4).
    fn confirm_quit(&mut self) {
        self.session
            .nvim
            .send(&Request::Command("confirm qa".to_owned()));
    }

    /// Sends `TryResize` when the window and the font give a new grid size (R6.1, R5.3).
    fn fit(&mut self) {
        let size = fit_grid(&self.window, self.font.cell);
        if size != self.size {
            self.size = size;
            self.session.resize(size);
        }
    }
}

/// nvim's output that the reader has read and main has not taken yet (spec.md 「スレッド」, R2.7).
#[derive(Default)]
struct Inbox(Mutex<Vec<u8>>);

impl Inbox {
    /// Appends `bytes`, and returns true when main had taken every earlier byte.
    fn put(&self, bytes: &[u8]) -> bool {
        let mut waiting = self.0.lock().unwrap();
        let taken = waiting.is_empty();
        waiting.extend_from_slice(bytes);
        taken
    }

    fn take(&self) -> Vec<u8> {
        mem::take(&mut *self.0.lock().unwrap())
    }
}

/// Runs on the reader thread. Main gets a new block only for bytes that no block will take yet.
fn forward(inbox: &Arc<Inbox>, output: Output) {
    match output {
        Output::Bytes(bytes) => {
            if inbox.put(&bytes) {
                let inbox = Arc::clone(inbox);
                DispatchQueue::main().exec_async(move || on_output(&inbox));
            }
        }
        // R1.4. The blocks for every byte the process wrote ran before this one, so the session
        // knows whether nvim answered (R1.9).
        Output::Exited(status) => DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
            let (answered, command, activate) = with_app(|app| {
                (
                    app.session.answered(),
                    app.session.nvim.command.clone(),
                    app.activate,
                )
            });
            if !answered {
                let status = match status {
                    Ok(status) => status.to_string(),
                    Err(err) => format!("a status that cannot be read ({err})"),
                };
                fail(
                    &format!(
                        "{command} ended with {status} before nvim answered. Run it in a \
                         terminal to see why."
                    ),
                    activate,
                );
            }
            with_app(|app| app.nvim_exited = true);
            NSApplication::sharedApplication(mtm).terminate(None);
        }),
    }
}

fn on_output(inbox: &Inbox) {
    let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
    let bytes = inbox.take();
    with_app(|app| app.session.push(&bytes));
    loop {
        let mut effects = Vec::new();
        let flushed = with_app(|app| app.session.until_last_flush(&mut effects));
        run_effects(effects);
        if !flushed {
            return;
        }
        if with_app(App::flushed) {
            let (window, activate) = with_app(|app| (app.window.clone(), app.activate));
            window.makeKeyAndOrderFront(None);
            if activate {
                NSApplication::sharedApplication(mtm).activate();
            }
        }
    }
}

/// Runs Input's effects in order (spec.md 「キーイベントの受け方」). The input method can call back
/// into the view from discardMarkedText, so that call runs outside the App borrow.
fn run_effects(effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::Send(keys) => with_app(|app| {
                app.session.nvim.send(&Request::Input(keys));
            }),
            Effect::Preedit { text, cursor_utf16 } => {
                with_app(|app| app.set_preedit(Some(Preedit { text, cursor_utf16 })));
            }
            Effect::ClearPreedit => with_app(|app| app.set_preedit(None)),
            // The frame at nvim's next flush drops it from the screen (spec.md 「preedit」).
            Effect::ClearPreeditAtFlush => with_app(|app| app.preedit = None),
            Effect::DiscardMarkedText => {
                let view = with_app(|app| app.view.clone());
                if let Some(context) = view.inputContext() {
                    context.discardMarkedText();
                }
            }
        }
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and WindowDelegate does not implement
    // Drop.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    struct WindowDelegate;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for WindowDelegate {}

    // SAFETY: NSWindowDelegate has no safety requirements.
    unsafe impl NSWindowDelegate for WindowDelegate {
        // SAFETY: the signature matches windowDidResize:.
        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, _notification: &NSNotification) {
            with_app(App::fit);
        }

        // SAFETY: the signature matches windowDidChangeBackingProperties:.
        #[unsafe(method(windowDidChangeBackingProperties:))]
        fn window_did_change_backing_properties(&self, _notification: &NSNotification) {
            with_app(App::rescale);
        }

        /// The window closes only when nvim exits (R6.4).
        // SAFETY: the signature matches windowShouldClose:.
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            with_app(App::confirm_quit);
            false
        }

        /// R6.2
        // SAFETY: the signature matches windowDidBecomeKey:.
        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _notification: &NSNotification) {
            with_app(|app| app.session.nvim.send(&Request::SetFocus(true)));
        }

        // SAFETY: the signature matches windowDidResignKey:.
        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _notification: &NSNotification) {
            with_app(|app| app.session.nvim.send(&Request::SetFocus(false)));
        }
    }
);

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and AppDelegate does not implement Drop.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    struct AppDelegate;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for AppDelegate {}

    // SAFETY: NSApplicationDelegate has no safety requirements.
    unsafe impl NSApplicationDelegate for AppDelegate {
        /// Quitting from the Dock runs confirm qa as closing the window does, so unsaved changes
        /// survive. The GUI ends only after nvim exits (R1.4).
        // SAFETY: the signature matches applicationShouldTerminate:.
        #[unsafe(method(applicationShouldTerminate:))]
        fn application_should_terminate(
            &self,
            _sender: &NSApplication,
        ) -> NSApplicationTerminateReply {
            with_app(|app| {
                if app.nvim_exited {
                    NSApplicationTerminateReply::TerminateNow
                } else {
                    app.confirm_quit();
                    NSApplicationTerminateReply::TerminateCancel
                }
            })
        }
    }
);

impl AppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<AppDelegate> {
        let this = AppDelegate::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's init has this signature.
        unsafe { msg_send![super(this), init] }
    }
}

/// R1.6: a held key repeats instead of opening the accent menu, which swallows the repeats of
/// keys such as j (D11). The value sits in the registration domain, so the user's own setting
/// still wins.
fn turn_off_press_and_hold() {
    let key = NSString::from_str("ApplePressAndHoldEnabled");
    let no = NSNumber::numberWithBool(false);
    let defaults = NSDictionary::from_slices(&[&*key], &[no.as_ref()]);
    // SAFETY: the dictionary maps an NSString to an NSNumber, as registerDefaults: expects.
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&defaults) };
}

impl WindowDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<WindowDelegate> {
        let this = WindowDelegate::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's init has this signature.
        unsafe { msg_send![super(this), init] }
    }
}

/// Creates the hidden window with a GridView inside, and restores the frame saved under
/// `instance` (spec.md 「ウィンドウとアプリ」).
fn create_window(
    mtm: MainThreadMarker,
    instance: &str,
    cell: (f64, f64),
) -> (Retained<NSWindow>, Retained<GridView>) {
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;
    let content = NSRect::new(
        NSPoint::ZERO,
        NSSize::new(80.0 * cell.0 + 2.0 * PADDING, 24.0 * cell.1 + 2.0 * PADDING),
    );
    // SAFETY: setReleasedWhenClosed(false) below stops AppKit from releasing the window that App
    // owns.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            content,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: false is the safe value, because the Retained that App holds owns the window.
    unsafe { window.setReleasedWhenClosed(false) };
    let view = GridView::new(mtm, content);
    window.setContentView(Some(&view));
    window.makeFirstResponder(Some(&view));
    window.setTitlebarAppearsTransparent(true);
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    for button in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        if let Some(button) = window.standardWindowButton(button) {
            button.setHidden(true);
        }
    }
    let name = NSString::from_str(instance);
    if !window.setFrameUsingName(&name) {
        window.center();
    }
    window.setFrameAutosaveName(&name);
    (window, view)
}

/// The grid size that fits the window's content (spec.md 「レイアウト」).
fn fit_grid(window: &NSWindow, cell: (f64, f64)) -> (u16, u16) {
    let size = window
        .contentView()
        .expect("an NSWindow has a content view")
        .frame()
        .size;
    grid_inside((size.width, size.height), cell)
}

/// The grid size for `content` points once the padding comes off each side.
fn grid_inside(content: (f64, f64), cell: (f64, f64)) -> (u16, u16) {
    grid_size((content.0 - 2.0 * PADDING, content.1 - 2.0 * PADDING), cell)
}

/// Splits off `--instance NAME` and keeps every other argument, in order, for nvim (R1.3).
fn parse_args(mut args: impl Iterator<Item = OsString>) -> Result<(String, Vec<OsString>), String> {
    let mut instance = "main".to_owned();
    let mut nvim_args = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--instance" {
            let name = args.next().ok_or("--instance needs a name")?;
            instance = name
                .into_string()
                .map_err(|_| "--instance needs a UTF-8 name")?;
        } else {
            nvim_args.push(arg);
        }
    }
    Ok((instance, nvim_args))
}

/// Tells the person why the GUI cannot run nvim, then ends with 1 (spec.md 「起動できないとき」).
/// A GUI started from the Dock shows no stderr, so the reason also goes in an alert, unless
/// `activate` is false for `run_inactive`.
fn fail(message: &str, activate: bool) -> ! {
    eprintln!("neovim-gui: {message}");
    if activate {
        let mtm = MainThreadMarker::new().expect("the GUI runs on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.activate();
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str("neovim-gui cannot start"));
        alert.setInformativeText(&NSString::from_str(message));
        alert.runModal();
    }
    process::exit(1);
}

/// Runs the GUI with the arguments that follow the program name. Returns only if NSApplication
/// stops its run loop, since the GUI ends by terminating the process when nvim exits (R1.4).
pub fn run(args: impl Iterator<Item = OsString>) {
    start(args, true);
}

/// Runs the GUI as `run` does, but as an app that macOS never activates. The active app takes the
/// keys that the person at the keyboard types, so the AppKit test runs the GUI this way (D17).
/// Skipping `activate` is not enough: macOS also activated a GUI started from the terminal in
/// front when it showed its first window.
pub fn run_inactive(args: impl Iterator<Item = OsString>) {
    start(args, false);
}

fn start(args: impl Iterator<Item = OsString>, activate: bool) {
    let (instance, nvim_args) = parse_args(args).unwrap_or_else(|err| fail(&err, activate));
    // A working directory that no longer exists counts as / (spec.md 「起動の順序」 step 1).
    let from = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    // R1.2: nvim starts first, and the window is built while it boots.
    let inbox = Arc::new(Inbox::default());
    let nvim = nvim::spawn(&nvim_args, &from, move |output| forward(&inbox, output))
        .unwrap_or_else(|err| fail(&format!("cannot start nvim: {err}"), activate));
    // R7.1: the Metal objects are made off the main thread, which AppKit keeps busy until run.
    let (gpu_sender, gpu) = mpsc::sync_channel(1);
    thread::spawn(move || gpu_sender.send(Gpu::new()));

    turn_off_press_and_hold();
    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(if activate {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Prohibited
    });

    let font = Font::load(STARTUP_GUIFONT, 0);
    let (window, view) = create_window(mtm, &instance, font.cell);
    let size = fit_grid(&window, font.cell);
    APP.set(Some(App {
        session: Session::start(nvim, size),
        font,
        font_source: (STARTUP_GUIFONT.to_owned(), 0),
        size,
        window: window.clone(),
        view,
        drawing: Drawing::Starting(gpu),
        shown: false,
        preedit: None,
        nvim_exited: false,
        activate,
    }));
    // The delegate goes on last, because restoring the frame above resizes the window before APP
    // is set.
    let delegate = WindowDelegate::new(mtm);
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // Both delegates are weak references, so they live on this frame, which run never leaves.
    let app_delegate = AppDelegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*app_delegate)));
    app.run();
}

#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStringExt;

    use super::*;

    fn os(bytes: &[u8]) -> OsString {
        OsString::from_vec(bytes.to_vec())
    }

    fn parse(args: &[&[u8]]) -> Result<(String, Vec<OsString>), String> {
        parse_args(args.iter().map(|arg| os(arg)))
    }

    #[test]
    fn the_padding_comes_off_each_side_before_the_grid_fits() {
        let cell = (7.0, 14.0);
        let exact = (80.0 * 7.0 + 12.0, 24.0 * 14.0 + 12.0);
        assert_eq!(grid_inside(exact, cell), (80, 24));
        assert_eq!(grid_inside((exact.0 - 0.5, exact.1 - 0.5), cell), (79, 23));
        assert_eq!(grid_inside((exact.0 + 6.5, exact.1 + 13.5), cell), (80, 24));
    }

    #[test]
    fn instance_is_the_only_argument_kept_from_nvim() {
        let nvim = |args: &[&[u8]]| args.iter().map(|arg| os(arg)).collect::<Vec<_>>();
        assert_eq!(
            parse(&[b"a.txt"]),
            Ok(("main".to_owned(), nvim(&[b"a.txt"])))
        );
        assert_eq!(
            parse(&[b"-c", b"set ts=4", b"--instance", b"notes", b"\xff.txt"]),
            Ok(("notes".to_owned(), nvim(&[b"-c", b"set ts=4", b"\xff.txt"])))
        );
        assert!(parse(&[b"--instance"]).is_err());
        assert!(parse(&[b"--instance", b"\xff"]).is_err());
    }
}
