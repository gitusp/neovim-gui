//! Runs the GUI with `run_inactive` through a login shell whose .zprofile writes to stdout or reads
//! stdin before nvim starts. Neither touches the pipes to nvim, so nvim answers, and the GUI ends
//! with 0 after `qa!` (spec.md 「起動の順序」 step 1). `run_inactive` needs the main thread, so
//! the GUI runs in a child process of this test's own binary.

use std::io::Read;
use std::process::{self, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

/// Set in the child process, which runs the GUI.
const CHILD: &str = "NEOVIM_GUI_TEST_CHILD";

fn main() {
    if env::var_os(CHILD).is_some() {
        neovim_gui::run_inactive(env::args_os().skip(1));
        return;
    }

    // UTF-8 lead and continuation bytes read as the start of a msgpack map, array or string (D34).
    let (banner, banner_stderr) = run_gui("banner", "echo 'ようこそ'\n");
    let (read, read_stderr) = run_gui("read", "read -r _\n");
    assert_eq!(
        banner.map(|status| status.code()),
        Some(Some(0)),
        "the GUI ends with 0 after a banner. stderr: {banner_stderr}"
    );
    assert!(
        banner_stderr.contains("ようこそ"),
        "the banner reaches the GUI's stderr. stderr: {banner_stderr}"
    );
    assert_eq!(
        read.map(|status| status.code()),
        Some(Some(0)),
        "the GUI ends with 0 after .zprofile reads stdin. stderr: {read_stderr}"
    );
}

/// Runs the GUI with `-c qa!` through zsh with `zprofile`, and returns how it ended within 10 s,
/// if it did, and what it wrote to stderr.
fn run_gui(name: &str, zprofile: &str) -> (Option<ExitStatus>, String) {
    let dir = env::temp_dir().join(format!("neovim-gui-login-shell-{name}-{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".zprofile"), zprofile).unwrap();
    let mut gui = Command::new(env::current_exe().unwrap())
        .env(CHILD, "1")
        .env("SHELL", "/bin/zsh")
        .env("ZDOTDIR", &dir)
        .args(["--instance", "", "--clean", "-n", "-i", "NONE", "-c", "qa!"])
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the GUI");
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = gui.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() > deadline {
            let _ = gui.kill();
            let _ = gui.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let mut stderr = String::new();
    gui.stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    (status, stderr)
}
