use std::cell::Cell;
use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use uuid::Uuid;

use super::acts::{Act, Hands, NOBODY, plain};
use super::client::{Address, CALL_TIMEOUT, CallError, Client, Kind, Token, WriteKey};
use super::contract::{
    Claim, ClaimAsk, Comment, Connection, Person, Release, Report as Progress, RunState, Take,
    Text, Ticket, Words,
};
use super::report::Report;

#[derive(Clone, Debug)]
pub struct Plan {
    pub address: Address,
    pub token: Token,
    pub scope: String,
    pub first: String,
    pub second: String,
}

#[derive(Clone, Copy, Debug)]
pub struct Pace {
    pub shortest: Duration,
    pub longest: Duration,
    pub person: Duration,
    pub retry: Duration,
    pub away: Duration,
    pub leave: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            shortest: Duration::from_millis(50),
            longest: Duration::from_secs(2),
            person: Duration::from_secs(15 * 60),
            retry: Duration::from_secs(20),
            away: Duration::from_secs(2 * 60),
            leave: Duration::from_secs(2 * 60),
        }
    }
}

struct Halt(String);

impl From<CallError> for Halt {
    fn from(error: CallError) -> Self {
        Self(error.to_string())
    }
}

struct Kept {
    why: String,
    again: Option<Duration>,
}

impl Kept {
    fn told(why: &str) -> Self {
        Self {
            why: why.to_owned(),
            again: None,
        }
    }
}

impl From<CallError> for Kept {
    fn from(error: CallError) -> Self {
        let wait = error.wait.unwrap_or_default();
        Self {
            why: error.kind.to_string(),
            again: error.kind.may_pass().then_some(wait),
        }
    }
}

type Step<T = ()> = Result<T, Halt>;

struct Held {
    by: usize,
    claim: Claim,
    ask: ClaimAsk,
    key: WriteKey,
    title: Text,
    body: Text,
}

impl Held {
    fn has_its_text(&self, claim: &Claim) -> bool {
        claim.title == self.title && claim.body == self.body
    }
}

struct Suite<'a> {
    plan: &'a Plan,
    pace: Pace,
    stop: &'a AtomicBool,
    hands: &'a mut dyn Hands,
    connections: [Client; 2],
    taken: Vec<(String, usize)>,
    presses: BTreeSet<String>,
    posted: Option<String>,
    persons: Option<Comment>,
    report: Report,
    told: bool,
}

pub fn check(plan: &Plan, pace: Pace, stop: &AtomicBool, hands: &mut dyn Hands) -> Report {
    let client = || Client::new(plan.address.clone(), plan.token.clone(), Uuid::new_v4());
    let mut suite = Suite {
        plan,
        pace,
        stop,
        hands,
        connections: [client(), client()],
        taken: Vec::new(),
        presses: BTreeSet::new(),
        posted: None,
        persons: None,
        report: Report::default(),
        told: false,
    };
    if let Err(Halt(why)) = suite.run() {
        suite.report.stop(why);
    }
    suite.leave_as_found();
    suite.report
}

impl Suite<'_> {
    fn run(&mut self) -> Step {
        let (me, other) = self.look()?;
        self.told = true;
        self.tell(Take::Me)?;
        self.arrange(&me)?;
        self.token_cannot_press(&me)?;
        let stale = self.ready_is_for_one_text_and_person(&other)?;
        self.stale_claims_are_refused(&me, &other, &stale)?;
        let held = self.two_claims_at_once()?;
        self.lost_claim_is_found(&held)?;
        self.claim_took_all(&held)?;
        self.token_comments(&held)?;
        self.claim_keeps_its_text(&held)?;
        self.ticket_changes_hands(&held, &me, &other)?;
        self.release_while_going(&held)?;
        let held = self.next_attempt(&held)?;
        self.blocked_claim_is_refused()?;
        self.done_closes(&held)?;
        self.everyone_assigns(&me)?;
        self.closed_claim_is_refused()
    }

    fn look(&mut self) -> Step<(Person, Person)> {
        let plan = self.plan;
        if plan.first == plan.second {
            return Err(Halt("the two tickets must not be the same one".to_owned()));
        }
        let first = match self.connections[0].hello() {
            Err(error) if matches!(error.kind, Kind::Unreachable { .. }) => {
                return Err(error.into());
            }
            answer => Cell::new(Some(answer)),
        };
        let hello = self.send(|suite| {
            let again = || suite.connections[0].hello();
            first.take().unwrap_or_else(again)
        })?;
        let me = hello.person;
        let scopes = self.send(|suite| suite.connections[0].scopes())?;
        let Some(scope) = scopes.into_iter().find(|scope| scope.id == plan.scope) else {
            return Err(Halt("the tracker has no scope with that id".to_owned()));
        };
        let people = self.send(|suite| suite.connections[0].people(&plan.scope))?;
        let other = people.into_iter().find(|person| person.id != me.id);
        let other = other.ok_or_else(|| {
            Halt("the scope needs a second person a ticket can be assigned to".to_owned())
        })?;
        for key in [&plan.first, &plan.second] {
            let ticket = self.read(key)?;
            let blocked = ticket
                .blocked_by
                .iter()
                .any(|blocker| !blocker.closed && blocker.key != plan.first);
            let wrong = if ticket.key != *key || !key.starts_with(&scope.prefix) {
                "is not a ticket of that scope"
            } else if ticket.closed {
                "is closed"
            } else if ticket.claim.is_some() {
                "is claimed"
            } else if blocked {
                "waits for another ticket that is open"
            } else {
                self.presses.extend(ticket.ready.map(|ready| ready.id));
                continue;
            };
            return Err(Halt(format!("{} {wrong}", plain(key))));
        }
        self.listed(0)?;
        self.send(|suite| suite.connections[0].ready(&plan.scope))?;
        Ok((me, other))
    }

    fn arrange(&mut self, me: &Person) -> Step {
        let plan = self.plan;
        self.assign(&plan.first, Some(me))?;
        self.assign(&plan.second, None)?;
        let waits = |ticket: &Ticket| {
            ticket
                .blocked_by
                .iter()
                .any(|blocker| blocker.key == plan.first)
        };
        if !waits(&self.read(&plan.second)?) {
            let act = Act::WaitFor {
                ticket: plan.second.clone(),
                blocker: plan.first.clone(),
            };
            self.person(&act, &plan.second, waits)?;
        }
        Ok(())
    }

    fn token_cannot_press(&mut self, me: &Person) -> Step {
        let plan = self.plan;
        let before = self.read(&plan.first)?;
        self.send(|suite| suite.connections[0].try_to_press(&before, me))?;
        let after = self.read(&plan.first)?;
        let same = after.ready_id() == before.ready_id();
        self.presses.extend(after.ready.map(|ready| ready.id));
        self.report.saw(
            1,
            same,
            "this token could not press it",
            "this token pressed it",
        );
        Ok(())
    }

    fn ready_is_for_one_text_and_person(&mut self, other: &Person) -> Step<[Ticket; 2]> {
        let plan = self.plan;
        let first = &plan.first;
        let old = self.press(first)?;
        let title = Act::EditTitle {
            ticket: first.clone(),
        };
        let retitled = self.person(&title, first, |ticket| {
            ticket.title != old.title && ticket.body == old.body
        })?;
        self.an_edit_was_seen(&old, &retitled, "title");
        let pressed = self.press(first)?;
        let body = Act::EditBody {
            ticket: first.clone(),
        };
        let rewritten = self.person(&body, first, |ticket| {
            ticket.body != pressed.body && ticket.title == pressed.title
        })?;
        self.an_edit_was_seen(&pressed, &rewritten, "body");
        let read = self.press(first)?;
        let moved = self.assign(first, Some(other))?;
        self.report.saw(
            2,
            moved.ready.is_none(),
            "a change of the assigned person cleared it",
            "it stayed after a change of the assigned person",
        );
        Ok([old, read])
    }

    fn an_edit_was_seen(&mut self, before: &Ticket, after: &Ticket, part: &str) {
        self.report.saw(
            2,
            after.ready.is_none(),
            &format!("an edit of the {part} cleared it"),
            format!("it stayed after an edit of the {part}"),
        );
        self.report.saw(
            2,
            after.revision != before.revision,
            &format!("an edit of the {part} made a new revision"),
            format!("the revision stayed after an edit of the {part}"),
        );
    }

    fn stale_claims_are_refused(
        &mut self,
        me: &Person,
        other: &Person,
        [old, read]: &[Ticket; 2],
    ) -> Step {
        let plan = self.plan;
        let first = &plan.first;
        let old_ready = read.ready_id().unwrap_or_default().to_owned();
        self.press(first)?;
        let id = |person: &Person| Some(person.id.clone());
        let cases = [
            (
                "a claim read before a new assigned person and a new Ready",
                Some(&old_ready),
                None,
                id(me),
            ),
            (
                "a claim with an old Ready id",
                Some(&old_ready),
                None,
                id(other),
            ),
            (
                "a claim with an old revision",
                None,
                Some(&old.revision),
                id(other),
            ),
            ("a claim that names another person", None, None, id(me)),
            ("a claim that names nobody", None, None, None),
        ];
        for (what, ready, revision, assignee) in cases {
            let ticket = self.fresh(first)?;
            let right = ask(&ticket);
            let sent = ClaimAsk {
                ready: ready.cloned().unwrap_or_else(|| right.ready.clone()),
                revision: revision.cloned().unwrap_or_else(|| right.revision.clone()),
                assignee,
            };
            if sent != right {
                self.claim_is_refused(first, &ticket, &sent, what)?;
            }
        }
        Ok(())
    }

    fn two_claims_at_once(&mut self) -> Step<Held> {
        let plan = self.plan;
        let first = &plan.first;
        let ticket = self.fresh(first)?;
        let sent = ask(&ticket);
        let keys = [WriteKey::new(), WriteKey::new()];
        self.going()?;
        let [one, two] = &self.connections;
        let (pace, stop) = (self.pace, Some(self.stop));
        let until = Instant::now() + pace.away;
        let answers = std::thread::scope(|scope| {
            let late = scope.spawn(|| {
                persist(pace, until, until, stop, || {
                    two.claim(first, &sent, &keys[1])
                })
            });
            let early = persist(pace, until, until, stop, || {
                one.claim(first, &sent, &keys[0])
            });
            [Some(early), late.join().ok()]
        });
        for (by, answer) in answers.iter().enumerate() {
            if let Some(Ok(claim)) = answer {
                self.taken.push((claim.id.clone(), by));
            }
        }
        self.going()?;
        let taken = answers
            .iter()
            .flatten()
            .filter(|answer| answer.is_ok())
            .count();
        let refused = answers.iter().flatten();
        let refused = refused.filter(|answer| is_conflict(answer)).count();
        self.report.saw(
            3,
            taken == 1 && refused == 1,
            "of two claims at once, one was taken",
            format!("of two claims at once, {taken} were taken and {refused} answered 409"),
        );
        let now = self.read(first)?;
        let holder = now.claim.as_ref().and_then(|claim| self.holder(claim));
        let Some((claim, by)) = now.claim.zip(holder) else {
            return Err(Halt(format!("{} could not be claimed", plain(first))));
        };
        if self.connections[by].connection() != claim.connection {
            return Err(Halt(format!(
                "{} is claimed, and its claim names another connection than the one that took it",
                plain(first)
            )));
        }
        Ok(Held {
            by,
            claim,
            ask: sent,
            key: keys[by],
            title: ticket.title,
            body: ticket.body,
        })
    }

    fn lost_claim_is_found(&mut self, held: &Held) -> Step {
        let found = self.listed(held.by)?;
        let same = found
            .iter()
            .find(|ticket| ticket.key == self.plan.first)
            .is_some_and(|ticket| ticket.claim.as_ref() == Some(&held.claim));
        self.report.saw(
            7,
            same,
            "a claim whose answer was lost was found again",
            "a claim whose answer was lost is not in this connection's list",
        );
        let others = self.listed(1 - held.by)?;
        self.report.saw(
            7,
            others.iter().all(|ticket| ticket.key != self.plan.first),
            "a second connection does not see it as its own",
            "a second connection sees the claim as its own",
        );
        self.repeat_claim(held, "a repeated claim")
    }

    fn repeat_claim(&mut self, held: &Held, what: &str) -> Step {
        let plan = self.plan;
        let first = &plan.first;
        let answer =
            self.answer(|suite| suite.connections[held.by].claim(first, &held.ask, &held.key))?;
        self.report.saw(
            7,
            answer.as_ref() == Ok(&held.claim),
            &format!("{what} had the same answer"),
            format!("{what} {}", outcome(&answer, "had another answer")),
        );
        Ok(())
    }

    fn claim_took_all(&mut self, held: &Held) -> Step {
        let ticket = self.read(&self.plan.first)?;
        self.report.saw(
            4,
            ticket.ready.is_none(),
            "the claim used it up",
            "it was still there after the claim",
        );
        self.kept_text(&ticket, held, "the claim has the text that was claimed");
        Ok(())
    }

    fn kept_text(&mut self, ticket: &Ticket, held: &Held, good: &str) {
        let same = ticket
            .claim
            .as_ref()
            .is_some_and(|claim| held.has_its_text(claim) && held.has_its_text(&held.claim));
        let bad = "the claim did not keep the title and the body that were claimed";
        self.report.saw(4, same, good, bad);
    }

    fn press_while_claimed(&mut self) -> Step {
        let plan = self.plan;
        let first = &plan.first;
        let before = self.read(first)?;
        let known: BTreeSet<&str> = before.comments.iter().map(|c| c.id.as_str()).collect();
        let act = Act::PressThenComment {
            ticket: first.clone(),
        };
        let after = self.person(&act, first, |ticket| new_comment(ticket, &known).is_some())?;
        let written = new_comment(&after, &known);
        self.report.saw(
            2,
            after.ready_id() == before.ready_id(),
            "it could not be pressed on a claimed ticket",
            "it was pressed on a claimed ticket",
        );
        self.report.saw(
            6,
            written.is_some_and(|comment| comment.instructs),
            "a person's comment instructs",
            "the comment of a person who may press Ready does not instruct",
        );
        self.persons = written.cloned();
        self.presses.extend(after.ready.map(|ready| ready.id));
        Ok(())
    }

    fn token_edits_a_persons_comment(&mut self, held: &Held) -> Step {
        let Some(person) = self.persons.clone() else {
            return Ok(());
        };
        let plan = self.plan;
        let first = &plan.first;
        let assignee = self.assignee(first)?;
        let words = words(held, assignee.as_deref(), "An edit that must be refused.");
        let key = WriteKey::new();
        let result = self.answer(|suite| {
            suite.connections[held.by].edit_comment(first, &person.id, &words, &key)
        })?;
        let ticket = self.read(first)?;
        let same = ticket
            .comments
            .iter()
            .any(|comment| comment.id == person.id && comment.body == person.body);
        self.report.saw(
            6,
            result.is_err() && same,
            "this token could not edit a person's comment",
            "this token could edit a person's comment",
        );
        Ok(())
    }

    fn token_comments(&mut self, held: &Held) -> Step {
        let plan = self.plan;
        let first = &plan.first;
        let mark = format!("A comment of `foundryd tracker check`, {}.", Uuid::new_v4());
        let assignee = self.assignee(first)?;
        let words = words(held, assignee.as_deref(), &mark);
        let key = WriteKey::new();
        let one = self.answer(|suite| suite.connections[held.by].comment(first, &words, &key))?;
        let Ok(posted) = one else {
            self.report.saw(
                5,
                false,
                "",
                format!("a comment that names its claim {}", outcome(&one, "")),
            );
            return Ok(());
        };
        self.posted = Some(posted.id.clone());
        let two = self.answer(|suite| suite.connections[held.by].comment(first, &words, &key))?;
        let ticket = self.read(first)?;
        let copies = ticket.comments.iter().filter(|c| c.body == words.body);
        let copies = copies.count();
        self.report.saw(
            7,
            two.as_ref() == Ok(&posted) && copies <= 1,
            "a repeated comment was posted once",
            format!(
                "a repeated comment {}, and the ticket has {copies} of it",
                outcome(&two, "was answered")
            ),
        );
        let edited = Words {
            body: Text::new(format!("{mark} Edited.")),
            ..words
        };
        let key = WriteKey::new();
        let result = self.answer(|suite| {
            suite.connections[held.by].edit_comment(first, &posted.id, &edited, &key)
        })?;
        let ticket = self.read(first)?;
        let shown = ticket.comments.iter().find(|c| c.id == posted.id);
        self.report.saw(
            5,
            result.is_ok() && shown.is_some_and(|comment| comment.body == edited.body),
            "its comment was posted and edited",
            "a comment that names its claim was not posted, or not edited",
        );
        self.report.saw(
            6,
            shown.is_none_or(|comment| !comment.instructs),
            "this token's comment does not instruct",
            "a comment made with this token instructs",
        );
        Ok(())
    }

    fn claim_keeps_its_text(&mut self, held: &Held) -> Step {
        let plan = self.plan;
        let first = &plan.first;
        let before = self.read(first)?;
        let act = Act::Edit {
            ticket: first.clone(),
        };
        let after = self.person(&act, first, |ticket| all_new(&before, ticket))?;
        self.kept_text(&after, held, "it kept that text after an edit");
        self.presses.extend(after.ready.map(|ready| ready.id));
        Ok(())
    }

    fn ticket_changes_hands(&mut self, held: &Held, me: &Person, other: &Person) -> Step {
        let plan = self.plan;
        let first = &plan.first;
        let moved = self.assign(first, Some(me))?;
        self.report.saw(
            5,
            holds(&moved, &held.claim),
            "the claim stood when the ticket changed hands",
            "the claim did not stand when the ticket changed hands",
        );
        if holds(&moved, &held.claim) {
            self.press_while_claimed()?;
            self.token_edits_a_persons_comment(held)?;
            self.a_comment_of_another_person()?;
        } else {
            self.report.skip(
                "what a person may do on a claimed ticket, because the claim did not stand when \
                 the ticket changed hands"
                    .to_owned(),
            );
        }
        for (what, result) in self.writes(held, held.by, Some(&other.id))? {
            self.report.saw(
                5,
                is_conflict(&result),
                "each write that named the person before was answered 409",
                format!(
                    "{what} that named the person before {}",
                    outcome(&result, "was taken")
                ),
            );
        }
        for (what, result) in self.writes(held, 1 - held.by, Some(&me.id))? {
            self.report.saw(
                5,
                result.is_err(),
                "each write of a second connection was refused",
                format!("{what} of a second connection was taken"),
            );
        }
        let pull_request = "https://example.com/pull/1".to_owned();
        for state in [
            RunState::Building,
            RunState::NeedsInfo,
            RunState::InReview { pull_request },
            RunState::Stuck,
        ] {
            let result = self.progress(held, held.by, Some(&me.id), state)?;
            self.report.saw(
                5,
                result.is_ok(),
                "each state of the run was taken",
                format!(
                    "a state that names its claim {}",
                    outcome(&result, "was taken")
                ),
            );
        }
        self.release_from_a_second_connection(held)
    }

    fn a_comment_of_another_person(&mut self) -> Step {
        let plan = self.plan;
        let first = &plan.first;
        let before = self.read(first)?;
        let known: BTreeSet<&str> = before.comments.iter().map(|c| c.id.as_str()).collect();
        let presser = self.persons.as_ref().map(|comment| comment.by.id.clone());
        let theirs = |ticket: &Ticket| {
            let mut new = ticket.comments.iter();
            new.find(|comment| {
                !known.contains(comment.id.as_str())
                    && (is_nobody(comment) || Some(&comment.by.id) != presser.as_ref())
            })
            .cloned()
        };
        let act = Act::CommentAsAnother {
            ticket: first.clone(),
        };
        let after = self.person(&act, first, |ticket| theirs(ticket).is_some())?;
        let Some(comment) = theirs(&after) else {
            return Ok(());
        };
        if is_nobody(&comment) {
            self.report.skip(
                "whether the comment of a person who may not press Ready instructs, because \
                 everybody may press it"
                    .to_owned(),
            );
            return Ok(());
        }
        self.report.saw(
            6,
            !comment.instructs,
            "the comment of a person who may not press Ready does not instruct",
            "the comment of a person who may not press Ready instructs",
        );
        Ok(())
    }

    fn release_from_a_second_connection(&mut self, held: &Held) -> Step {
        let plan = self.plan;
        let first = &plan.first;
        let release = release(&held.claim);
        let key = WriteKey::new();
        let result =
            self.answer(|suite| suite.connections[1 - held.by].release(first, &release, &key))?;
        let stands = holds(&self.read(first)?, &held.claim);
        self.report.saw(
            5,
            result.is_err() && stands,
            "a release of a second connection was refused",
            if stands {
                "a release of a second connection was taken"
            } else {
                "the claim was gone after a release of a second connection"
            },
        );
        Ok(())
    }

    fn release_while_going(&mut self, held: &Held) -> Step {
        let plan = self.plan;
        let first = &plan.first;
        let mut released = self.read(first)?;
        if holds(&released, &held.claim) {
            let act = Act::Release {
                ticket: first.clone(),
            };
            released = self.person(&act, first, |ticket| !holds(ticket, &held.claim))?;
        }
        let assignee = released.assignee_id().map(str::to_owned);
        let mut results = self.writes(held, held.by, assignee.as_deref())?;
        let release = release(&held.claim);
        let key = WriteKey::new();
        let again =
            self.answer(|suite| suite.connections[held.by].release(first, &release, &key))?;
        results.push(("a release", again));
        for (what, result) in results {
            self.report.saw(
                5,
                result.is_err(),
                "each write after a person released the claim was refused",
                format!("{what} after a person released the claim was taken"),
            );
        }
        self.repeat_claim(held, "a claim repeated after its release")?;
        let ticket = self.read(first)?;
        self.report.saw(
            7,
            ticket.claim.is_none(),
            "a claim repeated after its release did not claim the ticket again",
            "a claim repeated after its release claimed the ticket again",
        );
        if let Some(claim) = &ticket.claim {
            self.give_back(first, claim, held.by)?;
        }
        Ok(())
    }

    fn next_attempt(&mut self, before: &Held) -> Step<Held> {
        let plan = self.plan;
        let first = &plan.first;
        let ticket = self.fresh(first)?;
        let held = self.claim(first, &ticket, before.by)?;
        let (was, is) = (before.claim.attempt, held.claim.attempt);
        self.report.saw(
            4,
            Some(is) == was.checked_add(1),
            "the next claim had the next attempt number",
            format!("attempt {was} was followed by attempt {is}"),
        );
        let ticket = self.read(first)?;
        self.kept_text(
            &ticket,
            &held,
            "the next claim has the text of its own time",
        );
        Ok(held)
    }

    fn blocked_claim_is_refused(&mut self) -> Step {
        let plan = self.plan;
        let second = &plan.second;
        let ticket = self.fresh(second)?;
        let what = "a claim of a ticket that waits for an open one";
        self.claim_is_refused(second, &ticket, &ask(&ticket), what)
    }

    fn done_closes(&mut self, held: &Held) -> Step {
        let plan = self.plan;
        let first = &plan.first;
        let assignee = self.assignee(first)?;
        let result = self.progress(held, held.by, assignee.as_deref(), RunState::Done)?;
        let closed = self.read(first)?.closed;
        self.report.saw(
            5,
            result.is_ok() && closed,
            "`done` closed the ticket",
            "`done` did not close the ticket",
        );
        if !closed {
            let act = Act::Close {
                ticket: first.clone(),
            };
            self.person(&act, first, |ticket| ticket.closed)?;
        }
        Ok(())
    }

    fn everyone_assigns(&mut self, me: &Person) -> Step {
        let plan = self.plan;
        let second = &plan.second;
        self.tell(Take::Everyone)?;
        self.assign(second, None)?;
        let ticket = self.fresh(second)?;
        let held = self.claim(second, &ticket, 0)?;
        let claimed = self.read(second)?;
        self.report.saw(
            4,
            claimed.assignee_id() == Some(me.id.as_str()),
            "under Everyone it assigned the connected person",
            "under Everyone it did not assign the connected person to a ticket nobody had",
        );
        self.give_back(second, &held.claim, 0)?;
        let after = self.read(second)?;
        self.report.saw(
            4,
            after.assignee.is_none(),
            "giving it back before `building` cleared that",
            "giving the ticket back before `building` did not clear the assigned person",
        );
        Ok(())
    }

    fn closed_claim_is_refused(&mut self) -> Step {
        let plan = self.plan;
        let second = &plan.second;
        let ready = self.fresh(second)?;
        let act = Act::Close {
            ticket: second.clone(),
        };
        let closed = self.person(&act, second, |ticket| ticket.closed)?;
        self.claim_is_refused(second, &closed, &ask(&ready), "a claim of a closed ticket")
    }

    fn claim_is_refused(
        &mut self,
        key: &str,
        before: &Ticket,
        sent: &ClaimAsk,
        what: &str,
    ) -> Step {
        let write = WriteKey::new();
        let result = self.answer(|suite| suite.connections[0].claim(key, sent, &write))?;
        self.report.saw(
            3,
            is_conflict(&result),
            &format!("{what} was answered 409"),
            format!("{what} {}", outcome(&result, "was taken")),
        );
        if let Ok(claim) = result {
            self.taken.push((claim.id.clone(), 0));
            return self.give_back(key, &claim, 0);
        }
        let mut after = self.read(key)?;
        after.comments.clone_from(&before.comments);
        self.report.saw(
            3,
            after == *before,
            "a refused claim changed nothing",
            format!("{what} was refused, but it changed the ticket"),
        );
        Ok(())
    }

    fn claim(&mut self, key: &str, ticket: &Ticket, by: usize) -> Step<Held> {
        let sent = ask(ticket);
        let write = WriteKey::new();
        let claim = self
            .answer(|suite| suite.connections[by].claim(key, &sent, &write))?
            .map_err(|kind| Halt(format!("{} could not be claimed: {kind}", plain(key))))?;
        self.taken.push((claim.id.clone(), by));
        Ok(Held {
            by,
            claim,
            ask: sent,
            key: write,
            title: ticket.title.clone(),
            body: ticket.body.clone(),
        })
    }

    fn give_back(&mut self, key: &str, claim: &Claim, by: usize) -> Step {
        let release = release(claim);
        let write = WriteKey::new();
        self.answer(|suite| suite.connections[by].release(key, &release, &write))?
            .map_err(|kind| Halt(format!("{} could not be released: {kind}", plain(key))))
    }

    fn writes(
        &mut self,
        held: &Held,
        by: usize,
        assignee: Option<&str>,
    ) -> Step<Vec<(&'static str, Result<(), Kind>)>> {
        let plan = self.plan;
        let first = &plan.first;
        let words = words(held, assignee, "A comment that must be refused.");
        let key = WriteKey::new();
        let state = self.progress(held, by, assignee, RunState::Building)?;
        let comment = self
            .answer(|suite| suite.connections[by].comment(first, &words, &key))?
            .map(|_| ());
        let mut results = vec![("a state", state), ("a comment", comment)];
        if let Some(posted) = self.posted.clone() {
            let key = WriteKey::new();
            let edit = self
                .answer(|suite| suite.connections[by].edit_comment(first, &posted, &words, &key))?;
            results.push(("an edit of a comment", edit));
        }
        Ok(results)
    }

    fn progress(
        &mut self,
        held: &Held,
        by: usize,
        assignee: Option<&str>,
        state: RunState,
    ) -> Step<Result<(), Kind>> {
        let plan = self.plan;
        let first = &plan.first;
        let progress = Progress {
            claim: held.claim.id.clone(),
            assignee: assignee.map(str::to_owned),
            state,
        };
        let key = WriteKey::new();
        self.answer(|suite| suite.connections[by].report(first, &progress, &key))
    }

    fn tell(&mut self, take: Take) -> Step {
        let connection = Connection {
            scope: self.plan.scope.clone(),
            take,
        };
        for by in 0..self.connections.len() {
            let key = WriteKey::new();
            self.send(|suite| suite.connections[by].connect(&connection, &key))?;
        }
        Ok(())
    }

    fn listed(&mut self, by: usize) -> Step<Vec<Ticket>> {
        let plan = self.plan;
        self.send(|suite| suite.connections[by].claimed(&plan.scope))
    }

    fn assignee(&mut self, key: &str) -> Step<Option<String>> {
        Ok(self.read(key)?.assignee.map(|person| person.id))
    }

    fn assign(&mut self, key: &str, to: Option<&Person>) -> Step<Ticket> {
        let wanted = to.map(|person| person.id.as_str());
        let ticket = self.read(key)?;
        if ticket.assignee_id() == wanted {
            return Ok(ticket);
        }
        let act = Act::Assign {
            ticket: key.to_owned(),
            to: to.cloned(),
        };
        self.person(&act, key, |ticket| ticket.assignee_id() == wanted)
    }

    fn fresh(&mut self, key: &str) -> Step<Ticket> {
        let ticket = self.read(key)?;
        if ticket.ready.is_some() {
            return Ok(ticket);
        }
        self.press(key)
    }

    fn press(&mut self, key: &str) -> Step<Ticket> {
        let before = self.read(key)?.ready.map(|ready| ready.id);
        let act = Act::Press {
            ticket: key.to_owned(),
        };
        let ticket = self.person(&act, key, |ticket| {
            ticket.ready.is_some() && ticket.ready_id() != before.as_deref()
        })?;
        if let Some(ready) = &ticket.ready {
            let new = self.presses.insert(ready.id.clone());
            self.report.saw(
                1,
                new,
                "each press had a new id",
                "a press had the id of one before it",
            );
            self.report.saw(
                1,
                !ready.by.id.is_empty() && ready.revision == ticket.revision,
                "it named who and which revision",
                "it did not name who pressed it, or named another revision",
            );
        }
        Ok(ticket)
    }

    fn person(&mut self, act: &Act, key: &str, done: impl Fn(&Ticket) -> bool) -> Step<Ticket> {
        self.going()?;
        self.hands.ask(act);
        let asked = Instant::now();
        let mut pause = self.pace.shortest;
        loop {
            let ticket = self.read(key)?;
            if done(&ticket) {
                return Ok(ticket);
            }
            if asked.elapsed() >= self.pace.person {
                return Err(Halt(format!("nobody did this in time: {act}")));
            }
            self.rest(pause)?;
            pause = (pause * 2).min(self.pace.longest);
        }
    }

    fn read(&mut self, key: &str) -> Step<Ticket> {
        self.send(|suite| suite.connections[0].ticket(key))
    }

    fn answer<T>(&mut self, call: impl Fn(&Self) -> Result<T, CallError>) -> Step<Result<T, Kind>> {
        match self.attempt(call)? {
            Ok(answer) => Ok(Ok(answer)),
            Err(error) => match error.kind {
                Kind::Conflict | Kind::Refused { .. } => Ok(Err(error.kind)),
                _ => Err(error.into()),
            },
        }
    }

    fn send<T>(&mut self, call: impl Fn(&Self) -> Result<T, CallError>) -> Step<T> {
        Ok(self.attempt(call)??)
    }

    fn attempt<T>(
        &mut self,
        call: impl Fn(&Self) -> Result<T, CallError>,
    ) -> Step<Result<T, CallError>> {
        self.going()?;
        let until = Instant::now() + self.pace.away;
        let answer = persist(self.pace, until, until, Some(self.stop), || call(self));
        if answer.as_ref().is_err_and(|error| error.kind.may_pass()) {
            self.going()?;
        }
        Ok(answer)
    }

    fn going(&self) -> Step {
        if self.stop.load(Ordering::SeqCst) {
            return Err(Halt("it was interrupted".to_owned()));
        }
        Ok(())
    }

    fn rest(&self, pause: Duration) -> Step {
        slept(pause, Some(self.stop));
        self.going()
    }

    fn leave_as_found(&mut self) {
        if !self.told {
            return;
        }
        let end = Instant::now() + self.pace.leave;
        self.let_all_go(end);
        for (steps, by) in [(2, 0), (1, 1)] {
            let write = WriteKey::new();
            let gone = self.last(by, end, steps, |client| client.disconnect(&write));
            if let Err(error) = gone {
                self.report.leave(format!(
                    "the tracker still counts connection {} ({}).",
                    self.connections[by].connection(),
                    error.kind
                ));
            }
        }
    }

    fn let_all_go(&mut self, end: Instant) {
        let plan = self.plan;
        let enough = end - self.pace.leave / 4;
        let mut backoff = Backoff::new(self.pace);
        let mut tickets =
            VecDeque::from([&plan.first, &plan.second].map(|key| (key, WriteKey::new())));
        while let Some((key, write)) = tickets.pop_front() {
            let Err(kept) = self.let_go(key, &write, end) else {
                continue;
            };
            let pause = kept
                .again
                .and_then(|asked| backoff.next(asked, enough, end));
            if let Some(pause) = pause {
                slept(pause, None);
                tickets.push_back((key, write));
                continue;
            }
            self.report.leave(format!(
                "{} may still be claimed ({}). A person who may press Ready on it can release \
                 it in the tracker.",
                plain(key),
                kept.why
            ));
        }
    }

    fn last<T>(
        &self,
        by: usize,
        end: Instant,
        steps: u32,
        call: impl Fn(&Client) -> Result<T, CallError>,
    ) -> Result<T, CallError> {
        let until = Instant::now() + end.saturating_duration_since(Instant::now()) / steps;
        persist(self.pace, until, end, None, || {
            let left = end.saturating_duration_since(Instant::now());
            call(&self.hurried(by, last_call(left, steps)))
        })
    }

    fn hurried(&self, by: usize, limit: Duration) -> Client {
        Client::with_timeout(
            self.plan.address.clone(),
            self.plan.token.clone(),
            self.connections[by].connection(),
            limit,
        )
    }

    fn let_go(&self, key: &str, write: &WriteKey, end: Instant) -> Result<(), Kept> {
        let limit = || {
            let left = end.saturating_duration_since(Instant::now());
            last_call(left - left / 4, 1)
        };
        let claimed = || {
            self.hurried(0, limit())
                .ticket(key)
                .map(|ticket| ticket.claim)
        };
        let Some(claim) = claimed()? else {
            return Ok(());
        };
        let Some(by) = self.holder(&claim) else {
            return Err(Kept::told(
                "claimed by a connection that is not this check's",
            ));
        };
        let result = self
            .hurried(by, limit())
            .release(key, &release(&claim), write);
        match result {
            Err(error) if error.kind.may_pass() => Err(error.into()),
            result => match (claimed()?, result) {
                (None, _) => Ok(()),
                (Some(_), Err(error)) => Err(error.into()),
                (Some(_), Ok(())) => {
                    Err(Kept::told("the tracker took a release and kept the claim"))
                }
            },
        }
    }

    fn holder(&self, claim: &Claim) -> Option<usize> {
        let taken = self.taken.iter().find(|(id, _)| *id == claim.id);
        taken.map(|(_, by)| *by).or_else(|| {
            self.connections
                .iter()
                .position(|client| client.connection() == claim.connection)
        })
    }
}

pub fn last_call(left: Duration, steps: u32) -> Duration {
    (left / steps).clamp(Duration::from_millis(1), CALL_TIMEOUT)
}

struct Backoff {
    pause: Duration,
    longest: Duration,
}

impl Backoff {
    fn new(pace: Pace) -> Self {
        Self {
            pause: pace.shortest,
            longest: pace.retry,
        }
    }

    fn next(&mut self, asked: Duration, until: Instant, end: Instant) -> Option<Duration> {
        let now = Instant::now();
        let left = until.saturating_duration_since(now);
        if left.is_zero() || asked > end.saturating_duration_since(now) {
            return None;
        }
        let pause = self.pause.min(left).max(asked);
        self.pause = (self.pause * 4).min(self.longest);
        Some(pause)
    }
}

fn persist<T>(
    pace: Pace,
    until: Instant,
    end: Instant,
    stop: Option<&AtomicBool>,
    call: impl Fn() -> Result<T, CallError>,
) -> Result<T, CallError> {
    let mut backoff = Backoff::new(pace);
    loop {
        let error = match call() {
            Err(error) if error.kind.may_pass() => error,
            answer => return answer,
        };
        let asked = error.wait.unwrap_or_default();
        match backoff.next(asked, until, end) {
            Some(pause) if slept(pause, stop) => {}
            _ => return Err(error),
        }
    }
}

fn slept(pause: Duration, stop: Option<&AtomicBool>) -> bool {
    const TICK: Duration = Duration::from_millis(100);
    let until = Instant::now() + pause;
    loop {
        if stop.is_some_and(|stop| stop.load(Ordering::SeqCst)) {
            return false;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(TICK));
    }
}

fn holds(ticket: &Ticket, claim: &Claim) -> bool {
    ticket.claim.as_ref().map(|now| &now.id) == Some(&claim.id)
}

fn is_nobody(comment: &Comment) -> bool {
    comment.body.as_str().trim() == NOBODY
}

fn ask(ticket: &Ticket) -> ClaimAsk {
    ClaimAsk {
        ready: ticket.ready_id().unwrap_or_default().to_owned(),
        revision: ticket.revision.clone(),
        assignee: ticket.assignee_id().map(str::to_owned),
    }
}

fn release(claim: &Claim) -> Release {
    Release {
        claim: claim.id.clone(),
    }
}

fn words(held: &Held, assignee: Option<&str>, body: &str) -> Words {
    Words {
        claim: held.claim.id.clone(),
        assignee: assignee.map(str::to_owned),
        body: Text::new(body),
    }
}

trait Told {
    fn conflicts(&self) -> bool;
}

impl Told for Kind {
    fn conflicts(&self) -> bool {
        *self == Self::Conflict
    }
}

impl Told for CallError {
    fn conflicts(&self) -> bool {
        self.kind == Kind::Conflict
    }
}

fn is_conflict<T, E: Told>(result: &Result<T, E>) -> bool {
    result.as_ref().is_err_and(Told::conflicts)
}

fn outcome<T>(result: &Result<T, Kind>, taken: &str) -> String {
    match result {
        Ok(_) => taken.to_owned(),
        Err(Kind::Conflict) => "was answered 409".to_owned(),
        Err(Kind::Refused { status }) => format!("was answered {status}"),
        Err(kind) => format!("failed: {kind}"),
    }
}

fn all_new(old: &Ticket, now: &Ticket) -> bool {
    old.revision != now.revision && old.title != now.title && old.body != now.body
}

fn new_comment<'t>(ticket: &'t Ticket, known: &BTreeSet<&str>) -> Option<&'t Comment> {
    ticket
        .comments
        .iter()
        .find(|comment| !known.contains(comment.id.as_str()))
}
