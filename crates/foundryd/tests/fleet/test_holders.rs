use std::io::Read as _;
use std::os::unix::net::UnixListener;
use std::path::Path;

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
