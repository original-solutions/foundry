use std::io::{Read as _, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use foundry_holder::protocol::Request;
use tempfile::TempDir;

pub(crate) fn built(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let path = exe.parent().and_then(Path::parent).unwrap().join(name);
    assert!(
        path.exists(),
        "{} is not built: run `cargo test --workspace`",
        path.display()
    );
    path
}

pub(crate) fn close_holders(data: &TempDir, folder: &str) {
    let Ok(entries) = std::fs::read_dir(data.path().join(folder)) else {
        return;
    };
    for entry in entries.flatten() {
        if let Ok(mut stream) = UnixStream::connect(entry.path()) {
            let _ = stream.write_all(&Request::Close.encode());
        }
    }
}

pub(crate) struct MockHolder(UnixListener);

impl MockHolder {
    pub(crate) fn listen(dir: &Path) -> Self {
        std::fs::create_dir_all(dir).unwrap();
        let listener = UnixListener::bind(dir.join("m.sock")).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self(listener)
    }

    pub(crate) fn received(&self) -> Vec<Vec<u8>> {
        std::iter::from_fn(|| match self.0.accept() {
            Ok((mut stream, _)) => {
                let mut bytes = Vec::new();
                stream.set_nonblocking(false).unwrap();
                stream.read_to_end(&mut bytes).unwrap();
                Some(bytes)
            }
            Err(error) => {
                assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
                None
            }
        })
        .collect()
    }
}

pub(crate) fn already_closed(socket: &Path) {
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    drop(UnixListener::bind(socket).unwrap());
    assert!(socket.exists());
}

#[test]
fn closing_reaches_each_holder_in_the_folder_and_none_outside_it() {
    let data = tempfile::tempdir().unwrap();
    let terminals = data.path().join("terminals");
    already_closed(&terminals.join("a.sock"));
    std::fs::write(terminals.join("b.txt"), "").unwrap();
    let ordinary = MockHolder::listen(&terminals);
    let held = MockHolder::listen(&terminals.join("held"));
    let other = MockHolder::listen(&data.path().join("other"));

    close_holders(&data, "terminals");
    assert_eq!(ordinary.received(), [Request::Close.encode()]);
    assert!(held.received().is_empty());

    close_holders(&data, "terminals/held");
    assert!(ordinary.received().is_empty());
    assert_eq!(held.received(), [Request::Close.encode()]);
    assert!(other.received().is_empty());
}

#[test]
fn closing_a_folder_that_is_absent_does_nothing() {
    let data = tempfile::tempdir().unwrap();

    close_holders(&data, "terminals/held");

    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
}

#[test]
#[should_panic(expected = "no-such-binary is not built: run `cargo test --workspace`")]
fn a_binary_that_is_not_built_is_named_with_the_command_that_builds_it() {
    built("no-such-binary");
}

#[test]
fn a_built_binary_is_found_beside_the_test_binary_folder() {
    assert!(built("foundry-holder").is_file());
}
