use std::sync::LazyLock;
use std::time::Duration;

use foundry_proto::factory::{PoolLine, PoolMode, PoolState};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use crate::gateway::Pool;

static ZONE: LazyLock<TimeZone> = LazyLock::new(local_zone);

pub fn zone() -> &'static TimeZone {
    &ZONE
}

pub fn at_ms(ms: u64) -> Timestamp {
    crate::schedule::timestamp(ms).unwrap_or_else(Timestamp::now)
}

pub fn hold(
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
    zone_from(std::env::var("TZ").ok().as_deref(), |path| {
        std::fs::read(path).ok()
    })
}

fn zone_from(tz: Option<&str>, read: impl Fn(&str) -> Option<Vec<u8>>) -> TimeZone {
    let from_file = |path: &str| TimeZone::tzif(path, &read(path)?).ok();
    tz.map(|tz| tz.trim_start_matches(':'))
        .filter(|name| !name.is_empty())
        .and_then(|name| {
            if name.starts_with('/') {
                from_file(name)
            } else {
                crate::schedule::zone(name).or_else(|| TimeZone::posix(name).ok())
            }
        })
        .or_else(|| from_file("/etc/localtime"))
        .unwrap_or(TimeZone::UTC)
}

#[cfg(test)]
#[cfg(not(macos_check))]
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
        hold(mode, pool, urgent, now(), &TimeZone::UTC)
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
            hold(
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
            hold(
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

    mod the_zone {
        use super::*;

        fn tzif(hours: i32) -> Vec<u8> {
            let mut bytes = b"TZif".to_vec();
            bytes.push(0);
            bytes.extend([0; 15]);
            for count in [0u32, 0, 0, 0, 1, 4] {
                bytes.extend(count.to_be_bytes());
            }
            bytes.extend((hours * 3600).to_be_bytes());
            bytes.extend([0, 0]);
            bytes.extend(b"TST\0");
            bytes
        }

        fn offset_of(zone: &TimeZone, at: &str) -> i32 {
            zone.to_offset(at.parse().unwrap()).seconds() / 3600
        }

        fn none(_: &str) -> Option<Vec<u8>> {
            None
        }

        fn only_localtime(hours: i32) -> impl Fn(&str) -> Option<Vec<u8>> {
            move |path| (path == "/etc/localtime").then(|| tzif(hours))
        }

        #[test]
        fn a_bare_iana_name_and_one_after_a_colon_are_read_from_the_bundled_database() {
            for tz in ["Australia/Sydney", ":Australia/Sydney"] {
                let zone = zone_from(Some(tz), none);
                assert_eq!(zone.iana_name(), Some("Australia/Sydney"), "{tz}");
                assert_eq!(offset_of(&zone, "2026-12-05T00:00:00Z"), 11);
            }
        }

        #[test]
        fn an_absolute_path_is_read_as_tzif_bytes() {
            let read = |path: &str| (path == "/zones/mine").then(|| tzif(3));
            let zone = zone_from(Some("/zones/mine"), read);
            assert_eq!(offset_of(&zone, "2026-12-05T00:00:00Z"), 3);
        }

        #[test]
        fn a_posix_string_gives_its_standard_and_summer_offsets() {
            let zone = zone_from(Some("CET-1CEST,M3.5.0,M10.5.0/3"), none);
            assert_eq!(offset_of(&zone, "2026-01-15T12:00:00Z"), 1);
            assert_eq!(offset_of(&zone, "2026-07-15T12:00:00Z"), 2);
        }

        #[test]
        fn a_name_the_database_and_posix_do_not_know_falls_to_the_localtime_file() {
            let zone = zone_from(Some("Not/AZone"), only_localtime(5));
            assert_eq!(offset_of(&zone, "2026-12-05T00:00:00Z"), 5);
        }

        #[test]
        fn no_tz_and_an_empty_one_and_an_unreadable_path_fall_to_the_localtime_file() {
            for tz in [None, Some(""), Some(":"), Some("/zones/missing")] {
                let zone = zone_from(tz, only_localtime(-4));
                assert_eq!(offset_of(&zone, "2026-12-05T00:00:00Z"), -4, "{tz:?}");
            }
        }

        #[test]
        fn garbage_bytes_and_nothing_at_all_are_utc() {
            let garbage = |_: &str| Some(b"not a zone".to_vec());
            assert_eq!(zone_from(None, garbage), TimeZone::UTC);
            assert_eq!(zone_from(Some("/zones/mine"), garbage), TimeZone::UTC);
            assert_eq!(zone_from(None, none), TimeZone::UTC);
            assert_eq!(zone_from(Some("Not/AZone"), none), TimeZone::UTC);
        }
    }

    #[test]
    fn a_millisecond_count_is_that_instant_and_one_out_of_range_is_now() {
        assert_eq!(at_ms(1_000).as_millisecond(), 1_000);
        let before = Timestamp::now();
        let at = at_ms(u64::MAX);
        assert!(at >= before);
    }
}
