mod atlas;
mod font;
mod frame;
mod image;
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
use neovim_gui_core::mouse;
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
    NSArray, NSDictionary, NSNotification, NSNumber, NSObject, NSObjectProtocol, NSPoint, NSRect,
    NSSize, NSString, NSURL, NSUserDefaults,
};

use crate::font::{Font, STARTUP_GUIFONT};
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
    window: Retained<NSWindow>,
    view: Retained<GridView>,
    drawing: Drawing,
    /// The input method's marked text, drawn over the last frame (R4.3).
    preedit: Option<Preedit>,
    /// Set when nvim's process ends. From then on the GUI may quit (R1.4).
    nvim_exited: bool,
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
        if !self.session.drawable() {
            return false;
        }
        let first = matches!(self.drawing, Drawing::Starting(_));
        self.draw();
        first
    }

    fn draw(&mut self) {
        if let Drawing::Starting(gpu) = &self.drawing {
            let gpu = gpu.recv().expect("the GPU thread sends its Metal objects");
            let scale = self.window.backingScaleFactor();
            let renderer = Renderer::new(gpu, self.view.metal_layer(), &self.font, scale);
            self.drawing = Drawing::Ready(Box::new(renderer));
        }
        if let Drawing::Ready(renderer) = &mut self.drawing {
            let session = &self.session;
            renderer.draw(&session.ui, &session.images, self.preedit.as_ref());
        }
    }

    /// Rebuilds the atlas for a display with another backing scale, then fits the grid again,
    /// since the cell's size in points can change with the scale (R5.6). The frame is drawn again
    /// now only if `ui` then holds a whole flush that may show. Otherwise the next one will
    /// (spec.md 「ビューとレイヤー」).
    fn rescale(&mut self) {
        let scale = self.window.backingScaleFactor();
        let rebuilt = match &mut self.drawing {
            Drawing::Ready(renderer) => renderer.set_scale(scale),
            Drawing::Starting(_) => false,
        };
        self.fit();
        if rebuilt && self.session.drawable() {
            self.draw();
        }
    }

    /// Draws the last frame again with the new preedit (spec.md 「preedit」, 「atlas」).
    fn set_preedit(&mut self, preedit: Option<Preedit>) {
        self.preedit = preedit;
        let session = &self.session;
        let flushed = session.drawable().then_some((&session.ui, &session.images));
        if let Drawing::Ready(renderer) = &mut self.drawing {
            renderer.show(self.preedit.as_ref(), flushed);
        }
    }

    /// Where the preedit starts, in the view's coordinates (spec.md 「NSTextInputClient」). Before
    /// the first frame, and after the font or the scale changes until the next frame, it is the
    /// cursor's cell.
    fn preedit_rect(&self) -> NSRect {
        let rect = match &self.drawing {
            Drawing::Ready(renderer) => renderer.preedit_rect(self.preedit.as_ref()),
            Drawing::Starting(_) => None,
        };
        let scale = self.window.backingScaleFactor();
        let cursor = || {
            let (row, col) = self.session.ui.cursor();
            Cell::at(&self.font.metrics(scale), row, col).rect(false)
        };
        let [x, y, width, height] = rect.unwrap_or_else(cursor).map(|n| f64::from(n) / scale);
        // The cell's y is from the top, and the view's y axis points up.
        let bottom = self.view.bounds().size.height - y - height;
        NSRect::new(NSPoint::new(x, bottom), NSSize::new(width, height))
    }

    /// The cell under `point`, a point in the view, in the last frame drawn, or None before the
    /// first frame (spec.md 「位置」). The view's y axis points up, and rows count from the top.
    fn pointer_cell(&self, point: NSPoint) -> Option<(u16, u16)> {
        let Drawing::Ready(renderer) = &self.drawing else {
            return None;
        };
        let grid = renderer.grid()?;
        let scale = self.window.backingScaleFactor();
        let top = self.view.bounds().size.height - point.y;
        let pixels = |points: f64| (points * scale).floor() as i64 - grid.padding as i64;
        let (x, y) = (pixels(point.x), pixels(top));
        Some(mouse::cell(&grid.layout, grid.size, grid.cell, x, y))
    }

    /// Closing the window and quitting both run `confirm qa`, so nvim asks about unsaved changes
    /// and decides whether to exit (R6.4).
    fn confirm_quit(&mut self) {
        self.session
            .nvim
            .send(&Request::Command("confirm qa".to_owned()));
    }

    fn fit(&mut self) {
        let scale = self.window.backingScaleFactor();
        let grid = grid_inside(self.view.frame().size, &self.font, scale);
        self.session.fit(grid, cell_points(&self.font, scale));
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
fn forward(inbox: &Arc<Inbox>, activate: bool, output: Output) {
    match output {
        Output::Bytes(bytes) => {
            if inbox.put(&bytes) {
                let inbox = Arc::clone(inbox);
                DispatchQueue::main().exec_async(move || on_output(&inbox, activate));
            }
        }
        // R1.4. The blocks for every byte the process wrote ran before this one, so the session
        // knows whether nvim answered (R1.9).
        Output::Exited(status) => DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
            let (answered, command) =
                with_app(|app| (app.session.answered(), app.session.nvim.command.clone()));
            if !answered {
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

/// Takes nvim's output on main. The first frame brings the app to the front if `activate`.
fn on_output(inbox: &Inbox, activate: bool) {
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
            let window = with_app(|app| app.window.clone());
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
            Effect::Send(keys) => with_app(|app| app.session.send_keys(keys)),
            Effect::Preedit {
                text,
                selected_utf16,
            } => {
                with_app(|app| {
                    app.set_preedit(Some(Preedit {
                        text,
                        selected_utf16,
                    }));
                });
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
    // SAFETY: NSObject has no subclassing requirements, and Delegate does not implement Drop.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    struct Delegate;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: NSWindowDelegate has no safety requirements.
    unsafe impl NSWindowDelegate for Delegate {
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
            with_app(|app| app.session.set_focus(true));
        }

        // SAFETY: the signature matches windowDidResignKey:.
        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _notification: &NSNotification) {
            with_app(|app| app.session.set_focus(false));
        }
    }

    // SAFETY: NSApplicationDelegate has no safety requirements.
    unsafe impl NSApplicationDelegate for Delegate {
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

        /// R8.2, D42.
        // SAFETY: the signature matches application:openURLs:.
        #[unsafe(method(application:openURLs:))]
        fn application_open_urls(&self, _application: &NSApplication, urls: &NSArray<NSURL>) {
            let paths: Vec<String> = urls
                .iter()
                .filter(|url| url.isFileURL())
                .filter_map(|url| url.path())
                .map(|path| path.to_string())
                .collect();
            if !paths.is_empty() {
                with_app(|app| app.session.nvim.send(&Request::Open(paths)));
            }
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Delegate> {
        let this = Delegate::alloc(mtm).set_ivars(());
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

/// Creates the hidden window with a GridView inside, and restores the frame saved under
/// `frame_name`. With no saved frame, the window holds 80 x 24 cells of `font` at its own backing
/// scale (spec.md 「ウィンドウとアプリ」).
fn create_window(
    mtm: MainThreadMarker,
    frame_name: &str,
    font: &Font,
) -> (Retained<NSWindow>, Retained<GridView>) {
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;
    // SAFETY: setReleasedWhenClosed(false) below stops AppKit from releasing the window that App
    // owns.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::ZERO,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: false is the safe value, because the Retained that App holds owns the window.
    unsafe { window.setReleasedWhenClosed(false) };
    let view = GridView::new(mtm);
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
    let name = NSString::from_str(frame_name);
    if !window.setFrameUsingName(&name) {
        window.setContentSize(first_content(font, window.backingScaleFactor()));
        window.center();
    }
    window.setFrameAutosaveName(&name);
    (window, view)
}

/// The content size in points that holds 80 x 24 cells inside the padding.
fn first_content(font: &Font, scale: f64) -> NSSize {
    let metrics = font.metrics(scale);
    let side = |cells: f64, cell: u32| (cells * f64::from(cell) + 2.0 * metrics.padding) / scale;
    NSSize::new(side(80.0, metrics.cell.0), side(24.0, metrics.cell.1))
}

/// The grid size that fits `content`, the size of the window's content in points, at `scale`. It
/// divides the pixels left once the padding comes off each side (spec.md 「レイアウト」).
fn grid_inside(content: NSSize, font: &Font, scale: f64) -> (u16, u16) {
    let metrics = font.metrics(scale);
    let inside = |points: f64| points * scale - 2.0 * metrics.padding;
    let (width, height) = metrics.cell;
    grid_size(
        (inside(content.width), inside(content.height)),
        (f64::from(width), f64::from(height)),
    )
}

fn cell_points(font: &Font, scale: f64) -> (f64, f64) {
    let (width, height) = font.metrics(scale).cell;
    (f64::from(width) / scale, f64::from(height) / scale)
}

/// R1.3, D40.
fn refuse_args(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    match args.next() {
        None => Ok(()),
        Some(arg) => Err(format!(
            "neovim-gui takes no arguments, so it does not pass {} to nvim. Open files from nvim.",
            arg.to_string_lossy()
        )),
    }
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

/// Runs the GUI, unless the program got arguments after its name. Returns only if NSApplication
/// stops its run loop, since the GUI ends by terminating the process when nvim exits (R1.4).
pub fn run(args: impl Iterator<Item = OsString>) {
    refuse_args(args).unwrap_or_else(|err| fail(&err, true));
    start("main", &[], true);
}

/// Runs the GUI as `run` does, but as an app that macOS never activates (D17), with no saved frame,
/// and with `nvim_args` for nvim. Skipping `activate` is not enough: macOS also activated a GUI
/// started from the terminal in front when it showed its first window.
pub fn run_inactive(nvim_args: impl Iterator<Item = OsString>) {
    start("", &nvim_args.collect::<Vec<_>>(), false);
}

fn start(frame_name: &str, nvim_args: &[OsString], activate: bool) {
    // A working directory that no longer exists counts as / (spec.md 「起動の順序」 step 1).
    let from = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    // R1.2: nvim starts first, and the window is built while it boots.
    let inbox = Arc::new(Inbox::default());
    let nvim = nvim::spawn(nvim_args, &from, move |output| {
        forward(&inbox, activate, output)
    })
    .unwrap_or_else(|err| fail(&format!("cannot start nvim: {err}"), activate));
    // R7.1: the Metal objects are made off the main thread, which AppKit keeps busy until run.
    let (gpu_sender, gpu) = mpsc::sync_channel(1);
    thread::spawn(move || gpu_sender.send(Gpu::new()));
    let loader = image::spawn(|loaded| {
        DispatchQueue::main().exec_async(move || with_app(|app| app.session.loaded(loaded)));
    });

    turn_off_press_and_hold();
    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(if activate {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Prohibited
    });

    let font = Font::load(STARTUP_GUIFONT, 0);
    let (window, view) = create_window(mtm, frame_name, &font);
    let scale = window.backingScaleFactor();
    let grid = grid_inside(view.frame().size, &font, scale);
    APP.set(Some(App {
        session: Session::start(nvim, loader, grid, cell_points(&font, scale)),
        font,
        font_source: (STARTUP_GUIFONT.to_owned(), 0),
        window: window.clone(),
        view,
        drawing: Drawing::Starting(gpu),
        preedit: None,
        nvim_exited: false,
    }));
    // The delegate goes on last, because restoring the frame above resizes the window before APP
    // is set. The window and the app hold it weakly, so it lives on this frame, which run never
    // leaves.
    let delegate = Delegate::new(mtm);
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}

#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStringExt;

    use super::*;

    fn refuse(args: &[&[u8]]) -> Result<(), String> {
        refuse_args(args.iter().map(|arg| OsString::from_vec(arg.to_vec())))
    }

    #[test]
    fn the_padding_comes_off_each_side_before_the_grid_fits() {
        let mut font = Font::load("Menlo", 0);
        font.cell = (7.0, 14.0);
        let (width, height) = (80.0 * 7.0 + 12.0, 24.0 * 14.0 + 12.0);
        let fit = |width, height| grid_inside(NSSize::new(width, height), &font, 1.0);
        assert_eq!(fit(width, height), (80, 24));
        assert_eq!(fit(width - 0.5, height - 0.5), (79, 23));
        assert_eq!(fit(width + 6.5, height + 13.5), (80, 24));
    }

    #[test]
    fn the_grid_divides_pixels_so_a_new_scale_can_change_it() {
        // 6.336 points rounds to 6 pixels at scale 1 and 13 at scale 2, and Menlo's line of
        // 13.96875 points to 14 and 28 (spec.md 「レイアウト」).
        let font = Font::load("Menlo:h12:w6.336", 0);
        let content = NSSize::new(80.0 * 6.5 + 12.0, 24.0 * 14.0 + 12.0);
        assert_eq!(grid_inside(content, &font, 2.0), (80, 24));
        assert_eq!(grid_inside(content, &font, 1.0), (86, 24));
    }

    #[test]
    fn the_first_window_holds_80_by_24_cells_at_its_own_scale() {
        let font = Font::load("Menlo:h12:w6.336", 0);
        let height = 24.0 * 14.0 + 12.0;
        assert_eq!(
            first_content(&font, 1.0),
            NSSize::new(80.0 * 6.0 + 12.0, height)
        );
        assert_eq!(
            first_content(&font, 2.0),
            NSSize::new(80.0 * 6.5 + 12.0, height)
        );
        for scale in [1.0, 2.0] {
            let content = first_content(&font, scale);
            assert_eq!(grid_inside(content, &font, scale), (80, 24));
        }
    }

    #[test]
    fn the_cell_in_points_is_its_whole_pixels_divided_by_the_scale() {
        let mut font = Font::load("Menlo", 0);
        font.cell = (7.5, 14.0);
        assert_eq!(cell_points(&font, 2.0), (7.5, 14.0));
        assert_eq!(cell_points(&font, 1.0), (8.0, 14.0));
    }

    #[test]
    fn the_gui_takes_no_arguments() {
        assert_eq!(refuse(&[]), Ok(()));
        assert!(refuse(&[b"a.txt"]).is_err());
        assert!(refuse(&[b"\xff.txt"]).is_err());
        assert!(refuse(&[b"--instance", b"notes"]).is_err());
    }
}
