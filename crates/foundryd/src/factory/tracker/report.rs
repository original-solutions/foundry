pub const PROMISES: [&str; 7] = [
    "Ready is a person's",
    "Ready is for one text and one person",
    "A claim is one step",
    "A claim uses up its Ready",
    "A write names its claim and the assigned person",
    "`instructs` is true only for a person's comment",
    "A call can be repeated",
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Seen {
    held: Vec<String>,
    broken: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    promises: [Seen; 7],
    unchecked: Vec<String>,
    stopped: Option<String>,
    left: Vec<String>,
}

impl Report {
    pub(super) fn saw(&mut self, promise: usize, held: bool, good: &str, bad: impl Into<String>) {
        let Some(seen) = promise
            .checked_sub(1)
            .and_then(|index| self.promises.get_mut(index))
        else {
            return;
        };
        let (list, what) = if held {
            (&mut seen.held, good.to_owned())
        } else {
            (&mut seen.broken, bad.into())
        };
        if !list.contains(&what) {
            list.push(what);
        }
    }

    pub(super) fn skip(&mut self, what: String) {
        self.unchecked.push(what);
    }

    pub(super) fn stop(&mut self, why: String) {
        self.stopped = Some(why);
    }

    pub(super) fn leave(&mut self, what: String) {
        self.left.push(what);
    }

    pub fn failed(&self) -> Vec<usize> {
        let unfinished = self.stopped.is_some();
        (1..=self.promises.len())
            .zip(&self.promises)
            .filter(|(_, seen)| unfinished || !seen.broken.is_empty() || seen.held.is_empty())
            .map(|(promise, _)| promise)
            .collect()
    }

    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    pub fn left(&self) -> &[String] {
        &self.left
    }

    pub fn passed(&self) -> bool {
        self.failed().is_empty() && self.left.is_empty()
    }

    pub fn lines(&self) -> Vec<String> {
        let failed = self.failed();
        let mut lines: Vec<String> = (1..=self.promises.len())
            .zip(PROMISES.iter().zip(&self.promises))
            .map(|(promise, (name, seen))| {
                let verdict = if failed.contains(&promise) {
                    "FAIL"
                } else {
                    "PASS"
                };
                let what = if !seen.broken.is_empty() {
                    seen.broken.join("; ")
                } else if self.stopped.is_some() || seen.held.is_empty() {
                    "the check stopped before it had seen all of this".to_owned()
                } else {
                    seen.held.join("; ")
                };
                format!("{verdict}  {promise}. {name}: {what}")
            })
            .collect();
        lines.extend(
            self.unchecked
                .iter()
                .map(|what| format!("Not checked: {what}")),
        );
        if let Some(why) = &self.stopped {
            lines.push(format!("The check stopped: {why}"));
        }
        lines.extend(self.left.iter().map(|what| format!("Left behind: {what}")));
        lines
    }
}
