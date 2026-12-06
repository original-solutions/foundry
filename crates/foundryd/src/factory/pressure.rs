use std::sync::LazyLock;
use std::time::Duration;

use foundry_proto::factory::{PoolLine, PoolMode, PoolState};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use crate::gateway::Pool;

pub trait Local: Send + Sync {
    fn now(&self) -> Timestamp;
    fn zone(&self) -> &TimeZone;
}

pub struct System;

static ZONE: LazyLock<TimeZone> = LazyLock::new(local_zone);

impl Local for System {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    fn zone(&self) -> &TimeZone {
        &ZONE
    }
}

pub fn hold(mode: PoolMode, pool: &Pool, urgent: bool) -> Option<String> {
    held(mode, pool, urgent, System.now(), System.zone())
}

pub fn held(
    mode: PoolMode,
    pool: &Pool,
    urgent: bool,
    now: Timestamp,
    zone: &TimeZone,
) -> Option<String> {
    if mode != PoolMode::DeferBulk || urgent {
        return None;
    }
    let Pool::Spent {
        horizon,
        no_accounts,
    } = pool
    else {
        return None;
    };
    let rule = "(defer_bulk holds issues without priority:high)";
    if *no_accounts {
        return Some(format!("the gateway has no enabled accounts {rule}"));
    }
    let when = match horizon.and_then(|horizon| expected(now, horizon)) {
        Some(at) => format!(
            "capacity expected around {}",
            at.to_zoned(zone.clone()).strftime("%H:%M")
        ),
        None => "capacity time unknown".to_owned(),
    };
    Some(format!("the model pool is spent; {when} {rule}"))
}

fn expected(now: Timestamp, horizon: Duration) -> Option<Timestamp> {
    now.checked_add(SignedDuration::try_from(horizon).ok()?)
        .ok()
}

pub fn line(pool: &Pool, now: Timestamp) -> Option<PoolLine> {
    let (state, horizon, reason) = match pool {
        Pool::NoGateway => return None,
        Pool::Free => (PoolState::Free, None, None),
        Pool::Spent {
            no_accounts: true, ..
        } => (PoolState::NoAccounts, None, None),
        Pool::Spent { horizon, .. } => (
            PoolState::Spent,
            horizon
                .and_then(|horizon| expected(now, horizon))
                .map(|at| at.to_string()),
            None,
        ),
        Pool::Unknown { reason } => (PoolState::Unknown, None, Some(reason.clone())),
    };
    Some(PoolLine {
        state,
        horizon,
        reason,
    })
}

fn local_zone() -> TimeZone {
    let named = std::env::var("TZ")
        .ok()
        .map(|tz| tz.trim_start_matches(':').to_owned());
    let from_file = |path: &str| {
        let bytes = std::fs::read(path).ok()?;
        TimeZone::tzif(path, &bytes).ok()
    };
    named
        .filter(|name| !name.is_empty())
        .and_then(|name| {
            if name.starts_with('/') {
                from_file(&name)
            } else {
                crate::schedule::zone(&name)
            }
        })
        .or_else(|| from_file("/etc/localtime"))
        .unwrap_or(TimeZone::UTC)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use foundry_proto::factory::{PoolLine, PoolMode, PoolState};
    use jiff::Timestamp;
    use jiff::tz::TimeZone;

    use super::*;
    use crate::gateway::Pool;

    fn spent(horizon: Option<u64>) -> Pool {
        Pool::Spent {
            horizon: horizon.map(Duration::from_secs),
            no_accounts: false,
        }
    }

    fn no_accounts() -> Pool {
        Pool::Spent {
            horizon: None,
            no_accounts: true,
        }
    }

    fn unknown() -> Pool {
        Pool::Unknown {
            reason: "the gateway does not answer".into(),
        }
    }

    fn now() -> Timestamp {
        "2026-12-05T12:30:00Z".parse().unwrap()
    }

    fn why(mode: PoolMode, pool: &Pool, urgent: bool) -> Option<String> {
        held(mode, pool, urgent, now(), &TimeZone::UTC)
    }

    #[test]
    fn ignore_never_holds() {
        for pool in [
            Pool::NoGateway,
            Pool::Free,
            spent(Some(5400)),
            spent(None),
            no_accounts(),
            unknown(),
        ] {
            for urgent in [false, true] {
                assert_eq!(why(PoolMode::Ignore, &pool, urgent), None, "{pool:?}");
            }
        }
    }

    #[test]
    fn defer_bulk_holds_a_bulk_issue_on_a_spent_pool_and_lets_an_urgent_one_go() {
        for pool in [spent(Some(5400)), spent(None), no_accounts()] {
            assert!(why(PoolMode::DeferBulk, &pool, false).is_some(), "{pool:?}");
            assert_eq!(why(PoolMode::DeferBulk, &pool, true), None, "{pool:?}");
        }
    }

    #[test]
    fn defer_bulk_lets_every_issue_go_on_a_free_unknown_or_absent_pool() {
        for pool in [Pool::Free, unknown(), Pool::NoGateway] {
            for urgent in [false, true] {
                assert_eq!(why(PoolMode::DeferBulk, &pool, urgent), None, "{pool:?}");
            }
        }
    }

    #[test]
    fn the_reason_names_the_time_capacity_is_expected_in_the_zone_it_is_given() {
        assert_eq!(
            why(PoolMode::DeferBulk, &spent(Some(90 * 60)), false).unwrap(),
            "the model pool is spent; capacity expected around 14:00 (defer_bulk holds issues \
             without priority:high)"
        );
        let plus_ten = TimeZone::fixed(jiff::tz::offset(10));
        assert_eq!(
            held(
                PoolMode::DeferBulk,
                &spent(Some(90 * 60)),
                false,
                now(),
                &plus_ten
            )
            .unwrap(),
            "the model pool is spent; capacity expected around 00:00 (defer_bulk holds issues \
             without priority:high)"
        );
        let early: Timestamp = "2026-12-05T01:00:00Z".parse().unwrap();
        assert_eq!(
            held(
                PoolMode::DeferBulk,
                &spent(Some(5 * 60)),
                false,
                early,
                &TimeZone::UTC
            )
            .unwrap(),
            "the model pool is spent; capacity expected around 01:05 (defer_bulk holds issues \
             without priority:high)"
        );
    }

    #[test]
    fn the_reason_says_the_time_is_unknown_with_no_horizon() {
        assert_eq!(
            why(PoolMode::DeferBulk, &spent(None), false).unwrap(),
            "the model pool is spent; capacity time unknown (defer_bulk holds issues without \
             priority:high)"
        );
    }

    #[test]
    fn the_reason_says_no_account_is_enabled_whatever_a_horizon() {
        assert_eq!(
            why(PoolMode::DeferBulk, &no_accounts(), false).unwrap(),
            "the gateway has no enabled accounts (defer_bulk holds issues without priority:high)"
        );
    }

    #[test]
    fn hold_reads_the_clock_and_the_zone_itself_and_agrees_on_what_it_holds() {
        assert!(hold(PoolMode::DeferBulk, &spent(Some(60)), false).is_some());
        assert_eq!(hold(PoolMode::DeferBulk, &spent(Some(60)), true), None);
        assert_eq!(hold(PoolMode::Ignore, &spent(Some(60)), false), None);
    }

    #[test]
    fn the_line_has_no_state_without_a_gateway_and_one_state_for_each_pool() {
        assert_eq!(line(&Pool::NoGateway, now()), None);
        assert_eq!(
            line(&Pool::Free, now()),
            Some(PoolLine {
                state: PoolState::Free,
                horizon: None,
                reason: None
            })
        );
        assert_eq!(
            line(&no_accounts(), now()),
            Some(PoolLine {
                state: PoolState::NoAccounts,
                horizon: None,
                reason: None
            })
        );
        assert_eq!(
            line(&spent(Some(90 * 60)), now()),
            Some(PoolLine {
                state: PoolState::Spent,
                horizon: Some("2026-12-05T14:00:00Z".into()),
                reason: None
            })
        );
        assert_eq!(
            line(&spent(None), now()),
            Some(PoolLine {
                state: PoolState::Spent,
                horizon: None,
                reason: None
            })
        );
        assert_eq!(
            line(&unknown(), now()),
            Some(PoolLine {
                state: PoolState::Unknown,
                horizon: None,
                reason: Some("the gateway does not answer".into())
            })
        );
    }
}
