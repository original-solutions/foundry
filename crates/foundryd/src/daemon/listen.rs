use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use tokio::task::{AbortHandle, JoinSet};

use crate::api;
use crate::store::Store;
use crate::tailscale::{AskError, Entry, tailscale_ips};

fn listen_on(
    port: u16,
    reported: impl IntoIterator<Item = IpAddr>,
    found: &BTreeSet<IpAddr>,
) -> Vec<SocketAddr> {
    let mut addrs = Vec::new();
    for ip in reported {
        let addr = SocketAddr::new(ip, port);
        if found.contains(&ip) && api::allowed(ip) && !ip.is_loopback() && !addrs.contains(&addr) {
            addrs.push(addr);
        }
    }
    addrs
}

fn interface_addresses() -> Option<BTreeSet<IpAddr>> {
    match sysinfo::Networks::new_with_refreshed_list() {
        Ok(networks) => Some(
            networks
                .values()
                .flat_map(|network| network.ip_networks().iter().map(|ip| ip.addr))
                .collect(),
        ),
        Err(error) => {
            tracing::warn!("cannot list this machine's addresses: {error}");
            None
        }
    }
}

fn new_addresses(
    port: u16,
    reported: impl IntoIterator<Item = IpAddr>,
    found: &BTreeSet<IpAddr>,
    served: &BTreeSet<SocketAddr>,
) -> Vec<SocketAddr> {
    listen_on(port, reported, found)
        .into_iter()
        .filter(|addr| !served.contains(addr))
        .collect()
}

fn withdrawn(
    reported: &BTreeSet<IpAddr>,
    served: impl IntoIterator<Item = SocketAddr>,
) -> Vec<SocketAddr> {
    served
        .into_iter()
        .filter(|addr| !reported.contains(&addr.ip()))
        .collect()
}

pub(super) async fn list_this_machine<F>(
    mut answered: tokio::sync::watch::Receiver<BTreeSet<IpAddr>>,
    mut listing: api::machine_names::Listing,
    store: Arc<Mutex<Store>>,
    me: foundry_proto::ids::MachineId,
    ask: impl Fn() -> F,
) where
    F: Future<Output = Result<Entry, String>>,
{
    let mut told = Told::default();
    let mut warned = false;
    while answered.changed().await.is_ok() {
        let ips = answered.borrow_and_update().clone();
        let entry = told.entry(&ips, &ask).await;
        list_unless_removed(&mut listing, &store, me, &mut warned, entry).await;
    }
}

pub async fn list_unless_removed(
    listing: &mut api::machine_names::Listing,
    store: &Arc<Mutex<Store>>,
    me: foundry_proto::ids::MachineId,
    warned: &mut bool,
    entry: Result<Entry, String>,
) {
    let settings = crate::sync::on_store(store, |store| store.settings()).await;
    if let Ok(settings) = &settings
        && settings.is_removed(me)
    {
        if !*warned {
            tracing::warn!(
                "this machine was removed from the fleet and no longer lists itself; it needs a \
                 new identity to join again"
            );
        }
        *warned = true;
        return;
    }
    listing.list(entry).await;
}

#[derive(Default)]
struct Told {
    ips: BTreeSet<IpAddr>,
    entry: Option<Entry>,
}

impl Told {
    async fn entry<F>(
        &mut self,
        ips: &BTreeSet<IpAddr>,
        ask: impl FnOnce() -> F,
    ) -> Result<Entry, String>
    where
        F: Future<Output = Result<Entry, String>>,
    {
        if let Some(entry) = &self.entry
            && self.ips == *ips
        {
            return Ok(entry.clone());
        }
        let asked = ask().await;
        self.ips = ips.clone();
        self.entry = asked
            .as_ref()
            .ok()
            .filter(|entry| {
                entry
                    .address
                    .parse()
                    .is_ok_and(|address: IpAddr| ips.contains(&address))
            })
            .cloned();
        asked
    }
}

const RESCAN: Duration = Duration::from_secs(5);

pub(super) struct Tailscale {
    port: u16,
    app: Router,
    interfaces: Box<dyn Fn() -> Option<BTreeSet<IpAddr>> + Send + Sync>,
    served: BTreeMap<SocketAddr, AbortHandle>,
    failed: BTreeSet<SocketAddr>,
    unanswered: bool,
    timing_out: bool,
    servers: JoinSet<SocketAddr>,
    pub(super) answered: tokio::sync::watch::Sender<BTreeSet<IpAddr>>,
    away: Arc<AtomicBool>,
}

impl Tailscale {
    pub(super) fn new(port: u16, app: Router) -> Self {
        Self {
            port,
            app,
            interfaces: Box::new(interface_addresses),
            served: BTreeMap::new(),
            failed: BTreeSet::new(),
            unanswered: false,
            timing_out: false,
            servers: JoinSet::new(),
            answered: tokio::sync::watch::Sender::new(BTreeSet::new()),
            away: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn listing(
        &self,
        me: foundry_proto::ids::MachineId,
        key: foundry_proto::hex::Hex,
        coordinator: Arc<crate::coordinator::Coordinator>,
        store: Arc<Mutex<Store>>,
    ) -> api::machine_names::Listing {
        api::machine_names::Listing::new(
            me,
            key,
            coordinator,
            store,
            crate::sync::OFFLINE_AFTER,
            self.away.clone(),
        )
    }

    pub(super) async fn scan(&mut self, first: bool, reported: Result<BTreeSet<IpAddr>, AskError>) {
        while let Some(ended) = self.servers.try_join_next() {
            if let Ok(addr) = ended {
                self.served.remove(&addr);
            }
        }
        let reported = match reported {
            Ok(reported) => {
                self.unanswered = false;
                self.timing_out = false;
                self.answered.send_replace(reported.clone());
                reported
            }
            Err(AskError::TimedOut(why)) => {
                self.timed_out(&why);
                return;
            }
            Err(AskError::Failed(why)) => {
                self.timing_out = false;
                if !self.unanswered {
                    tracing::warn!(
                        "cannot ask Tailscale for this machine's addresses, so none is listened on until it answers: {why}"
                    );
                }
                self.unanswered = true;
                self.away.store(true, Ordering::Relaxed);
                BTreeSet::new()
            }
        };
        for addr in withdrawn(&reported, self.served.keys().copied()) {
            if let Some(server) = self.served.remove(&addr) {
                server.abort();
                tracing::info!("stopped listening on {addr}: Tailscale no longer reports it");
            }
        }
        if self.unanswered {
            return;
        }
        let found = (self.interfaces)().unwrap_or_default();
        let served = self.served.keys().copied().collect();
        for addr in new_addresses(self.port, reported, &found, &served) {
            match api::bind(addr).await {
                Ok(listener) => {
                    tracing::info!("listening on {addr}");
                    self.failed.remove(&addr);
                    let app = self.app.clone();
                    let server = self.servers.spawn(async move {
                        serve_on(listener, app).await;
                        addr
                    });
                    self.served.insert(addr, server);
                }
                Err(error) => {
                    if self.failed.insert(addr) {
                        tracing::warn!("{error}");
                    }
                }
            }
        }
        if first && self.served.is_empty() {
            tracing::warn!(
                "no Tailscale address is bound yet, so peers cannot reach this machine until one appears"
            );
        }
    }

    fn timed_out(&mut self, why: &str) {
        if let Some(found) = (self.interfaces)() {
            for addr in withdrawn(&found, self.served.keys().copied()) {
                if let Some(server) = self.served.remove(&addr) {
                    server.abort();
                    tracing::info!(
                        "stopped listening on {addr}: no interface on this machine has it any more"
                    );
                }
            }
        }
        if self.timing_out {
            return;
        }
        self.timing_out = true;
        if self.served.is_empty() {
            tracing::warn!(
                "Tailscale did not answer in time, so no address is listened on yet (peers cannot reach this machine until it answers): {why}"
            );
        } else {
            tracing::warn!(
                "Tailscale did not answer in time, so the addresses already listened on stay: {why}"
            );
        }
    }

    pub(super) async fn watch(mut self) {
        loop {
            tokio::time::sleep(RESCAN).await;
            self.scan(false, tailscale_ips().await).await;
        }
    }
}

pub(super) async fn serve_on(listener: tokio::net::TcpListener, app: Router) {
    let served = axum::serve(
        without_delay(listener),
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await;
    if let Err(error) = served {
        tracing::error!("the server failed: {error}");
    }
}

fn without_delay(
    listener: tokio::net::TcpListener,
) -> axum::serve::TapIo<tokio::net::TcpListener, fn(&mut tokio::net::TcpStream)> {
    use axum::serve::ListenerExt as _;
    listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    })
}

#[cfg(test)]
mod tests {
    use std::io;

    use foundry_proto::hex::Hex;
    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::{SettingKey, SharedSettings, StampKey};

    use super::*;
    use crate::sync::Peers;
    use crate::sync::ws::WsDialer;
    use crate::test_log::Logged;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn failed(why: &str) -> Result<BTreeSet<IpAddr>, AskError> {
        Err(AskError::Failed(why.to_owned()))
    }

    fn timed_out() -> Result<BTreeSet<IpAddr>, AskError> {
        Err(AskError::TimedOut(
            "`tailscale ip` did not answer".to_owned(),
        ))
    }

    fn ips<const N: usize>(texts: [&str; N]) -> BTreeSet<IpAddr> {
        texts.into_iter().map(ip).collect()
    }

    #[test]
    fn the_daemon_listens_on_tailscale_addresses_only_each_once() {
        let reported = [
            ip("100.101.102.103"),
            ip("fd7a:115c:a1e0::1"),
            ip("127.0.0.1"),
            ip("0.0.0.0"),
            ip("fe80::1"),
            ip("8.8.8.8"),
            ip("100.101.102.103"),
        ];
        let found = ips([
            "192.168.1.20",
            "100.101.102.103",
            "fd7a:115c:a1e0::1",
            "127.0.0.1",
            "0.0.0.0",
            "fe80::1",
            "8.8.8.8",
        ]);
        let listening: Vec<SocketAddr> = listen_on(7433, reported, &found);

        assert_eq!(
            listening,
            vec![
                "100.101.102.103:7433".parse().unwrap(),
                "[fd7a:115c:a1e0::1]:7433".parse().unwrap(),
            ]
        );
    }

    #[test]
    fn with_no_tailscale_there_is_nothing_besides_loopback_to_listen_on() {
        let found = ips(["10.0.0.5", "127.0.0.1", "100.64.0.1"]);
        assert!(listen_on(9000, [], &found).is_empty());
    }

    #[test]
    fn a_vpn_address_on_a_utun_that_tailscale_does_not_report_is_not_listened_on() {
        let found = ips(["100.96.0.5", "100.101.102.103"]);
        let reported = [ip("100.101.102.103")];

        assert_eq!(
            listen_on(7433, reported, &found),
            vec![addr("100.101.102.103:7433")]
        );
    }

    #[test]
    fn a_tailscale_range_address_tailscale_does_not_report_is_not_listened_on() {
        let found = ips(["100.72.10.5", "100.72.10.6", "fd7a:115c:a1e0::2"]);
        assert!(listen_on(7433, [ip("100.64.0.1")], &found).is_empty());
    }

    #[test]
    fn a_reported_address_no_interface_has_yet_is_not_listened_on() {
        assert!(listen_on(7433, [ip("100.64.0.1")], &BTreeSet::new()).is_empty());
    }

    fn addr(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn only_tailscale_addresses_not_yet_served_are_new() {
        let served: BTreeSet<SocketAddr> = [addr("100.101.102.103:7433")].into();
        let reported = [
            ip("100.101.102.103"),
            ip("100.64.0.9"),
            ip("fd7a:115c:a1e0::1"),
            ip("100.64.0.9"),
        ];
        let found = ips([
            "100.101.102.103",
            "100.64.0.9",
            "192.168.1.20",
            "fd7a:115c:a1e0::1",
            "127.0.0.1",
        ]);

        assert_eq!(
            new_addresses(7433, reported, &found, &served),
            vec![addr("100.64.0.9:7433"), addr("[fd7a:115c:a1e0::1]:7433")]
        );
    }

    #[test]
    fn with_everything_served_nothing_is_new() {
        let served: BTreeSet<SocketAddr> = [addr("100.64.0.9:7433")].into();
        let found = ips(["10.0.0.5", "100.64.0.9"]);

        assert!(new_addresses(7433, [ip("100.64.0.9")], &found, &served).is_empty());
    }

    #[test]
    fn an_address_tailscale_reports_after_the_start_is_new_once() {
        let found = ips(["100.64.0.9"]);
        let mut served = BTreeSet::new();
        assert!(new_addresses(7433, [], &found, &served).is_empty());

        let later = new_addresses(7433, [ip("100.64.0.9")], &found, &served);
        assert_eq!(later, vec![addr("100.64.0.9:7433")]);

        served.extend(later);
        assert!(new_addresses(7433, [ip("100.64.0.9")], &found, &served).is_empty());
    }

    #[test]
    fn a_served_address_tailscale_no_longer_reports_is_withdrawn() {
        let served = [addr("100.101.102.103:7433"), addr("100.64.0.9:7433")];

        assert_eq!(
            withdrawn(&ips(["100.64.0.9"]), served),
            vec![addr("100.101.102.103:7433")]
        );
        assert!(withdrawn(&ips(["100.101.102.103", "100.64.0.9"]), served).is_empty());
    }

    fn serving(addr: SocketAddr) -> Tailscale {
        let mut tailscale = Tailscale::new(7433, Router::new());
        let server = tailscale.servers.spawn(async move {
            std::future::pending::<()>().await;
            addr
        });
        tailscale.served.insert(addr, server);
        tailscale
    }

    fn on_interfaces<const N: usize>(tailscale: &mut Tailscale, texts: [&str; N]) {
        let held = ips(texts);
        tailscale.interfaces = Box::new(move || Some(held.clone()));
    }

    fn also_serving(tailscale: &mut Tailscale, addr: SocketAddr) {
        let server = tailscale.servers.spawn(async move {
            std::future::pending::<()>().await;
            addr
        });
        tailscale.served.insert(addr, server);
    }

    fn on_interfaces_that_cannot_be_listed(tailscale: &mut Tailscale) {
        tailscale.interfaces = Box::new(|| None);
    }

    async fn stopped(mut tailscale: Tailscale) -> bool {
        let ended = tokio::time::timeout(Duration::from_secs(5), tailscale.servers.join_next())
            .await
            .expect("the server was not stopped")
            .unwrap();
        ended.is_err_and(|error| error.is_cancelled())
    }

    #[tokio::test]
    async fn the_server_on_an_address_tailscale_no_longer_reports_is_stopped() {
        let gone = addr("100.101.102.103:7433");
        let mut tailscale = serving(gone);

        tailscale.scan(false, Ok(ips(["100.64.0.9"]))).await;

        assert!(!tailscale.served.contains_key(&gone));
        assert!(stopped(tailscale).await);
    }

    #[tokio::test]
    async fn each_connection_the_api_accepts_sends_small_writes_at_once() {
        use axum::serve::Listener as _;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut listener = without_delay(listener);
        let _client = tokio::net::TcpStream::connect(addr).await.unwrap();

        let (accepted, _) = listener.accept().await;

        assert!(accepted.nodelay().unwrap(), "Nagle's algorithm is on");
    }

    #[tokio::test]
    async fn when_tailscale_cannot_be_asked_every_server_is_stopped() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let mut tailscale = serving(addr("100.101.102.103:7433"));

        tailscale.scan(false, failed("logged out")).await;
        tailscale.scan(false, failed("logged out")).await;

        assert!(tailscale.served.is_empty());
        assert_eq!(logged.warnings().len(), 1, "{:?}", logged.warnings());
        assert!(stopped(tailscale).await);
    }

    #[tokio::test]
    async fn one_ask_that_times_out_keeps_the_servers_and_does_not_mark_tailscale_away() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let kept = addr("100.101.102.103:7433");
        let mut tailscale = serving(kept);
        on_interfaces(&mut tailscale, ["100.101.102.103"]);
        let answered = tailscale.answered.subscribe();

        tailscale.scan(false, timed_out()).await;

        assert!(tailscale.served.contains_key(&kept));
        assert!(!tailscale.away.load(Ordering::Relaxed));
        assert!(!answered.has_changed().unwrap());
        assert!(
            tokio::time::timeout(Duration::from_millis(100), tailscale.servers.join_next())
                .await
                .is_err(),
            "none aborted"
        );
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("stay"), "{warnings:?}");
    }

    #[tokio::test]
    async fn a_first_ask_that_times_out_at_the_start_warns_once_and_binds_nothing() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let mut tailscale = Tailscale::new(7433, Router::new());

        tailscale.scan(true, timed_out()).await;

        assert!(tailscale.served.is_empty());
        assert!(tailscale.servers.is_empty());
        assert!(!tailscale.away.load(Ordering::Relaxed));
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("no address is listened on yet"),
            "{warnings:?}"
        );
        assert!(
            warnings[0].contains("`tailscale ip` did not answer"),
            "{warnings:?}"
        );
        assert!(!warnings[0].contains("stay"), "{warnings:?}");
    }

    #[tokio::test]
    async fn asks_that_keep_timing_out_keep_a_server_whose_address_an_interface_still_has() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let kept = addr("100.101.102.103:7433");
        let mut tailscale = serving(kept);
        on_interfaces(&mut tailscale, ["100.101.102.103"]);
        let answered = tailscale.answered.subscribe();

        for _ in 0..10 {
            tailscale.scan(false, timed_out()).await;
        }

        assert!(tailscale.served.contains_key(&kept));
        assert!(!tailscale.away.load(Ordering::Relaxed));
        assert!(!answered.has_changed().unwrap());
        assert!(
            tokio::time::timeout(Duration::from_millis(100), tailscale.servers.join_next())
                .await
                .is_err(),
            "none aborted"
        );
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("stay"), "{warnings:?}");
    }

    #[tokio::test]
    async fn an_ask_that_times_out_stops_a_server_whose_address_no_interface_has() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let gone = addr("100.101.102.103:7433");
        let mut tailscale = serving(gone);
        on_interfaces(&mut tailscale, []);

        tailscale.scan(false, timed_out()).await;

        assert!(!tailscale.served.contains_key(&gone));
        assert!(!tailscale.away.load(Ordering::Relaxed));
        let text = logged.text();
        assert!(
            text.lines().any(|line| line.contains("INFO")
                && line.contains("stopped listening on 100.101.102.103:7433")
                && line.contains("no interface")),
            "{text}"
        );
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("no address is listened on"),
            "{warnings:?}"
        );
        assert!(!warnings[0].contains("stay"), "{warnings:?}");
        assert!(stopped(tailscale).await);
    }

    #[tokio::test]
    async fn an_ask_that_times_out_stops_only_the_served_address_no_interface_has() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let kept = addr("100.101.102.103:7433");
        let gone = addr("100.64.0.9:7433");
        let mut tailscale = serving(kept);
        also_serving(&mut tailscale, gone);
        on_interfaces(&mut tailscale, ["100.101.102.103"]);

        tailscale.scan(false, timed_out()).await;

        assert!(tailscale.served.contains_key(&kept));
        assert!(!tailscale.served.contains_key(&gone));
        assert!(!tailscale.away.load(Ordering::Relaxed));
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("stay"), "{warnings:?}");
        let ended = tokio::time::timeout(Duration::from_secs(5), tailscale.servers.join_next())
            .await
            .expect("the server on the address no interface has was not stopped")
            .unwrap();
        assert!(ended.is_err_and(|error| error.is_cancelled()));
        assert!(
            tokio::time::timeout(Duration::from_millis(100), tailscale.servers.join_next())
                .await
                .is_err(),
            "the server on the address an interface has was aborted"
        );
    }

    #[tokio::test]
    async fn asks_that_time_out_while_the_interfaces_cannot_be_listed_keep_every_server() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let kept = addr("100.101.102.103:7433");
        let mut tailscale = serving(kept);
        on_interfaces_that_cannot_be_listed(&mut tailscale);

        tailscale.scan(false, timed_out()).await;
        tailscale.scan(false, timed_out()).await;

        assert!(tailscale.served.contains_key(&kept));
        assert!(!tailscale.away.load(Ordering::Relaxed));
        assert!(
            tokio::time::timeout(Duration::from_millis(100), tailscale.servers.join_next())
                .await
                .is_err(),
            "none aborted"
        );
        assert!(
            !logged.text().contains("stopped listening"),
            "{}",
            logged.text()
        );
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("stay"), "{warnings:?}");
    }

    #[tokio::test]
    async fn an_answer_between_timeouts_ends_the_run_so_the_next_timeout_warns_again() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let kept = addr("100.101.102.103:7433");
        let mut tailscale = serving(kept);
        on_interfaces(&mut tailscale, ["100.101.102.103"]);

        tailscale.scan(false, timed_out()).await;
        tailscale.scan(false, timed_out()).await;
        tailscale.scan(false, Ok(ips(["100.101.102.103"]))).await;
        tailscale.scan(false, timed_out()).await;
        tailscale.scan(false, timed_out()).await;

        assert!(tailscale.served.contains_key(&kept));
        assert!(!tailscale.away.load(Ordering::Relaxed));
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings.iter().all(|w| w.contains("stay")), "{warnings:?}");
    }

    #[tokio::test]
    async fn a_definite_failure_between_timeouts_ends_the_run_so_the_next_timeout_warns_again() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let mut tailscale = serving(addr("100.101.102.103:7433"));
        on_interfaces(&mut tailscale, ["100.101.102.103"]);

        tailscale.scan(false, timed_out()).await;
        tailscale.scan(false, failed("logged out")).await;
        tailscale.scan(false, timed_out()).await;

        assert!(tailscale.served.is_empty());
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(
            warnings[2].contains("did not answer in time"),
            "{warnings:?}"
        );
    }

    #[tokio::test]
    async fn a_definite_failure_after_a_timeout_stops_the_servers_at_once() {
        let _capture = Logged::default().capture();
        let mut tailscale = serving(addr("100.101.102.103:7433"));
        on_interfaces(&mut tailscale, ["100.101.102.103"]);

        tailscale.scan(false, timed_out()).await;
        tailscale.scan(false, failed("logged out")).await;

        assert!(tailscale.served.is_empty());
        assert!(tailscale.away.load(Ordering::Relaxed));
        assert!(stopped(tailscale).await);
    }

    #[tokio::test]
    async fn when_tailscale_cannot_be_asked_nothing_is_bound_and_one_warning_says_why() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let mut tailscale = Tailscale::new(7433, Router::new());
        let cannot = || failed("Tailscale is stopped.");

        tailscale.scan(true, cannot()).await;
        tailscale.scan(false, cannot()).await;
        tailscale.scan(false, cannot()).await;

        assert!(tailscale.served.is_empty());
        assert!(tailscale.servers.is_empty());
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("Tailscale is stopped."),
            "{warnings:?}"
        );
    }

    #[tokio::test]
    async fn an_ask_that_fails_marks_tailscale_away_until_the_mark_is_read() {
        let _capture = Logged::default().capture();
        let mut tailscale = Tailscale::new(7433, Router::new());
        assert!(!tailscale.away.load(Ordering::Relaxed));

        tailscale.scan(false, failed("logged out")).await;
        tailscale.scan(false, Ok(BTreeSet::new())).await;

        assert!(tailscale.away.swap(false, Ordering::Relaxed));
        tailscale.scan(false, Ok(BTreeSet::new())).await;
        assert!(!tailscale.away.load(Ordering::Relaxed));
    }

    #[tokio::test(start_paused = true)]
    async fn the_listing_waits_again_after_its_watch_found_tailscale_away() {
        let _capture = Logged::default().capture();
        let data = tempfile::tempdir().unwrap();
        let me = foundry_proto::ids::MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(data.path().join("foundry.db")).unwrap(),
        ));
        let peers = Peers::new(me, store.clone(), Arc::new(WsDialer { port: 9 }));
        let coordinator = Arc::new(crate::coordinator::Coordinator::new(
            me,
            store.clone(),
            peers.clone(),
        ));
        peers.coordinate(coordinator.clone());
        let mut tailscale = Tailscale::new(7433, Router::new());
        let mut listing = tailscale.listing(
            me,
            foundry_proto::hex::Hex::default(),
            coordinator,
            store.clone(),
        );
        let here = || {
            Ok(Entry {
                name: "personal-mac".into(),
                address: "100.91.54.18".into(),
            })
        };
        let listed = || {
            store
                .lock()
                .unwrap()
                .settings()
                .unwrap()
                .machines
                .iter()
                .any(|m| m.id == me)
        };
        listing.list(here()).await;

        tokio::time::sleep(crate::sync::OFFLINE_AFTER).await;
        tailscale.scan(false, failed("logged out")).await;
        listing.list(here()).await;
        assert!(!listed(), "the look after Tailscale was away sends nothing");

        tokio::time::sleep(crate::sync::OFFLINE_AFTER).await;
        listing.list(here()).await;
        assert!(listed());
    }

    #[tokio::test]
    async fn each_answer_is_handed_on_with_its_addresses_and_a_failure_is_not() {
        let _capture = Logged::default().capture();
        let mut tailscale = Tailscale::new(7433, Router::new());
        let mut answered = tailscale.answered.subscribe();
        let ips = BTreeSet::from([ip("100.127.254.253")]);

        for _ in 0..2 {
            tailscale.scan(false, Ok(ips.clone())).await;
            assert!(answered.has_changed().unwrap());
            assert_eq!(*answered.borrow_and_update(), ips);
        }
        tailscale.scan(false, failed("logged out")).await;
        assert!(!answered.has_changed().unwrap());
    }

    #[tokio::test]
    async fn tailscale_status_is_asked_again_only_when_what_ip_said_changed() {
        use std::sync::atomic::AtomicUsize;

        let asks = AtomicUsize::new(0);
        let at = |address: &str| {
            let address = address.to_owned();
            let asks = &asks;
            move || {
                asks.fetch_add(1, Ordering::Relaxed);
                async move {
                    Ok(Entry {
                        name: "personal-mac".into(),
                        address,
                    })
                }
            }
        };
        let failing = || {
            asks.fetch_add(1, Ordering::Relaxed);
            async { Err("status failed".to_owned()) }
        };
        let ips = |text: &str| BTreeSet::from([ip(text)]);
        let mut told = Told::default();

        let first = told.entry(&ips("100.91.54.18"), at("100.91.54.18")).await;
        let again = told.entry(&ips("100.91.54.18"), at("100.91.54.18")).await;
        assert_eq!(again, first);
        assert_eq!(asks.load(Ordering::Relaxed), 1, "the same answer asks once");

        let moved = told.entry(&ips("100.91.54.19"), at("100.91.54.19")).await;
        assert_eq!(moved.map(|e| e.address), Ok("100.91.54.19".to_owned()));
        assert_eq!(asks.load(Ordering::Relaxed), 2, "a new answer asks again");

        assert!(told.entry(&ips("100.91.54.20"), failing).await.is_err());
        told.entry(&ips("100.91.54.20"), at("100.91.54.20"))
            .await
            .unwrap();
        assert_eq!(
            asks.load(Ordering::Relaxed),
            4,
            "a failed ask is asked again"
        );

        told.entry(&ips("100.91.54.21"), at("100.91.54.20"))
            .await
            .unwrap();
        let read = told.entry(&ips("100.91.54.21"), at("100.91.54.21")).await;
        assert_eq!(read.map(|e| e.address), Ok("100.91.54.21".to_owned()));
        assert_eq!(
            asks.load(Ordering::Relaxed),
            6,
            "a status ip disagrees with is asked again"
        );
    }

    #[tokio::test]
    async fn a_failure_after_tailscale_answered_again_is_warned_again() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let mut tailscale = Tailscale::new(7433, Router::new());

        tailscale.scan(false, failed("not running")).await;
        tailscale.scan(false, Ok(BTreeSet::new())).await;
        tailscale.scan(false, failed("logged out")).await;

        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[1].contains("logged out"), "{warnings:?}");
    }

    fn listing_over(
        settings: impl FnOnce(MachineId, &mut SharedSettings),
    ) -> (
        tempfile::TempDir,
        MachineId,
        Arc<Mutex<Store>>,
        api::machine_names::Listing,
    ) {
        struct Nobody;
        impl crate::sync::Dialer for Nobody {
            fn dial(
                &self,
                _: &foundry_proto::settings::Machine,
            ) -> futures::future::BoxFuture<'static, io::Result<crate::sync::Conn>> {
                Box::pin(async { Err(io::Error::other("nobody")) })
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let me = foundry_proto::ids::MachineId::random();
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        settings(me, &mut held);
        store.apply_settings(held).unwrap();
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(me, store.clone(), Arc::new(Nobody));
        let coordinator = Arc::new(crate::coordinator::Coordinator::new(
            me,
            store.clone(),
            peers.clone(),
        ));
        peers.coordinate(coordinator.clone());
        let listing = api::machine_names::Listing::new(
            me,
            Hex::of(&[0xab; 32]),
            coordinator,
            store.clone(),
            Duration::ZERO,
            Arc::new(AtomicBool::new(false)),
        );
        (dir, me, store, listing)
    }

    fn here() -> Entry {
        Entry {
            name: "studio".into(),
            address: "100.64.0.1".into(),
        }
    }

    #[tokio::test]
    async fn a_machine_removed_from_the_fleet_does_not_list_itself_again() {
        let (_dir, me, store, mut listing) = listing_over(|me, settings| {
            settings.stamps.insert(
                StampKey::Setting(SettingKey::Machine(me)),
                foundry_proto::settings::Stamp { seq: 1, by: me },
            );
        });
        let before = store.lock().unwrap().settings().unwrap();
        let mut warned = false;

        for _ in 0..5 {
            list_unless_removed(&mut listing, &store, me, &mut warned, Ok(here())).await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let after = store.lock().unwrap().settings().unwrap();
        assert_eq!(after.seq, before.seq);
        assert!(after.machines.is_empty());
        assert!(warned);
    }

    #[tokio::test]
    async fn a_machine_never_listed_lists_itself_as_before() {
        let (_dir, me, store, mut listing) = listing_over(|_, _| {});
        let mut warned = false;

        list_unless_removed(&mut listing, &store, me, &mut warned, Ok(here())).await;

        let after = store.lock().unwrap().settings().unwrap();
        assert!(after.machines.iter().any(|m| m.id == me));
        assert!(!warned);
    }

    async fn run_loop(
        settings: impl FnOnce(MachineId, &mut SharedSettings),
        changes: u8,
    ) -> (tempfile::TempDir, Arc<Mutex<Store>>, MachineId) {
        let (dir, me, store, listing) = listing_over(settings);
        let (sender, answered) = tokio::sync::watch::channel(BTreeSet::new());
        let looping = tokio::spawn(list_this_machine(
            answered,
            listing,
            store.clone(),
            me,
            || async { Ok(here()) },
        ));
        for n in 0..changes {
            sender
                .send(BTreeSet::from([ip(&format!("100.64.0.{}", n + 1))]))
                .unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        looping.abort();
        (dir, store, me)
    }

    #[tokio::test]
    async fn the_daemons_listing_loop_never_lists_a_machine_that_was_removed() {
        let (_dir, store, me) = run_loop(
            |me, settings| {
                settings.stamps.insert(
                    StampKey::Setting(SettingKey::Machine(me)),
                    foundry_proto::settings::Stamp { seq: 1, by: me },
                );
            },
            4,
        )
        .await;

        let after = store.lock().unwrap().settings().unwrap();
        assert!(after.machines.iter().all(|m| m.id != me), "{after:?}");
    }

    #[tokio::test]
    async fn the_daemons_listing_loop_lists_a_machine_never_removed() {
        let (_dir, store, me) = run_loop(|_, _| {}, 2).await;

        let after = store.lock().unwrap().settings().unwrap();
        assert!(after.machines.iter().any(|m| m.id == me), "{after:?}");
    }
}
