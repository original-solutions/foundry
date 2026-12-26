use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use foundry_proto::ids::MachineId;
use tokio::time::Instant;

use super::{Inner, OFFLINE_AFTER, RETRY_REFUSED, WARN_EVERY, lock};

const SETTLED_AFTER: Duration =
    Duration::from_secs(RETRY_REFUSED.as_secs() + 2 * OFFLINE_AFTER.as_secs());

#[derive(Default)]
struct Written {
    marked: u64,
    unsettled: VecDeque<(u64, Instant)>,
    again: Again,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Again {
    #[default]
    Unasked,
    Owed,
    Took(Instant),
}

struct CatchUp {
    done: u16,
    since: Option<Instant>,
    lapsed: bool,
}

#[derive(Default)]
pub(super) struct Delivery {
    speak: u16,
    said: u64,
    settled: u64,
    lapsed: u64,
    sent: u64,
    newest: u64,
    seen: u64,
    waits: VecDeque<(u64, Instant)>,
    links: BTreeMap<u64, Written>,
    catch_up: Option<CatchUp>,
    warned: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
struct Late {
    waited: Duration,
    sent: u64,
    newest: u64,
    again: Option<u64>,
}

impl Delivery {
    fn opened(&mut self, link: u64, speak: u16, said: u64) {
        if self.speak != speak || said < self.said {
            self.speak = speak;
            self.sent = said;
            self.seen = 0;
            self.waits.clear();
            self.catch_up = None;
        }
        self.said = said;
        self.sent = self.sent.max(said);
        self.settled = 0;
        self.lapsed = 0;
        self.waits.retain(|&(version, _)| version > said);
        for written in self.links.values_mut() {
            written.unsettled.clear();
        }
        self.links.insert(
            link,
            Written {
                marked: said,
                ..Written::default()
            },
        );
    }

    fn asked(&mut self, link: u64, done: Option<u16>) {
        let before = self.catch_up.take();
        self.catch_up = done.map(|done| CatchUp {
            done,
            since: before
                .filter(|before| before.done == done)
                .and_then(|before| before.since),
            lapsed: false,
        });
        for (&number, written) in &mut self.links {
            if number == link && done.is_some() {
                written.again = Again::Owed;
            } else if matches!(written.again, Again::Took(_)) {
                written.again = Again::Unasked;
            }
        }
    }

    fn owes(&mut self, any: bool, now: Instant) {
        if let Some(catch_up) = &mut self.catch_up {
            catch_up.since = any.then(|| catch_up.since.unwrap_or(now));
        }
    }

    fn took(&mut self, link: u64, now: Instant) {
        if let Some(written) = self.links.get_mut(&link)
            && written.again == Again::Owed
        {
            written.again = Again::Took(now);
        }
    }

    fn catch_up_waits(&self) -> Option<Instant> {
        let catch_up = self.catch_up.as_ref()?;
        let mut links = self.links.values().map(|written| written.again);
        let taken = links.clone().any(|again| matches!(again, Again::Took(_)))
            || catch_up.lapsed && links.all(|again| again != Again::Owed);
        catch_up.since.filter(|_| !taken)
    }

    fn handed(&mut self, sent: u64) {
        self.sent = self.sent.max(sent);
    }

    fn see(&mut self, version: u64, now: Instant) {
        if version > self.seen.max(self.said) {
            self.seen = version;
            self.waits.push_back((version, now));
        }
    }

    fn written(&mut self, link: u64, version: u64, now: Instant) {
        if let Some(written) = self.links.get_mut(&link)
            && version > written.marked
        {
            written.marked = version;
            written.unsettled.push_back((version, now));
        }
    }

    fn settle(&mut self, now: Instant) {
        for written in self.links.values_mut() {
            while let Some(&(version, at)) = written.unsettled.front()
                && now.duration_since(at) >= SETTLED_AFTER
            {
                self.settled = self.settled.max(version);
                written.unsettled.pop_front();
            }
        }
    }

    fn presumed(&self) -> u64 {
        let lapsed = self
            .links
            .values()
            .all(|written| written.marked >= self.lapsed)
            .then_some(self.lapsed);
        self.links
            .values()
            .filter_map(|written| written.unsettled.back())
            .map(|&(version, _)| version)
            .chain(lapsed)
            .fold(self.said.max(self.settled), u64::max)
    }

    fn closed(&mut self, link: u64, now: Instant) {
        self.settle(now);
        let Some(written) = self.links.remove(&link) else {
            return;
        };
        if let Some(&(version, _)) = written.unsettled.back() {
            self.lapsed = self.lapsed.max(version);
        }
        if let Again::Took(at) = written.again
            && let Some(catch_up) = &mut self.catch_up
        {
            catch_up.lapsed = true;
            if now.duration_since(at) >= SETTLED_AFTER {
                for other in self.links.values_mut() {
                    other.again = Again::Unasked;
                }
            }
        }
    }

    fn newest_is(&mut self, newest: u64, carried: u64, online: bool, now: Instant) {
        self.newest = newest;
        self.settle(now);
        self.see(carried, now);
        if !online && let Some(&(version, _)) = self.waits.back() {
            self.waits.clear();
            self.waits.push_back((version, now));
        }
        if !online && let Some(catch_up) = &mut self.catch_up {
            catch_up.since = catch_up.since.map(|_| now);
        }
        self.thin(now);
    }

    fn thin(&mut self, now: Instant) {
        let presumed = self.presumed();
        let mut at = 1;
        while let Some(&(_, next)) = self.waits.get(at + 1)
            && now.duration_since(next) >= WARN_EVERY
        {
            let (before, since) = self.waits[at - 1];
            let longest_waiting = before <= presumed && self.waits[at].0 > presumed;
            let gap = next.duration_since(since);
            if !longest_waiting && gap * 10 <= now.duration_since(next) {
                self.waits.remove(at);
            } else {
                at += 1;
            }
        }
    }

    fn late(&mut self, now: Instant) -> Option<Late> {
        let presumed = self.presumed();
        let catch_up = self.catch_up_waits();
        let since = self
            .waits
            .iter()
            .filter(|&&(version, _)| version > presumed)
            .map(|&(_, since)| since)
            .chain(catch_up)
            .min()?;
        let waited = now.duration_since(since);
        if waited < WARN_EVERY
            || self
                .warned
                .is_some_and(|at| now.duration_since(at) < WARN_EVERY)
        {
            return None;
        }
        self.warned = Some(now);
        Some(Late {
            waited,
            sent: self.sent,
            newest: self.newest,
            again: catch_up.map(|_| self.said),
        })
    }
}

pub(super) fn opened(
    inner: &Inner,
    peer: MachineId,
    link: u64,
    speak: u16,
    held: u64,
    asked: Option<u16>,
) {
    let now = Instant::now();
    let online = inner.hears(peer, now);
    let late = {
        let mut deliveries = lock(&inner.deliveries);
        let delivery = deliveries.entry(peer).or_default();
        delivery.opened(link, speak, held);
        delivery.asked(link, asked);
        online.then(|| delivery.late(now)).flatten()
    };
    if let Some(late) = late {
        warn(peer, &late);
    }
}

pub(super) fn owes(inner: &Inner, peer: MachineId, any: bool) {
    if let Some(delivery) = lock(&inner.deliveries).get_mut(&peer) {
        delivery.owes(any, Instant::now());
    }
}

pub(super) fn took(inner: &Inner, peer: MachineId, link: u64) {
    if let Some(delivery) = lock(&inner.deliveries).get_mut(&peer) {
        delivery.took(link, Instant::now());
    }
}

pub(super) fn closed(inner: &Inner, peer: MachineId, link: u64) {
    if let Some(delivery) = lock(&inner.deliveries).get_mut(&peer) {
        delivery.closed(link, Instant::now());
    }
}

pub(super) fn handed(inner: &Inner, peer: MachineId, sent: u64) {
    if let Some(delivery) = lock(&inner.deliveries).get_mut(&peer) {
        delivery.handed(sent);
    }
}

pub(super) fn written(inner: &Inner, peer: MachineId, link: u64, version: u64) {
    if let Some(delivery) = lock(&inner.deliveries).get_mut(&peer) {
        delivery.written(link, version, Instant::now());
    }
}

pub(super) fn online_protocols(inner: &Inner) -> BTreeSet<u16> {
    let now = Instant::now();
    let speaks: Vec<(MachineId, u16)> = lock(&inner.deliveries)
        .iter()
        .map(|(&peer, delivery)| (peer, delivery.speak))
        .collect();
    speaks
        .into_iter()
        .filter(|&(peer, _)| inner.hears(peer, now))
        .map(|(_, speak)| speak)
        .collect()
}

pub(super) fn watch(inner: &Inner, newest: u64, carried: &BTreeMap<u16, u64>) {
    let now = Instant::now();
    let peers: Vec<MachineId> = lock(&inner.deliveries).keys().copied().collect();
    for peer in peers {
        let online = inner.hears(peer, now);
        let late = lock(&inner.deliveries).get_mut(&peer).and_then(|delivery| {
            let carried = carried.get(&delivery.speak).copied().unwrap_or(0);
            delivery.newest_is(newest, carried, online, now);
            online.then(|| delivery.late(now)).flatten()
        });
        if let Some(late) = late {
            warn(peer, &late);
        }
    }
}

fn warn(peer: MachineId, late: &Late) {
    let again = late.again.map_or_else(String::new, |held| {
        format!("; among them are records of kinds new to it, at or below version {held}")
    });
    tracing::warn!(
        "sync: this machine's factory records have waited {} s undelivered to {peer}: the last \
         version sent to it is {}, and this machine's newest is {}{again}",
        late.waited.as_secs(),
        late.sent,
        late.newest
    );
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::{Arc, Mutex};

    use foundry_proto::settings::Machine;
    use futures::future::BoxFuture;

    use super::super::{Conn, Dialer, Peers};
    use super::*;
    use crate::store::Store;
    use crate::test_log::Logged;

    const SPEAK: u16 = 40;

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            Box::pin(async { Err(io::Error::other("no peers in these tests")) })
        }
    }

    fn seconds(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    impl Delivery {
        fn writes(&mut self, newest: u64, online: bool, now: Instant) {
            self.newest_is(newest, newest, online, now);
        }
    }

    fn ticks(
        delivery: &mut Delivery,
        start: Instant,
        during: std::ops::Range<u64>,
        newest: u64,
    ) -> Vec<(u64, Late)> {
        during
            .filter_map(|n| {
                let now = start + seconds(n);
                delivery.writes(newest, true, now);
                delivery.late(now).map(|late| (n, late))
            })
            .collect()
    }

    #[test]
    fn a_peer_that_refuses_what_it_is_sent_is_late_from_when_the_records_were_first_new() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5);
        delivery.writes(10, true, start);
        delivery.handed(10);
        delivery.written(1, 10, start + seconds(1));
        assert_eq!(ticks(&mut delivery, start, 1..61, 10), []);

        delivery.closed(1, start + seconds(61));
        delivery.opened(2, SPEAK, 5);

        let late = Late {
            waited: seconds(62),
            sent: 10,
            newest: 10,
            again: None,
        };
        assert_eq!(delivery.late(start + seconds(62)), Some(late));
    }

    #[test]
    fn it_is_late_once_a_minute_and_no_more_once_the_peer_says_it_holds_the_newest() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5);

        let late = ticks(&mut delivery, start, 0..200, 10);
        assert_eq!(
            late.iter()
                .map(|(at, late)| (*at, late.sent))
                .collect::<Vec<_>>(),
            [(60, 5), (120, 5), (180, 5)]
        );

        delivery.opened(2, SPEAK, 10);
        assert_eq!(ticks(&mut delivery, start, 200..400, 10), []);
    }

    #[test]
    fn records_of_kinds_its_protocol_does_not_carry_leave_a_peer_caught_up() {
        let start = Instant::now();
        let reopened = |speak| {
            let mut delivery = Delivery::default();
            delivery.opened(1, SPEAK, 5);
            delivery.newest_is(10, 8, true, start);
            delivery.handed(10);
            delivery.closed(1, start);
            delivery.opened(2, speak, 8);
            delivery.opened(3, speak, 8);
            let carried = if speak == SPEAK { 8 } else { 10 };
            (3..100).find(|&at| {
                delivery.newest_is(10, carried, true, start + seconds(at));
                delivery.late(start + seconds(at)).is_some()
            })
        };
        assert_eq!(reopened(SPEAK), None);
        assert_eq!(reopened(SPEAK + 1), Some(63));
    }

    #[test]
    fn time_a_peer_spends_offline_does_not_count() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5);
        for n in 0..100 {
            delivery.writes(10, false, start + seconds(n));
        }

        let late = ticks(&mut delivery, start, 100..170, 10);

        assert_eq!(late.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [159]);
    }

    #[test]
    fn a_peer_that_asks_from_the_start_again_waits_from_when_it_asked() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 10);
        assert_eq!(ticks(&mut delivery, start, 0..100, 10), []);

        delivery.opened(2, SPEAK, 0);

        let late = ticks(&mut delivery, start, 100..170, 10);
        assert_eq!(
            late.iter()
                .map(|(at, late)| (*at, late.sent))
                .collect::<Vec<_>>(),
            [(160, 0)]
        );
    }

    #[test]
    fn a_peer_that_goes_back_below_what_it_said_it_held_is_waiting_again() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5);
        delivery.opened(2, SPEAK, 12);
        delivery.opened(3, SPEAK, 8);

        let late = ticks(&mut delivery, start, 0..70, 12);

        assert_eq!(
            late.iter()
                .map(|(at, late)| (*at, late.sent))
                .collect::<Vec<_>>(),
            [(60, 8)]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn what_a_closed_link_took_is_not_counted_while_an_older_link_stays_open() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("foundry.db")).unwrap();
        let peers = Peers::new(
            MachineId::random(),
            Arc::new(Mutex::new(store)),
            Arc::new(NoDial),
        );
        let inner = &peers.inner;
        let peer = MachineId::random();
        let (send, _recv) = tokio::sync::mpsc::channel(1);
        inner.heard_from(peer);
        let older = inner.opened(peer, SPEAK, send.clone());
        opened(inner, peer, older.number, SPEAK, 5, None);
        let newer = inner.opened(peer, SPEAK, send);
        opened(inner, peer, newer.number, SPEAK, 5, None);
        watch(inner, 10, &BTreeMap::from([(SPEAK, 10)]));
        handed(inner, peer, 10);
        written(inner, peer, newer.number, 10);
        drop(newer);

        for _ in 0..61 {
            tokio::time::advance(seconds(1)).await;
            inner.heard_from(peer);
            watch(inner, 10, &BTreeMap::from([(SPEAK, 10)]));
        }

        let warnings = logged.warnings();
        assert_eq!(
            warnings
                .iter()
                .filter(|line| line.contains("undelivered"))
                .count(),
            1,
            "{warnings:?}"
        );
        drop(older);
    }

    #[test]
    fn a_new_link_says_what_the_peer_holds_whatever_an_older_one_was_handed() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5);
        delivery.writes(10, true, start);
        delivery.handed(10);
        delivery.written(1, 10, start);
        delivery.opened(2, SPEAK, 5);
        delivery.written(1, 10, start + seconds(2));

        let late = ticks(&mut delivery, start, 2..61, 10);

        assert_eq!(late.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [60]);
    }

    #[test]
    fn what_a_link_took_counts_as_held_only_once_the_link_outlives_a_refusal() {
        let start = Instant::now();
        let late_after = |closed: u64| {
            let mut delivery = Delivery::default();
            delivery.opened(1, SPEAK, 5);
            delivery.opened(2, SPEAK, 5);
            delivery.handed(10);
            delivery.written(1, 10, start);
            assert_eq!(ticks(&mut delivery, start, 0..closed, 10), []);
            delivery.closed(1, start + seconds(closed));
            ticks(&mut delivery, start, closed..closed + 5, 10).len()
        };
        assert_eq!(late_after(SETTLED_AFTER.as_secs() - 1), 1);
        assert_eq!(late_after(SETTLED_AFTER.as_secs()), 0);
    }

    #[test]
    fn a_peer_that_took_every_record_is_not_late_between_its_link_and_the_next() {
        let start = Instant::now();
        for closed in 60..SETTLED_AFTER.as_secs() + 5 {
            let mut delivery = Delivery::default();
            delivery.opened(1, SPEAK, 5);
            delivery.writes(10, true, start);
            delivery.handed(10);
            delivery.written(1, 10, start + seconds(1));
            assert_eq!(ticks(&mut delivery, start, 1..closed, 10), []);

            delivery.closed(1, start + seconds(closed));

            let late = ticks(&mut delivery, start, closed..closed + 10, 10);
            assert_eq!(late, [], "its link closed after {closed} s");
        }
    }

    #[test]
    fn a_record_written_after_the_last_link_closed_still_waits() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5);
        delivery.writes(10, true, start);
        delivery.handed(10);
        delivery.written(1, 10, start + seconds(1));
        delivery.closed(1, start + seconds(70));

        let late = ticks(&mut delivery, start, 70..135, 11);

        assert_eq!(
            late.iter()
                .map(|(at, late)| (*at, late.waited))
                .collect::<Vec<_>>(),
            [(130, seconds(60))]
        );
    }

    #[test]
    fn a_peer_that_asks_from_the_start_again_is_not_late_for_what_it_had_taken() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5);
        delivery.writes(10, true, start);
        delivery.handed(10);
        delivery.written(1, 10, start + seconds(1));
        assert_eq!(ticks(&mut delivery, start, 1..75, 10), []);
        delivery.closed(1, start + seconds(75));

        delivery.opened(2, SPEAK, 0);

        assert_eq!(delivery.late(start + seconds(75)), None);
        let late = ticks(&mut delivery, start, 75..140, 10);
        assert_eq!(
            late.iter()
                .map(|(at, late)| (*at, late.sent))
                .collect::<Vec<_>>(),
            [(135, 0)]
        );
    }

    #[test]
    fn a_peer_that_refuses_records_long_after_a_link_took_them_is_late_at_each_redial() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5);
        delivery.writes(10, true, start);
        delivery.handed(10);
        delivery.written(1, 10, start + seconds(1));
        let mut named = Vec::new();
        for (link, closes) in [(1, 120), (2, 240)] {
            assert_eq!(ticks(&mut delivery, start, closes - 118..closes, 10), []);
            delivery.closed(link, start + seconds(closes));
            assert_eq!(ticks(&mut delivery, start, closes..closes + 1, 10), []);
            delivery.opened(link + 1, SPEAK, 5);
            let now = start + seconds(closes + 1);
            named.extend(delivery.late(now).map(|late| late.waited));
            delivery.written(link + 1, 10, now);
        }
        assert_eq!(named, [seconds(121), seconds(241)]);
    }

    #[test]
    fn what_a_hello_denies_stays_denied_when_its_link_closes_too() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5);
        delivery.writes(10, true, start);
        delivery.handed(10);
        delivery.written(1, 10, start + seconds(1));
        delivery.closed(1, start + seconds(30));
        delivery.opened(2, SPEAK, 5);
        delivery.closed(2, start + seconds(31));

        let late = ticks(&mut delivery, start, 31..70, 10);

        assert_eq!(late.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [60]);
    }

    #[test]
    fn records_its_protocol_does_not_carry_lend_no_age_to_the_next_ones() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5);
        delivery.newest_is(10, 8, true, start);
        delivery.handed(10);
        delivery.closed(1, start);
        delivery.opened(2, SPEAK, 8);
        delivery.writes(12, true, start + seconds(50));
        delivery.handed(12);
        delivery.closed(2, start + seconds(61));
        delivery.opened(3, SPEAK, 8);

        let late = ticks(&mut delivery, start, 61..120, 12);

        assert_eq!(late.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [110]);
    }

    #[test]
    fn steady_writing_keeps_a_bounded_list_that_still_knows_the_oldest_wait() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 0);
        for n in 1..=1_000 {
            delivery.writes(n, true, start + seconds(n));
            assert!(
                delivery.waits.len() <= 130,
                "{} waits",
                delivery.waits.len()
            );
        }
        let now = start + seconds(1_000);
        assert_eq!(delivery.late(now).unwrap().waited, seconds(999));

        delivery.warned = None;
        delivery.opened(2, SPEAK, 970);
        delivery.settle(now);
        assert_eq!(delivery.late(now), None);
        assert_eq!(
            delivery.late(start + seconds(1_031)).unwrap().waited,
            seconds(60)
        );
    }

    #[test]
    fn a_stalled_link_is_late_by_its_whole_wait_however_much_is_written_meanwhile() {
        let start = Instant::now();
        for (quiet, every) in [(2, 1), (100, 1), (100, 7), (100, 30)] {
            let mut delivery = Delivery::default();
            delivery.opened(1, SPEAK, 5);
            delivery.writes(10, true, start);
            delivery.handed(10);
            delivery.written(1, 10, start + seconds(1));
            let late: Vec<_> = (1..=2_000)
                .filter_map(|n| {
                    let written = if n < quiet {
                        0
                    } else {
                        (n - quiet) / every + 1
                    };
                    let now = start + seconds(n);
                    delivery.writes(10 + written, true, now);
                    delivery.late(now).map(|late| (n, late.waited))
                })
                .collect();
            let whole: Vec<_> = (quiet + 60..=2_000)
                .step_by(60)
                .map(|n| (n, seconds(n - quiet)))
                .collect();
            assert_eq!(late, whole, "a record every {every} s from {quiet} s");
        }
    }

    #[test]
    fn a_hello_that_holds_part_of_the_records_brings_back_nearly_all_of_the_wait() {
        let start = Instant::now();
        for every in [1, 7, 100] {
            for held in (0..=1_000 / every).step_by(if every == 1 { 45 } else { 1 }) {
                let mut delivery = Delivery::default();
                delivery.opened(1, SPEAK, 0);
                for n in 0..=1_000 {
                    delivery.writes(n / every + 1, true, start + seconds(n));
                }
                delivery.opened(2, SPEAK, held);

                let waited = delivery
                    .late(start + seconds(1_000))
                    .map(|late| late.waited.as_secs());

                let whole = 1_000 - held * every;
                let told = waited.unwrap_or(0);
                assert_eq!(waited.is_some(), whole >= 60, "{held} held, {whole} s");
                assert!(
                    whole < 60 || (told <= whole && told * 11 >= whole * 10),
                    "{held} held: told {told} s of {whole} s"
                );
            }
        }
    }

    #[test]
    fn a_hello_that_holds_part_of_the_records_is_late_a_minute_after_the_first_it_lacks() {
        let start = Instant::now();
        for held in 0..30 {
            let mut delivery = Delivery::default();
            delivery.opened(1, SPEAK, 0);
            for n in 0..held + 59 {
                delivery.writes(n + 1, true, start + seconds(n));
            }
            delivery.opened(2, SPEAK, held);

            let late = ticks(&mut delivery, start, held + 59..200, held + 59);

            assert_eq!(late[0].0, held + 60, "{held} held");
        }
    }

    #[test]
    fn a_link_that_closes_leaves_a_peer_caught_up_when_another_took_the_same_records() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5);
        delivery.writes(10, true, start);
        delivery.handed(10);
        delivery.written(1, 10, start + seconds(1));
        delivery.opened(2, SPEAK, 5);
        delivery.written(2, 10, start + seconds(3));
        delivery.closed(2, start + seconds(70));

        assert_eq!(ticks(&mut delivery, start, 70..140, 10), []);
    }

    mod records_not_carried {
        use super::*;

        fn first_late(delivery: &mut Delivery, start: Instant, from: u64, newest: u64) -> u64 {
            ticks(delivery, start, from..from + 200, newest)[0].0
        }

        #[test]
        fn one_passed_over_long_ago_lends_no_age_to_one_lost_as_its_link_closed() {
            let start = Instant::now();
            for online in [true, false] {
                let mut delivery = Delivery::default();
                delivery.opened(1, SPEAK, 8);
                delivery.newest_is(9, 8, true, start);
                delivery.handed(9);
                delivery.written(1, 9, start + seconds(1));
                delivery.newest_is(9, 8, online, start + seconds(1));
                delivery.writes(10, true, start + seconds(7_200));
                delivery.handed(10);
                delivery.written(1, 10, start + seconds(7_201));
                delivery.closed(1, start + seconds(7_201));

                delivery.opened(2, SPEAK, 8);

                assert_eq!(delivery.late(start + seconds(7_202)), None);
                assert_eq!(first_late(&mut delivery, start, 7_202, 10), 7_260);
            }
        }

        #[test]
        fn those_among_carried_ones_leave_each_carried_one_its_own_wait() {
            let start = Instant::now();
            let late_from = |held| {
                let mut delivery = Delivery::default();
                delivery.opened(1, SPEAK, 5);
                for (at, newest, carried) in [(0, 6, 6), (10, 7, 6), (20, 8, 6), (30, 9, 9)] {
                    delivery.newest_is(newest, carried, true, start + seconds(at));
                }
                delivery.handed(9);
                delivery.opened(2, SPEAK, held);
                first_late(&mut delivery, start, 31, 9)
            };
            assert_eq!(late_from(5), 60);
            assert_eq!(late_from(6), 90);
        }

        #[test]
        fn a_message_leaves_the_records_before_and_after_it_their_own_waits() {
            let start = Instant::now();
            let late_from = |held| {
                let mut delivery = Delivery::default();
                delivery.opened(1, SPEAK, 5);
                for (at, newest) in [(0, 6), (10, 7), (20, 8), (30, 9)] {
                    delivery.writes(newest, true, start + seconds(at));
                }
                delivery.handed(6);
                delivery.handed(7);
                delivery.handed(8);
                delivery.opened(2, SPEAK, held);
                first_late(&mut delivery, start, 34, 9)
            };
            assert_eq!([5, 6, 7, 8].map(late_from), [60, 70, 80, 90]);
        }

        #[test]
        fn records_first_seen_together_wait_until_the_last_carried_one_is_held() {
            let start = Instant::now();
            let late_from = |held| {
                let mut delivery = Delivery::default();
                delivery.opened(1, SPEAK, 5);
                delivery.newest_is(10, 7, true, start);
                delivery.handed(7);
                delivery.handed(10);
                delivery.writes(12, true, start + seconds(50));
                delivery.handed(12);
                delivery.opened(2, SPEAK, held);
                first_late(&mut delivery, start, 51, 12)
            };
            assert_eq!(late_from(6), 60);
            assert_eq!(late_from(7), 110);
        }
    }

    #[test]
    fn a_record_replaced_by_a_newer_one_waits_from_when_the_first_was_written() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        for (link, version) in [(1, 10), (2, 11), (3, 12)] {
            let now = start + seconds(30 * (link - 1));
            delivery.opened(link, SPEAK, 5);
            delivery.writes(version, true, now);
            delivery.handed(version);
            delivery.written(link, version, now);
            delivery.closed(link, now + seconds(20));
        }
        delivery.opened(4, SPEAK, 5);

        let late = delivery.late(start + seconds(81)).unwrap();

        assert_eq!((late.waited, late.sent), (seconds(81), 12));
    }

    mod catch_ups_of_newer_kinds {
        use super::*;

        const DONE: u16 = 30;

        fn asks(delivery: &mut Delivery, link: u64, done: Option<u16>, now: Instant) {
            delivery.opened(link, SPEAK, 9);
            delivery.asked(link, done);
            delivery.owes(true, now);
        }

        fn waited(delivery: &mut Delivery, now: Instant) -> Option<Duration> {
            delivery.warned = None;
            delivery.writes(9, true, now);
            delivery.late(now).map(|late| {
                assert_eq!(late.again, Some(9));
                late.waited
            })
        }

        #[test]
        fn one_taken_but_asked_for_again_waits_from_when_it_was_first_asked() {
            let start = Instant::now();
            let mut delivery = Delivery::default();
            asks(&mut delivery, 1, Some(DONE), start);
            assert_eq!(
                waited(&mut delivery, start + seconds(70)),
                Some(seconds(70))
            );
            delivery.took(1, start + seconds(71));
            assert_eq!(waited(&mut delivery, start + seconds(80)), None);
            delivery.closed(1, start + seconds(81));
            assert_eq!(waited(&mut delivery, start + seconds(500)), None);

            asks(&mut delivery, 2, Some(DONE), start + seconds(501));
            assert_eq!(
                waited(&mut delivery, start + seconds(502)),
                Some(seconds(502))
            );
        }

        #[test]
        fn one_the_peer_no_longer_asks_for_waits_no_more() {
            let start = Instant::now();
            let mut delivery = Delivery::default();
            asks(&mut delivery, 1, Some(DONE), start);
            asks(&mut delivery, 2, None, start + seconds(30));
            assert_eq!(waited(&mut delivery, start + seconds(100)), None);
        }

        #[test]
        fn one_of_kinds_newer_still_waits_from_when_it_was_asked() {
            let start = Instant::now();
            let mut delivery = Delivery::default();
            asks(&mut delivery, 1, Some(DONE), start);
            delivery.took(1, start + seconds(1));
            asks(&mut delivery, 2, Some(DONE + 1), start + seconds(300));
            assert_eq!(waited(&mut delivery, start + seconds(359)), None);
            assert_eq!(
                waited(&mut delivery, start + seconds(360)),
                Some(seconds(60))
            );
        }

        #[test]
        fn one_asked_for_from_the_start_again_or_in_another_protocol_waits_from_then() {
            let start = Instant::now();
            for (speak, said) in [(SPEAK, 8), (SPEAK - 1, 9), (SPEAK + 1, 9)] {
                let mut delivery = Delivery::default();
                asks(&mut delivery, 1, Some(DONE), start);
                delivery.took(1, start + seconds(1));
                let again = start + seconds(300);
                delivery.opened(2, speak, said);
                delivery.asked(2, Some(DONE));
                delivery.owes(true, again);
                let late = ticks(&mut delivery, start, 300..361, said);
                assert_eq!(
                    late.iter()
                        .map(|(at, late)| (*at, late.waited, late.again))
                        .collect::<Vec<_>>(),
                    [(360, seconds(60), Some(said))],
                    "protocol {speak}, holding {said}"
                );
            }
        }

        #[test]
        fn time_a_peer_spends_offline_does_not_count_for_one() {
            let start = Instant::now();
            let mut delivery = Delivery::default();
            asks(&mut delivery, 1, Some(DONE), start);
            delivery.writes(9, false, start + seconds(100));
            assert_eq!(waited(&mut delivery, start + seconds(159)), None);
            assert_eq!(
                waited(&mut delivery, start + seconds(160)),
                Some(seconds(60))
            );
        }

        #[test]
        fn one_with_no_record_to_send_is_not_late() {
            let start = Instant::now();
            let mut delivery = Delivery::default();
            asks(&mut delivery, 1, Some(DONE), start);
            delivery.owes(false, start);
            assert_eq!(waited(&mut delivery, start + seconds(100)), None);
        }

        #[test]
        fn one_a_closed_link_took_waits_again_while_another_link_owes_it() {
            let start = Instant::now();
            let late_after = |closes: u64| {
                let mut delivery = Delivery::default();
                asks(&mut delivery, 1, Some(DONE), start);
                asks(&mut delivery, 2, Some(DONE), start);
                delivery.took(2, start + seconds(1));
                assert_eq!(waited(&mut delivery, start + seconds(closes)), None);
                delivery.closed(2, start + seconds(closes));
                let late = waited(&mut delivery, start + seconds(closes + 1));
                delivery.took(1, start + seconds(closes + 2));
                assert_eq!(waited(&mut delivery, start + seconds(closes + 3)), None);
                late
            };
            assert_eq!(late_after(70), Some(seconds(71)));
            assert_eq!(late_after(1 + SETTLED_AFTER.as_secs()), None);
        }

        #[test]
        fn one_a_closed_link_took_stays_taken_when_no_other_link_owes_it() {
            let start = Instant::now();
            let mut delivery = Delivery::default();
            asks(&mut delivery, 1, Some(DONE), start);
            delivery.took(1, start + seconds(1));
            asks(&mut delivery, 2, Some(DONE), start + seconds(2));
            delivery.took(2, start + seconds(3));
            delivery.closed(2, start + seconds(4));
            assert_eq!(waited(&mut delivery, start + seconds(100)), None);
        }
    }
}
