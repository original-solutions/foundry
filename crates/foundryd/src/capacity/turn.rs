use std::fs::File;
use std::io;

use super::machine::Machine;
use super::queue::{Held, Line, Queue, Record, State};
use super::request::{Kind, Request};
use super::rules::{self, Place, Share, Window};
use crate::clock::Clock;
use crate::wall::WallClock;

const WRITE_MS: u64 = 1_000;
const BLIND_MS: u64 = 5 * 60 * 1_000;
const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

pub(crate) struct World<'a> {
    pub(crate) machine: &'a dyn Machine,
    pub(crate) clock: &'a dyn Clock,
    pub(crate) wall: &'a dyn WallClock,
}

impl World<'_> {
    pub(crate) fn now(&self) -> u64 {
        millis(self.clock)
    }

    fn today(&self) -> u64 {
        self.wall.now() / DAY_MS
    }
}

pub(crate) fn millis(clock: &dyn Clock) -> u64 {
    u64::try_from(clock.now().as_millis()).unwrap_or(u64::MAX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Go,
    Wait { room: u64, ahead: usize },
}

#[derive(Clone, Copy, Debug)]
struct Seen {
    at: u64,
    available: u64,
}

#[derive(Debug)]
pub(crate) struct Waiter {
    record: Record,
    life: File,
    kind: Kind,
    total: u64,
    seen: Option<Seen>,
}

impl Waiter {
    pub(crate) fn join(held: &Held<'_>, request: &Request, world: &World<'_>) -> io::Result<Self> {
        let total = world.machine.total()?;
        let (ticket, life) = held.join()?;
        let now = world.now();
        let record = Record {
            ticket,
            place: request.place,
            since: request.since,
            name: request.kind.name.clone(),
            test: request.kind.test,
            state: State::Waits,
            asked: rules::ask(held.peak(&request.kind, world.today()), total),
            used: 0,
            lowest: 0,
            began: now,
            written: now,
        };
        held.write(&record)?;
        Ok(Self {
            record,
            life,
            kind: request.kind.clone(),
            total,
            seen: None,
        })
    }

    pub(crate) fn ticket(&self) -> u64 {
        self.record.ticket
    }

    pub(crate) fn asked(&self) -> u64 {
        self.record.asked
    }

    pub(crate) fn step(&mut self, held: &Held<'_>, world: &World<'_>) -> io::Result<Step> {
        let now = world.now();
        if now.saturating_sub(self.record.written) >= WRITE_MS {
            self.record.written = now;
            held.write(&self.record)?;
        }
        let line = held.line()?;
        let available = world.machine.available()?;
        let running = shares(&line, now);
        let ahead = line
            .records
            .iter()
            .filter(|other| other.waits() && !other.is_silent(now))
            .filter(|other| other.order() < self.record.order())
            .count();
        let wait = Step::Wait {
            room: rules::room(available, self.total, &running),
            ahead,
        };
        if ahead > 0 || !line.unreadable.is_empty() {
            self.seen = None;
            return Ok(wait);
        }
        self.record.asked = rules::ask(held.peak(&self.kind, world.today()), self.total);
        let goes = if running.is_empty() {
            self.fits(available, &running) || self.may_go_blind(held, world, now)
        } else {
            self.fits_beside(&line, &running, available, world)
        };
        if !goes {
            return Ok(wait);
        }
        self.record.state = State::Runs;
        self.record.began = now;
        self.record.written = now;
        held.write(&self.record)?;
        held.ran(now)?;
        Ok(Step::Go)
    }

    fn fits(&self, available: u64, running: &[Share]) -> bool {
        rules::fits(self.record.asked, available, self.total, running)
    }

    fn fits_beside(
        &mut self,
        line: &Line,
        running: &[Share],
        available: u64,
        world: &World<'_>,
    ) -> bool {
        let at = world.now();
        let lower = match self.seen {
            Some(seen) if awaits(line, seen.at, at) => return false,
            Some(seen) => Some(seen.available.min(available)),
            None => None,
        };
        let fits = lower.is_some_and(|lower| self.fits(lower, running));
        self.seen = Some(Seen { at, available });
        fits
    }

    fn may_go_blind(&self, held: &Held<'_>, world: &World<'_>, now: u64) -> bool {
        let long = |since: u64| now.saturating_sub(since) >= BLIND_MS;
        long(self.record.began)
            && held.last_ran(now).is_none_or(long)
            && (self.record.place == Place::Person || world.machine.can_raise())
    }

    pub(crate) fn leave(self, queue: &Queue, patience: std::time::Duration) {
        let Self { record, life, .. } = self;
        drop(life);
        if let Ok(held) = queue.hold(patience) {
            held.remove_ended(record.ticket);
        }
    }

    pub(crate) fn run(self) -> Runner {
        let mut window = Window::default();
        window.add(self.record.began, 0);
        Runner {
            record: self.record,
            life: self.life,
            kind: self.kind,
            window,
            highest: 0,
            shown: 0,
        }
    }
}

fn shares(line: &Line, now: u64) -> Vec<Share> {
    line.records
        .iter()
        .filter(|other| !other.waits())
        .map(|other| Share {
            asked: other.asked,
            used: if other.is_silent(now) {
                0
            } else {
                other.lowest
            },
        })
        .collect()
}

fn awaits(line: &Line, seen: u64, now: u64) -> bool {
    line.records
        .iter()
        .any(|other| !other.waits() && !other.is_silent(now) && other.written <= seen)
}

#[derive(Debug)]
pub(crate) struct Runner {
    record: Record,
    life: File,
    kind: Kind,
    window: Window,
    highest: u64,
    shown: u64,
}

impl Runner {
    pub(crate) fn ticket(&self) -> u64 {
        self.record.ticket
    }

    pub(crate) fn life(&self) -> &File {
        &self.life
    }

    pub(crate) fn measured(&mut self, at: u64, used: u64) {
        self.window.add(at, used);
        self.highest = self.highest.max(used);
        self.record.used = used;
        self.record.lowest = self.window.lowest();
        self.record.written = at;
    }

    pub(crate) fn is_due(&self, now: u64) -> bool {
        now.saturating_sub(self.shown) >= WRITE_MS
    }

    pub(crate) fn publish(&mut self, held: &Held<'_>, world: &World<'_>) -> io::Result<()> {
        let now = world.now();
        self.shown = now;
        let peak = self.raise(held, world);
        held.write(&self.record)?;
        held.ran(now)?;
        peak
    }

    fn raise(&self, held: &Held<'_>, world: &World<'_>) -> io::Result<()> {
        if self.highest == 0 {
            return Ok(());
        }
        held.raise_peak(&self.kind, world.today(), self.highest)
    }

    pub(crate) fn finish(self, queue: &Queue, world: &World<'_>, patience: std::time::Duration) {
        let held = queue.hold(patience);
        if let Ok(held) = &held {
            let _ = self.raise(held, world);
            let _ = held.ran(world.now());
        }
        let Self { record, life, .. } = self;
        drop(life);
        if let Ok(held) = held {
            held.remove_ended(record.ticket);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    use super::*;
    use crate::capacity::rules::GB;
    use crate::clock::FakeClock;

    const SOON: Duration = Duration::from_millis(500);

    struct Fake {
        total: u64,
        available: Cell<u64>,
        scored: Cell<bool>,
    }

    impl Machine for Fake {
        fn total(&self) -> io::Result<u64> {
            Ok(self.total)
        }

        fn available(&self) -> io::Result<u64> {
            Ok(self.available.get())
        }

        fn used(&self, _: u32) -> u64 {
            0
        }

        fn can_raise(&self) -> bool {
            self.scored.get()
        }

        fn raise(&self, _: &mut Command) {}
    }

    struct Scene {
        home: tempfile::TempDir,
        queue: Queue,
        machine: Fake,
        clock: FakeClock,
        day: Cell<u64>,
    }

    struct Wall(u64);

    impl WallClock for Wall {
        fn now(&self) -> u64 {
            self.0 * DAY_MS
        }
    }

    impl Scene {
        fn new(total: u64, available: u64) -> Self {
            let home = tempfile::tempdir().unwrap();
            let clock = FakeClock::new();
            clock.advance(Duration::from_secs(1_000));
            Self {
                queue: Queue::make(home.path()).unwrap(),
                home,
                machine: Fake {
                    total,
                    available: Cell::new(available),
                    scored: Cell::new(true),
                },
                clock,
                day: Cell::new(100),
            }
        }

        fn with<T>(&self, act: impl FnOnce(&Held<'_>, &World<'_>) -> T) -> T {
            let wall = Wall(self.day.get());
            let held = self.queue.hold(SOON).unwrap();
            act(
                &held,
                &World {
                    machine: &self.machine,
                    clock: &self.clock,
                    wall: &wall,
                },
            )
        }

        fn peak(&self, name: &str, peak: u64) {
            self.with(|held, world| {
                held.raise_peak(&request(name, Place::Other, 0).kind, world.today(), peak)
                    .unwrap();
            });
        }

        fn join(&self, name: &str, place: Place, since: u64) -> Waiter {
            self.with(|held, world| {
                Waiter::join(held, &request(name, place, since), world).unwrap()
            })
        }

        fn step(&self, waiter: &mut Waiter) -> Step {
            self.with(|held, world| waiter.step(held, world).unwrap())
        }

        fn goes(&self, waiter: &mut Waiter) -> bool {
            self.step(waiter) == Step::Go
        }

        fn run(&self, name: &str) -> Runner {
            let mut waiter = self.join(name, Place::Other, 0);
            assert!(self.goes(&mut waiter), "{name} runs");
            waiter.run()
        }

        fn write(&self, runner: &mut Runner, used: u64) {
            self.with(|held, world| {
                runner.measured(world.now(), used);
                runner.publish(held, world).unwrap();
            });
        }

        fn finish(&self, runner: Runner) {
            let world = World {
                machine: &self.machine,
                clock: &self.clock,
                wall: &Wall(self.day.get()),
            };
            runner.finish(&self.queue, &world, SOON);
        }

        fn pass(&self, ms: u64) {
            self.clock.advance(Duration::from_millis(ms));
        }

        fn folder(&self) -> std::path::PathBuf {
            Path::new(self.home.path()).join("cache/capacity/v1")
        }
    }

    fn request(name: &str, place: Place, since: u64) -> Request {
        Request {
            place,
            since,
            kind: Kind {
                project: "project-1".to_owned(),
                name: name.to_owned(),
                source: "src/lib.rs".to_owned(),
                test: false,
                code: true,
                level: "0".to_owned(),
                compiler: "rustc".to_owned(),
            },
        }
    }

    #[test]
    fn memory_let_go_and_taken_again_is_not_counted_as_free() {
        let scene = Scene::new(32 * GB, 31 * GB);
        scene.peak("a", 12 * GB);
        scene.peak("b", 12 * GB);
        let mut a = scene.run("a");
        scene.pass(5_001);
        scene.write(&mut a, 2 * GB);
        scene.machine.available.set(20 * GB);
        let mut b = scene.join("b", Place::Other, 0);
        assert!(!scene.goes(&mut b));
        scene.pass(1_000);
        scene.write(&mut a, 12 * GB);
        assert!(
            !scene.goes(&mut b),
            "b was let in on 20 GB with 10 GB to come"
        );

        for _ in 0..6 {
            scene.pass(1_000);
            scene.write(&mut a, 12 * GB);
        }
        assert!(scene.goes(&mut b), "a used 12 GB for 5 seconds");
    }

    #[test]
    fn the_lower_of_two_readings_counts_and_the_record_between_is_awaited() {
        let scene = Scene::new(40 * GB, 40 * GB);
        scene.peak("a", 10 * GB);
        scene.peak("b", 10 * GB);
        let mut a = scene.run("a");
        scene.pass(5_001);
        scene.write(&mut a, 10 * GB);
        scene.machine.available.set(13 * GB);
        let mut b = scene.join("b", Place::Other, 0);
        assert!(!scene.goes(&mut b), "nothing newer was read");
        scene.pass(200);
        scene.machine.available.set(30 * GB);
        assert!(!scene.goes(&mut b), "a has not written since");
        scene.pass(800);
        scene.write(&mut a, 10 * GB);
        assert!(!scene.goes(&mut b), "the first reading was lower");
        scene.pass(1_000);
        assert!(!scene.goes(&mut b), "a has not written since the last try");
        scene.write(&mut a, 10 * GB);
        assert!(scene.goes(&mut b));
    }

    #[test]
    fn two_that_do_not_fit_run_in_turn_and_two_that_do_run_together() {
        for (peak, together) in [(25 * GB, false), (10 * GB, true)] {
            let scene = Scene::new(40 * GB, 40 * GB);
            scene.peak("a", peak);
            scene.peak("b", peak);
            let (mut a, mut b) = (
                scene.join("a", Place::Other, 0),
                scene.join("b", Place::Other, 0),
            );
            assert!(!scene.goes(&mut b), "a is ahead");
            assert!(scene.goes(&mut a));
            let mut a = a.run();
            assert!(!scene.goes(&mut b));
            scene.pass(1_000);
            scene.write(&mut a, 0);
            assert_eq!(scene.goes(&mut b), together);
            scene.finish(a);
            if !together {
                assert!(scene.goes(&mut b));
            }
        }
    }

    #[test]
    fn the_line_goes_by_place_then_start_then_ticket_and_only_the_first_goes() {
        let scene = Scene::new(40 * GB, 40 * GB);
        scene.peak("large", 36 * GB);
        let mut line = [
            scene.join("small", Place::Other, 5),
            scene.join("small", Place::Other, 4),
            scene.join("small", Place::Other, 4),
            scene.join("small", Place::Gate, 9),
            scene.join("large", Place::Person, 9),
        ];
        let places: Vec<usize> = line
            .iter_mut()
            .map(|waiter| match scene.step(waiter) {
                Step::Wait { ahead, .. } => ahead,
                Step::Go => 0,
            })
            .collect();
        assert_eq!(places, [4, 2, 3, 1, 0]);
    }

    #[test]
    fn a_small_one_behind_a_large_one_waits_too() {
        let scene = Scene::new(40 * GB, 40 * GB);
        scene.peak("a", 20 * GB);
        scene.peak("large", 36 * GB);
        scene.peak("small", GB);
        let mut a = scene.run("a");
        let mut large = scene.join("large", Place::Other, 0);
        let mut small = scene.join("small", Place::Other, 0);
        for _ in 0..3 {
            scene.pass(1_000);
            scene.write(&mut a, 20 * GB);
            assert!(!scene.goes(&mut large));
            assert!(!scene.goes(&mut small));
        }
    }

    #[test]
    fn a_silent_waiter_is_passed_over_until_it_writes_again() {
        let scene = Scene::new(40 * GB, 40 * GB);
        let mut first = scene.join("a", Place::Person, 0);
        let mut second = scene.join("b", Place::Other, 0);
        scene.pass(4_999);
        assert!(!scene.goes(&mut second));
        assert!(!matches!(scene.step(&mut second), Step::Go));
        scene.pass(1);
        scene.machine.available.set(0);
        assert!(matches!(
            scene.step(&mut second),
            Step::Wait { ahead: 0, .. }
        ));
        scene.step(&mut first);
        assert!(matches!(
            scene.step(&mut second),
            Step::Wait { ahead: 1, .. }
        ));
    }

    #[test]
    fn a_silent_runner_is_not_awaited_and_keeps_all_it_asked_for() {
        let scene = Scene::new(40 * GB, 40 * GB);
        scene.peak("a", 10 * GB);
        scene.peak("b", 10 * GB);
        let mut a = scene.run("a");
        scene.write(&mut a, 10 * GB);
        scene.pass(5_001);
        scene.write(&mut a, 10 * GB);
        let mut b = scene.join("b", Place::Other, 0);
        scene.machine.available.set(23 * GB);
        scene.pass(5_000);
        assert!(!scene.goes(&mut b));
        assert!(!scene.goes(&mut b), "10 GB of a's is still to come");
        scene.machine.available.set(24 * GB);
        assert!(!scene.goes(&mut b));
        assert!(scene.goes(&mut b));
    }

    #[test]
    fn nothing_goes_while_a_live_record_cannot_be_read() {
        let scene = Scene::new(40 * GB, 40 * GB);
        let mut waiter = scene.join("a", Place::Person, 0);
        let (ticket, life) = scene.with(|held, _| held.join().unwrap());
        std::fs::write(scene.folder().join(format!("{ticket}.json")), "{").unwrap();
        scene.pass(BLIND_MS);
        assert!(!scene.goes(&mut waiter));
        drop(life);
        assert!(scene.goes(&mut waiter));
    }

    #[test]
    fn a_first_in_line_goes_blind_after_five_minutes_in_which_nothing_ran() {
        let scene = Scene::new(40 * GB, 0);
        let mut waiter = scene.join("a", Place::Other, 0);
        scene.pass(BLIND_MS - 1);
        assert!(!scene.goes(&mut waiter));
        scene.pass(1);
        scene.machine.scored.set(false);
        assert!(!scene.goes(&mut waiter), "its score cannot be raised");
        scene.machine.scored.set(true);
        assert!(scene.goes(&mut waiter));

        scene.finish(waiter.run());
        let mut next = scene.join("b", Place::Person, 0);
        scene.machine.scored.set(false);
        scene.pass(BLIND_MS - 1);
        assert!(!scene.goes(&mut next));
        scene.pass(1);
        assert!(scene.goes(&mut next), "a person's is never raised");
    }

    #[test]
    fn no_compile_goes_blind_until_nothing_has_run_for_five_minutes() {
        let scene = Scene::new(40 * GB, 40 * GB);
        scene.peak("b", 36 * GB);
        let mut a = scene.run("a");
        scene.machine.available.set(0);
        let mut b = scene.join("b", Place::Other, 0);
        scene.pass(BLIND_MS);
        scene.write(&mut a, GB);
        assert!(!scene.goes(&mut b), "a runs");
        scene.finish(a);
        scene.pass(BLIND_MS - 1);
        assert!(!scene.goes(&mut b), "a ran less than five minutes ago");
        scene.pass(1);
        assert!(scene.goes(&mut b));
    }

    #[test]
    fn what_it_asks_for_is_looked_up_again_before_it_goes() {
        let scene = Scene::new(40 * GB, 40 * GB);
        scene.peak("a", GB);
        let mut waiter = scene.join("a", Place::Other, 0);
        assert_eq!(waiter.asked(), GB);
        scene.peak("a", 30 * GB);
        scene.machine.available.set(20 * GB);
        assert!(!scene.goes(&mut waiter));
        assert_eq!(waiter.asked(), 30 * GB);
    }

    #[test]
    fn a_compile_killed_as_it_grows_leaves_its_peak_and_small_ones_do_not_lower_it() {
        let scene = Scene::new(40 * GB, 40 * GB);
        scene.peak("a", 2 * GB);
        let mut a = scene.run("a");
        scene.write(&mut a, 9 * GB);
        drop(a);
        for _ in 0..5 {
            let mut small = scene.run("a");
            scene.write(&mut small, GB);
            scene.finish(small);
        }
        assert_eq!(scene.join("a", Place::Other, 0).asked(), 9 * GB);
        scene.day.set(107);
        assert_eq!(scene.join("a", Place::Other, 0).asked(), 20 * GB);
    }

    #[test]
    fn a_compile_shorter_than_a_second_leaves_its_peak_as_it_ends() {
        let scene = Scene::new(40 * GB, 40 * GB);
        let mut a = scene.run("a");
        a.measured(1_000_100, 3 * GB);
        scene.finish(a);
        assert_eq!(scene.join("a", Place::Other, 0).asked(), 3 * GB);
    }

    mod property {
        use super::*;

        struct Random(u64);

        impl Random {
            fn below(&mut self, limit: u64) -> u64 {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                self.0 % limit
            }
        }

        #[test]
        fn what_all_that_run_asked_for_is_never_more_than_the_offer() {
            let (mut went, mut most) = (0, 0);
            for seed in 1..=60 {
                let mut random = Random(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
                let total = (2 + random.below(62)) * GB;
                let scene = Scene::new(total, total);
                let (mut waiting, mut running) = (Vec::<Waiter>::new(), Vec::<Runner>::new());
                for _ in 0..80 {
                    let place = [Place::Person, Place::Gate, Place::Other]
                        [usize::try_from(random.below(3)).unwrap()];
                    match random.below(8) {
                        0 | 1 => {
                            let name = random.below(6).to_string();
                            waiting.push(scene.join(&name, place, random.below(3)));
                        }
                        2 => scene.machine.available.set(random.below(total + 1)),
                        3 => scene.pass(
                            [100, 1_000, 5_000, BLIND_MS]
                                [usize::try_from(random.below(4)).unwrap()],
                        ),
                        4 if !running.is_empty() => {
                            let at = random.below(running.len() as u64);
                            drop(running.swap_remove(usize::try_from(at).unwrap()));
                        }
                        5 => {
                            for runner in &mut running {
                                if random.below(4) > 0 {
                                    scene.write(runner, random.below(total * 2));
                                }
                            }
                        }
                        _ => {
                            let mut still = Vec::new();
                            for mut waiter in waiting {
                                if scene.goes(&mut waiter) {
                                    went += 1;
                                    running.push(waiter.run());
                                } else {
                                    still.push(waiter);
                                }
                            }
                            waiting = still;
                        }
                    }
                    let asked: u64 = running.iter().map(|runner| runner.record.asked).sum();
                    assert!(
                        asked <= rules::offer(total),
                        "seed {seed}: {asked} of {total}"
                    );
                    most = most.max(running.len());
                }
            }
            assert!(went > 100 && most > 1, "{went} went, {most} at once");
        }
    }
}
