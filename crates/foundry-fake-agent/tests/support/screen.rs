use std::fs::File;
use std::io::{Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use nix::sys::termios::{self, LocalFlags};

pub const WAIT: Duration = Duration::from_secs(20);

pub struct Screen {
    master: File,
    terminal: OwnedFd,
    chunks: mpsc::Receiver<Vec<u8>>,
    seen: Vec<u8>,
}

impl Screen {
    pub fn start(command: &mut Command) -> (Self, Child) {
        let pty = nix::pty::openpty(None, None).unwrap();
        let terminal = pty.slave.try_clone().unwrap();
        let child = command
            .stdin(Stdio::from(pty.slave.try_clone().unwrap()))
            .stdout(Stdio::from(pty.slave.try_clone().unwrap()))
            .stderr(Stdio::from(pty.slave))
            .spawn()
            .unwrap();
        let master = File::from(pty.master);
        let mut reader = master.try_clone().unwrap();
        let (tx, chunks) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let screen = Screen {
            master,
            terminal,
            chunks,
            seen: Vec::new(),
        };
        (screen, child)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen).into_owned()
    }

    #[track_caller]
    pub fn until(&mut self, wanted: &str) {
        let deadline = Instant::now() + WAIT;
        while !self.text().contains(wanted) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.chunks.recv_timeout(left) {
                Ok(bytes) => self.seen.extend(bytes),
                Err(e) => panic!("{wanted:?} never came ({e}): {:?}", self.text()),
            }
        }
    }

    #[track_caller]
    pub fn type_when_raw(&mut self, keys: &str) {
        let cooked = LocalFlags::ECHO | LocalFlags::ICANON;
        let deadline = Instant::now() + WAIT;
        while termios::tcgetattr(&self.terminal)
            .unwrap()
            .local_flags
            .intersects(cooked)
        {
            assert!(Instant::now() < deadline, "not raw: {:?}", self.text());
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut master = self.master.try_clone().unwrap();
        let keys = keys.to_string();
        std::thread::spawn(move || master.write_all(keys.as_bytes()));
    }
}
