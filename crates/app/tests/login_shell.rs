//! Runs the GUI with `run_inactive` through a login shell whose .zprofile writes to stdout or reads
//! stdin before nvim starts. Neither touches the pipes to nvim, so nvim answers, and the GUI ends
//! with 0 after `qa!` (spec.md 「起動の順序」 step 1). A .zprofile that starts a background job
//! leaves it holding the pipe that is nvim's stdout, and the GUI still ends when nvim does (D28).
//! A .zprofile that prints a line and then leaves nvim out of PATH makes the GUI end with 1 and
//! tell why (spec.md 「起動できないとき」). `run_inactive` needs the main thread, so the GUI runs
//! in a child process of this test's own binary.

use std::fs::File;
use std::process::{self, Command, ExitStatus};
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
    let (banner, banner_stderr) = run_gui("banner", "echo 'ようこそ'\n", &["-c", "qa!"]);
    let (read, read_stderr) = run_gui("read", "read -r _\n", &["-c", "qa!"]);
    let (job, job_stderr) = run_gui("job", "sleep 20 &!\n", &["-c", "qa!"]);
    let (no_nvim, no_nvim_stderr) = run_gui("no-nvim", "echo 'Welcome'\nPATH=/usr/bin:/bin\n", &[]);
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
    assert_eq!(
        job.map(|status| status.code()),
        Some(Some(0)),
        "the GUI ends with 0 while sleep 20 holds nvim's stdout. stderr: {job_stderr}"
    );
    assert_eq!(
        no_nvim.map(|status| status.code()),
        Some(Some(1)),
        "the GUI ends with 1 without nvim in PATH. stderr: {no_nvim_stderr}"
    );
    assert!(
        no_nvim_stderr.contains("neovim-gui: ") && no_nvim_stderr.contains("exit status: 127"),
        "the GUI gives the shell's exit status. stderr: {no_nvim_stderr}"
    );
}

/// Runs the GUI through zsh with `zprofile`, and nvim with `nvim_args` after `--clean -n -i NONE`.
/// Returns how the GUI ended within 10 s, if it did, and what it wrote to stderr.
fn run_gui(name: &str, zprofile: &str, nvim_args: &[&str]) -> (Option<ExitStatus>, String) {
    let dir = env::temp_dir().join(format!("neovim-gui-login-shell-{name}-{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".zprofile"), zprofile).unwrap();
    // A file and not a pipe, which a job that .zprofile leaves behind would hold open.
    let stderr = dir.join("stderr");
    let mut gui = Command::new(env::current_exe().unwrap())
        .env(CHILD, "1")
        .env("SHELL", "/bin/zsh")
        .env("HOME", &dir)
        .env("ZDOTDIR", &dir)
        .args(["--instance", "", "--clean", "-n", "-i", "NONE"])
        .args(nvim_args)
        .stderr(File::create(&stderr).unwrap())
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
    let stderr = fs::read_to_string(stderr).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    (status, stderr)
}
