//! Runs the GUI with `run_inactive` through a login shell whose .zprofile prints a line and then
//! leaves nvim out of PATH. The line reaches nvim's stdout, and the GUI still ends with 1 and tells
//! why (spec.md 「起動できないとき」). `run_inactive` needs the main thread, so the GUI runs in a
//! child process of this test's own binary.

use std::io::Read;
use std::process::{self, Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

/// Set in the child process, which runs the GUI.
const CHILD: &str = "NEOVIM_GUI_TEST_CHILD";

fn main() {
    if env::var_os(CHILD).is_some() {
        neovim_gui::run_inactive(env::args_os().skip(1));
        return;
    }
    let dir = env::temp_dir().join(format!("neovim-gui-cannot-start-{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(".zprofile"),
        "echo 'Welcome'\nPATH=/usr/bin:/bin\n",
    )
    .unwrap();
    let mut gui = Command::new(env::current_exe().unwrap())
        .env(CHILD, "1")
        .env("SHELL", "/bin/zsh")
        .env("HOME", &dir)
        .env("ZDOTDIR", &dir)
        .args(["--instance", "", "--clean", "-n", "-i", "NONE"])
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
    let status = status.expect("the GUI ends within 10 s");
    assert_eq!(
        status.code(),
        Some(1),
        "the GUI ends with 1. stderr: {stderr}"
    );
    assert!(
        stderr.contains("neovim-gui: ") && stderr.contains("exit status: 127"),
        "the GUI gives the shell's exit status. stderr: {stderr}"
    );
}
