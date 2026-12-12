use std::collections::HashSet;
use std::time::Duration;

use foundry_proto::ids::{MachineId, SessionId};
use foundry_proto::record::{AnyRecord, Record, Session};

use super::{Inner, Sessions, is_busy, lock};
use crate::store::{Store, StoreError};

pub(super) const SETTLED_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub(super) fn past_window(since: Option<u64>, now: u64) -> bool {
    let window = u64::try_from(SETTLED_FOR.as_millis()).unwrap_or(u64::MAX);
    since.is_some_and(|since| now.saturating_sub(since) >= window)
}

fn terminal_kept(store: &Store, body: &Session) -> Result<bool, StoreError> {
    match store.terminal(body.terminal) {
        Ok(terminal) => Ok(matches!(terminal, Some(t) if !t.deleted)),
        Err(error) if is_busy(&error) => Err(error),
        Err(error) => {
            tracing::warn!(session = %body.id, %error, "the session's terminal cannot be read, so the session is not expired");
            Ok(true)
        }
    }
}

fn expire(
    store: &mut Store,
    me: MachineId,
    now: u64,
    live: &HashSet<SessionId>,
) -> (Vec<SessionId>, Option<StoreError>) {
    let mut deleted = Vec::new();
    let records = match store.sessions_of(me) {
        Ok(records) => records,
        Err(error) => return (deleted, Some(error)),
    };
    for record in records {
        let body = record.body;
        if !body.state.is_ended()
            || body.conversation.is_none()
            || !past_window(body.since, now)
            || live.contains(&body.id)
        {
            continue;
        }
        match terminal_kept(store, &body) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => return (deleted, Some(error)),
        }
        let id = body.id;
        let written = store.write_own(|version| {
            AnyRecord::Session(Record {
                owner: me,
                version,
                deleted: true,
                body: Session {
                    folder: None,
                    conversation: None,
                    transcript: None,
                    resumed_from: None,
                    ..body
                },
            })
        });
        if let Err(error) = written {
            return (deleted, Some(error));
        }
        deleted.push(id);
    }
    (deleted, None)
}

impl Inner {
    pub(super) fn wall_now(&self) -> u64 {
        self.wall.get().map_or_else(super::wall_ms, |w| w.now())
    }

    async fn expire_settled(&self) {
        let now = self.wall_now();
        let live: HashSet<SessionId> = lock(&self.live).keys().copied().collect();
        let me = self.me;
        let outcome = self
            .on_store(move |store| Ok(expire(store, me, now, &live)))
            .await;
        let (deleted, failure) = match outcome {
            Ok((deleted, failure)) => (deleted, failure.map(|error| error.to_string())),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        for id in &deleted {
            tracing::info!(session = %id, "a settled session expired and its record was deleted");
        }
        if let Some(error) = failure {
            tracing::warn!(%error, "the rest of the settled sessions could not be expired this pass");
        }
    }
}

impl Sessions {
    pub async fn expire_settled(&self) {
        self.inner.expire_settled().await;
    }
}
