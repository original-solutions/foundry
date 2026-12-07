use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use tokio::net::TcpListener;

use super::{Api, error};

const BIND_RULE: &str = "foundryd listens only on loopback (127.0.0.0/8, ::1) or a Tailscale \
                         address (100.64.0.0/10, fd7a:115c:a1e0::/48)";

#[derive(Debug, thiserror::Error)]
pub enum BindError {
    #[error("{BIND_RULE}; {0} is neither")]
    NotAllowed(IpAddr),
    #[error("cannot listen on {addr}: {source}")]
    Io { addr: SocketAddr, source: io::Error },
}

pub fn allowed(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.is_loopback() || in_v4(v4, Ipv4Addr::new(100, 64, 0, 0), 10),
        IpAddr::V6(v6) => {
            v6.is_loopback() || in_v6(v6, Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0), 48)
        }
    }
}

fn in_v4(ip: Ipv4Addr, net: Ipv4Addr, bits: u32) -> bool {
    let mask = u32::MAX << (32 - bits);
    u32::from(ip) & mask == u32::from(net) & mask
}

fn in_v6(ip: Ipv6Addr, net: Ipv6Addr, bits: u32) -> bool {
    let mask = u128::MAX << (128 - bits);
    u128::from(ip) & mask == u128::from(net) & mask
}

pub async fn bind(addr: SocketAddr) -> Result<TcpListener, BindError> {
    if !allowed(addr.ip()) {
        return Err(BindError::NotAllowed(addr.ip()));
    }
    TcpListener::bind(addr)
        .await
        .map_err(|source| BindError::Io { addr, source })
}

pub(super) fn trusted_host(host: &str, names: &[String]) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((ip, _)) => ip,
            None => return false,
        },
        None => match host.rsplit_once(':') {
            Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
            _ => host,
        },
    };
    if let Ok(ip) = name.parse::<IpAddr>() {
        return allowed(ip);
    }
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    !name.is_empty()
        && (name == "localhost"
            || names.iter().any(|own| {
                own.strip_suffix('.')
                    .unwrap_or(own)
                    .eq_ignore_ascii_case(&name)
            }))
}

pub(crate) async fn same_site(State(api): State<Api>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !trusted_host(host, &api.names) {
        return refuse(format!(
            "foundryd answers only to a loopback or Tailscale address or one of its own names; \
             the request names {host:?}"
        ));
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let origin = origin.to_str().unwrap_or("");
        let from = origin.split_once("://").map_or("", |(_, rest)| rest);
        if !from.eq_ignore_ascii_case(host) {
            return refuse(format!(
                "a request from another site is refused: it came from {origin:?}, not {host:?}"
            ));
        }
    }
    next.run(request).await
}

fn refuse(message: String) -> Response {
    error(StatusCode::FORBIDDEN, message)
}
