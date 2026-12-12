use std::ffi::{OsStr, OsString, c_int, c_void};
use std::io::{self, ErrorKind, PipeReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::{env, ptr, thread};

use neovim_gui_core::rpc::{self, Request};

pub enum Output {
    Bytes(Vec<u8>),
    /// The exit status of nvim's process.
    Exited(ExitStatus),
}

pub struct Nvim {
    child: Arc<Mutex<Child>>,
    writer: Sender<Vec<u8>>,
    last_id: u32,
    /// The command that started nvim, quoted so that it runs the same when pasted in a terminal.
    pub command: String,
}

/// The fds on which the login shell gets the pipes for nvim's stdin and stdout. The script moves
/// them onto nvim at `exec`, so what the shell itself reads from stdin or writes to stdout never
/// reaches them (D34).
const NVIM_FDS: [c_int; 2] = [3, 4];

/// Starts `nvim --embed` through `$SHELL -lc`, so nvim sees the PATH from the login shell (R1.1).
/// `from` is the GUI's working directory, and nvim starts there, or in `$HOME` when `from` is `/`
/// (R1.8).
/// A reader thread hands each read of nvim's stdout to `on_output`, then `Output::Exited` once,
/// after nvim's process ends (spec.md 「スレッド」).
pub fn spawn(
    args: &[OsString],
    from: &Path,
    mut on_output: impl FnMut(Output) + Send + 'static,
) -> io::Result<Nvim> {
    let shell = login_shell(env::var_os("SHELL"))?;
    let dir = match env::var_os("HOME") {
        Some(home) if from == Path::new("/") => PathBuf::from(home),
        _ => from.to_owned(),
    };
    let [stdin_fd, stdout_fd] = NVIM_FDS;
    let mut script = script("exec nvim --embed", args);
    script.push(format!(
        " <&{stdin_fd} >&{stdout_fd} {stdin_fd}<&- {stdout_fd}>&-"
    ));
    let command = format!(
        "{} -lc {} {stdin_fd}<&0 {stdout_fd}>&1",
        quote(&shell).to_string_lossy(),
        quote(&script).to_string_lossy()
    );
    let (nvim_stdin, mut stdin) = io::pipe()?;
    let (mut stdout, nvim_stdout) = io::pipe()?;
    let pipes = [nvim_stdin.as_raw_fd(), nvim_stdout.as_raw_fd()];
    let mut login = Command::new(shell);
    login
        .arg("-lc")
        .arg(script)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(io::stderr());
    // SAFETY: pass_pipes makes only async-signal-safe calls. It replaces what the child has on
    // NVIM_FDS. spawn makes its own pipe for a failed exec after these pipes, so that pipe is not
    // on NVIM_FDS unless another thread closes one of them in between.
    unsafe { login.pre_exec(move || pass_pipes(pipes)) };
    let child = login.spawn()?;
    drop((nvim_stdin, nvim_stdout));
    let pid = child.id();
    let child = Arc::new(Mutex::new(child));

    let (writer, requests) = mpsc::channel::<Vec<u8>>();
    thread::spawn(move || {
        for bytes in requests {
            if stdin.write_all(&bytes).is_err() {
                break;
            }
        }
    });

    let reaped = Arc::clone(&child);
    thread::spawn(move || {
        if let Err(err) = read_until_exit(&mut stdout, pid, &mut on_output) {
            eprintln!("neovim-gui: cannot read nvim's stdout: {err}");
        }
        let status = reaped.lock().unwrap().wait();
        let status = status.expect("only this Child reaps the shell's process");
        on_output(Output::Exited(status));
    });

    Ok(Nvim {
        child,
        writer,
        last_id: 0,
        command,
    })
}

/// Runs in the shell's process between fork and exec, and puts `pipes` on `NVIM_FDS` without
/// close-on-exec. Each pipe is first copied above `NVIM_FDS`, because `dup2` keeps close-on-exec
/// on a pipe that is already on its fd, and closes a pipe that is on the other one.
fn pass_pipes(pipes: [c_int; 2]) -> io::Result<()> {
    let above = NVIM_FDS[1] + 1;
    let mut copies = [0; 2];
    for (copy, pipe) in copies.iter_mut().zip(pipes) {
        // SAFETY: F_DUPFD_CLOEXEC only makes a new fd.
        *copy = unsafe { fcntl(pipe, F_DUPFD_CLOEXEC, above) };
        if *copy < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    for (copy, fd) in copies.into_iter().zip(NVIM_FDS) {
        // SAFETY: dup2 replaces what the child had on fd, which the comment in spawn allows.
        if unsafe { dup2(copy, fd) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// The value of `SHELL` if it can start nvim, or the reason it cannot (spec.md 「起動の順序」
/// step 1).
fn login_shell(shell: Option<OsString>) -> io::Result<OsString> {
    let shell = shell.ok_or_else(|| {
        io::Error::new(
            ErrorKind::NotFound,
            "SHELL is not set, and neovim-gui starts nvim only through the login shell",
        )
    })?;
    let name = Path::new(&shell).file_name();
    if name == Some(OsStr::new("csh")) || name == Some(OsStr::new("tcsh")) {
        let message = format!(
            "SHELL is {}, and neovim-gui does not support csh or tcsh, which cannot combine -l \
             with -c. Set SHELL to a POSIX shell such as /bin/zsh.",
            Path::new(&shell).display()
        );
        return Err(io::Error::new(ErrorKind::Unsupported, message));
    }
    Ok(shell)
}

impl Nvim {
    /// Queues `request` for the writer thread and returns its msgid. Never blocks (R2.6).
    pub fn send(&mut self, request: &Request) -> u32 {
        self.last_id += 1;
        // The writer stops only when nvim's stdin is gone, and then the reader reports Exited.
        let _ = self.writer.send(rpc::encode(self.last_id, request));
        self.last_id
    }

    /// Queues `answer`, which `Ui::reply` made for one of nvim's requests, for the writer thread
    /// (spec.md 「スレッド」).
    pub fn reply(&self, answer: Vec<u8>) {
        let _ = self.writer.send(answer);
    }
}

impl Drop for Nvim {
    fn drop(&mut self) {
        let mut child = self.child.lock().unwrap();
        if let Ok(None) = child.try_wait() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Hands `on_output` each read of `stdout` until the process `pid` ends or `stdout` ends. Once the
/// process ends, every byte it wrote is already in the pipe, so this reads what the pipe holds then
/// and returns. A background job of the login shell may keep the pipe open longer (D28).
fn read_until_exit(
    stdout: &mut PipeReader,
    pid: u32,
    on_output: &mut impl FnMut(Output),
) -> io::Result<()> {
    let queue = Kqueue::new()?;
    queue.add(stdout.as_raw_fd() as usize, EVFILT_READ, 0, 0)?;
    let mut running = match queue.add(pid as usize, EVFILT_PROC, EV_ONESHOT, NOTE_EXIT) {
        Err(err) if err.raw_os_error() == Some(ESRCH) => false,
        Err(err) => return Err(err),
        Ok(()) => true,
    };
    while let Some(event) = queue.next(running)? {
        if event.filter == EVFILT_PROC {
            running = false;
        } else if event.data == 0 {
            // A read event with no bytes is the end of stdout.
            break;
        } else {
            let mut bytes = vec![0; event.data as usize];
            stdout.read_exact(&mut bytes)?;
            on_output(Output::Bytes(bytes));
            if !running {
                break;
            }
        }
    }
    Ok(())
}

/// `struct kevent` from <sys/event.h>.
#[repr(C)]
struct Kevent {
    ident: usize,
    filter: i16,
    flags: u16,
    fflags: u32,
    data: isize,
    udata: *mut c_void,
}

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

const EVFILT_READ: i16 = -1;
const EVFILT_PROC: i16 = -5;
const EV_ADD: u16 = 0x0001;
const EV_ONESHOT: u16 = 0x0010;
const NOTE_EXIT: u32 = 0x8000_0000;
/// kevent's error for a process that has already ended.
const ESRCH: i32 = 3;
const F_DUPFD_CLOEXEC: c_int = 67;

unsafe extern "C" {
    safe fn kqueue() -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn dup2(from: c_int, to: c_int) -> c_int;
    fn kevent(
        kq: c_int,
        changelist: *const Kevent,
        nchanges: c_int,
        eventlist: *mut Kevent,
        nevents: c_int,
        timeout: *const Timespec,
    ) -> c_int;
}

struct Kqueue(OwnedFd);

impl Kqueue {
    fn new() -> io::Result<Kqueue> {
        let fd = kqueue();
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: kqueue returned a new descriptor that nothing else owns.
        Ok(Kqueue(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    fn add(&self, ident: usize, filter: i16, flags: u16, fflags: u32) -> io::Result<()> {
        let change = Kevent {
            ident,
            filter,
            flags: EV_ADD | flags,
            fflags,
            data: 0,
            udata: ptr::null_mut(),
        };
        // SAFETY: the change list is one kevent, and the empty event list is never written.
        let n = unsafe {
            kevent(
                self.0.as_raw_fd(),
                &change,
                1,
                ptr::null_mut(),
                0,
                ptr::null(),
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// The next event. Waits for one if `wait`, and otherwise returns None when none is ready.
    fn next(&self, wait: bool) -> io::Result<Option<Kevent>> {
        let mut event = Kevent {
            ident: 0,
            filter: 0,
            flags: 0,
            fflags: 0,
            data: 0,
            udata: ptr::null_mut(),
        };
        let now = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let timeout = if wait { ptr::null() } else { &now };
        loop {
            // SAFETY: the event list has room for the one event that nevents allows.
            let n = unsafe { kevent(self.0.as_raw_fd(), ptr::null(), 0, &mut event, 1, timeout) };
            if n >= 0 {
                return Ok((n == 1).then_some(event));
            }
            let err = io::Error::last_os_error();
            if err.kind() != ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }
}

fn script(command: &str, args: &[OsString]) -> OsString {
    let mut script = OsString::from(command);
    for arg in args {
        script.push(" ");
        script.push(quote(arg));
    }
    script
}

/// No `'` or `\` stays inside the single quotes, because fish reads `\'` and `\\` there as escapes
/// (D39).
fn quote(arg: &OsStr) -> OsString {
    let mut quoted = vec![b'\''];
    for &byte in arg.as_bytes() {
        match byte {
            b'\'' => quoted.extend_from_slice(br"'\''"),
            b'\\' => quoted.extend_from_slice(br"'\\'"),
            _ => quoted.push(byte),
        }
    }
    quoted.push(b'\'');
    OsString::from_vec(quoted)
}

/// Starts nvim for a test with `--clean -n -i NONE` and then `extra`, and returns it with the
/// channel that receives its output.
#[cfg(test)]
pub fn spawn_clean(extra: &[&str], from: &Path) -> (Nvim, mpsc::Receiver<Output>) {
    let (tx, output) = mpsc::channel();
    let args: Vec<OsString> = ["--clean", "-n", "-i", "NONE"]
        .iter()
        .chain(extra)
        .map(OsString::from)
        .collect();
    let nvim = spawn(&args, from, move |out| {
        let _ = tx.send(out);
    })
    .expect("spawn nvim through $SHELL -lc");
    (nvim, output)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    use neovim_gui_core::rpc::{Decoder, Message, ValueRef};

    use super::*;

    /// The directory that nvim reports from `getcwd()` when the GUI starts in `from`.
    fn nvim_dir(from: &Path) -> PathBuf {
        let (mut nvim, output) = spawn_clean(&[], from);
        nvim.send(&Request::Command(
            "call rpcnotify(0, 'cwd', getcwd())".to_owned(),
        ));
        let mut decoder = Decoder::new();
        loop {
            match output.recv_timeout(Duration::from_secs(10)) {
                Ok(Output::Bytes(bytes)) => decoder.push(&bytes),
                Ok(Output::Exited(_)) => panic!("nvim exited before it sent getcwd()"),
                Err(_) => panic!("no getcwd() from nvim within 10 s"),
            }
            for msg in decoder.messages() {
                if let Message::Notification { method, params } = msg
                    && method == "cwd"
                    && let Some(params) = params.items()
                    && let [dir] = params.collect::<Vec<ValueRef>>()[..]
                    && let Some(dir) = dir.as_str()
                {
                    return PathBuf::from(&*dir);
                }
            }
            let len = decoder.messages().len();
            decoder.release(len);
        }
    }

    #[test]
    fn nvim_starts_in_the_guis_working_directory() {
        let src = fs::canonicalize(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap();
        assert_eq!(nvim_dir(&src), src);
    }

    /// Dock, Finder, and `open` start the GUI in `/` (R1.8).
    #[test]
    fn nvim_starts_in_home_when_the_gui_starts_in_root() {
        let home = env::var_os("HOME").expect("HOME is set");
        assert_eq!(nvim_dir(Path::new("/")), fs::canonicalize(home).unwrap());
    }

    #[test]
    fn bytes_from_before_nvim_exits_come_before_exited_and_nothing_follows() {
        let (mut nvim, output) = spawn_clean(&[], Path::new(env!("CARGO_MANIFEST_DIR")));
        nvim.send(&Request::Command(
            "call rpcnotify(0, 'bye') | qa!".to_owned(),
        ));
        let mut decoder = Decoder::new();
        loop {
            match output.recv_timeout(Duration::from_secs(10)) {
                Ok(Output::Bytes(bytes)) => decoder.push(&bytes),
                Ok(Output::Exited(_)) => break,
                Err(_) => panic!("no Exited within 10 s of qa!"),
            }
        }
        assert!(
            decoder
                .messages()
                .any(|msg| matches!(msg, Message::Notification { method, .. } if method == "bye")),
            "bye arrives before Exited"
        );
        assert_eq!(
            output.recv_timeout(Duration::from_secs(1)).err(),
            Some(RecvTimeoutError::Disconnected),
            "nothing follows Exited"
        );
    }

    #[test]
    fn exited_carries_the_exit_status() {
        let (_nvim, output) = spawn_clean(&["--badflag"], Path::new(env!("CARGO_MANIFEST_DIR")));
        match output.recv_timeout(Duration::from_secs(10)) {
            Ok(Output::Exited(status)) => assert_eq!(status.code(), Some(1)),
            Ok(Output::Bytes(bytes)) => panic!("nvim wrote {} bytes", bytes.len()),
            Err(_) => panic!("no Exited within 10 s"),
        }
        assert_eq!(
            output.recv_timeout(Duration::from_secs(1)).err(),
            Some(RecvTimeoutError::Disconnected),
            "nothing follows Exited"
        );
    }

    /// kevent refuses a process that has already ended, and the reader takes that as the exit
    /// (D28 「待ち始める前に終わったプロセス」). A test cannot make the shell that `spawn` starts
    /// end that early, so this hands such a process to `read_until_exit` itself.
    #[test]
    fn a_process_that_ended_before_the_reader_waits_gives_its_bytes_and_then_its_status() {
        let (mut stdout, child_stdout) = io::pipe().unwrap();
        let (mut ended, child_stderr) = io::pipe().unwrap();
        let mut child = Command::new("/bin/sh")
            .args(["-c", "printf bye; exit 7"])
            .stdout(child_stdout)
            .stderr(child_stderr)
            .spawn()
            .unwrap();
        // The child has the only other end of `ended` and closes it by ending. Nothing has reaped
        // the child.
        ended.read_to_end(&mut Vec::new()).unwrap();
        let mut bytes = Vec::new();
        read_until_exit(&mut stdout, child.id(), &mut |output| {
            if let Output::Bytes(read) = output {
                bytes.extend(read);
            }
        })
        .unwrap();
        assert_eq!(bytes, b"bye");
        assert_eq!(child.wait().unwrap().code(), Some(7));
    }

    #[test]
    fn the_login_shell_is_set_and_neither_csh_nor_tcsh() {
        let kind =
            |shell: Option<&str>| login_shell(shell.map(OsString::from)).map_err(|err| err.kind());
        assert_eq!(kind(None), Err(ErrorKind::NotFound));
        assert_eq!(kind(Some("/bin/csh")), Err(ErrorKind::Unsupported));
        assert_eq!(kind(Some("/bin/tcsh")), Err(ErrorKind::Unsupported));
        assert_eq!(kind(Some("tcsh")), Err(ErrorKind::Unsupported));
        assert_eq!(kind(Some("/bin/zsh")), Ok(OsString::from("/bin/zsh")));
    }

    fn shells() -> Vec<PathBuf> {
        let posix =
            ["/bin/sh", "/bin/bash", "/bin/zsh", "/bin/dash", "/bin/ksh"].map(PathBuf::from);
        let fish = env::var_os("PATH").and_then(|path| {
            env::split_paths(&path)
                .map(|dir| dir.join("fish"))
                .find(|fish| fish.is_file())
        });
        let mut shells: Vec<PathBuf> = env::var_os("SHELL")
            .map(PathBuf::from)
            .into_iter()
            .chain(posix.into_iter().filter(|shell| shell.is_file()))
            .chain(fish)
            .collect();
        shells.sort();
        shells.dedup();
        shells
    }

    #[test]
    fn quote_survives_the_login_shell() {
        let args = [
            &b"plain"[..],
            b"two words",
            b"it's",
            b"",
            b"$HOME `x` \\ \"q\"",
            b"\xff.txt",
            b"it'\xfe\x80",
            b"a\\\\b",
            b"ends\\",
            b"x\\'y",
            b"\\'(touch ran)\\'",
        ]
        .map(|arg| OsString::from_vec(arg.to_vec()));
        let expected: Vec<u8> = args
            .iter()
            .flat_map(|arg| [arg.as_bytes(), b"\n"].concat())
            .collect();
        let home = env::temp_dir().join(format!("neovim-gui-quote-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        for shell in shells() {
            let out = Command::new(&shell)
                .arg("-lc")
                .arg(script("printf '%s\\n'", &args))
                .current_dir(&home)
                .env("HOME", &home)
                .env_remove("ZDOTDIR")
                .env_remove("XDG_CONFIG_HOME")
                .env_remove("XDG_DATA_HOME")
                .output()
                .unwrap();
            let shell = shell.display();
            assert!(
                !home.join("ran").exists(),
                "an argument ran as code in {shell}"
            );
            assert_eq!(
                OsStr::from_bytes(&out.stdout),
                OsStr::from_bytes(&expected),
                "{shell}"
            );
        }
        fs::remove_dir_all(&home).unwrap();
    }
}
