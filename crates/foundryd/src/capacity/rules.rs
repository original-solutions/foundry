use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

pub(crate) const GB: u64 = 1 << 30;
pub(crate) const RECENT_MS: u64 = 5_000;
const PEAK_DAYS: u64 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Place {
    Person,
    Gate,
    Other,
}

impl Place {
    pub(crate) fn named(name: &str) -> Self {
        match name {
            "person" => Self::Person,
            "gate" => Self::Gate,
            _ => Self::Other,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Gate => "gate",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Share {
    pub(crate) asked: u64,
    pub(crate) used: u64,
}

pub(crate) fn reserve(total: u64) -> u64 {
    (total / 10).max(GB)
}

pub(crate) fn offer(total: u64) -> u64 {
    total.saturating_sub(reserve(total))
}

pub(crate) fn ask(peak: Option<u64>, total: u64) -> u64 {
    peak.unwrap_or(total / 2).min(offer(total))
}

fn promised(running: &[Share]) -> u64 {
    running
        .iter()
        .fold(0, |sum, share| sum.saturating_add(share.asked))
}

pub(crate) fn is_promisable(ask: u64, total: u64, running: &[Share]) -> bool {
    promised(running).saturating_add(ask) <= offer(total)
}

pub(crate) fn room(available: u64, total: u64, running: &[Share]) -> u64 {
    let growth = running.iter().fold(0_u64, |sum, share| {
        sum.saturating_add(share.asked.saturating_sub(share.used))
    });
    available
        .saturating_sub(reserve(total))
        .saturating_sub(growth)
        .min(offer(total).saturating_sub(promised(running)))
}

pub(crate) fn fits(ask: u64, available: u64, total: u64, running: &[Share]) -> bool {
    is_promisable(ask, total, running) && ask <= room(available, total, running)
}

#[derive(Debug, Default)]
pub(crate) struct Window(VecDeque<(u64, u64)>);

impl Window {
    pub(crate) fn add(&mut self, at: u64, used: u64) {
        self.0.push_back((at, used));
        while self
            .0
            .front()
            .is_some_and(|(seen, _)| at.saturating_sub(*seen) > RECENT_MS)
        {
            self.0.pop_front();
        }
    }

    pub(crate) fn lowest(&self) -> u64 {
        self.0.iter().map(|(_, used)| *used).min().unwrap_or(0)
    }
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Peak {
    days: BTreeMap<u64, u64>,
}

impl Peak {
    pub(crate) fn highest(&self, today: u64) -> Option<u64> {
        self.days
            .iter()
            .filter(|(day, _)| is_kept(**day, today))
            .map(|(_, used)| *used)
            .max()
    }

    pub(crate) fn raise(&mut self, today: u64, used: u64) -> bool {
        if self.days.get(&today).is_some_and(|kept| *kept >= used) {
            return false;
        }
        self.days.retain(|day, _| is_kept(*day, today));
        self.days.insert(today, used);
        true
    }
}

fn is_kept(day: u64, today: u64) -> bool {
    day <= today && today - day < PEAK_DAYS
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn share(asked: u64, used: u64) -> Share {
        Share {
            asked: asked * GB,
            used: used * GB,
        }
    }

    #[test]
    fn a_tenth_and_at_least_one_gb_is_kept_back() {
        assert_eq!(reserve(40 * GB), 4 * GB);
        assert_eq!(reserve(4 * GB), GB);
        assert_eq!(offer(40 * GB), 36 * GB);
        assert_eq!(offer(GB / 2), 0);
    }

    #[test]
    fn a_compile_asks_for_its_peak_or_half_the_machine_and_never_more_than_the_offer() {
        assert_eq!(ask(Some(3 * GB), 40 * GB), 3 * GB);
        assert_eq!(ask(None, 40 * GB), 20 * GB);
        assert_eq!(ask(Some(39 * GB), 40 * GB), 36 * GB);
        assert_eq!(ask(None, GB + GB / 2), GB / 2);
    }

    #[test]
    fn both_rules_decide_what_fits() {
        let total = 40 * GB;
        for (fits_, ask, available, running) in [
            (true, 36, 40, vec![]),
            (false, 37, 40, vec![]),
            (true, 10, 14, vec![]),
            (false, 11, 14, vec![]),
            (true, 20, 24, vec![share(16, 16)]),
            (false, 21, 40, vec![share(16, 16)]),
            (true, 8, 20, vec![share(10, 2)]),
            (false, 9, 20, vec![share(10, 2)]),
            (true, 16, 20, vec![share(10, 12)]),
            (false, 1, 3, vec![]),
            (false, 5, 20, vec![share(10, 4), share(8, 2)]),
            (true, 4, 20, vec![share(10, 4), share(8, 2)]),
        ] {
            assert_eq!(
                fits(ask * GB, available * GB, total, &running),
                fits_,
                "{ask} of {available} beside {running:?}"
            );
        }
        assert!(!fits(1, u64::MAX, total, &[share(u64::MAX / GB, 0); 3]));
    }

    #[test]
    fn a_person_is_before_a_gate_and_a_gate_before_the_rest() {
        assert!(Place::Person < Place::Gate && Place::Gate < Place::Other);
    }

    #[test]
    fn the_lowest_use_is_kept_for_five_seconds_and_no_longer() {
        let mut window = Window::default();
        assert_eq!(window.lowest(), 0);
        window.add(1_000, 2);
        window.add(3_000, 12);
        window.add(6_000, 9);
        assert_eq!(window.lowest(), 2);
        window.add(6_001, 12);
        assert_eq!(window.lowest(), 9);
    }

    #[test]
    fn small_builds_do_not_lower_a_peak_and_seven_days_do() {
        let mut peak = Peak::default();
        assert_eq!(peak.highest(100), None);
        assert!(peak.raise(100, 9 * GB));
        for _ in 0..5 {
            assert!(!peak.raise(100, GB));
        }
        assert_eq!(peak.highest(100), Some(9 * GB));
        assert!(peak.raise(103, 2 * GB));
        assert_eq!(peak.highest(106), Some(9 * GB));
        assert_eq!(peak.highest(107), Some(2 * GB));
        assert_eq!(peak.highest(110), None);
    }

    #[test]
    fn a_day_still_to_come_is_no_peak_and_is_dropped() {
        let mut peak = Peak::default();
        peak.raise(200, 30 * GB);
        assert_eq!(peak.highest(100), None);
        peak.raise(100, GB);
        assert_eq!(peak.highest(200), None);
        assert_eq!(peak.highest(100), Some(GB));
    }
}
