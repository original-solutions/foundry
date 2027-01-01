use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher as _, Hasher as _};
use std::net::TcpListener;
use std::ops::Range;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};

const PORTS: Range<u32> = 20000..32000;

static GIVEN: LazyLock<Ports> = LazyLock::new(|| {
    let random = RandomState::new().build_hasher().finish();
    let offset = random % u64::from(PORTS.end - PORTS.start);
    Ports::starting_at(PORTS.start + u32::try_from(offset).unwrap())
});

struct Ports {
    start: u32,
    next: AtomicU32,
}

impl Ports {
    fn starting_at(port: u32) -> Self {
        Self {
            start: port - PORTS.start,
            next: AtomicU32::new(0),
        }
    }

    fn listen(&self) -> TcpListener {
        let span = PORTS.end - PORTS.start;
        loop {
            let n = self.next.fetch_add(1, Ordering::Relaxed);
            assert!(n < span, "every port in {PORTS:?} is taken");
            let port = PORTS.start + (self.start + n) % span;
            let port = u16::try_from(port).unwrap();
            if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) {
                return listener;
            }
        }
    }
}

pub(crate) fn listen() -> TcpListener {
    GIVEN.listen()
}

pub(crate) fn free_port() -> u16 {
    listen().local_addr().unwrap().port()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::ErrorKind;
    use std::net::TcpStream;

    use super::*;

    const LOWEST_EPHEMERAL: u16 = 32768;

    #[test]
    fn twenty_ports_are_distinct_refuse_and_are_below_every_ephemeral_range() {
        let mut given = BTreeSet::new();
        for _ in 0..20 {
            let port = free_port();
            let refused = TcpStream::connect(("127.0.0.1", port)).unwrap_err();
            assert_eq!(refused.kind(), ErrorKind::ConnectionRefused, "{port}");
            assert!(port < LOWEST_EPHEMERAL, "{port}");
            assert!(given.insert(port), "{port} was given twice");
        }
    }

    #[test]
    fn a_port_already_bound_is_skipped() {
        let held = listen();
        let bound = held.local_addr().unwrap().port();
        assert!(PORTS.contains(&u32::from(bound)), "{bound}");

        let given = Ports::starting_at(bound.into()).listen();

        let port = given.local_addr().unwrap().port();
        assert_ne!(port, bound);
        assert!(PORTS.contains(&u32::from(port)), "{port}");
    }
}
