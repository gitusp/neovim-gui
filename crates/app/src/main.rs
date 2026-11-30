mod font;
mod nvim;
mod session;

use std::cell::RefCell;
use std::{env, process};

use dispatch2::DispatchQueue;
use neovim_gui_core::font::grid_size;
use neovim_gui_core::rpc::Request;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSWindow, NSWindowButton,
    NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
};

use crate::font::{Font, STARTUP_GUIFONT};
use crate::nvim::Output;
use crate::session::Session;

/// The state of the GUI. Only the main thread touches it.
struct App {
    session: Session,
    font: Font,
    /// The `guifont` and `linespace` that built `font`.
    font_source: (String, i64),
    /// The grid size last sent to nvim in `UiAttach` or `TryResize`.
    size: (u16, u16),
    window: Retained<NSWindow>,
    shown: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Lends the App for one short step. AppKit calls that can call back into our classes, such as
/// showing the window, run outside this borrow.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with_borrow_mut(|app| {
        f(app
            .as_mut()
            .expect("main sets APP before NSApplication runs"))
    })
}

impl App {
    /// Handles messages up to the next flush, or returns None once nothing is left to decode.
    /// Returns Some(true) for the first frame to show (spec.md 「起動の順序」 steps 4 and 5).
    fn next_flush(&mut self) -> Option<bool> {
        if !self.session.until_flush() {
            return None;
        }
        let ui = &self.session.ui;
        if (ui.guifont(), ui.linespace()) != (self.font_source.0.as_str(), self.font_source.1) {
            self.font_source = (ui.guifont().to_owned(), ui.linespace());
            self.font = Font::load(&self.font_source.0, self.font_source.1);
            self.fit();
        }
        let title = self.session.ui.title();
        if self.window.title().to_string() != title {
            self.window.setTitle(&NSString::from_str(title));
        }
        let frame = self.session.ui.size() == self.size;
        // Step 4 draws each frame here (R4.7).
        let first = frame && !self.shown;
        self.shown |= frame;
        Some(first)
    }

    /// Sends `TryResize` when the window and the font give a new grid size (R6.1, R5.3).
    fn fit(&mut self) {
        let size = grid_size(content_size(&self.window), self.font.cell);
        if size != self.size {
            self.size = size;
            let (cols, rows) = size;
            self.session.nvim.send(&Request::TryResize { cols, rows });
        }
    }
}

fn on_output(output: Output) {
    let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
    let Output::Bytes(bytes) = output else {
        // R1.4
        NSApplication::sharedApplication(mtm).terminate(None);
        return;
    };
    with_app(|app| app.session.push(&bytes));
    while let Some(first) = with_app(App::next_flush) {
        if first {
            let window = with_app(|app| app.window.clone());
            window.makeKeyAndOrderFront(None);
            NSApplication::sharedApplication(mtm).activate();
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

        /// The window closes only when nvim exits (R6.4).
        // SAFETY: the signature matches windowShouldClose:.
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            with_app(|app| {
                app.session
                    .nvim
                    .send(&Request::Command("confirm qa".to_owned()))
            });
            false
        }
    }
);

impl WindowDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<WindowDelegate> {
        let this = WindowDelegate::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's init has this signature.
        unsafe { msg_send![super(this), init] }
    }
}

/// Creates the hidden window and restores the frame saved under `instance` (spec.md
/// 「ウィンドウとアプリ」).
fn create_window(mtm: MainThreadMarker, instance: &str, cell: (f64, f64)) -> Retained<NSWindow> {
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;
    let content = NSRect::new(NSPoint::ZERO, NSSize::new(80.0 * cell.0, 24.0 * cell.1));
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
    window
}

fn content_size(window: &NSWindow) -> (f64, f64) {
    let size = window
        .contentView()
        .expect("an NSWindow has a content view")
        .frame()
        .size;
    (size.width, size.height)
}

/// Splits off `--instance NAME` and keeps every other argument, in order, for nvim (R1.3).
fn parse_args(mut args: impl Iterator<Item = String>) -> Result<(String, Vec<String>), String> {
    let mut instance = "main".to_owned();
    let mut nvim_args = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--instance" {
            instance = args.next().ok_or("--instance needs a name")?;
        } else {
            nvim_args.push(arg);
        }
    }
    Ok((instance, nvim_args))
}

fn fail(message: &str) -> ! {
    eprintln!("neovim-gui: {message}");
    process::exit(1);
}

fn main() {
    let (instance, nvim_args) = parse_args(env::args().skip(1)).unwrap_or_else(|err| fail(&err));
    // R1.2: nvim starts first, and the window is built while it boots.
    let nvim = nvim::spawn(&nvim_args, |output| {
        DispatchQueue::main().exec_async(move || on_output(output));
    })
    .unwrap_or_else(|err| fail(&format!("cannot start nvim: {err}")));

    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);

    let font = Font::load(STARTUP_GUIFONT, 0);
    let window = create_window(mtm, &instance, font.cell);
    let size = grid_size(content_size(&window), font.cell);
    APP.set(Some(App {
        session: Session::start(nvim, size),
        font,
        font_source: (STARTUP_GUIFONT.to_owned(), 0),
        size,
        window: window.clone(),
        shown: false,
    }));
    // The delegate goes on last, because restoring the frame above resizes the window before APP
    // is set.
    let delegate = WindowDelegate::new(mtm);
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<(String, Vec<String>), String> {
        parse_args(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn instance_is_the_only_argument_kept_from_nvim() {
        let nvim = |args: &[&str]| args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        assert_eq!(parse(&["a.txt"]), Ok(("main".to_owned(), nvim(&["a.txt"]))));
        assert_eq!(
            parse(&["-c", "set ts=4", "--instance", "notes", "b"]),
            Ok(("notes".to_owned(), nvim(&["-c", "set ts=4", "b"])))
        );
        assert!(parse(&["--instance"]).is_err());
    }
}
