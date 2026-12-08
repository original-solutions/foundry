use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Starting,
    Working,
    WaitingForYou,
    Idle,
    Finished,
    Failed,
    Stuck,
    Unreachable,
}

impl SessionState {
    pub fn is_ended(self) -> bool {
        matches!(self, SessionState::Finished | SessionState::Failed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum TerminalState {
    Running,
    Exited,
    Unreachable,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{assert_round_trip, parse_error};

    #[test]
    fn only_finished_and_failed_sessions_have_ended() {
        let all = [
            SessionState::Starting,
            SessionState::Working,
            SessionState::WaitingForYou,
            SessionState::Idle,
            SessionState::Finished,
            SessionState::Failed,
            SessionState::Stuck,
            SessionState::Unreachable,
        ];
        let ended: Vec<SessionState> = all.into_iter().filter(|s| s.is_ended()).collect();
        assert_eq!(ended, [SessionState::Finished, SessionState::Failed]);
    }

    #[test]
    fn every_session_state_round_trips_under_its_spec_name() {
        let states = [
            (SessionState::Starting, "starting"),
            (SessionState::Working, "working"),
            (SessionState::WaitingForYou, "waiting_for_you"),
            (SessionState::Idle, "idle"),
            (SessionState::Finished, "finished"),
            (SessionState::Failed, "failed"),
            (SessionState::Stuck, "stuck"),
            (SessionState::Unreachable, "unreachable"),
        ];
        for (state, name) in states {
            assert_round_trip(&state);
            assert_eq!(
                serde_json::to_string(&state).unwrap(),
                format!("\"{name}\"")
            );
        }
    }

    #[test]
    fn every_terminal_state_round_trips_under_its_spec_name() {
        let states = [
            (TerminalState::Running, "running"),
            (TerminalState::Exited, "exited"),
            (TerminalState::Unreachable, "unreachable"),
        ];
        for (state, name) in states {
            assert_round_trip(&state);
            assert_eq!(
                serde_json::to_string(&state).unwrap(),
                format!("\"{name}\"")
            );
        }
    }

    #[test]
    fn an_unknown_state_is_an_error_that_names_it() {
        assert!(parse_error::<SessionState>("\"paused\"").contains("paused"));
        assert!(parse_error::<TerminalState>("\"sleeping\"").contains("sleeping"));
    }
}
