//! Runs the GUI's binary with a login shell whose .zprofile starts a background job. The job
//! inherits nvim's stdout and outlives nvim, and the GUI still ends when nvim does (D28).

use std::fs;
use std::process::{self, Command};
use std::thread;
use std::time::{Duration, Instant};

#[test]
#[ignore = "fails until the GUI ends when nvim's process ends (D28)"]
fn the_gui_ends_with_nvim_while_a_background_job_holds_its_stdout() {
    let dir = std::env::temp_dir().join(format!("neovim-gui-exit-{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".zprofile"), "sleep 20 &!\n").unwrap();
    let ran = dir.join("ran");
    let mut gui = Command::new(env!("CARGO_BIN_EXE_neovim-gui"))
        .env("SHELL", "/bin/zsh")
        .env("ZDOTDIR", &dir)
        .args(["--instance", "", "--clean", "-n", "-i", "NONE", "-c"])
        .arg(format!("call writefile([], '{}')", ran.display()))
        .args(["-c", "qa!"])
        .spawn()
        .expect("start the GUI");
    let deadline = Instant::now() + Duration::from_secs(5);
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
    let nvim_ran = ran.exists();
    fs::remove_dir_all(&dir).unwrap();
    assert!(nvim_ran, "nvim runs the -c commands");
    let status = status.expect("the GUI ends within 5 s, while sleep 20 holds nvim's stdout");
    assert!(status.success(), "the GUI exits with 0: {status}");
}
