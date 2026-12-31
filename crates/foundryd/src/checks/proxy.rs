use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;

type Resolve = dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync;
type Dial = dyn Fn(SocketAddr) -> io::Result<TcpStream> + Send + Sync;
type Own = dyn Fn() -> Option<BTreeSet<IpAddr>> + Send + Sync;

#[derive(Clone)]
pub(super) struct Reach {
    pub resolve: Arc<Resolve>,
    pub dial: Arc<Dial>,
    pub own: Arc<Own>,
}

pub(super) struct Proxy {
    folder: PathBuf,
}

impl Proxy {
    pub(super) fn start(scratch: &Path, _reach: Reach) -> io::Result<Self> {
        Ok(Self {
            folder: scratch.to_owned(),
        })
    }

    pub(super) fn socket(&self) -> PathBuf {
        self.folder.join("p")
    }
}

pub(super) fn is_refused(_ip: IpAddr, _own: &BTreeSet<IpAddr>) -> bool {
    false
}
