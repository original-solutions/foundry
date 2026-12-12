use std::collections::HashSet;
use std::time::Duration;

use foundry_proto::ids::SessionId;
use foundry_proto::record::{AnyRecord, Record, Session};

use super::{Inner, Sessions, lock};

pub const SETTLED_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

impl Inner {
    fn wall_now(&self) -> u64 {
        self.wall.get().map_or_else(super::wall_ms, |w| w.now())
    }

    async fn expire_settled(&self) -> Vec<SessionId> {
        let now = self.wall_now();
        let live: HashSet<SessionId> = lock(&self.live).keys().copied().collect();
        let me = self.me;
        let settled_ms = u64::try_from(SETTLED_FOR.as_millis()).unwrap_or(u64::MAX);
        let expired = self
            .on_store(move |store| {
                let mut deleted = Vec::new();
                for record in store.sessions_of(me)? {
                    let body = record.body;
                    let old_enough = body
                        .since
                        .is_some_and(|since| now.saturating_sub(since) >= settled_ms);
                    if !body.state.is_ended()
                        || body.conversation.is_none()
                        || !old_enough
                        || live.contains(&body.id)
                        || matches!(store.terminal(body.terminal)?, Some(t) if !t.deleted)
                    {
                        continue;
                    }
                    let id = body.id;
                    store.write_own(|version| {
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
                    })?;
                    deleted.push(id);
                }
                Ok(deleted)
            })
            .await;
        match expired {
            Ok(ids) => {
                for id in &ids {
                    tracing::info!(session = %id, "a settled session expired and its record was deleted");
                }
                ids
            }
            Err(error) => {
                tracing::warn!(%error, "settled sessions could not be expired, so this pass skips them");
                Vec::new()
            }
        }
    }
}

impl Sessions {
    pub async fn expire_settled(&self) -> Vec<SessionId> {
        self.inner.expire_settled().await
    }
}
