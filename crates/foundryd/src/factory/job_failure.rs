#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JobFailure {
    FilesNotWritten,
    SessionNotStarted,
    TimedOut,
    NoLastMessage,
    TokenMissing,
    CommentRefused,
}

impl JobFailure {
    const ALL: [Self; 6] = [
        Self::FilesNotWritten,
        Self::SessionNotStarted,
        Self::TimedOut,
        Self::NoLastMessage,
        Self::TokenMissing,
        Self::CommentRefused,
    ];

    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::FilesNotWritten => "files-not-written",
            Self::SessionNotStarted => "session-not-started",
            Self::TimedOut => "timed-out",
            Self::NoLastMessage => "no-last-message",
            Self::TokenMissing => "token-missing",
            Self::CommentRefused => "comment-refused",
        }
    }

    pub(crate) fn read(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|failure| failure.code() == code)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::JobFailure;

    #[test]
    fn each_failure_keeps_the_code_older_machines_send_and_reads_back_from_it() {
        let codes = [
            (JobFailure::FilesNotWritten, "files-not-written"),
            (JobFailure::SessionNotStarted, "session-not-started"),
            (JobFailure::TimedOut, "timed-out"),
            (JobFailure::NoLastMessage, "no-last-message"),
            (JobFailure::TokenMissing, "token-missing"),
            (JobFailure::CommentRefused, "comment-refused"),
        ];
        assert_eq!(codes.len(), JobFailure::ALL.len());
        for (failure, code) in codes {
            assert_eq!(failure.code(), code);
            assert_eq!(JobFailure::read(code), Some(failure));
        }
    }

    #[test]
    fn a_code_a_newer_machine_sends_is_not_read() {
        for code in ["", "timed-out ", "Timed-Out", "lost-in-post"] {
            assert_eq!(JobFailure::read(code), None, "{code:?}");
        }
    }
}
