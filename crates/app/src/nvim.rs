use std::env;
use std::io::{self, ErrorKind, Read, Write};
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
/// A reader thread hands each read of nvim's stdout to `on_output`, then `Output::Exited` at EOF.
pub fn spawn(
    args: &[String],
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
    let script = ["exec nvim --embed".to_owned()]
        .into_iter()
        .chain(args.iter().map(|arg| quote(arg)))
        .collect::<Vec<_>>()
        .join(" ");
    let mut child = Command::new(shell)
        .arg("-lc")
        .arg(script)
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

/// Quotes `arg` for a POSIX shell, so nvim receives it unchanged (R1.3).
fn quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_survives_the_login_shell() {
        let args = ["plain", "two words", "it's", "", "$HOME `x` \\ \"q\""];
        let script = format!(
            "printf '%s\\n' {}",
            args.iter()
                .map(|arg| quote(arg))
                .collect::<Vec<_>>()
                .join(" ")
        );
        let shell = env::var_os("SHELL").expect("SHELL is set");
        let out = Command::new(shell).arg("-lc").arg(script).output().unwrap();
        let expected: String = args.iter().map(|arg| format!("{arg}\n")).collect();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
    }
}
