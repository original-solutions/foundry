use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::{QueuePlace, RunId};
use foundry_proto::settings::Stamp;

use super::rules::MINUTE_MS;
use crate::factory::github::PullChange;
use crate::factory::release_manager::{ChangedPath, Placed};

const PATHS_SHOWN: usize = 100;
const LONGEST_WAIT_DOUBLINGS: u32 = 5;

pub(super) type Heads = BTreeMap<RunId, String>;
pub(super) type NoteKey = Option<(Stamp, u32)>;

#[derive(Debug, Default)]
pub(super) struct Orders {
    pub(super) asked: Option<Vec<Waited>>,
    pub(super) given: Option<Vec<QueuePlace>>,
    pub(super) noted: BTreeSet<RunId>,
    pub(super) told: Option<Told>,
    pub(super) changes: BTreeMap<(u64, String), PullChange>,
    pub(super) refused: Option<String>,
    pub(super) for_a_note: bool,
    failed: Option<Failed>,
    note_waits: Option<((Stamp, u32), u64)>,
}

#[derive(Debug)]
struct Failed {
    waiting: Heads,
    note: NoteKey,
    times: u32,
    until_ms: u64,
}

impl Orders {
    pub(super) fn give(&mut self, order: Vec<QueuePlace>) {
        self.given = Some(order);
        self.noted.clear();
    }

    pub(super) fn waits_after_a_failure(
        &self,
        waiting: &Heads,
        note: NoteKey,
        now_ms: u64,
    ) -> bool {
        self.failed.as_ref().is_some_and(|failed| {
            failed.waiting == *waiting && failed.note == note && now_ms < failed.until_ms
        })
    }

    pub(super) fn failed(&mut self, waiting: Heads, note: NoteKey, now_ms: u64) {
        let times = match &self.failed {
            Some(failed) if failed.waiting == waiting && failed.note == note => failed.times + 1,
            _ => 0,
        };
        let wait_ms = MINUTE_MS << times.min(LONGEST_WAIT_DOUBLINGS);
        self.failed = Some(Failed {
            waiting,
            note,
            times,
            until_ms: now_ms + wait_ms,
        });
    }

    pub(super) fn note_waits_since(&mut self, note: (Stamp, u32), now_ms: u64) -> u64 {
        match self.note_waits {
            Some((waits, since)) if waits == note => since,
            _ => {
                self.note_waits = Some((note, now_ms));
                now_ms
            }
        }
    }

    pub(super) fn started(&mut self, asked: Vec<Waited>, told: Told) {
        self.asked = Some(asked);
        self.told = Some(told);
        self.failed = None;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Waited {
    pub(super) pull: u64,
    pub(super) run: RunId,
    pub(super) head: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Told {
    waiting: Heads,
    pub(super) changed: bool,
}

impl Told {
    pub(super) fn of(waiting: Heads) -> Told {
        Told {
            waiting,
            changed: false,
        }
    }

    pub(super) fn note(&mut self, waiting: Heads) {
        self.changed |= self.waiting != waiting;
        self.waiting = waiting;
    }

    pub(super) fn merged(&mut self, run: &RunId) {
        self.waiting.remove(run);
    }
}

pub(super) fn places(asked: &[Waited], order: Vec<Placed>) -> Vec<QueuePlace> {
    order
        .into_iter()
        .filter_map(|placed| {
            let waited = asked.iter().find(|waited| waited.pull == placed.number)?;
            Some(QueuePlace {
                run: waited.run.clone(),
                head: waited.head.clone(),
                why: placed.why,
            })
        })
        .collect()
}

pub(super) fn kind(title: &str) -> String {
    let before = title.split_once(':').map_or("", |(before, _)| before);
    let word = before.split_once('(').map_or(before, |(word, _)| word);
    word.trim_end_matches('!').to_owned()
}

pub(super) fn paths(change: &PullChange) -> Vec<ChangedPath> {
    let mut paths: Vec<ChangedPath> = change
        .files
        .iter()
        .map(|file| ChangedPath {
            path: file.path.clone(),
            added: file.added,
            removed: file.removed,
        })
        .collect();
    if paths.len() <= PATHS_SHOWN {
        return paths;
    }
    paths.sort_by_key(|file| std::cmp::Reverse(file.added.saturating_add(file.removed)));
    let rest = paths.split_off(PATHS_SHOWN);
    paths.push(ChangedPath {
        path: format!("{} more files", rest.len()),
        added: rest.iter().map(|file| file.added).sum(),
        removed: rest.iter().map(|file| file.removed).sum(),
    });
    paths
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;
    use crate::factory::github::PullFile;

    fn heads(of: &[(&str, &str)]) -> Heads {
        of.iter()
            .map(|(run, head)| {
                let issue = u64::from(run.as_bytes()[0]);
                let run = RunId::new("rawphp/softfac", issue, 1).unwrap();
                (run, (*head).to_owned())
            })
            .collect()
    }

    #[test]
    fn only_joining_leaving_or_a_new_head_is_a_reason_to_ask() {
        for (what, waiting, reason) in [
            ("nothing", &[("a", "1"), ("b", "1")][..], false),
            ("one joined", &[("a", "1"), ("b", "1"), ("c", "1")], true),
            ("one left", &[("a", "1")], true),
            ("a new head", &[("a", "2"), ("b", "1")], true),
        ] {
            let mut told = Told::of(heads(&[("a", "1"), ("b", "1")]));
            told.note(heads(waiting));
            assert_eq!(told.changed, reason, "{what}");
        }
    }

    #[test]
    fn one_that_merged_is_no_reason_to_ask() {
        let mut told = Told::of(heads(&[("a", "1"), ("b", "1")]));
        told.merged(&RunId::new("rawphp/softfac", u64::from(b'a'), 1).unwrap());
        told.note(heads(&[("b", "1")]));
        assert!(!told.changed);
    }

    #[test]
    fn a_reason_to_ask_lasts_until_the_next_question() {
        let mut told = Told::of(heads(&[("a", "1")]));
        told.note(heads(&[("a", "1"), ("b", "1")]));
        told.note(heads(&[("a", "1"), ("b", "1")]));
        assert!(told.changed);
    }

    #[test]
    fn the_type_is_the_word_before_the_colon() {
        for (title, word) in [
            ("feat: a queue", "feat"),
            ("fix(web): a card", "fix"),
            ("feat!: a queue", "feat"),
            ("fix(web)!: a card", "fix"),
            ("Make it faster", ""),
        ] {
            assert_eq!(kind(title), word, "{title}");
        }
    }

    #[test]
    fn a_long_list_of_paths_keeps_the_largest_and_counts_the_rest() {
        let files = (0..103_u64)
            .map(|n| PullFile {
                path: format!("src/{n}.rs"),
                added: n,
                removed: 1,
            })
            .collect();
        let shown = paths(&PullChange {
            title: "feat: a queue".to_owned(),
            files,
        });
        assert_eq!(shown.len(), 101);
        assert_eq!(shown[0].path, "src/102.rs");
        assert_eq!(
            shown[100],
            ChangedPath {
                path: "3 more files".to_owned(),
                added: 3,
                removed: 3
            }
        );
    }
}
