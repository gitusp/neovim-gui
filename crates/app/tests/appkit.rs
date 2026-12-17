//! Runs the GUI on the main thread with a real nvim, and drives it from another thread the way
//! AppKit and an input method would (testing.md 「crates/app の AppKit テスト」).
//!
//! The app never becomes active, because the active app takes the keys meant for the app that
//! the person at the keyboard is using (D17). The test starts the GUI with `run_inactive`, and
//! every wait fails if the app is active. `run_inactive` leaves the frame name empty, which keeps
//! AppKit from saving the window's frame, so the test leaves nothing in the defaults.

use std::ffi::{OsString, c_int, c_void};
use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{env, fs, panic, process, thread};

use dispatch2::run_on_main;
use neovim_gui::with_ui;
use neovim_gui_core::ui::Ui;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingDestination, NSDraggingInfo, NSEvent,
    NSEventModifierFlags, NSEventType, NSPasteboard, NSPasteboardWriting, NSView, NSWindow,
    NSWindowDidBecomeKeyNotification, NSWindowDidResignKeyNotification,
};
use objc2_core_foundation::{CFRetained, CFType, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGEvent,
    CGEventField, CGEventSource, CGEventSourceStateID, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGScrollEventUnit, CGWindowImageOption, CGWindowListOption,
    kCGColorSpaceSRGB,
};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventSendOptions, NSArray, NSAttributedString, NSDictionary,
    NSNotFound, NSNotificationCenter, NSNumber, NSObject, NSObjectProtocol, NSPoint, NSProcessInfo,
    NSRange, NSRect, NSRegistrationDomain, NSString, NSUInteger, NSURL, NSUserDefaults,
};

const WAIT: Duration = Duration::from_secs(10);

/// nvim takes at most 10 `-c`, so the <D-j> and <ScrollWheelDown> mappings and the NeovimGuiOpen
/// and NeovimGuiDrop autocmds come with `--cmd`.
const NVIM_ARGS: &[&str] = &[
    "--clean",
    "-n",
    "-i",
    "NONE",
    "--cmd",
    "nnoremap <D-j> <Cmd>let j = jobstart(['sleep', '2']) <Bar> while jobwait([j], 1)[0] == -1 <Bar> endwhile <Bar> hi Normal guibg=#00fe00<CR>",
    "--cmd",
    "lua vim.api.nvim_create_autocmd('User', { pattern = 'NeovimGuiOpen', callback = function(ev) vim.o.title = true vim.o.titlestring = 'open ' .. table.concat(vim.tbl_map(vim.fs.basename, ev.data.paths), ' ') end })",
    "--cmd",
    "lua vim.api.nvim_create_autocmd('User', { pattern = 'NeovimGuiDrop', callback = function(ev) vim.o.title = true vim.o.titlestring = 'drop ' .. table.concat(vim.tbl_map(vim.fs.basename, ev.data.paths), ' ') end })",
    "--cmd",
    SCALE_LUA,
    "--cmd",
    "lua local n = 0 vim.keymap.set('n', '<ScrollWheelDown>', function() n = n + 1 vim.o.title = true vim.o.titlestring = 'wheel ' .. n end)",
    "--cmd",
    MOUSE_LUA,
    "-c",
    "call setline(1, ['10', 'x', '██'])",
    "-c",
    "hi Faint gui=dim guifg=#fe0000 guibg=#0000fe | hi Plain guifg=#fe0000 guibg=#0000fe",
    "-c",
    "call matchadd('Faint', '^█') | call matchadd('Plain', '█$')",
    "-c",
    "nnoremap <D-s> <Cmd>set title titlestring=cmd-s<CR>",
    "-c",
    "nnoremap <C-Tab> <Cmd>set title titlestring=ctrl-tab<CR>",
    "-c",
    "inoremap <D-e> <Esc>",
    "-c",
    "nnoremap <D-r> <Cmd>set cursorline<Bar>hi CursorLine guibg=#ff0000<Bar>redraw<Bar>hi CursorLine guibg=#0000ff<CR>",
    "-c",
    "au FocusLost * set title titlestring=lost",
    "-c",
    "au FocusGained * set title titlestring=gained",
    "-c",
    "nnoremap <D-g> <Cmd>set columns=300 lines=100 title titlestring=resized<CR>",
];

/// `<D-h>` lays out the line AB as a 2x heading the way a plugin would, with no plugin (spec.md
/// 「大きさを変えて描く文字」): a pad after each char, and a reserved row of pads below it.
const SCALE_LUA: &str = "lua vim.keymap.set('n', '<D-h>', function() \
    vim.wo.cursorline = false \
    vim.api.nvim_set_hl(0, 'NeovimGuiScale200', { bold = true, fg = '#fe00fe' }) \
    vim.api.nvim_set_hl(0, 'NeovimGuiScalePad', { bold = true }) \
    vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'body', 'AB', 'tail' }) \
    local ns = vim.api.nvim_create_namespace('appkit_scale') \
    local pad = { ' ', 'NeovimGuiScalePad' } \
    vim.api.nvim_buf_set_extmark(0, ns, 1, 0, { end_col = 2, hl_group = 'NeovimGuiScale200' }) \
    vim.api.nvim_buf_set_extmark(0, ns, 1, 0, { \
        virt_lines = { { { string.rep(' ', vim.o.columns), 'NeovimGuiScalePad' } } } }) \
    for col = 1, 2 do \
        vim.api.nvim_buf_set_extmark(0, ns, 1, col, { virt_text = { pad }, \
            virt_text_pos = 'inline', right_gravity = false }) \
    end \
    vim.cmd('normal! gg0') \
end)";

/// `<MouseMove>` and `<LeftDrag>` count their runs, and `<D-m>` writes both counts to the title.
const MOUSE_LUA: &str = "lua local n = { move = 0, drag = 0 } \
    vim.keymap.set('n', '<MouseMove>', function() n.move = n.move + 1 end) \
    vim.keymap.set('n', '<LeftDrag>', function() n.drag = n.drag + 1 end) \
    vim.keymap.set('n', '<D-m>', function() \
        vim.o.titlestring = 'move ' .. n.move .. ' drag ' .. n.drag \
    end)";

const IMAGE_LUA: &str = "lua local function gui() \
    for _, ui in ipairs(vim.api.nvim_list_uis()) do \
        local client = vim.api.nvim_get_chan_info(ui.chan).client \
        if client and client.attributes and client.attributes.neovim_gui_image then \
            return ui.chan, client.attributes \
        end \
    end \
end \
local function digits(v) \
    return vim.fn.nr2char(0x300 + math.floor(v / 112)) .. vim.fn.nr2char(0x300 + v % 112) \
end \
local function cell(id, row, col, cols) \
    return ' ' .. digits(id) .. digits(row) .. digits(col) .. digits(cols) \
end \
vim.api.nvim_create_autocmd('User', { pattern = 'NeovimGuiImage', callback = function(ev) \
    local d = ev.data \
    vim.o.title = true \
    if d.error then vim.o.titlestring = 'image error ' .. d.error return end \
    local _, a = gui() \
    local cw, ch = tonumber(a.neovim_gui_cell_width), tonumber(a.neovim_gui_cell_height) \
    local cols = math.ceil(d.width / cw) \
    local rows = math.ceil(math.min(cols * cw, d.width) * d.height / d.width / ch) \
    local lines = { { { ' ', 'AppkitA' }, { ' ', 'AppkitB' } } } \
    for r = 0, rows - 1 do \
        local cells = {} \
        for c = 0, cols - 1 do cells[#cells + 1] = cell(d.id, r, c, cols) end \
        lines[#lines + 1] = { { table.concat(cells), 'NeovimGuiImage' } } \
    end \
    local ns = vim.api.nvim_create_namespace('appkit_image') \
    vim.api.nvim_buf_set_extmark(0, ns, vim.fn.line('$') - 1, 0, { virt_lines = lines }) \
    vim.o.titlestring = 'image ' .. cols .. 'x' .. rows \
end }) \
vim.keymap.set('n', '<D-i>', function() \
    vim.api.nvim_set_hl(0, 'NeovimGuiImage', { bold = true }) \
    vim.api.nvim_set_hl(0, 'AppkitA', { bg = '{a}' }) \
    vim.api.nvim_set_hl(0, 'AppkitB', { bg = '{b}' }) \
    vim.rpcnotify((gui()), 'neovim_gui_image_load', 1, {path}) \
end) \
vim.keymap.set('n', '<D-u>', function() \
    vim.rpcnotify((gui()), 'neovim_gui_image_unload', 1) \
    vim.o.titlestring = 'unloaded' \
end)";

const IMAGE_COLORS: [[u8; 4]; 2] = [[0x62, 0x7f, 0x2a, 0xff], [0x2d, 0x55, 0xd2, 0xff]];

/// Set once every check has passed, so that the GUI exiting any earlier fails the test.
static CHECKED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    fn atexit(callback: extern "C" fn()) -> c_int;
    fn _exit(status: c_int) -> !;
}

extern "C" fn fail_unless_checked() {
    if !CHECKED.load(Ordering::SeqCst) {
        eprintln!("appkit: the GUI exited before every check passed");
        // SAFETY: _exit ends the process without running the other exit handlers again.
        unsafe { _exit(1) };
    }
}

fn main() {
    // SAFETY: the handler only reads an atomic and may end the process.
    unsafe { atexit(fail_unless_checked) };
    // While the display sleeps, the window server hands back black images of another size.
    // caffeinate wakes the display, keeps it on, and exits with this process.
    Command::new("caffeinate")
        .args(["-d", "-u", "-w", &process::id().to_string()])
        .spawn()
        .expect("caffeinate starts");
    let dir = env::temp_dir().join(format!("neovim-gui-appkit-image-{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    let png = dir.join("halves.png");
    write_halves(&png);
    let image_lua = IMAGE_LUA
        .replace("{path}", &format!("{:?}", png.to_str().unwrap()))
        .replace("{a}", &hex(IMAGE_COLORS[0]))
        .replace("{b}", &hex(IMAGE_COLORS[1]));
    thread::spawn(move || {
        if panic::catch_unwind(|| checks(&dir)).is_err() {
            process::exit(1);
        }
    });
    let args = NVIM_ARGS.iter().copied().chain(["--cmd", &image_lua]);
    neovim_gui::run_inactive(args.map(OsString::from));
    eprintln!("appkit: the run loop stopped");
    process::exit(1);
}

fn checks(image_dir: &Path) {
    wait("the first frame", |ui| row(ui, 0).trim_end() == "10");

    // <D-r> makes nvim flush twice, with a red cursor line and then a blue one. Both flushes reach
    // the main queue while this block holds the main thread, so one turn of the run loop draws
    // both. The window must show the second with no further event (D19).
    let took = main_thread(|mtm| {
        let took = press_on(mtm, cmd('r'));
        thread::sleep(Duration::from_millis(200));
        took
    });
    assert!(took, "performKeyEquivalent: takes Cmd+r");
    wait("<D-r> leaves the cursor line blue", |ui| {
        ui.hl(0, 40).background == Some(BLUE)
    });
    let middle_of_row_0 = main_thread(|mtm| {
        let size = grid_window(mtm).frame().size;
        let rows = with_ui(|ui| ui.size().1);
        // The grid sits inside 6 points of padding (spec.md 「レイアウト」).
        let cell_height = (size.height - 12.0) / f64::from(rows);
        (size.width / 2.0, 6.0 + cell_height / 2.0)
    });
    wait_for_window(
        "the window shows the blue cursor line",
        middle_of_row_0,
        BLUE,
    );

    // Normal mode and the : cmdline take raw keys, whatever the input source is.
    press(CTRL_A);
    wait("<C-a> adds 1 to 10 once", |ui| {
        row(ui, 0).trim_end() == "11"
    });
    press(char_key('j'));
    wait("j moves the cursor down", |ui| ui.cursor() == (1, 0));
    type_keys(":w");
    wait("w lands in the : cmdline", |ui| {
        ui.cmdtype() == ":" && row(ui, ui.size().1 - 1).trim_end() == ":w"
    });
    press(ESC);
    wait("Esc leaves the cmdline", |ui| ui.mode() == "normal");

    assert!(press(cmd('s')), "performKeyEquivalent: takes Cmd+s");
    wait("<D-s> reaches nvim", |ui| ui.title() == "cmd-s");
    assert!(press(CTRL_TAB), "performKeyEquivalent: takes Ctrl+Tab");
    wait("<C-Tab> reaches nvim", |ui| ui.title() == "ctrl-tab");

    // AppKit posts these when the window loses or gains key status. Posting them stands in for
    // switching apps, which would bring the app to the front.
    post_key(false);
    wait("FocusLost runs when the window resigns key", |ui| {
        ui.title() == "lost"
    });
    post_key(true);
    wait("FocusGained runs when the window becomes key", |ui| {
        ui.title() == "gained"
    });
    let press_and_hold = main_thread(|_| {
        // SAFETY: NSRegistrationDomain is Foundation's name for the registered defaults.
        let registered = NSUserDefaults::standardUserDefaults()
            .volatileDomainForName(unsafe { NSRegistrationDomain });
        let value = registered.objectForKey(&NSString::from_str("ApplePressAndHoldEnabled"))?;
        Some(value.downcast::<NSNumber>().ok()?.boolValue())
    });
    assert_eq!(press_and_hold, Some(false), "R1.6 registers NO");
    println!("ok: ApplePressAndHoldEnabled is registered as NO");

    // The callbacks that macSKK makes, called directly.
    press(char_key('o'));
    wait("o opens a line in insert mode", |ui| {
        ui.mode() == "insert" && ui.cursor() == (2, 0)
    });
    set_marked_text("▽か", 2);
    assert_eq!(
        marked_range(),
        NSRange::new(0, 2),
        "setMarkedText makes a preedit"
    );
    // The content view fills the window, so the cell at row 2, column 0 starts 6 points of
    // padding and two cell heights below the window's top edge on screen.
    let start = main_thread(preedit_cell);
    assert!(
        (start.left - 6.0).abs() < 0.01 && (start.top - 6.0 - 2.0 * start.size.1).abs() < 0.01,
        "firstRectForCharacterRange gives the cell at row 2, column 0: {start:?}"
    );
    println!("ok: firstRectForCharacterRange gives the preedit's first cell on screen");
    // While this block holds the main thread, nvim's flush cannot draw 漢字, so the image shows
    // the window right after the commit. か covers columns 1 and 2 of row 2. Column 0 holds
    // nvim's cursor (R4.9).
    let changed = main_thread(|mtm| {
        insert_text_on(mtm, "漢字");
        thread::sleep(Duration::from_millis(200));
        start.off_background(&window_image(), 1.0..3.0, 10.5)
    });
    assert!(
        changed > 0,
        "right after insertText, before nvim's flush, the cells of か show only the row's background"
    );
    println!("ok: the committed preedit stays on screen until nvim's flush ({changed} pixels)");
    wait(
        "insertText sends the text, and the preedit never reached nvim",
        |ui| row(ui, 2).trim_end() == "漢字",
    );
    assert!(!has_marked_text(), "insertText clears the preedit");
    // ▽あ covers columns 4 to 6 of row 2, after 漢字, and its cursor stands in column 7.
    set_marked_text("▽あ", 2);
    assert!(has_marked_text());
    let after = main_thread(preedit_cell);
    wait_for_image("the preedit ▽あ shows after 漢字", |image| {
        after.off_background(image, 0.0..4.0, 10.5) > 0
    });
    press(cmd('e'));
    wait("a raw <D-e> leaves insert mode", |ui| ui.mode() == "normal");
    assert!(
        !has_marked_text(),
        "the route change to raw discards the preedit"
    );
    wait_for_image("the window drops the discarded preedit (R3.8)", |image| {
        after.off_background(image, 0.0..4.0, 10.5) == 0
    });
    wait(
        "the discarded preedit never reached nvim, and 11 stayed 11",
        |ui| row(ui, 2).trim_end() == "漢字" && row(ui, 0).trim_end() == "11",
    );

    // An app that is not active does not pass keys to the input source, even macSKK (D20), so
    // this only reports.
    press(char_key('A'));
    wait("A appends in insert mode", |ui| ui.mode() == "insert");
    press(char_key('a'));
    let marked = has_marked_text().then(marked_range);
    // macSKK confirms an Esc that is not bound to cancel as text (issue #4).
    insert_text("\u{1b}");
    wait("insertText of ESC leaves insert mode", |ui| {
        ui.mode() == "normal"
    });
    // nvim takes its input in order, so the line already holds whatever a put there.
    let line = main_thread(|_| with_ui(|ui| row(ui, 2).trim_end().to_owned()));
    println!(
        "interpretKeyEvents: with the current input source, a made the line {line:?} with marked \
         text {marked:?}"
    );

    // かな from the last column moves 4 columns left, so that its end cursor takes the last
    // column. With no preedit, firstRectForCharacterRange gives the cursor's cell, so the cursor
    // in the fifth column from the right shows where the moved preedit must start. The line holds
    // spaces, so those columns show only the row's background until the preedit draws there.
    press(char_key('o'));
    wait("o opens a line below 漢字 in insert mode", |ui| {
        ui.mode() == "insert" && ui.cursor() == (3, 0)
    });
    let cols = main_thread(|_| with_ui(|ui| ui.size().0));
    insert_text(&" ".repeat(usize::from(cols - 5)));
    wait("the cursor reaches the fifth column from the right", |ui| {
        ui.cursor() == (3, cols - 5)
    });
    let fifth = main_thread(preedit_cell);
    insert_text("    ");
    wait("the cursor reaches the last column", |ui| {
        ui.cursor() == (3, cols - 1)
    });
    set_marked_text("かな", 2);
    // The check stops half a cell short of the last column, where the frame's cursor stands. The
    // row's background shows three cells to the left, in the spaces.
    wait_for_image(
        "かな shows in the four columns left of the last one",
        |image| fifth.off_background(image, 0.0..3.5, -2.5) > 0,
    );
    let moved = main_thread(preedit_cell);
    assert!(
        (moved.left - fifth.left).abs() < 0.01 && (moved.top - fifth.top).abs() < 0.01,
        "firstRectForCharacterRange gives the moved preedit's first cell {fifth:?}: {moved:?}"
    );
    println!("ok: firstRectForCharacterRange gives the first cell of a preedit moved left");
    press(cmd('e'));
    wait("a raw <D-e> leaves insert mode over かな", |ui| {
        ui.mode() == "normal"
    });

    // Both █ are #fe0000 on #0000fe, and the dim one draws halfway to its background (D25).
    let r = main_thread(|_| {
        with_ui(|ui| {
            (0..ui.size().1)
                .find(|&r| row(ui, r).starts_with("██"))
                .expect("a row starts with ██")
        })
    });
    // The grid sits inside 6 points of padding (spec.md 「レイアウト」).
    let cell = start.size;
    let top = 6.0 + f64::from(r) * cell.1;
    let center = |col: f64| (6.0 + (col + 0.5) * cell.0, top + cell.1 / 2.0);
    wait_for_window("the plain █ shows its foreground", center(1.0), 0xfe0000);
    // Menlo's █ starts about 1.75 points below the cell's top edge. The rects fill the cell (R4.10).
    wait_for_window(
        "the plain █ fills its cell up to the top edge",
        (center(1.0).0, top + 1.0),
        0xfe0000,
    );
    wait_for_window(
        "the dim █ shows the color halfway to its background",
        center(0.0),
        0x7f007f,
    );

    // <D-j> waits 2 s on a job, and nvim flushes about 870 times a second meanwhile (D27).
    let center = main_thread(|mtm| {
        let size = grid_window(mtm).frame().size;
        (size.width / 2.0, size.height / 2.0)
    });
    let pressed = Instant::now();
    assert!(press(cmd('j')), "performKeyEquivalent: takes Cmd+j");
    wait_for_window_within(
        "the window shows the background that <D-j> sets after its 2 s wait",
        center,
        0x00fe00,
        pressed,
        Duration::from_secs(4),
    );

    let window = main_thread(|_| with_ui(|ui| ui.size()));
    assert!(press(cmd('g')), "performKeyEquivalent: takes Cmd+g");
    wait(
        "the grid goes back to the window's size after set columns and lines",
        |ui| ui.title() == "resized" && ui.size() == window,
    );

    let dir = env::temp_dir().join(format!("neovim-gui-appkit-{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    let files = ["a.txt", "b.txt"].map(|name| {
        let file = dir.join(name);
        fs::write(&file, "").unwrap();
        file
    });
    open_documents(&files);
    wait("one Open brings both files to NeovimGuiOpen", |ui| {
        ui.title() == "open a.txt b.txt"
    });
    drop_files(&files);
    wait("one Drop brings both files to NeovimGuiDrop", |ui| {
        ui.title() == "drop a.txt b.txt"
    });
    // nvim takes requests in order, so once : shows, all that the drop sent has run. Neither
    // NeovimGuiOpen nor FocusGained changed the title after NeovimGuiDrop.
    type_keys(":");
    wait("the title that NeovimGuiDrop set stays", |ui| {
        ui.cmdtype() == ":" && ui.title() == "drop a.txt b.txt"
    });
    press(ESC);
    wait("<Esc> leaves the cmdline", |ui| ui.mode() == "normal");
    fs::remove_dir_all(&dir).unwrap();

    // A Block on a wide char covers both of its cells. Normal mode draws one, and so does insert
    // mode with an empty guicursor (spec.md 「UI の状態」). The preedit a, with its cursor before
    // it, covers only the left half of 漢, and the frame's cursor must not show in the right half
    // (issue #106). The cursor line is on, so the right half is first taken with the cursor at
    // the end of the same row.
    let right_half = |image: &WindowImage| start.pixels(image, 1.0..2.0);
    let off_the_line = right_half(&window_image());
    type_keys("ggjj$");
    wait("the cursor ends the row of 漢字", |ui| {
        ui.cursor().0 == 2 && ui.cursor().1 >= 2
    });
    wait_for_image("the cursor line takes the row of 漢字", |image| {
        right_half(image) != off_the_line
    });
    let bare = right_half(&window_image());
    press(char_key('0'));
    wait("0 puts the cursor on 漢", |ui| ui.cursor() == (2, 0));
    wait_for_image("the Block covers the right half of 漢 too", |image| {
        right_half(image) != bare
    });
    set_marked_text("a", 0);
    wait_for_image(
        "under the preedit a, the right half of 漢 shows without the frame's cursor",
        |image| right_half(image) == bare,
    );
    set_marked_text("", 0);

    scaled_heading(start.size);
    image_cells(start.size);
    fs::remove_dir_all(image_dir).unwrap();
    mouse(start.size);

    // Quitting asks nvim first, and the GUI ends only when nvim does.
    terminate();
    wait("terminate: with changes shows nvim's prompt", |ui| {
        (0..ui.size().1).any(|r| row(ui, r).contains("Save changes"))
    });
    // nvim 0.12.6 reports the prompt as cmdtype -, which takes raw keys, so c answers it even when
    // the input method is in kana mode.
    press(char_key('c'));
    wait("c cancels the prompt", |ui| ui.mode() == "normal");
    type_keys(":set nomod");
    press(RETURN);
    wait("the buffer has no changes", |ui| {
        !row(ui, ui.size().1 - 2).contains("[+]")
    });
    println!("ok: the app was not active at any wait, from the first frame to the end");
    CHECKED.store(true, Ordering::SeqCst);
    terminate();
    thread::sleep(WAIT);
    eprintln!("appkit: the GUI did not exit within {WAIT:?} of terminate: without changes");
    process::exit(1);
}

/// The 2x heading that `<D-h>` lays out draws over its reserved row, and so do the cursor and the
/// preedit on it (R9.2, R9.7, R9.8, R9.9). `cell` is the cell's size in points.
fn scaled_heading(cell: (f64, f64)) {
    assert!(press(cmd('h')), "performKeyEquivalent: takes Cmd+h");
    wait(
        "<D-h> lays out AB as a 2x heading over a reserved row",
        |ui| ui.cursor() == (0, 0) && row(ui, 1).starts_with("A B "),
    );
    // The grid sits inside 6 points of padding (spec.md 「レイアウト」). Row 1 holds AB, and row 2
    // is the reserved row.
    let text = 6.0 + cell.1;
    let reserved = text + cell.1;
    let magenta = 0xfe00fe;
    let px = |points: f64, scale: f64| (points * scale) as usize;
    let count = |image: &WindowImage, cols: Range<f64>, color: Option<u32>| {
        let xs =
            px(6.0 + cols.start * cell.0, image.scale)..px(6.0 + cols.end * cell.0, image.scale);
        let ys = px(reserved, image.scale)..px(reserved + cell.1, image.scale);
        // Column 20 of the reserved row is a pad, which shows the default background.
        let background = image.color((6.0 + 20.5 * cell.0, reserved + cell.1 / 2.0));
        ys.flat_map(|y| xs.clone().map(move |x| (x, y)))
            .filter(|&(x, y)| match color {
                Some(color) => image.pixel(x, y) == color,
                None => image.pixel(x, y) != background,
            })
            .count()
    };
    wait_for_image("the 2x glyphs reach down into the reserved row", |image| {
        count(image, 0.0..4.0, Some(magenta)) > 0
    });

    press(char_key('j'));
    wait("j puts the cursor on A", |ui| ui.cursor() == (1, 0));
    // A's span is 2 cells wide, and the block covers it over both rows in A's foreground. The
    // bottom left corner of the reserved row is below A's glyph.
    wait_for_window(
        "the block on A covers the reserved row below A",
        (6.0 + 1.0, reserved + cell.1 - 1.0),
        magenta,
    );
    let on_a = main_thread(preedit_cell);
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    assert!(
        near(on_a.left, 6.0)
            && near(on_a.top, text)
            && near(on_a.size.0, 2.0 * cell.0)
            && near(on_a.size.1, 2.0 * cell.1),
        "firstRectForCharacterRange gives A's span over both rows: {on_a:?}"
    );
    println!("ok: firstRectForCharacterRange gives A's span over both rows");

    press(char_key('A'));
    wait("A appends to the heading in insert mode", |ui| {
        ui.mode() == "insert" && ui.cursor() == (1, 4)
    });
    // か takes columns 4 to 7 at 2x. The bar cursors of the frame and of the preedit's end are
    // at columns 4 and 8, so columns 5 to 7 of the reserved row show only the glyph.
    assert_eq!(count(&window_image(), 5.0..8.0, None), 0);
    set_marked_text("か", 1);
    wait_for_image(
        "the preedit at 2x reaches down into the reserved row",
        |image| count(image, 5.0..8.0, None) > 0,
    );
    let preedit = main_thread(preedit_cell);
    assert!(
        near(preedit.left, 6.0 + 4.0 * cell.0)
            && near(preedit.top, text)
            && near(preedit.size.0, 4.0 * cell.0)
            && near(preedit.size.1, 2.0 * cell.1),
        "firstRectForCharacterRange gives か's span at 2x over both rows: {preedit:?}"
    );
    println!("ok: firstRectForCharacterRange gives the 2x preedit's first char");
    press(cmd('e'));
    wait("a raw <D-e> leaves insert mode over the heading", |ui| {
        ui.mode() == "normal"
    });
}

/// A click on the reserved row of the heading that `<D-h>` laid out goes to the char drawn there
/// (R11.1, R11.3). Column 3 of the reserved row is under B's right half, and nvim puts the cursor
/// on A for any cell of the reserved row. No click goes while nvim says mouse_off (R11.2). nvim
/// takes requests in order, so such a click would have moved the cursor before mouse_on. A mouse
/// wheel's 2.6 lines go as 3 events (R11.5). `mouseMoved:` runs `<MouseMove>` only under
/// `mousemoveevent`, once for each change of cell (R11.4), and `mouseDragged:` runs `<LeftDrag>`
/// once for each change of cell after the press (R11.1). `cell` is the cell's size in points.
fn mouse(cell: (f64, f64)) {
    let center = |row: f64, col: f64| (6.0 + (col + 0.5) * cell.0, 6.0 + (row + 0.5) * cell.1);
    press(char_key('0'));
    wait("0 puts the cursor on A", |ui| ui.cursor() == (1, 0));
    click(center(2.0, 3.0));
    wait(
        "a click on the reserved row under B puts the cursor on B",
        |ui| ui.cursor() == (1, 2),
    );

    type_keys(":set mouse=");
    press(RETURN);
    wait("mouse= turns the mouse off", |ui| {
        ui.mode() == "normal" && !ui.mouse()
    });
    click(center(1.0, 0.0));
    type_keys(":set mouse=a");
    press(RETURN);
    wait("mouse=a turns the mouse on again", |ui| {
        ui.mode() == "normal" && ui.mouse()
    });
    let cursor = main_thread(|_| with_ui(|ui| ui.cursor()));
    assert_eq!(cursor, (1, 2), "a click under mouse_off moved the cursor");
    println!("ok: a click under mouse_off leaves the cursor on B");

    wheel_down();
    wait("<ScrollWheelDown> runs once for each of 3 events", |ui| {
        ui.title() == "wheel 3"
    });

    // Row 3 holds tail. nvim takes its input in order, so <D-m> writes the counts of every event
    // that the view passed on before it.
    let on_tail = |kind, col| (kind, center(3.0, col));
    let moves = [5.0, 5.0, 6.0, 6.0].map(|col| on_tail(NSEventType::MouseMoved, col));
    mouse_events(&moves);
    press(cmd('m'));
    wait(
        "mouseMoved: runs no <MouseMove> without mousemoveevent",
        |ui| ui.title() == "move 0 drag 0",
    );
    type_keys(":set mousemoveevent");
    press(RETURN);
    wait("mousemoveevent reaches the GUI", |ui| {
        ui.mode() == "normal" && ui.mousemoveevent()
    });
    mouse_events(&moves);
    press(cmd('m'));
    wait(
        "mouseMoved: twice over each of 2 cells runs <MouseMove> 2 times",
        |ui| ui.title() == "move 2 drag 0",
    );

    // nvim runs a press at the cell of the last event it has taken, so the drags go only after
    // the press has run. The drag ends on the press's cell, because nvim selects up to a release
    // on any other cell, even after a mapping took the drags.
    mouse_events(&[on_tail(NSEventType::LeftMouseDown, 1.0)]);
    wait("mouseDown: on the a of tail puts the cursor there", |ui| {
        ui.cursor() == (3, 1)
    });
    mouse_events(&[
        on_tail(NSEventType::LeftMouseDragged, 1.0),
        on_tail(NSEventType::LeftMouseDragged, 2.0),
        on_tail(NSEventType::LeftMouseDragged, 2.0),
        on_tail(NSEventType::LeftMouseDragged, 1.0),
        on_tail(NSEventType::LeftMouseUp, 1.0),
    ]);
    press(cmd('m'));
    wait(
        "mouseDragged: on the press's cell, twice on the next, and back runs <LeftDrag> 2 times",
        |ui| ui.title() == "move 2 drag 2" && ui.cursor() == (3, 1),
    );
}

/// Passes a left click at `point` to the view's mouseDown: and mouseUp:.
fn click(point: (f64, f64)) {
    mouse_events(&[
        (NSEventType::LeftMouseDown, point),
        (NSEventType::LeftMouseUp, point),
    ]);
}

/// Passes each event, at its point in points from the view's top left, to the view's method for
/// its type, as AppKit does in the key window.
fn mouse_events(events: &[(NSEventType, (f64, f64))]) {
    main_thread(|mtm| {
        let window = grid_window(mtm);
        let view = grid_view(mtm);
        for &(kind, point) in events {
            let from_bottom = NSPoint::new(point.0, view.bounds().size.height - point.1);
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,
                view.convertPoint_toView(from_bottom, None),
                NONE,
                NSProcessInfo::processInfo().systemUptime(),
                window.windowNumber(),
                None,
                0,
                1,
                1.0,
            )
            .expect("AppKit makes a mouse event");
            match kind {
                NSEventType::LeftMouseDown => view.mouseDown(&event),
                NSEventType::LeftMouseDragged => view.mouseDragged(&event),
                NSEventType::LeftMouseUp => view.mouseUp(&event),
                NSEventType::MouseMoved => view.mouseMoved(&event),
                _ => panic!("no method for {kind:?}"),
            }
        }
    });
}

/// Passes a mouse wheel's event of 2.6 lines down to the view's scrollWheel:. CoreGraphics makes
/// the event only with whole lines, so the fixed-point amount is set afterwards. The event comes
/// from a private source, so the keyboard's state in other apps stays out of it.
fn wheel_down() {
    main_thread(|mtm| {
        let source = CGEventSource::new(CGEventSourceStateID::Private)
            .expect("CoreGraphics makes a private event source");
        let lines =
            CGEvent::new_scroll_wheel_event2(Some(&source), CGScrollEventUnit::Line, 1, -3, 0, 0)
                .expect("CoreGraphics makes a scroll event");
        let axis = CGEventField::ScrollWheelEventFixedPtDeltaAxis1;
        CGEvent::set_double_value_field(Some(&lines), axis, -2.6);
        let event = NSEvent::eventWithCGEvent(&lines).expect("AppKit reads the scroll event");
        let delta = event.scrollingDeltaY();
        assert!(
            !event.hasPreciseScrollingDeltas() && (delta + 2.6).abs() < 0.01,
            "a mouse wheel's event of 2.6 lines down, not {delta}"
        );
        grid_view(mtm).scrollWheel(&event);
    });
}

/// The window's colors pass through the display's color transform, so each half of the image is
/// compared with the reference cell of the same color in the same image.
fn image_cells(cell: (f64, f64)) {
    assert!(press(cmd('i')), "performKeyEquivalent: takes Cmd+i");
    wait("the reply to the load places 2 x 1 image cells", |ui| {
        ui.title() == "image 2x1"
    });
    let image_row = main_thread(|_| {
        with_ui(|ui| {
            (0..ui.size().1)
                .find(|&r| ui.hl(r, 0).image)
                .expect("a row of image cells")
        })
    });
    let at = |row: u16| Cell {
        left: 6.0,
        top: 6.0 + f64::from(row) * cell.1,
        size: cell,
    };
    let center = |row: u16, col: f64| (6.0 + (col + 0.5) * cell.0, at(row).top + cell.1 / 2.0);
    let reference = image_row - 1;
    wait_for_image("each image cell shows its half of the image", |image| {
        (0..2).all(|col| {
            let col = f64::from(col);
            image.color(center(image_row, col)) == image.color(center(reference, col))
        })
    });
    let image = window_image();
    let colors = [0.0, 1.0, 5.0].map(|col| image.color(center(reference, col)));
    assert!(
        colors[0] != colors[1] && !colors[..2].contains(&colors[2]),
        "the halves and the background differ: {colors:06x?}"
    );

    assert!(press(cmd('u')), "performKeyEquivalent: takes Cmd+u");
    wait("<D-u> unloads the image", |ui| ui.title() == "unloaded");
    wait_for_image("the image cells show the background only", |image| {
        let background = image.color(center(image_row, 5.0));
        let cells = at(image_row).pixels(image, 0.0..2.0);
        cells.iter().all(|&pixel| pixel == background)
    });
}

fn write_halves(path: &Path) {
    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCGImagePropertyDPIWidth: &'static NSString;
        static kCGImagePropertyDPIHeight: &'static NSString;
        fn CGImageDestinationCreateWithURL(
            url: &NSURL,
            ty: &NSString,
            count: usize,
            options: Option<&NSDictionary<NSString, NSNumber>>,
        ) -> Option<NonNull<CFType>>;
        fn CGImageDestinationAddImage(
            destination: &CFType,
            image: &CGImage,
            properties: Option<&NSDictionary<NSString, NSNumber>>,
        );
        fn CGImageDestinationFinalize(destination: &CFType) -> bool;
    }
    let side = 28;
    let mut bgra: Vec<u8> = (0..side * side)
        .flat_map(|i| IMAGE_COLORS[usize::from(i % side >= side / 2)])
        .collect();
    // SAFETY: kCGColorSpaceSRGB is a valid color space name.
    let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    let info = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0;
    // SAFETY: `bgra` holds `side` rows of `side * 4` bytes and outlives the context.
    let context = unsafe {
        CGBitmapContextCreate(
            bgra.as_mut_ptr().cast::<c_void>(),
            side,
            side,
            8,
            side * 4,
            srgb.as_deref(),
            info,
        )
    }
    .expect("CoreGraphics makes an 8-bit BGRA context");
    let image = CGBitmapContextCreateImage(Some(&context)).expect("CoreGraphics makes the image");
    let dpi = NSNumber::numberWithInt(144);
    // SAFETY: the keys are ImageIO's constants, the destination is a new CF object that this
    // function owns, and the other arguments are valid objects.
    unsafe {
        let properties = NSDictionary::from_slices(
            &[kCGImagePropertyDPIWidth, kCGImagePropertyDPIHeight],
            &[&*dpi, &*dpi],
        );
        let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap()));
        let destination =
            CGImageDestinationCreateWithURL(&url, &NSString::from_str("public.png"), 1, None)
                .map(|d| CFRetained::from_raw(d))
                .expect("ImageIO writes PNG");
        CGImageDestinationAddImage(&destination, &image, Some(&properties));
        assert!(
            CGImageDestinationFinalize(&destination),
            "ImageIO writes {path:?}"
        );
    }
}

fn hex([b, g, r, _]: [u8; 4]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn open_documents(files: &[PathBuf]) {
    const K_CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
    const K_AE_OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
    const KEY_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
    const K_AUTO_GENERATE_RETURN_ID: i16 = -1;
    const K_ANY_TRANSACTION_ID: i32 = 0;
    // The Apple Event Manager runs the handler of an event that a process sends itself on the
    // sending thread, so the event goes out from the main thread.
    main_thread(|_| {
        let urls = NSAppleEventDescriptor::listDescriptor();
        for (index, file) in (1..).zip(files) {
            let url = NSURL::fileURLWithPath(&NSString::from_str(file.to_str().unwrap()));
            urls.insertDescriptor_atIndex(
                &NSAppleEventDescriptor::descriptorWithFileURL(&url),
                index,
            );
        }
        let target = NSAppleEventDescriptor::currentProcessDescriptor();
        // SAFETY: the arguments match appleEventWithEventClass:eventID:targetDescriptor:returnID:
        // transactionID: and setParamDescriptor:forKeyword:, whose bindings need
        // objc2-core-services.
        let event: Retained<NSAppleEventDescriptor> = unsafe {
            msg_send![NSAppleEventDescriptor::class(), appleEventWithEventClass: K_CORE_EVENT_CLASS, eventID: K_AE_OPEN_DOCUMENTS, targetDescriptor: &*target, returnID: K_AUTO_GENERATE_RETURN_ID, transactionID: K_ANY_TRANSACTION_ID]
        };
        let () =
            unsafe { msg_send![&event, setParamDescriptor: &*urls, forKeyword: KEY_DIRECT_OBJECT] };
        // The send returns errAETimeout within milliseconds, and AppKit still calls
        // application:openURLs: on the main thread. The title that the caller waits for is the
        // check.
        let _ = event.sendEventWithOptions_timeout_error(NSAppleEventSendOptions::NoReply, 10.0);
    });
}

define_class!(
    /// The NSDraggingInfo that AppKit passes a drag destination, reduced to its pasteboard.
    // SAFETY: NSObject has no subclassing requirements, and Drag does not implement Drop.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Retained<NSPasteboard>]
    struct Drag;

    impl Drag {
        // SAFETY: the signature matches draggingPasteboard.
        #[unsafe(method_id(draggingPasteboard))]
        fn dragging_pasteboard(&self) -> Retained<NSPasteboard> {
            self.ivars().clone()
        }
    }

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for Drag {}
);

// SAFETY: the view sends Drag only draggingPasteboard. Declaring the protocol in define_class!
// would make Drag define all of its required methods.
unsafe impl NSDraggingInfo for Drag {}

impl Drag {
    fn new(mtm: MainThreadMarker, pasteboard: Retained<NSPasteboard>) -> Retained<Drag> {
        let this = Drag::alloc(mtm).set_ivars(pasteboard);
        // SAFETY: NSObject's init has this signature.
        unsafe { msg_send![super(this), init] }
    }
}

/// Drags the files onto the view through an NSDraggingInfo on a pasteboard of the test's own
/// (R8.5). The title that the caller waits for shows what reached nvim.
fn drop_files(files: &[PathBuf]) {
    let (entered, performed) = main_thread(|mtm| {
        let view = grid_view(mtm);
        let pasteboard = NSPasteboard::pasteboardWithUniqueName();
        let drag = Drag::new(mtm, pasteboard.clone());
        let info = ProtocolObject::from_ref(&*drag);
        pasteboard.clearContents();
        let urls: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = files
            .iter()
            .map(|file| {
                let url = NSURL::fileURLWithPath(&NSString::from_str(file.to_str().unwrap()));
                ProtocolObject::from_retained(url)
            })
            .collect();
        pasteboard.writeObjects(&NSArray::from_retained_slice(&urls));
        let entered = view.draggingEntered(info);
        let performed = view.performDragOperation(info);
        // SAFETY: releaseGlobally takes no arguments and returns nothing. objc2-app-kit has no
        // binding for it.
        let () = unsafe { msg_send![&pasteboard, releaseGlobally] };
        (entered, performed)
    });
    assert_eq!(entered, NSDragOperation::Copy, "file URLs are a drop");
    assert!(performed, "performDragOperation: takes the file URLs");
}

/// Asks the app to quit, as the Dock's Quit does.
fn terminate() {
    main_thread(|mtm| NSApplication::sharedApplication(mtm).terminate(None));
}

/// Posts the notification that AppKit sends the window's delegate when the window becomes key
/// or stops being key.
fn post_key(became: bool) {
    main_thread(|mtm| {
        let window = grid_window(mtm);
        // SAFETY: the statics are AppKit's notification names, and their object is the window.
        unsafe {
            let name = if became {
                NSWindowDidBecomeKeyNotification
            } else {
                NSWindowDidResignKeyNotification
            };
            NSNotificationCenter::defaultCenter().postNotificationName_object(name, Some(&window));
        }
    });
}

/// Runs `f` on the main thread, between turns of the GUI's run loop. A panic in `f` comes back to
/// the test thread, because unwinding out of the main queue aborts.
fn main_thread<R: Send>(f: impl FnOnce(MainThreadMarker) -> R + Send) -> R {
    run_on_main(|mtm| panic::catch_unwind(AssertUnwindSafe(|| f(mtm))))
        .unwrap_or_else(|payload| panic::resume_unwind(payload))
}

/// Waits until `done` holds for the GUI's screen state. Every check also asserts that the app is
/// not active.
fn wait(what: &str, done: impl Fn(&Ui) -> bool + Sync) {
    let deadline = Instant::now() + WAIT;
    while !main_thread(|mtm| {
        assert!(
            !NSApplication::sharedApplication(mtm).isActive(),
            "the app became active before {what}"
        );
        with_ui(&done)
    }) {
        if Instant::now() > deadline {
            let screen = main_thread(|_| with_ui(dump));
            panic!("no {what} within {WAIT:?}. The screen:\n{screen}");
        }
        thread::sleep(Duration::from_millis(5));
    }
    println!("ok: {what}");
}

const BLUE: u32 = 0x0000ff;

/// Waits until the window server shows `color` at `point` in the GUI's window.
fn wait_for_window(what: &str, point: (f64, f64), color: u32) {
    wait_for_window_within(what, point, color, Instant::now(), WAIT);
}

/// `wait_for_window`, which fails unless the color shows within `limit` of `start`.
fn wait_for_window_within(
    what: &str,
    point: (f64, f64),
    color: u32,
    start: Instant,
    limit: Duration,
) {
    loop {
        let shown = window_image().color(point);
        let late = start.elapsed() > limit;
        if shown == color && !late {
            break;
        }
        if late {
            panic!(
                "no {what} within {limit:?}. After {:?} the window shows #{shown:06x} there",
                start.elapsed()
            );
        }
        thread::sleep(Duration::from_millis(20));
    }
    println!("ok: {what}");
}

fn wait_for_image(what: &str, done: impl Fn(&WindowImage) -> bool) {
    let start = Instant::now();
    loop {
        if done(&window_image()) {
            break;
        }
        assert!(start.elapsed() <= WAIT, "no {what} within {WAIT:?}");
        thread::sleep(Duration::from_millis(20));
    }
    println!("ok: {what}");
}

/// A grid cell in the window, in points from the window's top left corner.
#[derive(Clone, Copy, Debug)]
struct Cell {
    left: f64,
    top: f64,
    size: (f64, f64),
}

fn preedit_cell(mtm: MainThreadMarker) -> Cell {
    let view = grid_view(mtm);
    // SAFETY: the arguments match firstRectForCharacterRange:actualRange:.
    let rect: NSRect = unsafe {
        msg_send![&view, firstRectForCharacterRange: NSRange::new(0, 0), actualRange: std::ptr::null_mut::<NSRange>()]
    };
    let window = view.window().expect("the view is in a window").frame();
    Cell {
        left: rect.origin.x - window.origin.x,
        top: window.origin.y + window.size.height - (rect.origin.y + rect.size.height),
        size: (rect.size.width, rect.size.height),
    }
}

impl Cell {
    /// How many pixels inside the cells of `cols`, counted from this one, differ from the row's
    /// background, which shows at `background` cells from this one.
    fn off_background(self, image: &WindowImage, cols: Range<f64>, background: f64) -> usize {
        let (width, height) = self.size;
        let background = image.color((self.left + background * width, self.top + height / 2.0));
        self.pixels(image, cols)
            .into_iter()
            .filter(|&pixel| pixel != background)
            .count()
    }

    /// The pixels inside the cells of `cols`, counted from this one, row by row.
    fn pixels(self, image: &WindowImage, cols: Range<f64>) -> Vec<u32> {
        let (width, height) = self.size;
        let px = |points: f64| (points * image.scale) as usize;
        let xs = px(self.left + cols.start * width)..px(self.left + cols.end * width);
        let ys = px(self.top)..px(self.top + height);
        ys.flat_map(|y| xs.clone().map(move |x| image.pixel(x, y)))
            .collect()
    }
}

/// What the window server shows in a window, as BGRA rows.
struct WindowImage {
    bgra: Vec<u8>,
    width: usize,
    /// Pixels per point.
    scale: f64,
}

impl WindowImage {
    /// The sRGB color, as 0xRRGGBB, at `(x, y)` in points from the window's top left.
    fn color(&self, (x, y): (f64, f64)) -> u32 {
        self.pixel((x * self.scale) as usize, (y * self.scale) as usize)
    }

    fn pixel(&self, x: usize, y: usize) -> u32 {
        let i = (y * self.width + x) * 4;
        let b = &self.bgra;
        u32::from_be_bytes([0, b[i + 2], b[i + 1], b[i]])
    }
}

/// The window server's image of the GUI's window. A block that holds the main thread can call it
/// too. Every image also asserts that the app is not active.
fn window_image() -> WindowImage {
    let (number, width) = main_thread(|mtm| {
        assert!(!NSApplication::sharedApplication(mtm).isActive());
        let window = grid_window(mtm);
        (window.windowNumber(), window.frame().size.width)
    });
    let null = CGRect::new(
        CGPoint::new(f64::INFINITY, f64::INFINITY),
        CGSize::new(0.0, 0.0),
    );
    // ScreenCaptureKit replaces this call, but it only captures asynchronously.
    #[allow(deprecated)]
    let image = objc2_core_graphics::CGWindowListCreateImage(
        null,
        CGWindowListOption::OptionIncludingWindow,
        u32::try_from(number).expect("a window number is a CGWindowID"),
        CGWindowImageOption::BoundsIgnoreFraming | CGWindowImageOption::BestResolution,
    )
    .expect("the window server gives an image of the GUI's window");
    let (w, h) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
    let mut bgra = vec![0u8; w * h * 4];
    // SAFETY: kCGColorSpaceSRGB is a valid color space name.
    let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    let info = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0;
    // SAFETY: `bgra` holds `h` rows of `w * 4` bytes and outlives the context.
    let context = unsafe {
        CGBitmapContextCreate(
            bgra.as_mut_ptr().cast::<c_void>(),
            w,
            h,
            8,
            w * 4,
            srgb.as_deref(),
            info,
        )
    }
    .expect("CoreGraphics makes an 8-bit BGRA context");
    let bounds = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w as f64, h as f64));
    CGContext::draw_image(Some(&context), bounds, Some(&image));
    drop(context);
    WindowImage {
        bgra,
        width: w,
        scale: w as f64 / width,
    }
}

fn row(ui: &Ui, row: u16) -> String {
    (0..ui.size().0).map(|col| ui.cell(row, col)).collect()
}

fn dump(ui: &Ui) -> String {
    let (_, rows) = ui.size();
    let mut screen = format!(
        "mode {} cmdtype {:?} cursor {:?} title {:?}\n",
        ui.mode(),
        ui.cmdtype(),
        ui.cursor(),
        ui.title()
    );
    for r in 0..rows {
        screen += &format!("|{}|\n", row(ui, r));
    }
    screen
}

/// The window whose content view takes the input method's callbacks.
fn grid_window(mtm: MainThreadMarker) -> Retained<NSWindow> {
    NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .find(|window| {
            window
                .contentView()
                .is_some_and(|view| view.respondsToSelector(sel!(hasMarkedText)))
        })
        .expect("the GUI's window exists")
}

fn grid_view(mtm: MainThreadMarker) -> Retained<NSView> {
    grid_window(mtm)
        .contentView()
        .expect("the window has the grid")
}

#[derive(Clone, Copy)]
struct Key {
    code: u16,
    chars: &'static str,
    chars_ignoring_mods: &'static str,
    flags: NSEventModifierFlags,
}

const NONE: NSEventModifierFlags = NSEventModifierFlags(0);
const SHIFT: NSEventModifierFlags = NSEventModifierFlags::Shift;

const RETURN: Key = Key {
    code: 0x24,
    chars: "\r",
    chars_ignoring_mods: "\r",
    flags: NONE,
};
const ESC: Key = Key {
    code: 0x35,
    chars: "\u{1b}",
    chars_ignoring_mods: "\u{1b}",
    flags: NONE,
};
const CTRL_A: Key = Key {
    code: 0x00,
    chars: "\u{1}",
    chars_ignoring_mods: "a",
    flags: NSEventModifierFlags::Control,
};
const CTRL_TAB: Key = Key {
    code: 0x30,
    chars: "\t",
    chars_ignoring_mods: "\t",
    flags: NSEventModifierFlags::Control,
};

/// A key that types `c` on a US keyboard.
fn char_key(c: char) -> Key {
    let (code, chars, flags) = match c {
        'a' => (0x00, "a", NONE),
        'A' => (0x00, "A", SHIFT),
        'c' => (0x08, "c", NONE),
        'd' => (0x02, "d", NONE),
        'e' => (0x0E, "e", NONE),
        'g' => (0x05, "g", NONE),
        'h' => (0x04, "h", NONE),
        'i' => (0x22, "i", NONE),
        'j' => (0x26, "j", NONE),
        'm' => (0x2E, "m", NONE),
        'n' => (0x2D, "n", NONE),
        'o' => (0x1F, "o", NONE),
        'r' => (0x0F, "r", NONE),
        's' => (0x01, "s", NONE),
        't' => (0x11, "t", NONE),
        'u' => (0x20, "u", NONE),
        'v' => (0x09, "v", NONE),
        'w' => (0x0D, "w", NONE),
        ' ' => (0x31, " ", NONE),
        ':' => (0x29, ":", SHIFT),
        '$' => (0x15, "$", SHIFT),
        '0' => (0x1D, "0", NONE),
        '=' => (0x18, "=", NONE),
        _ => panic!("no key for {c:?}"),
    };
    Key {
        code,
        chars,
        chars_ignoring_mods: chars,
        flags,
    }
}

/// Cmd with the key that types `c`.
fn cmd(c: char) -> Key {
    Key {
        flags: NSEventModifierFlags::Command,
        ..char_key(c)
    }
}

fn type_keys(text: &str) {
    for c in text.chars() {
        press(char_key(c));
    }
}

/// Delivers a key as AppKit does in the key window: performKeyEquivalent: first, then sendEvent:
/// on to keyDown:. AppKit skips the first step in a background app (D17). Returns whether
/// performKeyEquivalent: took the key.
fn press(key: Key) -> bool {
    main_thread(|mtm| press_on(mtm, key))
}

/// `press`, from a block that already runs on the main thread.
fn press_on(mtm: MainThreadMarker, key: Key) -> bool {
    let window = grid_window(mtm);
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown,
        NSPoint::ZERO,
        key.flags,
        NSProcessInfo::processInfo().systemUptime(),
        window.windowNumber(),
        None,
        &NSString::from_str(key.chars),
        &NSString::from_str(key.chars_ignoring_mods),
        false,
        key.code,
    )
    .expect("AppKit makes a key event");
    if window.performKeyEquivalent(&event) {
        return true;
    }
    NSApplication::sharedApplication(mtm).sendEvent(&event);
    false
}

const NOT_FOUND: NSRange = NSRange::new(NSNotFound as NSUInteger, 0);

/// Marks `text` as macSKK does, with an attributed string and the cursor at `cursor`.
fn set_marked_text(text: &str, cursor: usize) {
    main_thread(|mtm| {
        let string = NSAttributedString::from_nsstring(&NSString::from_str(text));
        // SAFETY: the arguments match setMarkedText:selectedRange:replacementRange:.
        let () = unsafe {
            msg_send![&grid_view(mtm), setMarkedText: &*string, selectedRange: NSRange::new(cursor, 0), replacementRange: NOT_FOUND]
        };
    });
}

fn insert_text(text: &str) {
    main_thread(|mtm| insert_text_on(mtm, text));
}

/// `insert_text`, from a block that already runs on the main thread.
fn insert_text_on(mtm: MainThreadMarker, text: &str) {
    let string = NSString::from_str(text);
    // SAFETY: the arguments match insertText:replacementRange:.
    let () =
        unsafe { msg_send![&grid_view(mtm), insertText: &*string, replacementRange: NOT_FOUND] };
}

fn has_marked_text() -> bool {
    // SAFETY: hasMarkedText takes no arguments and returns BOOL.
    main_thread(|mtm| unsafe { msg_send![&grid_view(mtm), hasMarkedText] })
}

fn marked_range() -> NSRange {
    // SAFETY: markedRange takes no arguments and returns NSRange.
    main_thread(|mtm| unsafe { msg_send![&grid_view(mtm), markedRange] })
}
