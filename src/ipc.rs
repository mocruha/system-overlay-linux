//! Lightweight Unix domain socket IPC + SIGUSR1 toggle flag.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static SIGUSR1_FLAG: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_sigusr1(_: libc::c_int) {
    SIGUSR1_FLAG.store(true, Ordering::Relaxed);
}

pub fn install_sigusr1() {
    unsafe {
        let mut act: libc::sigaction = std::mem::zeroed();
        act.sa_sigaction = handle_sigusr1 as *const () as usize;
        libc::sigemptyset(&mut act.sa_mask);
        act.sa_flags = libc::SA_RESTART;
        libc::sigaction(libc::SIGUSR1, &act, std::ptr::null_mut());
    }
}

pub fn take_sigusr1() -> bool {
    SIGUSR1_FLAG.swap(false, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Toggle,
    Show,
    Hide,
    Quit,
}

impl Command {
    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim() {
            "toggle" => Some(Self::Toggle),
            "show" => Some(Self::Show),
            "hide" => Some(Self::Hide),
            "quit" => Some(Self::Quit),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::Show => "show",
            Self::Hide => "hide",
            Self::Quit => "quit",
        }
    }
}

pub fn socket_path() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        PathBuf::from(dir).join("sysoverlay.sock")
    } else {
        let uid = unsafe { libc::getuid() };
        PathBuf::from(format!("/tmp/sysoverlay-{uid}.sock"))
    }
}

pub fn send_command(cmd: Command) -> Result<(), String> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path)
        .map_err(|e| format!("failed to connect to {}: {e}", path.display()))?;
    stream
        .write_all(cmd.as_str().as_bytes())
        .map_err(|e| format!("failed to send command: {e}"))?;
    Ok(())
}

pub struct IpcServer {
    path: PathBuf,
    listener: UnixListener,
}

impl IpcServer {
    pub fn bind() -> Result<Self, String> {
        let path = socket_path();
        if path.exists() {
            // Clean up stale socket if no instance is listening.
            if UnixStream::connect(&path).is_ok() {
                return Err(format!("sysoverlay is already running ({})", path.display()));
            }
            let _ = fs::remove_file(&path);
        }
        let listener = UnixListener::bind(&path)
            .map_err(|e| format!("failed to bind {}: {e}", path.display()))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("failed to set nonblocking socket: {e}"))?;
        Ok(Self { path, listener })
    }

    pub fn fd(&self) -> std::os::unix::io::RawFd {
        use std::os::unix::io::AsRawFd;
        self.listener.as_raw_fd()
    }

    pub fn poll_command(&self) -> Option<Command> {
        let (mut stream, _) = self.listener.accept().ok()?;
        let mut buf = [0u8; 32];
        let n = stream.read(&mut buf).ok()?;
        let s = std::str::from_utf8(&buf[..n]).ok()?;
        Command::from_str(s)
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
