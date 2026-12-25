use std::collections::{BTreeMap, VecDeque};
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
}

#[derive(Default)]
pub(super) struct Delivery {
    speak: u16,
    held: u64,
    sent: u64,
    carried: u64,
    newest: u64,
    waits: VecDeque<(u64, Instant)>,
    links: BTreeMap<u64, Written>,
    warned: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
struct Late {
    waited: Duration,
    sent: u64,
    newest: u64,
}

impl Delivery {
    fn opened(&mut self, link: u64, speak: u16, held: u64, now: Instant) {
        if self.speak != speak {
            self.speak = speak;
            self.sent = held;
            self.carried = held;
        }
        let holds_all_carried = held >= self.carried;
        self.carried = self.carried.max(held);
        let held = if holds_all_carried {
            held.max(self.sent)
        } else {
            held
        };
        if held < self.held {
            self.waits.push_front((self.held, now));
            self.sent = held;
            self.carried = held;
        }
        self.held = held;
        self.sent = self.sent.max(held);
        for written in self.links.values_mut() {
            written.unsettled.clear();
        }
        self.links.insert(
            link,
            Written {
                marked: held,
                unsettled: VecDeque::new(),
            },
        );
    }

    fn handed(&mut self, sent: u64, carried: u64) {
        self.sent = self.sent.max(sent);
        self.carried = self.carried.max(carried);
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
                self.held = self.held.max(version);
                written.unsettled.pop_front();
            }
        }
        let held = self.held;
        self.waits.retain(|&(version, _)| version > held);
    }

    fn newest_is(&mut self, newest: u64, online: bool, now: Instant) {
        self.newest = newest;
        self.settle(now);
        if !online {
            self.waits.clear();
        }
        let known = self
            .waits
            .back()
            .map_or(self.held, |&(version, _)| version.max(self.held));
        if newest > known {
            self.waits.push_back((newest, now));
        }
        while self
            .waits
            .get(2)
            .is_some_and(|&(_, since)| now.duration_since(since) >= WARN_EVERY)
        {
            self.waits.remove(1);
        }
    }

    fn late(&mut self, now: Instant) -> Option<Late> {
        let presumed = self
            .links
            .values()
            .filter_map(|written| written.unsettled.back())
            .map(|&(version, _)| version)
            .fold(self.held, u64::max);
        let since = self
            .waits
            .iter()
            .filter(|&&(version, _)| version > presumed)
            .map(|&(_, since)| since)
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
        })
    }
}

pub(super) fn opened(inner: &Inner, peer: MachineId, link: u64, speak: u16, held: u64) {
    let now = Instant::now();
    let online = inner.hears(peer, now);
    let late = {
        let mut deliveries = lock(&inner.deliveries);
        let delivery = deliveries.entry(peer).or_default();
        delivery.opened(link, speak, held, now);
        online.then(|| delivery.late(now)).flatten()
    };
    if let Some(late) = late {
        warn(peer, &late);
    }
}

pub(super) fn closed(inner: &Inner, peer: MachineId, link: u64) {
    if let Some(delivery) = lock(&inner.deliveries).get_mut(&peer) {
        delivery.settle(Instant::now());
        delivery.links.remove(&link);
    }
}

pub(super) fn handed(inner: &Inner, peer: MachineId, sent: u64, carried: u64) {
    if let Some(delivery) = lock(&inner.deliveries).get_mut(&peer) {
        delivery.handed(sent, carried);
    }
}

pub(super) fn written(inner: &Inner, peer: MachineId, link: u64, version: u64) {
    if let Some(delivery) = lock(&inner.deliveries).get_mut(&peer) {
        delivery.written(link, version, Instant::now());
    }
}

pub(super) fn watch(inner: &Inner, newest: u64) {
    let now = Instant::now();
    let peers: Vec<MachineId> = lock(&inner.deliveries).keys().copied().collect();
    for peer in peers {
        let online = inner.hears(peer, now);
        let late = lock(&inner.deliveries).get_mut(&peer).and_then(|delivery| {
            delivery.newest_is(newest, online, now);
            online.then(|| delivery.late(now)).flatten()
        });
        if let Some(late) = late {
            warn(peer, &late);
        }
    }
}

fn warn(peer: MachineId, late: &Late) {
    tracing::warn!(
        "sync: this machine's factory records have waited {} s undelivered to {peer}: the last \
         version sent to it is {}, and this machine's newest is {}",
        late.waited.as_secs(),
        late.sent,
        late.newest
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEAK: u16 = 40;

    fn seconds(n: u64) -> Duration {
        Duration::from_secs(n)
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
                delivery.newest_is(newest, true, now);
                delivery.late(now).map(|late| (n, late))
            })
            .collect()
    }

    #[test]
    fn a_peer_that_refuses_what_it_is_sent_is_late_from_when_the_records_were_first_new() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5, start);
        delivery.newest_is(10, true, start);
        delivery.handed(10, 10);
        delivery.written(1, 10, start + seconds(1));
        assert_eq!(ticks(&mut delivery, start, 1..61, 10), []);

        delivery.settle(start + seconds(61));
        delivery.links.remove(&1);
        delivery.opened(2, SPEAK, 5, start + seconds(62));

        let late = Late {
            waited: seconds(62),
            sent: 10,
            newest: 10,
        };
        assert_eq!(delivery.late(start + seconds(62)), Some(late));
    }

    #[test]
    fn it_is_late_once_a_minute_and_no_more_once_the_peer_says_it_holds_the_newest() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5, start);

        let late = ticks(&mut delivery, start, 0..200, 10);
        assert_eq!(
            late.iter()
                .map(|(at, late)| (*at, late.sent))
                .collect::<Vec<_>>(),
            [(60, 5), (120, 5), (180, 5)]
        );

        delivery.opened(2, SPEAK, 10, start + seconds(200));
        assert_eq!(ticks(&mut delivery, start, 200..400, 10), []);
    }

    #[test]
    fn records_of_kinds_its_protocol_does_not_carry_leave_a_peer_caught_up() {
        let start = Instant::now();
        let reopened = |speak| {
            let mut delivery = Delivery::default();
            delivery.opened(1, SPEAK, 5, start);
            delivery.newest_is(10, true, start);
            delivery.handed(10, 8);
            delivery.links.remove(&1);
            delivery.opened(2, speak, 8, start + seconds(2));
            delivery.opened(3, speak, 8, start + seconds(3));
            ticks(&mut delivery, start, 3..100, 10)
                .first()
                .map(|(at, _)| *at)
        };
        assert_eq!(reopened(SPEAK), None);
        assert_eq!(reopened(SPEAK + 1), Some(60));
    }

    #[test]
    fn time_a_peer_spends_offline_does_not_count() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5, start);
        for n in 0..100 {
            delivery.newest_is(10, false, start + seconds(n));
        }

        let late = ticks(&mut delivery, start, 100..170, 10);

        assert_eq!(late.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [159]);
    }

    #[test]
    fn a_peer_that_asks_from_the_start_again_waits_from_when_it_asked() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 10, start);
        assert_eq!(ticks(&mut delivery, start, 0..100, 10), []);

        delivery.opened(2, SPEAK, 0, start + seconds(100));

        let late = ticks(&mut delivery, start, 100..170, 10);
        assert_eq!(
            late.iter()
                .map(|(at, late)| (*at, late.sent))
                .collect::<Vec<_>>(),
            [(160, 0)]
        );
    }

    #[test]
    fn a_new_link_says_what_the_peer_holds_whatever_an_older_one_was_handed() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 5, start);
        delivery.newest_is(10, true, start);
        delivery.handed(10, 10);
        delivery.written(1, 10, start);
        delivery.opened(2, SPEAK, 5, start + seconds(1));
        delivery.written(1, 10, start + seconds(2));

        let late = ticks(&mut delivery, start, 2..61, 10);

        assert_eq!(late.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [60]);
    }

    #[test]
    fn what_a_link_took_counts_as_held_only_once_the_link_outlives_a_refusal() {
        let start = Instant::now();
        let late_after = |closed: u64| {
            let mut delivery = Delivery::default();
            delivery.opened(1, SPEAK, 5, start);
            delivery.handed(10, 10);
            delivery.written(1, 10, start);
            assert_eq!(ticks(&mut delivery, start, 0..closed, 10), []);
            delivery.settle(start + seconds(closed));
            delivery.links.remove(&1);
            ticks(&mut delivery, start, closed..closed + 5, 10).len()
        };
        assert_eq!(late_after(SETTLED_AFTER.as_secs() - 1), 1);
        assert_eq!(late_after(SETTLED_AFTER.as_secs()), 0);
    }

    #[test]
    fn steady_writing_keeps_a_bounded_list_that_still_knows_the_oldest_wait() {
        let start = Instant::now();
        let mut delivery = Delivery::default();
        delivery.opened(1, SPEAK, 0, start);
        for n in 1..=1_000 {
            delivery.newest_is(n, true, start + seconds(n));
            assert!(delivery.waits.len() <= 63, "{} waits", delivery.waits.len());
        }
        let now = start + seconds(1_000);
        assert_eq!(delivery.late(now).unwrap().waited, seconds(999));

        delivery.warned = None;
        delivery.opened(2, SPEAK, 970, now);
        delivery.settle(now);
        assert_eq!(delivery.late(now), None);
        assert_eq!(
            delivery.late(start + seconds(1_031)).unwrap().waited,
            seconds(60)
        );
    }
}
