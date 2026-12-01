use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use neovim_gui_core::rpc::{self, Request};

pub enum Output {
    Bytes(Vec<u8>),
    Exited,
}

pub struct Nvim {
    child: Arc<Mutex<Child>>,
    writer: Sender<Vec<u8>>,
    last_id: u32,
}

/// Starts `nvim --embed` through `$SHELL -lc`, so nvim sees the PATH from the login shell (R1.1).
/// `from` is the GUI's working directory, and nvim starts there, or in `$HOME` when `from` is `/`
/// (R1.8).
/// A reader thread hands each read of nvim's stdout to `on_output`, then `Output::Exited` at EOF.
pub fn spawn(
    args: &[OsString],
    from: &Path,
    mut on_output: impl FnMut(Output) + Send + 'static,
) -> io::Result<Nvim> {
    let shell = env::var_os("SHELL")
        .filter(|shell| !shell.is_empty())
        .ok_or_else(|| {
            io::Error::new(
                ErrorKind::NotFound,
                "SHELL is not set, and neovim-gui starts nvim only through the login shell",
            )
        })?;
    let dir = match env::var_os("HOME") {
        Some(home) if !home.is_empty() && from == Path::new("/") => PathBuf::from(home),
        _ => from.to_owned(),
    };
    let mut child = Command::new(shell)
        .arg("-lc")
        .arg(script("exec nvim --embed", args))
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let mut stdout = child.stdout.take().expect("stdout is piped");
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
        let mut buf = vec![0; 64 * 1024];
        loop {
            match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => on_output(Output::Bytes(buf[..n].to_vec())),
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = reaped.lock().unwrap().wait();
        on_output(Output::Exited);
    });

    Ok(Nvim {
        child,
        writer,
        last_id: 0,
    })
}

impl Nvim {
    /// Queues `request` for the writer thread and returns its msgid. Never blocks (R2.6).
    pub fn send(&mut self, request: &Request) -> u32 {
        self.last_id += 1;
        // The writer stops only when nvim's stdin is gone, and then the reader reports Exited.
        let _ = self.writer.send(rpc::encode(self.last_id, request));
        self.last_id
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

/// `command` followed by each of `args` quoted for a POSIX shell, so the command receives each
/// argument's bytes unchanged, UTF-8 or not (R1.3).
fn script(command: &str, args: &[OsString]) -> OsString {
    let mut script = OsString::from(command);
    for arg in args {
        script.push(" ");
        script.push(quote(arg));
    }
    script
}

fn quote(arg: &OsStr) -> OsString {
    let mut quoted = vec![b'\''];
    for &byte in arg.as_bytes() {
        match byte {
            b'\'' => quoted.extend_from_slice(br"'\''"),
            _ => quoted.push(byte),
        }
    }
    quoted.push(b'\'');
    OsString::from_vec(quoted)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    use neovim_gui_core::rpc::{Decoder, Message, Value};

    use super::*;

    /// The directory that nvim reports from `getcwd()` when the GUI starts in `from`.
    fn nvim_dir(from: &Path) -> PathBuf {
        let (tx, output) = mpsc::channel();
        let args = ["--clean", "-n", "-i", "NONE"].map(OsString::from);
        let mut nvim = spawn(&args, from, move |out| {
            let _ = tx.send(out);
        })
        .expect("spawn nvim through $SHELL -lc");
        nvim.send(&Request::Command(
            "call rpcnotify(0, 'cwd', getcwd())".to_owned(),
        ));
        let mut decoder = Decoder::new();
        loop {
            match output.recv_timeout(Duration::from_secs(10)) {
                Ok(Output::Bytes(bytes)) => decoder.push(&bytes),
                Ok(Output::Exited) => panic!("nvim exited before it sent getcwd()"),
                Err(_) => panic!("no getcwd() from nvim within 10 s"),
            }
            for msg in decoder.by_ref() {
                if let Message::Notification { method, params } = msg
                    && method == "cwd"
                    && let [Value::Str(dir)] = &params[..]
                {
                    return PathBuf::from(dir);
                }
            }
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
        let (tx, output) = mpsc::channel();
        let args = ["--clean", "-n", "-i", "NONE"].map(OsString::from);
        let mut nvim = spawn(&args, Path::new(env!("CARGO_MANIFEST_DIR")), move |out| {
            let _ = tx.send(out);
        })
        .expect("spawn nvim through $SHELL -lc");
        nvim.send(&Request::Command(
            "call rpcnotify(0, 'bye') | qa!".to_owned(),
        ));
        let mut decoder = Decoder::new();
        loop {
            match output.recv_timeout(Duration::from_secs(10)) {
                Ok(Output::Bytes(bytes)) => decoder.push(&bytes),
                Ok(Output::Exited) => break,
                Err(_) => panic!("no Exited within 10 s of qa!"),
            }
        }
        assert!(
            decoder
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
    fn quote_survives_the_login_shell() {
        let args = [
            &b"plain"[..],
            b"two words",
            b"it's",
            b"",
            b"$HOME `x` \\ \"q\"",
            b"\xff.txt",
            b"it'\xfe\x80",
        ]
        .map(|arg| OsString::from_vec(arg.to_vec()));
        let shell = env::var_os("SHELL").expect("SHELL is set");
        let out = Command::new(shell)
            .arg("-lc")
            .arg(script("printf '%s\\n'", &args))
            .output()
            .unwrap();
        let expected: Vec<u8> = args
            .iter()
            .flat_map(|arg| [arg.as_bytes(), b"\n"].concat())
            .collect();
        assert_eq!(OsStr::from_bytes(&out.stdout), OsStr::from_bytes(&expected));
    }
}
