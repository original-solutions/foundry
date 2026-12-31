use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use url::{Host, Position, Url};

use super::relay::relay;
use crate::lock::lock;
use crate::private_folder;

type Resolve = dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync;
type Dial = dyn Fn(SocketAddr) -> io::Result<TcpStream> + Send + Sync;
type Own = dyn Fn() -> Option<BTreeSet<IpAddr>> + Send + Sync;

const SOCKET: &str = "p";
const HTTP: u16 = 80;
const HTTPS: u16 = 443;
const HEAD_AT_MOST: usize = 64 * 1024;
const CONNECTIONS_AT_MOST: usize = 64;
const WAIT: Duration = Duration::from_secs(10);
const TLS_HANDSHAKE: [u8; 2] = [0x16, 0x03];
const ESTABLISHED: &[u8] = b"HTTP/1.1 200 Connection established\r\n\r\n";
const OWN_TO_ONE_HOP: [&str; 5] = ["host", "connection", "keep-alive", "upgrade", "te"];

#[derive(Clone)]
pub(super) struct Reach {
    pub resolve: Arc<Resolve>,
    pub dial: Arc<Dial>,
    pub own: Arc<Own>,
}

impl Reach {
    pub(super) fn of_this_machine() -> Self {
        Self {
            resolve: Arc::new(|name, port| Ok((name, port).to_socket_addrs()?.collect())),
            dial: Arc::new(|to| TcpStream::connect_timeout(&to, WAIT)),
            own: Arc::new(|| {
                let networks = sysinfo::Networks::new_with_refreshed_list().ok()?;
                Some(
                    networks
                        .values()
                        .flat_map(|network| network.ip_networks().iter().map(|ip| ip.addr))
                        .collect(),
                )
            }),
        }
    }
}

#[derive(Default)]
struct Open {
    stopped: bool,
    next: u64,
    clients: BTreeMap<u64, UnixStream>,
    servers: BTreeMap<u64, TcpStream>,
}

pub(super) struct Proxy {
    folder: PathBuf,
    open: Arc<Mutex<Open>>,
    listening: Option<JoinHandle<()>>,
}

impl Proxy {
    pub(super) fn start(scratch: &Path, reach: Reach) -> io::Result<Self> {
        private_folder::make(scratch)?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let folder = scratch.join(&id[..12]);
        private_folder::make_new(&folder)?;
        let mut proxy = Self {
            folder,
            open: Arc::default(),
            listening: None,
        };
        let listener = UnixListener::bind(proxy.socket())?;
        let open = proxy.open.clone();
        proxy.listening = Some(
            thread::Builder::new()
                .name("check-proxy".into())
                .spawn(move || listen(&listener, &open, &reach))?,
        );
        Ok(proxy)
    }

    pub(super) fn socket(&self) -> PathBuf {
        self.folder.join(SOCKET)
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        {
            let mut open = lock(&self.open);
            open.stopped = true;
            for client in open.clients.values() {
                let _ = client.shutdown(Shutdown::Both);
            }
            for server in open.servers.values() {
                let _ = server.shutdown(Shutdown::Both);
            }
        }
        if let Some(listening) = self.listening.take()
            && UnixStream::connect(self.socket()).is_ok()
        {
            let _ = listening.join();
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn listen(listener: &UnixListener, open: &Arc<Mutex<Open>>, reach: &Reach) {
    for client in listener.incoming() {
        if lock(open).stopped {
            return;
        }
        let Ok(client) = client else {
            thread::sleep(Duration::from_millis(10));
            continue;
        };
        let Some(connection) = Connection::new(open, &client) else {
            continue;
        };
        let reach = reach.clone();
        let _ = thread::Builder::new()
            .name("check-proxy".into())
            .spawn(move || serve(client, &connection, &reach));
    }
}

struct Connection {
    id: u64,
    open: Arc<Mutex<Open>>,
}

impl Connection {
    fn new(open: &Arc<Mutex<Open>>, client: &UnixStream) -> Option<Self> {
        let kept = client.try_clone().ok()?;
        let mut held = lock(open);
        if held.stopped || held.clients.len() >= CONNECTIONS_AT_MOST {
            return None;
        }
        let id = held.next;
        held.next += 1;
        held.clients.insert(id, kept);
        Some(Self {
            id,
            open: open.clone(),
        })
    }

    fn is_stopped(&self) -> bool {
        lock(&self.open).stopped
    }

    fn keep(&self, server: &TcpStream) -> io::Result<()> {
        let kept = server.try_clone()?;
        let mut open = lock(&self.open);
        if open.stopped {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        open.servers.insert(self.id, kept);
        Ok(())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let mut open = lock(&self.open);
        open.clients.remove(&self.id);
        open.servers.remove(&self.id);
    }
}

#[derive(Clone, Copy)]
enum No {
    Malformed,
    Refused,
    Unreachable,
}

impl No {
    fn line(self) -> &'static str {
        match self {
            Self::Malformed => "400 Bad Request",
            Self::Refused => "403 Forbidden",
            Self::Unreachable => "502 Bad Gateway",
        }
    }
}

struct Request {
    host: Host<String>,
    port: u16,
    head: Option<Vec<u8>>,
}

fn serve(mut client: UnixStream, connection: &Connection, reach: &Reach) {
    let _ = client.set_read_timeout(Some(WAIT));
    let reached = read_request(&mut client).and_then(|(request, rest)| {
        let server = connect(&request, connection, reach)?;
        Ok((request, rest, server))
    });
    match reached {
        Ok((request, rest, server)) => {
            let _ = carry(client, server, request.head, rest);
        }
        Err(no) => {
            let answer = format!(
                "HTTP/1.1 {}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                no.line()
            );
            let _ = client.write_all(answer.as_bytes());
            let _ = client.shutdown(Shutdown::Both);
        }
    }
}

fn carry(
    mut client: UnixStream,
    mut server: TcpStream,
    head: Option<Vec<u8>>,
    mut first: Vec<u8>,
) -> io::Result<()> {
    match head {
        Some(head) => server.write_all(&head)?,
        None => {
            client.write_all(ESTABLISHED)?;
            while first.len() < TLS_HANDSHAKE.len() {
                let mut byte = [0];
                client.read_exact(&mut byte)?;
                first.push(byte[0]);
            }
            if !first.starts_with(&TLS_HANDSHAKE) {
                return Ok(());
            }
        }
    }
    server.write_all(&first)?;
    client.set_read_timeout(None)?;
    relay(client, server)
}

fn read_request(client: &mut UnixStream) -> Result<(Request, Vec<u8>), No> {
    let mut read = Vec::new();
    let mut part = [0; 4096];
    let end = loop {
        if let Some(at) = read.windows(4).position(|four| four == b"\r\n\r\n") {
            break at;
        }
        if read.len() >= HEAD_AT_MOST {
            return Err(No::Malformed);
        }
        match client.read(&mut part) {
            Ok(count) if count > 0 => read.extend_from_slice(&part[..count]),
            _ => return Err(No::Malformed),
        }
    };
    let rest = read.split_off(end + 4);
    read.truncate(end);
    let head = String::from_utf8(read).map_err(|_| No::Malformed)?;
    Ok((parse(&head).ok_or(No::Malformed)?, rest))
}

fn parse(head: &str) -> Option<Request> {
    let mut lines = head.split("\r\n");
    let mut words = lines.next()?.split(' ');
    let (method, target, version) = (words.next()?, words.next()?, words.next()?);
    if words.next().is_some()
        || !is_token(method)
        || !matches!(version, "HTTP/1.0" | "HTTP/1.1")
        || target.chars().any(char::is_control)
    {
        return None;
    }
    if method == "CONNECT" {
        if target.contains(['/', '?', '#', '@', '\\']) {
            return None;
        }
        let url = Url::parse(&format!("http://{target}/")).ok()?;
        return Some(Request {
            host: url.host()?.to_owned(),
            port: url.port_or_known_default()?,
            head: None,
        });
    }
    let url = Url::parse(target).ok()?;
    if url.scheme() != "http" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let mut sent = format!(
        "{method} {} {version}\r\nHost: {}\r\nConnection: close\r\n",
        &url[Position::BeforePath..Position::AfterQuery],
        url.host_str()?
    );
    for line in lines {
        let (name, value) = line.split_once(':')?;
        if !is_token(name) || value.contains(['\r', '\n', '\0']) {
            return None;
        }
        let name = name.to_ascii_lowercase();
        if !OWN_TO_ONE_HOP.contains(&name.as_str()) && !name.starts_with("proxy-") {
            sent.push_str(line);
            sent.push_str("\r\n");
        }
    }
    sent.push_str("\r\n");
    Some(Request {
        host: url.host()?.to_owned(),
        port: url.port_or_known_default()?,
        head: Some(sent.into_bytes()),
    })
}

fn is_token(word: &str) -> bool {
    !word.is_empty()
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

fn connect(request: &Request, connection: &Connection, reach: &Reach) -> Result<TcpStream, No> {
    let wanted = if request.head.is_some() { HTTP } else { HTTPS };
    if request.port != wanted {
        return Err(No::Refused);
    }
    let found = match &request.host {
        Host::Ipv4(ip) => vec![SocketAddr::new((*ip).into(), wanted)],
        Host::Ipv6(ip) => vec![SocketAddr::new((*ip).into(), wanted)],
        Host::Domain(name) => (reach.resolve)(name, wanted).map_err(|_| No::Unreachable)?,
    };
    let own = (reach.own)().ok_or(No::Refused)?;
    if found.iter().any(|to| is_refused(to.ip(), &own)) {
        return Err(No::Refused);
    }
    for to in found {
        if connection.is_stopped() {
            break;
        }
        if let Ok(server) = (reach.dial)(to) {
            connection.keep(&server).map_err(|_| No::Unreachable)?;
            return Ok(server);
        }
    }
    Err(No::Unreachable)
}

pub(super) fn is_refused(ip: IpAddr, own: &BTreeSet<IpAddr>) -> bool {
    own.contains(&ip)
        || match ip {
            IpAddr::V4(ip) => is_refused_v4(ip),
            IpAddr::V6(ip) => is_refused_v6(ip),
        }
}

fn is_refused_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || a == 0
        || a >= 224
        || (a == 100 && b & 0xc0 == 64)
        || (a == 198 && b & 0xfe == 18)
        || (a, b, c) == (192, 0, 0)
}

fn is_refused_v6(ip: Ipv6Addr) -> bool {
    let parts = ip.segments();
    let is_global = parts[0] & 0xe000 == 0x2000;
    let is_teredo = parts[0] == 0x2001 && parts[1] == 0;
    let is_6to4 = parts[0] == 0x2002;
    let is_isatap = parts[4] & 0xfdff == 0 && parts[5] == 0x5efe;
    !is_global || is_teredo || is_6to4 || is_isatap
}
