//! The factory block of a project's `.dw/config.yml`.

use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

use foundry_proto::settings::CouncilGate;
use serde_yaml_ng::{Mapping, Value};

use super::github::{CodeHost, TrackerError};

/// Where the coordinator reads a project's config, on the default branch.
pub const PATH: &str = ".dw/config.yml";

const DEFAULT_MINUTES: u64 = 180;
const DEFAULT_CHECKS_MINUTES: u64 = 30;
const DEFAULT_INTERRUPTION_RESUMES: u64 = 2;
const DEFAULT_REVIEW_ROUNDS: u64 = 10;
const DEFAULT_STUCK_ROUNDS: u64 = 0;
const DEFAULT_STUCK_WINDOW_HOURS: u64 = 24;

/// One problem found in the config: the file, the field it is about (none for a whole-file
/// problem) and what is wrong with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub file: String,
    pub field: Option<String>,
    pub message: String,
}

impl fmt::Display for ConfigError {
    /// `<file>: <field>: <message>`, or `<file>: <message>` with no field.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.field {
            Some(field) => write!(f, "{}: {}: {}", self.file, field, self.message),
            None => write!(f, "{}: {}", self.file, self.message),
        }
    }
}

/// Every problem found in one file, collected in one pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigErrors {
    pub file: String,
    pub errors: Vec<ConfigError>,
}

impl fmt::Display for ConfigErrors {
    /// Each error on its own line.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, error) in self.errors.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{error}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigErrors {}

/// The time and retry limits of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    pub minutes: u64,
    pub gate_retries: u64,
    pub checks_minutes: u64,
    pub interruption_resumes: u64,
    pub review_rounds: u64,
    pub stuck_rounds: u64,
    pub stuck_window_hours: u64,
}

pub type SetLimits = BTreeSet<&'static str>;

impl Limits {
    pub fn each(&self) -> [(&'static str, u64); 7] {
        let Limits {
            minutes,
            gate_retries,
            checks_minutes,
            interruption_resumes,
            review_rounds,
            stuck_rounds,
            stuck_window_hours,
        } = *self;
        [
            ("minutes", minutes),
            ("gate_retries", gate_retries),
            ("checks_minutes", checks_minutes),
            ("interruption_resumes", interruption_resumes),
            ("review_rounds", review_rounds),
            ("stuck_rounds", stuck_rounds),
            ("stuck_window_hours", stuck_window_hours),
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ReviewMode"))]
pub enum Review {
    Off,
    ReviewGate,
    Council,
    Shadow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Autonomy {
    Pr,
    Merge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeConfig {
    pub max_lines: u64,
    pub protected: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeNote {
    pub field: String,
    pub reason: String,
}

impl fmt::Display for MergeNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {}; the factory will not merge.",
            self.field, self.reason
        )
    }
}

const DEFAULT_MERGE_MAX_LINES: u64 = 400;

fn merge_note(field: &str, reason: &str) -> MergeNote {
    MergeNote {
        field: field.to_string(),
        reason: reason.to_string(),
    }
}

fn protected_prefix(item: &str) -> Result<String, &'static str> {
    if item.is_empty() {
        return Err("is empty");
    }
    if item.starts_with('/') {
        return Err("starts with /");
    }
    let kept = item.strip_suffix('/').unwrap_or(item);
    let mut segments = kept.split('/');
    if segments
        .clone()
        .any(|segment| segment == "." || segment == "..")
    {
        return Err("has a . or .. segment");
    }
    if segments.any(str::is_empty) {
        return Err("has an empty segment");
    }
    Ok(kept.to_string())
}

fn read_merge(value: &Value) -> (MergeConfig, Vec<MergeNote>) {
    let mut config = MergeConfig {
        max_lines: DEFAULT_MERGE_MAX_LINES,
        protected: Vec::new(),
    };
    let mut notes = Vec::new();
    let Some(block) = value.as_mapping() else {
        notes.push(merge_note("factory.merge", "must be a mapping"));
        return (config, notes);
    };
    if let Some(found) = get(block, "max_lines") {
        match found.as_u64().filter(|lines| *lines >= 1) {
            Some(lines) => config.max_lines = lines,
            None => notes.push(merge_note(
                "factory.merge.max_lines",
                "must be an integer of at least 1",
            )),
        }
    }
    if let Some(found) = get(block, "protected") {
        match found.as_sequence() {
            None => notes.push(merge_note(
                "factory.merge.protected",
                "must be a list of strings",
            )),
            Some(items) => {
                for (i, item) in items.iter().enumerate() {
                    let field = format!("factory.merge.protected[{i}]");
                    match item.as_str() {
                        None => notes.push(merge_note(&field, "must be a string")),
                        Some(text) => match protected_prefix(text) {
                            Ok(prefix) => config.protected.push(prefix),
                            Err(reason) => notes.push(merge_note(&field, reason)),
                        },
                    }
                }
            }
        }
    }
    (config, notes)
}

/// The `factory` block of a project's `.dw/config.yml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectConfig {
    pub instructors: Vec<String>,
    pub base: String,
    pub provision: Vec<String>,
    pub gate: Vec<String>,
    pub required_checks: Vec<String>,
    /// `factory.gate_in_ci`: false when absent, and `true` needs a non-empty `required_checks`.
    /// With it, an attempt on a pull request into the default branch that changes nothing under
    /// `.github/` (so not the workflows CI runs) is gated on its Actions checks alone, with no
    /// gate workspace (`runs::gating`, `docs/specs/ci-gate.md`).
    pub gate_in_ci: bool,
    pub review_gate: bool,
    pub review: Review,
    pub review_set: bool,
    pub autonomy: Autonomy,
    pub autonomy_asked: Autonomy,
    pub merge: MergeConfig,
    pub merge_notes: Vec<MergeNote>,
    pub arbiter_set: bool,
    pub limits: Limits,
    /// Whether `factory.owner` is set. The value is not kept.
    pub owner_set: bool,
}

impl ProjectConfig {
    pub fn follows_the_gate(&self) -> bool {
        self.review_gate && !self.review_set
    }

    pub fn review_that_asks(&self) -> Review {
        if self.follows_the_gate() {
            Review::ReviewGate
        } else {
            self.review
        }
    }

    pub fn with_gate(self, gate: CouncilGate) -> Self {
        if !self.follows_the_gate() {
            return self;
        }
        let review = match gate {
            CouncilGate::Off => Review::ReviewGate,
            CouncilGate::Advises => Review::Shadow,
            CouncilGate::Decides => Review::Council,
        };
        Self { review, ..self }
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn get<'a>(parent: &'a Mapping, key: &str) -> Option<&'a Value> {
    parent.get(Value::String(key.to_string()))
}

/// Collects every problem of one file. `None` stands for "no value": an absent key or a parent
/// that was already reported.
#[derive(Default)]
struct Checker {
    errors: Vec<ConfigError>,
    set_limits: SetLimits,
}

impl Checker {
    fn err(&mut self, field: &str, message: &str) {
        self.errors.push(ConfigError {
            file: PATH.to_string(),
            field: (!field.is_empty()).then(|| field.to_string()),
            message: message.to_string(),
        });
    }

    fn child<'a>(
        &mut self,
        parent: Option<&'a Mapping>,
        path: &str,
        key: &str,
    ) -> Option<&'a Value> {
        let parent = parent?;
        let found = get(parent, key);
        if found.is_none() {
            self.err(&join(path, key), "is missing");
        }
        found
    }

    fn mapping<'a>(&mut self, value: Option<&'a Value>, path: &str) -> Option<&'a Mapping> {
        let value = value?;
        match value.as_mapping() {
            Some(m) => Some(m),
            None => {
                self.err(path, "must be a mapping");
                None
            }
        }
    }

    fn non_empty_string(&mut self, value: Option<&Value>, path: &str) -> Option<String> {
        let value = value?;
        match value.as_str() {
            None => {
                self.err(path, "must be a string");
                None
            }
            Some("") => {
                self.err(path, "must not be empty");
                None
            }
            Some(s) => Some(s.to_string()),
        }
    }

    /// An integer at or above `min`. A float, even a whole one, is not an integer.
    fn uint(&mut self, value: Option<&Value>, path: &str, min: u64) -> Option<u64> {
        let value = value?;
        match value {
            Value::Number(n) => match n.as_u64() {
                Some(v) if v >= min => Some(v),
                _ => {
                    self.err(path, &format!("must be an integer of at least {min}"));
                    None
                }
            },
            _ => {
                self.err(path, "must be an integer");
                None
            }
        }
    }

    /// Like `uint` for `key` under `parent`, but an absent key takes `fallback`.
    fn optional_uint(
        &mut self,
        parent: Option<&Mapping>,
        path: &str,
        key: &str,
        fallback: u64,
        min: u64,
    ) -> Option<u64> {
        let parent = parent?;
        match get(parent, key) {
            None => Some(fallback),
            found => self.uint(found, &join(path, key), min),
        }
    }

    fn optional_bool(&mut self, parent: Option<&Mapping>, path: &str, key: &str) -> Option<bool> {
        match get(parent?, key) {
            None => Some(false),
            Some(Value::Bool(flag)) => Some(*flag),
            Some(_) => {
                self.err(&join(path, key), "must be true or false");
                None
            }
        }
    }

    fn string_list(
        &mut self,
        value: Option<&Value>,
        path: &str,
        allow_empty: bool,
    ) -> Option<Vec<String>> {
        let value = value?;
        let Some(items) = value.as_sequence() else {
            self.err(path, "must be a list of strings");
            return None;
        };
        if items.is_empty() && !allow_empty {
            self.err(path, "must not be empty");
            return None;
        }
        let before = self.errors.len();
        let out: Vec<String> = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| self.non_empty_string(Some(item), &format!("{path}[{i}]")))
            .collect();
        (self.errors.len() == before).then_some(out)
    }

    fn autonomy(&mut self, value: Option<&Value>, path: &str) -> Option<Autonomy> {
        let value = value?;
        match value.as_str() {
            Some("pr") => Some(Autonomy::Pr),
            Some("merge") => Some(Autonomy::Merge),
            Some(other) => {
                self.err(
                    path,
                    &format!("unsupported value `{other}`; it must be `pr` or `merge`"),
                );
                None
            }
            None => {
                self.err(path, "must be a string, `pr` or `merge`");
                None
            }
        }
    }

    fn review(
        &mut self,
        factory: Option<&Mapping>,
        path: &str,
        review_gate: Option<bool>,
    ) -> Option<Review> {
        let factory = factory?;
        let Some(value) = get(factory, "review") else {
            return review_gate.map(|on| if on { Review::ReviewGate } else { Review::Off });
        };
        let field = join(path, "review");
        match value.as_str() {
            Some("off") => Some(Review::Off),
            Some("review-gate") => Some(Review::ReviewGate),
            Some("council") => Some(Review::Council),
            Some("shadow") => Some(Review::Shadow),
            Some(other) => {
                self.err(
                    &field,
                    &format!(
                        "unsupported value `{other}`; it must be `off`, `review-gate`, `council` or `shadow`"
                    ),
                );
                None
            }
            None => {
                self.err(
                    &field,
                    "must be a string: `off`, `review-gate`, `council` or `shadow`",
                );
                None
            }
        }
    }

    fn limit(
        &mut self,
        limits: Option<&Mapping>,
        path: &str,
        key: &'static str,
        fallback: Option<u64>,
        min: u64,
    ) -> Option<u64> {
        if limits.is_some_and(|map| get(map, key).is_some()) {
            self.set_limits.insert(key);
        }
        match fallback {
            Some(fallback) => self.optional_uint(limits, path, key, fallback, min),
            None => {
                let found = self.child(limits, path, key);
                self.uint(found, &join(path, key), min)
            }
        }
    }

    fn limits(&mut self, limits: Option<&Mapping>, path: &str) -> Option<Limits> {
        let read = |checker: &mut Self, key, fallback, min| {
            checker.limit(limits, path, key, fallback, min)
        };
        let minutes = read(self, "minutes", Some(DEFAULT_MINUTES), 1);
        let gate_retries = read(self, "gate_retries", None, 0);
        let checks_minutes = read(self, "checks_minutes", Some(DEFAULT_CHECKS_MINUTES), 1);
        let interruption_resumes = read(
            self,
            "interruption_resumes",
            Some(DEFAULT_INTERRUPTION_RESUMES),
            0,
        );
        let review_rounds = read(self, "review_rounds", Some(DEFAULT_REVIEW_ROUNDS), 1);
        let stuck_rounds = read(self, "stuck_rounds", Some(DEFAULT_STUCK_ROUNDS), 0);
        let stuck_window_hours = read(
            self,
            "stuck_window_hours",
            Some(DEFAULT_STUCK_WINDOW_HOURS),
            1,
        );
        Some(Limits {
            minutes: minutes?,
            gate_retries: gate_retries?,
            checks_minutes: checks_minutes?,
            interruption_resumes: interruption_resumes?,
            review_rounds: review_rounds?,
            stuck_rounds: stuck_rounds?,
            stuck_window_hours: stuck_window_hours?,
        })
    }

    fn project(&mut self, root: &Mapping) -> Option<ProjectConfig> {
        let found = self.child(Some(root), "", "factory");
        let factory = self.mapping(found, "factory");

        let found = self.child(factory, "factory", "instructors");
        let instructors = self.string_list(found, "factory.instructors", false);
        let found = self.child(factory, "factory", "base");
        let base = self.non_empty_string(found, "factory.base");
        let found = self.child(factory, "factory", "provision");
        let provision = self.string_list(found, "factory.provision", true);
        let found = self.child(factory, "factory", "gate");
        let gate = self.string_list(found, "factory.gate", false);

        let required_checks = match factory {
            None => None,
            Some(f) => match get(f, "required_checks") {
                None => Some(Vec::new()),
                found => self.string_list(found, "factory.required_checks", true),
            },
        };

        let gate_in_ci = self.optional_bool(factory, "factory", "gate_in_ci");
        if gate_in_ci == Some(true) && required_checks.as_ref().is_some_and(Vec::is_empty) {
            self.err(
                "factory.gate_in_ci",
                "needs a non-empty `factory.required_checks`",
            );
        }

        let review_gate = self.optional_bool(factory, "factory", "review_gate");
        let review = self.review(factory, "factory", review_gate);
        let review_set = factory.is_some_and(|f| get(f, "review").is_some());
        let arbiter_set = factory.map(|f| get(f, "arbiter").is_some());

        let found = self.child(factory, "factory", "limits");
        let limits_map = self.mapping(found, "factory.limits");
        let limits = self.limits(limits_map, "factory.limits");

        let found = self.child(factory, "factory", "autonomy");
        let autonomy = self.autonomy(found, "factory.autonomy");

        let (merge, block_notes) = match factory.and_then(|f| get(f, "merge")) {
            Some(value) => read_merge(value),
            None => read_merge(&Value::Mapping(Mapping::new())),
        };

        let owner_set = match factory {
            None => None,
            Some(f) => match get(f, "owner") {
                None => Some(false),
                found => self.non_empty_string(found, "factory.owner").map(|_| true),
            },
        };

        review_gate?;
        let requested = autonomy?;
        let review = review?;
        let mut merge_notes = Vec::new();
        if requested == Autonomy::Merge && review != Review::Council {
            merge_notes.push(merge_note(
                "factory.autonomy",
                "merge needs factory.review: council",
            ));
        }
        let autonomy = if requested == Autonomy::Merge
            && review == Review::Council
            && block_notes.is_empty()
        {
            Autonomy::Merge
        } else {
            Autonomy::Pr
        };
        merge_notes.extend(block_notes);
        Some(ProjectConfig {
            instructors: instructors?,
            base: base?,
            provision: provision?,
            gate: gate?,
            required_checks: required_checks?,
            gate_in_ci: gate_in_ci?,
            review_gate: review != Review::Off,
            review,
            review_set,
            autonomy,
            autonomy_asked: requested,
            merge,
            merge_notes,
            arbiter_set: arbiter_set?,
            limits: limits?,
            owner_set: owner_set?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectorRefusal {
    NoneNamed,
    Bot,
    FactoryLogin(String),
    Instructor(String),
}

impl fmt::Display for DirectorRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DirectorRefusal::NoneNamed => f.write_str("the project names no Director login"),
            DirectorRefusal::Bot => f.write_str(
                "the Director login ends in [bot], and a GitHub App acts under its own installation, not a login",
            ),
            DirectorRefusal::FactoryLogin(login) => write!(
                f,
                "the Director login is `{login}`, one of the project's GitHub logins, so its rulings would read as the factory's own"
            ),
            DirectorRefusal::Instructor(login) => write!(
                f,
                "the Director login is `{login}`, an instructor in {PATH}, so its rulings would read as a person's"
            ),
        }
    }
}

pub fn director_refusal(
    director: &str,
    logins: &[String],
    instructors: &[String],
) -> Option<DirectorRefusal> {
    if director.is_empty() {
        return Some(DirectorRefusal::NoneNamed);
    }
    if director.to_ascii_lowercase().ends_with("[bot]") {
        return Some(DirectorRefusal::Bot);
    }
    if let Some(login) = logins
        .iter()
        .find(|login| login.eq_ignore_ascii_case(director))
    {
        return Some(DirectorRefusal::FactoryLogin(login.clone()));
    }
    instructors
        .iter()
        .find(|login| login.eq_ignore_ascii_case(director))
        .map(|login| DirectorRefusal::Instructor(login.clone()))
}

fn fail(errors: Vec<ConfigError>) -> ConfigErrors {
    ConfigErrors {
        file: PATH.to_string(),
        errors,
    }
}

/// The project's config at commit `head` of `branch`, read as the factory's pass reads it.
/// `Ok(Err(why))` is a file that is missing or does not load; `Err` is a tracker error.
pub fn read_at<G: CodeHost + ?Sized>(
    tracker: &G,
    repo: &str,
    branch: &str,
    head: &str,
) -> Result<Result<ProjectConfig, String>, TrackerError> {
    Ok(read_for_pass(tracker, repo, branch, head)?.map_err(|unread| unread.why))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unread {
    pub why: String,
    pub missing: bool,
}

pub fn read_for_pass<G: CodeHost + ?Sized>(
    tracker: &G,
    repo: &str,
    branch: &str,
    head: &str,
) -> Result<Result<ProjectConfig, Unread>, TrackerError> {
    match tracker.file_at(repo, PATH, head) {
        Ok(text) => Ok(parse(&text).map_err(|errors| Unread {
            why: format!("the {PATH} on {branch} does not load: {errors}"),
            missing: has_no_factory_key(&text),
        })),
        Err(TrackerError::NotFound { .. }) => Ok(Err(Unread {
            why: format!("the {PATH} on {branch} is missing"),
            missing: true,
        })),
        Err(error) => Err(error),
    }
}

fn has_no_factory_key(text: &str) -> bool {
    serde_yaml_ng::from_str::<Value>(text).is_ok_and(|config| config.get("factory").is_none())
}

/// The instructors in `repo`'s config at the tip of its default branch, the config the
/// factory's pass reads ([`read_at`]). `Ok(Err(why))` is a file that is missing or does not
/// load; `Err` is a tracker error.
pub fn instructors<G: CodeHost + ?Sized>(
    tracker: &G,
    repo: &str,
) -> Result<Result<Vec<String>, String>, TrackerError> {
    Ok(read_default(tracker, repo)?.map(|config| config.instructors))
}

pub fn read_default<G: CodeHost + ?Sized>(
    tracker: &G,
    repo: &str,
) -> Result<Result<ProjectConfig, String>, TrackerError> {
    let branch = tracker.default_branch(repo)?;
    let head = tracker.branch_tip(repo, &branch)?;
    read_at(tracker, repo, &branch, &head)
}

/// Parse the text of a project's `.dw/config.yml`, reporting every problem found in one pass.
/// Keys the factory does not read are ignored. `factory.owner`, when present, must be a non-empty
/// string; its value is dropped and it only sets `owner_set`.
pub fn parse(yaml: &str) -> Result<ProjectConfig, ConfigErrors> {
    parse_with_set_limits(yaml).map(|(config, _)| config)
}

pub fn parse_with_set_limits(yaml: &str) -> Result<(ProjectConfig, SetLimits), ConfigErrors> {
    let mut c = Checker::default();
    let value = match serde_yaml_ng::from_str::<Value>(yaml) {
        Ok(value) => value,
        Err(cause) => {
            c.err("", &format!("not valid YAML: {cause}"));
            return Err(fail(c.errors));
        }
    };
    let Some(root) = value.as_mapping() else {
        c.err("", "top level must be a mapping");
        return Err(fail(c.errors));
    };
    match c.project(root) {
        Some(config) if c.errors.is_empty() => Ok((config, c.set_limits)),
        _ => Err(fail(c.errors)),
    }
}

pub const QUEUE_BUILD_BRANCHES: [&str; 4] = [
    "foundry-queue-build/1-1",
    "foundry-queue-build/1-1-tip",
    "foundry-queue-build/2048-17",
    "foundry-queue-build/2048-17-tip",
];

pub fn push_runs_on(workflow: &Value, branch: &str) -> bool {
    let Some(root) = workflow.as_mapping() else {
        return false;
    };
    let on = root
        .get(Value::String("on".to_string()))
        .or_else(|| root.get(Value::Bool(true)));
    match on {
        Some(Value::String(event)) => event == "push",
        Some(Value::Sequence(events)) => events.iter().any(|event| event.as_str() == Some("push")),
        Some(Value::Mapping(events)) => match events.get("push") {
            Some(Value::Null) => true,
            Some(Value::Mapping(filters)) => filters_let_in(filters, branch),
            _ => false,
        },
        _ => false,
    }
}

fn patterns(value: &Value) -> Vec<&str> {
    match value {
        Value::String(one) => vec![one.as_str()],
        Value::Sequence(many) => many.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

fn filters_let_in(filters: &Mapping, branch: &str) -> bool {
    if let Some(branches) = filters.get("branches") {
        let mut runs = false;
        for pattern in patterns(branches) {
            match pattern.strip_prefix('!') {
                Some(negated) if glob_matches(negated, branch) => runs = false,
                None if glob_matches(pattern, branch) => runs = true,
                _ => {}
            }
        }
        return runs;
    }
    if let Some(ignored) = filters.get("branches-ignore") {
        return !patterns(ignored)
            .into_iter()
            .any(|pattern| glob_matches(pattern, branch));
    }
    !filters.contains_key("tags") && !filters.contains_key("tags-ignore")
}

#[derive(Clone)]
enum Atom {
    Char(char),
    Class(Vec<(char, char)>),
}

impl Atom {
    fn matches(&self, c: char) -> bool {
        match self {
            Atom::Char(want) => *want == c,
            Atom::Class(ranges) => ranges.iter().any(|(low, high)| (*low..=*high).contains(&c)),
        }
    }
}

enum Piece {
    Star,
    DoubleStar,
    One(Atom),
    Optional(Atom),
    Many(Atom),
}

fn class(chars: &[char]) -> Option<(Atom, usize)> {
    let close = chars.iter().skip(1).position(|c| *c == ']')? + 1;
    let inner = &chars[1..close];
    if inner.is_empty() {
        return None;
    }
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < inner.len() {
        if i + 2 < inner.len() && inner[i + 1] == '-' {
            ranges.push((inner[i], inner[i + 2]));
            i += 3;
        } else {
            ranges.push((inner[i], inner[i]));
            i += 1;
        }
    }
    Some((Atom::Class(ranges), close + 1))
}

fn pieces(pattern: &str) -> Vec<Piece> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out: Vec<Piece> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' if chars.get(i + 1) == Some(&'*') => {
                out.push(Piece::DoubleStar);
                i += 2;
            }
            '*' => {
                out.push(Piece::Star);
                i += 1;
            }
            '?' | '+' => {
                let quantified = match out.pop() {
                    Some(Piece::One(atom)) if c == '?' => Piece::Optional(atom),
                    Some(Piece::One(atom)) => Piece::Many(atom),
                    other => {
                        out.extend(other);
                        Piece::One(Atom::Char(c))
                    }
                };
                out.push(quantified);
                i += 1;
            }
            '\\' if i + 1 < chars.len() => {
                out.push(Piece::One(Atom::Char(chars[i + 1])));
                i += 2;
            }
            '[' => match class(&chars[i..]) {
                Some((atom, len)) => {
                    out.push(Piece::One(atom));
                    i += len;
                }
                None => {
                    out.push(Piece::One(Atom::Char('[')));
                    i += 1;
                }
            },
            _ => {
                out.push(Piece::One(Atom::Char(c)));
                i += 1;
            }
        }
    }
    out
}

fn pieces_match(pieces: &[Piece], text: &[char]) -> bool {
    let Some((first, rest)) = pieces.split_first() else {
        return text.is_empty();
    };
    match first {
        Piece::DoubleStar => (0..=text.len()).any(|n| pieces_match(rest, &text[n..])),
        Piece::Star => {
            let run = text.iter().take_while(|c| **c != '/').count();
            (0..=run).any(|n| pieces_match(rest, &text[n..]))
        }
        Piece::One(atom) => {
            text.first().is_some_and(|c| atom.matches(*c)) && pieces_match(rest, &text[1..])
        }
        Piece::Optional(atom) => {
            (text.first().is_some_and(|c| atom.matches(*c)) && pieces_match(rest, &text[1..]))
                || pieces_match(rest, text)
        }
        Piece::Many(atom) => {
            let run = text.iter().take_while(|c| atom.matches(**c)).count();
            (1..=run).any(|n| pieces_match(rest, &text[n..]))
        }
    }
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    pieces_match(&pieces(pattern), &text)
}

pub fn workflows_on_queue_build(config: &Path) -> Vec<String> {
    let Ok(config) = config.canonicalize() else {
        return Vec::new();
    };
    let Some(repo) = config
        .ancestors()
        .skip(1)
        .find(|dir| dir.join(".git").symlink_metadata().is_ok())
    else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(repo.join(".github/workflows")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".yml") || name.ends_with(".yaml"))
        .collect();
    names.sort();
    names
        .into_iter()
        .filter(|name| {
            std::fs::read_to_string(repo.join(".github/workflows").join(name))
                .ok()
                .and_then(|text| serde_yaml_ng::from_str::<Value>(&text).ok())
                .is_some_and(|workflow| {
                    QUEUE_BUILD_BRANCHES
                        .iter()
                        .any(|branch| push_runs_on(&workflow, branch))
                })
        })
        .map(|name| format!(".github/workflows/{name}"))
        .collect()
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;

    /// `read_at` of a fake GitHub whose config read answers `answer`.
    fn read_at_answering(
        answer: crate::factory::github::Answer,
    ) -> Result<Result<ProjectConfig, String>, TrackerError> {
        let fake = crate::factory::github::FakeTracker::answering([answer]);
        let read = read_at(
            &fake,
            "o/r",
            "main",
            "0123456789abcdef0123456789abcdef01234567",
        );
        assert_eq!(fake.calls().len(), 1);
        read
    }

    fn crate_dir() -> &'static std::path::Path {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
    }

    fn rs_files_with(
        dir: &std::path::Path,
        matches: impl Fn(&str) -> bool + Copy,
    ) -> Vec<std::path::PathBuf> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files.extend(rs_files_with(&path, matches));
            } else if path.extension().is_some_and(|e| e == "rs")
                && matches(&std::fs::read_to_string(&path).unwrap())
            {
                files.push(path);
            }
        }
        files
    }

    fn src_modules_with(matches: impl Fn(&str) -> bool + Copy) -> BTreeSet<String> {
        let src = crate_dir().join("src");
        rs_files_with(&src, matches)
            .iter()
            .map(|path| {
                let top = path.strip_prefix(&src).unwrap().iter().next().unwrap();
                let top = top.to_str().unwrap();
                top.strip_suffix(".rs").unwrap_or(top).to_string()
            })
            .collect()
    }

    mod the_director {
        use super::*;

        const DIRECTOR: &str = "Foundry-Director";

        fn list(items: &[&str]) -> Vec<String> {
            items.iter().map(|item| (*item).to_owned()).collect()
        }

        fn refusal(director: &str) -> Option<DirectorRefusal> {
            director_refusal(
                director,
                &list(&["Softfac-Bot", "tomkaczocha-factory"]),
                &list(&["TomKaczocha", "rawphp"]),
            )
        }

        #[test]
        fn a_login_that_is_none_of_the_others_may_act() {
            assert_eq!(refusal(DIRECTOR), None);
            assert_eq!(refusal("softfac"), None);
            assert_eq!(refusal("rawphp2"), None);
        }

        #[test]
        fn no_login_named_is_refused() {
            assert_eq!(refusal(""), Some(DirectorRefusal::NoneNamed));
        }

        #[test]
        fn a_bot_login_is_refused_in_any_case() {
            assert_eq!(refusal("foundry-app[bot]"), Some(DirectorRefusal::Bot));
            assert_eq!(refusal("Foundry-App[BOT]"), Some(DirectorRefusal::Bot));
        }

        #[test]
        fn a_factory_login_is_refused_in_any_case_naming_it() {
            assert_eq!(
                refusal("SOFTFAC-BOT"),
                Some(DirectorRefusal::FactoryLogin("Softfac-Bot".to_owned()))
            );
            assert_eq!(
                refusal("TomKaczocha-Factory"),
                Some(DirectorRefusal::FactoryLogin(
                    "tomkaczocha-factory".to_owned()
                ))
            );
        }

        #[test]
        fn a_login_once_stored_as_the_arbiter_may_act_as_the_director() {
            assert_eq!(refusal("Foundry-Arbiter"), None);
        }

        #[test]
        fn an_instructor_is_refused_in_any_case_naming_them() {
            assert_eq!(
                refusal("tomkaczocha"),
                Some(DirectorRefusal::Instructor("TomKaczocha".to_owned()))
            );
            assert_eq!(
                refusal("RAWPHP"),
                Some(DirectorRefusal::Instructor("rawphp".to_owned()))
            );
        }

        #[test]
        fn each_reason_says_why_in_a_sentence_naming_the_login_it_matched() {
            let factory = DirectorRefusal::FactoryLogin("Softfac-Bot".to_owned()).to_string();
            assert!(factory.contains("Softfac-Bot"), "{factory}");
            let instructor = DirectorRefusal::Instructor("rawphp".to_owned()).to_string();
            assert!(instructor.contains("rawphp"), "{instructor}");
            assert!(instructor.contains(PATH), "{instructor}");
            for reason in [DirectorRefusal::NoneNamed, DirectorRefusal::Bot] {
                assert!(!reason.to_string().is_empty(), "{reason:?}");
            }
        }

        #[test]
        fn a_failing_director_login_does_not_stop_a_config_loading() {
            let yaml = "factory:\n  instructors: [foundry-director]\n  base: main\n  provision: []\n  gate: [cargo test]\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";
            let config = parse(yaml).expect("the config loads");
            assert_eq!(
                director_refusal("foundry-director", &[], &config.instructors),
                Some(DirectorRefusal::Instructor("foundry-director".to_owned()))
            );
        }
    }

    #[test]
    fn read_at_says_a_missing_config_is_missing_and_gives_any_other_failure_as_an_error() {
        use crate::factory::github::Answer;
        let missing = read_at_answering(Answer::fail(1, "HTTP 404: Not Found\n")).unwrap();
        assert_eq!(
            missing.unwrap_err(),
            "the .dw/config.yml on main is missing"
        );
        let refused = read_at_answering(Answer::fail(1, "HTTP 500: Server Error\n"));
        assert!(refused.is_err(), "{refused:?}");
    }

    const PROJECT: &str = "
tracker:
  backend: do-work-io
factory:
  instructors: [tomkaczocha]
  base: main
  provision: [cargo fetch]
  gate:
    - cargo fmt --check
    - cargo test
  limits: { minutes: 90, gate_retries: 2 }
  autonomy: pr
";

    fn is_index(part: &str) -> bool {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
    }

    fn step<'a>(cur: &'a mut Value, part: &str) -> &'a mut Value {
        let found = if is_index(part) {
            cur.get_mut(part.parse::<usize>().unwrap())
        } else {
            cur.get_mut(part)
        };
        found.unwrap_or_else(|| panic!("no {part} in the tree"))
    }

    fn parent_of<'a>(tree: &'a mut Value, parts: &[&str]) -> &'a mut Value {
        let mut cur = tree;
        for part in &parts[..parts.len() - 1] {
            cur = step(cur, part);
        }
        cur
    }

    /// Parse `base`, apply `f` to the tree, and return the edited text.
    fn edit(base: &str, f: impl FnOnce(&mut Value)) -> String {
        let mut tree: Value = serde_yaml_ng::from_str(base).unwrap();
        f(&mut tree);
        serde_yaml_ng::to_string(&tree).unwrap()
    }

    /// Set a dotted path (numeric segments index lists) to the value of the YAML text `yaml`.
    fn set(tree: &mut Value, path: &str, yaml: &str) {
        let parts: Vec<&str> = path.split('.').collect();
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let last = parts[parts.len() - 1];
        let parent = parent_of(tree, &parts);
        if is_index(last) {
            *parent.get_mut(last.parse::<usize>().unwrap()).unwrap() = value;
        } else {
            parent
                .as_mapping_mut()
                .unwrap()
                .insert(Value::String(last.to_string()), value);
        }
    }

    fn remove(tree: &mut Value, path: &str) {
        let parts: Vec<&str> = path.split('.').collect();
        let last = parts[parts.len() - 1];
        parent_of(tree, &parts)
            .as_mapping_mut()
            .unwrap()
            .remove(last);
    }

    fn project_err(text: &str) -> Vec<ConfigError> {
        match parse(text) {
            Ok(_) => panic!("expected invalid project config"),
            Err(e) => e.errors,
        }
    }

    fn project(text: &str) -> ProjectConfig {
        parse(text).unwrap_or_else(|e| panic!("unexpected errors: {e:?}"))
    }

    /// Assert exactly one error whose field is exactly as given, on the config file.
    fn assert_one(errs: &[ConfigError], field: &str) {
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(errs[0].field.as_deref(), Some(field));
        assert_eq!(errs[0].file, PATH);
    }

    /// Assert exactly one file-level error (no field).
    fn assert_file_level(errs: &[ConfigError], message_part: &str) {
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(errs[0].field, None);
        assert_eq!(errs[0].file, PATH);
        assert!(errs[0].message.contains(message_part), "{errs:?}");
    }

    fn fields(errs: &[ConfigError]) -> Vec<&str> {
        errs.iter().filter_map(|e| e.field.as_deref()).collect()
    }

    fn project_missing(path: &str) {
        assert_one(&project_err(&edit(PROJECT, |t| remove(t, path))), path);
    }

    fn project_bad(path: &str, yaml: &str) {
        assert_one(&project_err(&edit(PROJECT, |t| set(t, path, yaml))), path);
    }

    fn strs(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    mod project_config {
        use super::*;

        mod valid {
            use super::*;

            #[test]
            fn project_valid_resolves_all_fields() {
                let c = project(PROJECT);
                assert_eq!(c.instructors, strs(&["tomkaczocha"]));
                assert_eq!(c.base, "main");
                assert_eq!(c.provision, strs(&["cargo fetch"]));
                assert_eq!(c.gate, strs(&["cargo fmt --check", "cargo test"]));
                assert_eq!(c.limits.minutes, 90);
                assert_eq!(c.limits.gate_retries, 2);
                assert!(c.required_checks.is_empty());
                assert_eq!(c.limits.checks_minutes, 30);
                assert!(!c.owner_set);
                assert!(!c.gate_in_ci);
            }
        }

        mod the_retired_regates_key {
            use super::*;

            #[test]
            fn is_accepted_and_ignored_set_as_a_block_key_or_inline() {
                let c = project(&edit(PROJECT, |t| set(t, "factory.limits.regates", "12")));
                assert_eq!(
                    c.limits,
                    Limits {
                        minutes: 90,
                        gate_retries: 2,
                        checks_minutes: 30,
                        interruption_resumes: 2,
                        review_rounds: 10,
                        stuck_rounds: 0,
                        stuck_window_hours: 24,
                    }
                );
                let inline = PROJECT.replace(
                    "limits: { minutes: 90, gate_retries: 2 }",
                    "limits: { minutes: 90, gate_retries: 2, regates: 3 }",
                );
                assert_eq!(project(&inline).limits, c.limits);
            }

            #[test]
            fn is_ignored_whatever_its_value() {
                let without = project(PROJECT).limits;
                for value in ["5", "0", "-1", "\"many\"", "[1]", "null"] {
                    let c = project(&edit(PROJECT, |t| set(t, "factory.limits.regates", value)));
                    assert_eq!(c.limits, without, "{value}");
                }
            }
        }

        mod the_required_checks {
            use super::*;

            const CHECKS: &str = "factory.required_checks";
            const CHECKS_MINUTES: &str = "factory.limits.checks_minutes";

            #[test]
            fn project_required_checks_are_kept_as_given() {
                let c = project(&edit(PROJECT, |t| {
                    set(t, CHECKS, "[gate, \"build (linux)\"]")
                }));
                assert_eq!(c.required_checks, strs(&["gate", "build (linux)"]));
            }

            #[test]
            fn project_required_checks_may_be_an_empty_list() {
                let c = project(&edit(PROJECT, |t| set(t, CHECKS, "[]")));
                assert!(c.required_checks.is_empty());
            }

            #[test]
            fn project_required_checks_must_be_a_list_of_non_empty_strings() {
                for bad in ["gate", "5", "null", "[1]", "[\"\"]", "[gate, \"\"]"] {
                    let errs = project_err(&edit(PROJECT, |t| set(t, CHECKS, bad)));
                    assert!(!errs.is_empty(), "{bad}");
                    for e in &errs {
                        assert!(
                            e.field.as_deref().is_some_and(|f| f.starts_with(CHECKS)),
                            "{bad}: {:?}",
                            e.field
                        );
                    }
                }
                let errs = project_err(&edit(PROJECT, |t| set(t, CHECKS, "[gate, \"\"]")));
                assert_one(&errs, "factory.required_checks[1]");
            }

            #[test]
            fn project_checks_minutes_defaults_to_30_and_can_be_set() {
                let at = |v: &str| {
                    project(&edit(PROJECT, |t| set(t, CHECKS_MINUTES, v)))
                        .limits
                        .checks_minutes
                };
                assert_eq!(project(PROJECT).limits.checks_minutes, 30);
                assert_eq!(at("45"), 45);
                assert_eq!(at("1"), 1);
            }

            #[test]
            fn project_checks_minutes_must_be_an_integer_of_at_least_one() {
                for bad in ["\"soon\"", "0", "-1", "1.5", "[1]", "null", "true"] {
                    let errs = project_err(&edit(PROJECT, |t| set(t, CHECKS_MINUTES, bad)));
                    assert_one(&errs, CHECKS_MINUTES);
                }
            }
        }

        mod the_gate_in_ci {
            use super::*;

            const FLAG: &str = "factory.gate_in_ci";
            const CHECKS: &str = "factory.required_checks";

            #[test]
            fn is_false_when_absent() {
                assert!(!project(PROJECT).gate_in_ci);
            }

            #[test]
            fn is_false_when_set_false() {
                let c = project(&edit(PROJECT, |t| set(t, FLAG, "false")));
                assert!(!c.gate_in_ci);
            }

            #[test]
            fn is_true_with_required_checks_and_keeps_them() {
                let c = project(&edit(PROJECT, |t| {
                    set(t, FLAG, "true");
                    set(t, CHECKS, "[gate]");
                }));
                assert!(c.gate_in_ci);
                assert_eq!(c.required_checks, strs(&["gate"]));
            }

            #[test]
            fn true_without_required_checks_does_not_load() {
                let absent = project_err(&edit(PROJECT, |t| set(t, FLAG, "true")));
                assert_one(&absent, FLAG);
                let empty = project_err(&edit(PROJECT, |t| {
                    set(t, FLAG, "true");
                    set(t, CHECKS, "[]");
                }));
                assert_one(&empty, FLAG);
            }

            #[test]
            fn true_with_invalid_required_checks_reports_only_the_checks() {
                for bad in ["5", "[gate, \"\"]"] {
                    let errs = project_err(&edit(PROJECT, |t| {
                        set(t, FLAG, "true");
                        set(t, CHECKS, bad);
                    }));
                    assert_eq!(errs.len(), 1, "{bad}: {errs:?}");
                    assert!(
                        errs[0]
                            .field
                            .as_deref()
                            .is_some_and(|f| f.starts_with(CHECKS)),
                        "{bad}: {errs:?}"
                    );
                }
            }

            #[test]
            fn must_be_a_boolean() {
                for bad in ["\"true\"", "\"yes\"", "1", "null", "[true]"] {
                    let errs = project_err(&edit(PROJECT, |t| {
                        set(t, FLAG, bad);
                        set(t, CHECKS, "[gate]");
                    }));
                    assert_one(&errs, FLAG);
                }
            }

            #[test]
            fn does_not_relax_the_gate() {
                for gate in [None, Some("[]")] {
                    let errs = project_err(&edit(PROJECT, |t| {
                        set(t, FLAG, "true");
                        set(t, CHECKS, "[gate]");
                        match gate {
                            Some(v) => set(t, "factory.gate", v),
                            None => remove(t, "factory.gate"),
                        }
                    }));
                    assert_one(&errs, "factory.gate");
                }
            }
        }

        // The runner's test names are kept. The owner must still be a non-empty string when present,
        // but its value is dropped and only `owner_set` is kept (spec F9: the owner does not decide who acts).
        mod the_owner {
            use super::*;

            const OWNER: &str = "factory.owner";

            #[test]
            fn project_owner_is_kept_as_given() {
                let c = project(&edit(PROJECT, |t| set(t, OWNER, "T3fac")));
                assert!(c.owner_set);
                assert_eq!(
                    c,
                    ProjectConfig {
                        owner_set: true,
                        ..project(PROJECT)
                    }
                );
            }

            #[test]
            fn project_owner_parses_sets_owner_set_and_changes_nothing_else() {
                assert!(!project(PROJECT).owner_set);
                assert_eq!(
                    parse(&edit(PROJECT, |t| set(t, OWNER, "t3fac"))).unwrap(),
                    ProjectConfig {
                        owner_set: true,
                        ..project(PROJECT)
                    }
                );
            }

            #[test]
            fn project_owner_is_null_when_the_key_is_absent() {
                assert!(!project(PROJECT).owner_set);
            }

            #[test]
            fn project_owner_must_be_a_non_empty_string() {
                for bad in ["\"\"", "5", "null", "[t3fac]", "{ name: t3fac }", "true"] {
                    assert_one(&project_err(&edit(PROJECT, |t| set(t, OWNER, bad))), OWNER);
                }
            }
        }

        mod the_review_stage {
            use super::*;

            const FLAG: &str = "factory.review_gate";
            const ROUNDS: &str = "factory.limits.review_rounds";

            #[test]
            fn review_gate_is_false_when_absent() {
                assert!(!project(PROJECT).review_gate);
            }

            #[test]
            fn review_gate_is_read_when_set() {
                assert!(project(&edit(PROJECT, |t| set(t, FLAG, "true"))).review_gate);
                assert!(!project(&edit(PROJECT, |t| set(t, FLAG, "false"))).review_gate);
            }

            #[test]
            fn review_gate_must_be_a_boolean() {
                for bad in ["\"true\"", "\"yes\"", "1", "null", "[true]"] {
                    let errs = project_err(&edit(PROJECT, |t| set(t, FLAG, bad)));
                    assert_one(&errs, FLAG);
                    assert_eq!(errs[0].message, "must be true or false", "{bad}");
                }
            }

            #[test]
            fn review_rounds_default_to_10() {
                assert_eq!(project(PROJECT).limits.review_rounds, 10);
            }

            #[test]
            fn with_the_default_the_tenth_open_round_is_rounds_spent_and_the_ninth_is_sent_back() {
                use crate::factory::gate_spend::{Event, Open, Stuck, Tally};
                let limits = project(PROJECT).limits;
                let mut tally = Tally::default();
                let round = |n: u64| {
                    Event::ReviewOpen(Open {
                        blockers: 1,
                        actions: 0,
                        ids: vec![format!("f{n}")],
                    })
                };
                for n in 1..=9 {
                    assert_eq!(tally.spend(round(n), &limits).stuck, None, "round {n}");
                }
                assert_eq!(
                    tally.spend(round(10), &limits).stuck,
                    Some(Stuck::ReviewRoundsSpent)
                );
            }

            #[test]
            fn review_rounds_can_be_set() {
                for (text, want) in [("1", 1), ("3", 3), ("12", 12)] {
                    let c = project(&edit(PROJECT, |t| set(t, ROUNDS, text)));
                    assert_eq!(c.limits.review_rounds, want, "{text}");
                }
            }

            #[test]
            fn review_rounds_are_read_from_a_limits_block_written_inline() {
                let t = PROJECT.replace(
                    "limits: { minutes: 90, gate_retries: 2 }",
                    "limits: { minutes: 90, gate_retries: 2, review_rounds: 4 }",
                );
                assert_eq!(project(&t).limits.review_rounds, 4);
            }

            #[test]
            fn zero_review_rounds_do_not_load_and_the_error_names_the_key() {
                let err = parse(&edit(PROJECT, |t| set(t, ROUNDS, "0"))).unwrap_err();
                assert_one(&err.errors, ROUNDS);
                assert_eq!(
                    err.to_string(),
                    ".dw/config.yml: factory.limits.review_rounds: must be an integer of at least 1"
                );
            }

            #[test]
            fn review_rounds_must_be_an_integer_of_at_least_one() {
                for bad in ["\"many\"", "-1", "1.5", "[1]", "null", "true"] {
                    assert_one(
                        &project_err(&edit(PROJECT, |t| set(t, ROUNDS, bad))),
                        ROUNDS,
                    );
                }
            }

            #[test]
            fn the_defaults_written_out_load_as_a_config_without_either_key() {
                let c = project(&edit(PROJECT, |t| {
                    set(t, FLAG, "false");
                    set(t, ROUNDS, "10");
                }));
                assert_eq!(c, project(PROJECT));
            }

            #[test]
            fn set_keys_change_nothing_else() {
                let c = project(&edit(PROJECT, |t| {
                    set(t, FLAG, "true");
                    set(t, ROUNDS, "2");
                }));
                let without = project(PROJECT);
                assert_eq!(
                    c,
                    ProjectConfig {
                        review_gate: true,
                        review: Review::ReviewGate,
                        limits: Limits {
                            review_rounds: 2,
                            ..without.limits.clone()
                        },
                        ..without
                    }
                );
            }

            #[test]
            fn errors_are_reported_with_the_others_in_the_check_order() {
                let t = edit(PROJECT, |tree| {
                    set(tree, "factory.autonomy", "deploy");
                    set(tree, ROUNDS, "0");
                    set(tree, "factory.limits.interruption_resumes", "-1");
                    set(tree, "factory.limits.minutes", "0");
                    set(tree, FLAG, "yes");
                    set(tree, "factory.gate_in_ci", "1");
                });
                assert_eq!(
                    fields(&project_err(&t)),
                    [
                        "factory.gate_in_ci",
                        FLAG,
                        "factory.limits.minutes",
                        "factory.limits.interruption_resumes",
                        ROUNDS,
                        "factory.autonomy",
                    ]
                );
            }
        }

        mod council {
            use super::*;

            const REVIEW: &str = "factory.review";
            const FLAG: &str = "factory.review_gate";
            const AUTONOMY: &str = "factory.autonomy";

            fn with(review: Option<&str>, flag: Option<&str>) -> ProjectConfig {
                project(&edit(PROJECT, |t| {
                    if let Some(review) = review {
                        set(t, REVIEW, review);
                    }
                    if let Some(flag) = flag {
                        set(t, FLAG, flag);
                    }
                }))
            }

            fn merging(review: Option<&str>, flag: Option<&str>, extra: &str) -> ProjectConfig {
                let mut text = edit(PROJECT, |t| {
                    if let Some(review) = review {
                        set(t, REVIEW, review);
                    }
                    if let Some(flag) = flag {
                        set(t, FLAG, flag);
                    }
                    set(t, AUTONOMY, "merge");
                });
                text.push_str(extra);
                project(&text)
            }

            fn autonomy_note() -> MergeNote {
                MergeNote {
                    field: "factory.autonomy".to_string(),
                    reason: "merge needs factory.review: council".to_string(),
                }
            }

            fn note(field: &str, reason: &str) -> MergeNote {
                MergeNote {
                    field: field.to_string(),
                    reason: reason.to_string(),
                }
            }

            fn council_with_merge(block: &str) -> ProjectConfig {
                merging(Some("council"), None, &format!("  merge:\n{block}"))
            }

            fn council_with_merge_yaml(merge: &str) -> ProjectConfig {
                let text = edit(PROJECT, |t| {
                    set(t, REVIEW, "council");
                    set(t, AUTONOMY, "merge");
                    set(t, "factory.merge", merge);
                });
                project(&text)
            }

            #[test]
            fn each_review_value_alone_reads_as_itself() {
                for (text, review) in [
                    ("off", Review::Off),
                    ("review-gate", Review::ReviewGate),
                    ("council", Review::Council),
                    ("shadow", Review::Shadow),
                ] {
                    assert_eq!(with(Some(text), None).review, review, "{text}");
                    assert_eq!(serde_json::to_value(review).unwrap(), text);
                }
            }

            #[test]
            fn a_bare_review_off_in_the_yaml_text_reads_off_and_not_a_boolean() {
                let text = PROJECT.replace("  autonomy: pr\n", "  autonomy: pr\n  review: off\n");
                assert!(text.contains("review: off"));
                assert_eq!(project(&text).review, Review::Off);
            }

            #[test]
            fn review_wins_over_review_gate_both_ways() {
                let on = with(Some("off"), Some("true"));
                assert_eq!(on.review, Review::Off);
                assert!(!on.review_gate);
                let off = with(Some("council"), Some("false"));
                assert_eq!(off.review, Review::Council);
                assert!(off.review_gate);
            }

            mod the_council_gate {
                use super::*;

                const ROWS: [(CouncilGate, Review); 3] = [
                    (CouncilGate::Off, Review::ReviewGate),
                    (CouncilGate::Advises, Review::Shadow),
                    (CouncilGate::Decides, Review::Council),
                ];

                #[test]
                fn a_project_with_review_gate_and_no_review_key_reads_the_gate() {
                    for (gate, review) in ROWS {
                        let config = with(None, Some("true")).with_gate(gate);
                        assert_eq!(config.review, review, "{gate:?}");
                        assert!(config.review_gate, "{gate:?}");
                    }
                }

                #[test]
                fn a_review_key_in_the_file_wins_over_the_gate() {
                    for (gate, _) in ROWS {
                        for flag in [None, Some("true"), Some("false")] {
                            for (text, review) in [
                                ("off", Review::Off),
                                ("review-gate", Review::ReviewGate),
                                ("council", Review::Council),
                                ("shadow", Review::Shadow),
                            ] {
                                let config = with(Some(text), flag).with_gate(gate);
                                assert_eq!(config.review, review, "{gate:?} {text} {flag:?}");
                                assert_eq!(config.review_gate, review != Review::Off);
                            }
                        }
                    }
                }

                #[test]
                fn a_project_with_neither_key_has_no_review_whatever_the_gate() {
                    for (gate, _) in ROWS {
                        for flag in [None, Some("false")] {
                            let config = with(None, flag).with_gate(gate);
                            assert_eq!(config.review, Review::Off, "{gate:?} {flag:?}");
                            assert!(!config.review_gate, "{gate:?} {flag:?}");
                        }
                    }
                }

                #[test]
                fn a_stored_decides_gives_no_right_to_merge() {
                    let config = merging(None, Some("true"), "").with_gate(CouncilGate::Decides);
                    assert_eq!(config.review, Review::Council);
                    assert_eq!(config.autonomy, Autonomy::Pr);
                    assert_eq!(config.merge_notes, [autonomy_note()]);
                }
            }

            #[test]
            fn review_gate_true_alone_reads_review_gate_and_false_or_absent_reads_off() {
                assert_eq!(with(None, Some("true")).review, Review::ReviewGate);
                assert_eq!(with(None, Some("false")).review, Review::Off);
                assert_eq!(with(None, None).review, Review::Off);
            }

            #[test]
            fn review_gate_is_true_exactly_when_the_effective_review_is_not_off() {
                for review in [
                    None,
                    Some("off"),
                    Some("review-gate"),
                    Some("council"),
                    Some("shadow"),
                ] {
                    for flag in [None, Some("true"), Some("false")] {
                        let c = with(review, flag);
                        assert_eq!(
                            c.review_gate,
                            c.review != Review::Off,
                            "{review:?} {flag:?}"
                        );
                    }
                }
            }

            #[test]
            fn review_council_or_shadow_alone_turns_the_gate_session_on() {
                assert!(with(Some("council"), None).review_gate);
                assert!(with(Some("shadow"), None).review_gate);
            }

            #[test]
            fn another_string_is_a_config_error() {
                let errs = project_err(&edit(PROJECT, |t| set(t, REVIEW, "\"loud\"")));
                assert_one(&errs, REVIEW);
                assert_eq!(
                    errs[0].message,
                    "unsupported value `loud`; it must be `off`, `review-gate`, `council` or `shadow`"
                );
            }

            #[test]
            fn a_non_string_is_a_config_error() {
                for bad in ["true", "false", "null", "5", "[council]", "{}"] {
                    let errs = project_err(&edit(PROJECT, |t| set(t, REVIEW, bad)));
                    assert_one(&errs, REVIEW);
                    assert_eq!(
                        errs[0].message,
                        "must be a string: `off`, `review-gate`, `council` or `shadow`",
                        "{bad}"
                    );
                }
            }

            #[test]
            fn review_gate_is_still_checked_as_a_boolean_beside_a_review() {
                let errs = project_err(&edit(PROJECT, |t| {
                    set(t, REVIEW, "council");
                    set(t, FLAG, "yes");
                }));
                assert_one(&errs, FLAG);
            }

            #[test]
            fn review_errors_follow_the_review_gate_error_and_precede_the_limits() {
                let t = edit(PROJECT, |tree| {
                    set(tree, "factory.limits.minutes", "0");
                    set(tree, REVIEW, "loud");
                    set(tree, FLAG, "yes");
                });
                assert_eq!(
                    fields(&project_err(&t)),
                    [FLAG, REVIEW, "factory.limits.minutes"]
                );
            }

            #[test]
            fn merge_with_council_reads_merge_and_carries_no_note() {
                let c = merging(Some("council"), None, "");
                assert_eq!(c.autonomy, Autonomy::Merge);
                assert!(c.merge_notes.is_empty());
            }

            #[test]
            fn merge_without_council_reads_pr_with_the_autonomy_note() {
                for (review, flag) in [
                    (None, None),
                    (Some("review-gate"), None),
                    (Some("shadow"), None),
                    (Some("off"), None),
                    (None, Some("true")),
                ] {
                    let c = merging(review, flag, "");
                    assert_eq!(c.autonomy, Autonomy::Pr, "{review:?} {flag:?}");
                    assert_eq!(c.merge_notes, vec![autonomy_note()], "{review:?} {flag:?}");
                }
            }

            #[test]
            fn the_note_displays_as_the_field_the_reason_and_the_refusal() {
                assert_eq!(
                    autonomy_note().to_string(),
                    "factory.autonomy: merge needs factory.review: council; the factory will not merge."
                );
            }

            #[test]
            fn what_the_file_asks_for_is_kept_where_the_factory_reads_it_as_pr() {
                let read = |config: ProjectConfig| (config.autonomy, config.autonomy_asked);
                let as_pr = (Autonomy::Pr, Autonomy::Merge);
                assert_eq!(read(council_with_merge_yaml("5")), as_pr);
                assert_eq!(read(merging(Some("shadow"), None, "")), as_pr);
                let merge = (Autonomy::Merge, Autonomy::Merge);
                assert_eq!(read(merging(Some("council"), None, "")), merge);
                let pr = (Autonomy::Pr, Autonomy::Pr);
                assert_eq!(read(with(Some("council"), None)), pr);
            }

            #[test]
            fn autonomy_pr_carries_no_autonomy_note() {
                let c = with(Some("council"), None);
                assert_eq!(c.autonomy, Autonomy::Pr);
                assert!(c.merge_notes.is_empty());
            }

            #[test]
            fn max_lines_defaults_to_400_and_protected_to_empty() {
                let c = with(None, None);
                assert_eq!(
                    c.merge,
                    MergeConfig {
                        max_lines: 400,
                        protected: vec![]
                    }
                );
                assert!(c.merge_notes.is_empty());
            }

            #[test]
            fn a_merge_block_is_read() {
                let c = council_with_merge("    max_lines: 50\n    protected: [src/auth, docs]\n");
                assert_eq!(c.autonomy, Autonomy::Merge);
                assert_eq!(c.merge.max_lines, 50);
                assert_eq!(c.merge.protected, strs(&["src/auth", "docs"]));
                assert!(c.merge_notes.is_empty());
            }

            #[test]
            fn one_trailing_slash_is_dropped_and_no_more() {
                let c = council_with_merge("    protected: [\"src/auth/\", \"docs\"]\n");
                assert_eq!(c.merge.protected, strs(&["src/auth", "docs"]));
                assert!(c.merge_notes.is_empty());
            }

            #[test]
            fn a_merge_block_that_is_not_a_mapping_loads_as_pr_with_its_note() {
                for bad in ["5", "null", "[a]", "\"x\""] {
                    let c = council_with_merge_yaml(bad);
                    assert_eq!(c.autonomy, Autonomy::Pr, "{bad}");
                    assert_eq!(
                        c.merge_notes,
                        vec![note("factory.merge", "must be a mapping")],
                        "{bad}"
                    );
                    assert_eq!(c.merge.max_lines, 400);
                    assert!(c.merge.protected.is_empty());
                }
            }

            #[test]
            fn a_bad_max_lines_loads_as_pr_with_its_note_and_keeps_400() {
                for bad in ["0", "-1", "1.5", "\"10\"", "null", "true", "[1]"] {
                    let c = council_with_merge_yaml(&format!("{{ max_lines: {bad} }}"));
                    assert_eq!(c.autonomy, Autonomy::Pr, "{bad}");
                    assert_eq!(
                        c.merge_notes,
                        vec![note(
                            "factory.merge.max_lines",
                            "must be an integer of at least 1"
                        )],
                        "{bad}"
                    );
                    assert_eq!(c.merge.max_lines, 400, "{bad}");
                }
            }

            #[test]
            fn a_protected_that_is_not_a_list_loads_as_pr_with_its_note() {
                for bad in ["src", "null", "5", "{}"] {
                    let c = council_with_merge_yaml(&format!("{{ protected: {bad} }}"));
                    assert_eq!(c.autonomy, Autonomy::Pr, "{bad}");
                    assert_eq!(
                        c.merge_notes,
                        vec![note("factory.merge.protected", "must be a list of strings")],
                        "{bad}"
                    );
                    assert!(c.merge.protected.is_empty());
                }
            }

            #[test]
            fn each_bad_prefix_is_left_out_with_its_own_note() {
                let cases = [
                    ("5", "must be a string"),
                    ("\"\"", "is empty"),
                    ("\"/src\"", "starts with /"),
                    ("\"/\"", "starts with /"),
                    ("\"src/./a\"", "has a . or .. segment"),
                    ("\"..\"", "has a . or .. segment"),
                    ("\"a/../b/\"", "has a . or .. segment"),
                    ("\"a//b\"", "has an empty segment"),
                    ("\"a//\"", "has an empty segment"),
                ];
                for (item, reason) in cases {
                    let c = council_with_merge_yaml(&format!(
                        "{{ protected: [good, {item}, \"fine/\"] }}"
                    ));
                    assert_eq!(c.autonomy, Autonomy::Pr, "{item}");
                    assert_eq!(
                        c.merge_notes,
                        vec![note("factory.merge.protected[1]", reason)],
                        "{item}"
                    );
                    assert_eq!(c.merge.protected, strs(&["good", "fine"]), "{item}");
                }
            }

            #[test]
            fn notes_come_in_the_order_the_loader_reads_them() {
                let c = merging(
                    None,
                    None,
                    "  merge:\n    max_lines: 0\n    protected: [\"\", ok, \"/x\"]\n",
                );
                assert_eq!(c.autonomy, Autonomy::Pr);
                assert_eq!(
                    c.merge_notes,
                    vec![
                        autonomy_note(),
                        note(
                            "factory.merge.max_lines",
                            "must be an integer of at least 1"
                        ),
                        note("factory.merge.protected[0]", "is empty"),
                        note("factory.merge.protected[2]", "starts with /"),
                    ]
                );
                assert_eq!(c.merge.protected, strs(&["ok"]));
            }

            #[test]
            fn merge_problems_show_even_under_autonomy_pr() {
                let text = format!("{PROJECT}  merge:\n    max_lines: 0\n");
                let c = project(&text);
                assert_eq!(c.autonomy, Autonomy::Pr);
                assert_eq!(
                    c.merge_notes,
                    vec![note(
                        "factory.merge.max_lines",
                        "must be an integer of at least 1"
                    )]
                );
            }

            #[test]
            fn unknown_keys_inside_merge_are_ignored() {
                let c = council_with_merge("    max_lines: 9\n    flavour: sweet\n");
                assert_eq!(c.autonomy, Autonomy::Merge);
                assert_eq!(c.merge.max_lines, 9);
                assert!(c.merge_notes.is_empty());
            }

            #[test]
            fn a_merge_problem_is_never_a_config_error() {
                let text = format!("{PROJECT}  merge: 5\n");
                assert!(parse(&text).is_ok());
            }
        }

        mod the_arbiter {
            use super::*;

            const KEY: &str = "factory.arbiter";

            const VALUES: [&str; 10] = [
                "true",
                "false",
                "foundry-arbiter",
                "\"other-bot\"",
                "\"\"",
                "5",
                "null",
                "[true]",
                "{ login: foundry-arbiter }",
                "{}",
            ];

            #[test]
            fn an_absent_key_loads_with_arbiter_set_false() {
                assert!(!project(PROJECT).arbiter_set);
            }

            #[test]
            fn any_value_of_the_key_loads_with_arbiter_set_and_changes_nothing_else() {
                for value in VALUES {
                    let c = project(&edit(PROJECT, |t| set(t, KEY, value)));
                    assert_eq!(
                        c,
                        ProjectConfig {
                            arbiter_set: true,
                            ..project(PROJECT)
                        },
                        "{value}"
                    );
                }
            }

            #[test]
            fn the_key_with_or_without_the_review_stage_loads_with_arbiter_set() {
                for flag in [None, Some("false"), Some("true")] {
                    let c = project(&edit(PROJECT, |t| {
                        set(t, KEY, "true");
                        if let Some(flag) = flag {
                            set(t, "factory.review_gate", flag);
                        }
                    }));
                    assert!(c.arbiter_set, "{flag:?}");
                    assert_eq!(c.review_gate, flag == Some("true"), "{flag:?}");
                }
            }

            #[test]
            fn the_key_beside_other_errors_adds_none_of_its_own() {
                let t = edit(PROJECT, |tree| {
                    set(tree, "factory.autonomy", "deploy");
                    set(tree, "factory.limits.minutes", "0");
                    set(tree, KEY, "\"foundry-arbiter\"");
                    set(tree, "factory.review_gate", "yes");
                    set(tree, "factory.gate_in_ci", "1");
                });
                assert_eq!(
                    fields(&project_err(&t)),
                    [
                        "factory.gate_in_ci",
                        "factory.review_gate",
                        "factory.limits.minutes",
                        "factory.autonomy",
                    ]
                );
            }
        }

        #[test]
        fn project_ignores_the_needs_info_limits_an_older_version_read() {
            let t = PROJECT.replace(
                "limits: { minutes: 90, gate_retries: 2 }",
                "limits: { minutes: 90, gate_retries: 2, needs_info_nudge_hours: 5, needs_info_timeout_hours: 3, needs_info_rounds: 0 }",
            );
            assert_eq!(project(&t), project(PROJECT));
        }

        mod the_stuck_rounds {
            use super::*;

            const ROUNDS: &str = "factory.limits.stuck_rounds";
            const HOURS: &str = "factory.limits.stuck_window_hours";

            #[test]
            fn the_cap_defaults_to_0_and_the_window_to_24_hours() {
                let c = project(PROJECT);
                assert_eq!(c.limits.stuck_rounds, 0);
                assert_eq!(c.limits.stuck_window_hours, 24);
            }

            #[test]
            fn both_keys_can_be_set() {
                for (rounds, hours) in [("0", "1"), ("3", "24"), ("12", "720")] {
                    let c = project(&edit(PROJECT, |t| {
                        set(t, ROUNDS, rounds);
                        set(t, HOURS, hours);
                    }));
                    assert_eq!(c.limits.stuck_rounds.to_string(), rounds);
                    assert_eq!(c.limits.stuck_window_hours.to_string(), hours);
                }
            }

            #[test]
            fn both_keys_are_read_from_a_limits_block_written_inline() {
                let t = PROJECT.replace(
                    "limits: { minutes: 90, gate_retries: 2 }",
                    "limits: { minutes: 90, gate_retries: 2, stuck_rounds: 4, stuck_window_hours: 6 }",
                );
                let c = project(&t);
                assert_eq!(c.limits.stuck_rounds, 4);
                assert_eq!(c.limits.stuck_window_hours, 6);
            }

            #[test]
            fn the_cap_must_be_an_integer_of_at_least_zero() {
                for bad in ["\"many\"", "-1", "1.5", "[1]", "null", "true"] {
                    assert_one(
                        &project_err(&edit(PROJECT, |t| set(t, ROUNDS, bad))),
                        ROUNDS,
                    );
                }
                assert_eq!(
                    project_err(&edit(PROJECT, |t| set(t, ROUNDS, "-1")))[0].message,
                    "must be an integer of at least 0"
                );
            }

            #[test]
            fn the_window_must_be_an_integer_of_at_least_one() {
                for bad in ["0", "\"many\"", "-1", "1.5", "[1]", "null", "true"] {
                    assert_one(&project_err(&edit(PROJECT, |t| set(t, HOURS, bad))), HOURS);
                }
                assert_eq!(
                    project_err(&edit(PROJECT, |t| set(t, HOURS, "0")))[0].message,
                    "must be an integer of at least 1"
                );
            }

            #[test]
            fn errors_are_reported_with_the_others_in_the_check_order() {
                let t = edit(PROJECT, |tree| {
                    set(tree, "factory.autonomy", "deploy");
                    set(tree, HOURS, "0");
                    set(tree, ROUNDS, "-1");
                    set(tree, "factory.limits.review_rounds", "0");
                    set(tree, "factory.limits.interruption_resumes", "-1");
                    set(tree, "factory.limits.minutes", "0");
                });
                assert_eq!(
                    fields(&project_err(&t)),
                    [
                        "factory.limits.minutes",
                        "factory.limits.interruption_resumes",
                        "factory.limits.review_rounds",
                        ROUNDS,
                        HOURS,
                        "factory.autonomy",
                    ]
                );
            }
        }

        mod the_interruption_resumes {
            use super::*;

            const RESUMES: &str = "factory.limits.interruption_resumes";

            fn with_resumes(resumes: &str) -> String {
                edit(PROJECT, |t| set(t, RESUMES, resumes))
            }

            #[test]
            fn project_interruption_resumes_default_to_2() {
                assert_eq!(project(PROJECT).limits.interruption_resumes, 2);
            }

            #[test]
            fn project_interruption_resumes_can_be_set_and_can_be_zero() {
                for (text, want) in [("0", 0), ("1", 1), ("2", 2), ("10", 10)] {
                    assert_eq!(
                        project(&with_resumes(text)).limits.interruption_resumes,
                        want
                    );
                }
            }

            #[test]
            fn project_interruption_resumes_are_read_from_a_limits_block_written_inline() {
                let t = PROJECT.replace(
                    "limits: { minutes: 90, gate_retries: 2 }",
                    "limits: { minutes: 90, gate_retries: 2, interruption_resumes: 4 }",
                );
                assert_eq!(project(&t).limits.interruption_resumes, 4);
            }

            #[test]
            fn project_interruption_resumes_must_be_an_integer_of_at_least_zero() {
                for bad in ["\"many\"", "-1", "1.5", "[1]", "null", "true"] {
                    assert_one(&project_err(&with_resumes(bad)), RESUMES);
                }
                assert_eq!(
                    project_err(&with_resumes("-1"))[0].message,
                    "must be an integer of at least 0"
                );
            }
        }

        mod the_limits_in_effect {
            use super::*;

            fn keys(text: &str) -> Vec<&'static str> {
                let (config, set) = parse_with_set_limits(text).unwrap();
                assert_eq!(config, project(text));
                set.into_iter().collect()
            }

            #[test]
            fn every_limit_is_listed_with_its_value_in_the_order_the_loader_reads_it() {
                assert_eq!(
                    project(PROJECT).limits.each(),
                    [
                        ("minutes", 90),
                        ("gate_retries", 2),
                        ("checks_minutes", 30),
                        ("interruption_resumes", 2),
                        ("review_rounds", 10),
                        ("stuck_rounds", 0),
                        ("stuck_window_hours", 24),
                    ]
                );
            }

            #[test]
            fn only_the_keys_the_file_sets_are_recorded_as_present() {
                let mut want = vec!["gate_retries", "minutes"];
                assert_eq!(keys(PROJECT), want);
                let t = edit(PROJECT, |t| set(t, "factory.limits.stuck_rounds", "3"));
                want.push("stuck_rounds");
                assert_eq!(keys(&t), want);
            }

            #[test]
            fn a_key_set_to_its_default_value_is_still_present() {
                let t = edit(PROJECT, |t| set(t, "factory.limits.review_rounds", "10"));
                assert_eq!(project(&t).limits.review_rounds, DEFAULT_REVIEW_ROUNDS);
                assert!(keys(&t).contains(&"review_rounds"));
            }

            #[test]
            fn a_retired_or_unknown_key_is_not_recorded() {
                let t = edit(PROJECT, |t| set(t, "factory.limits.regates", "12"));
                assert_eq!(keys(&t), ["gate_retries", "minutes"]);
            }

            #[test]
            fn a_config_that_does_not_load_gives_the_same_errors_as_parse() {
                let t = edit(PROJECT, |t| set(t, "factory.limits.stuck_rounds", "nope"));
                assert_eq!(
                    parse_with_set_limits(&t).unwrap_err(),
                    parse(&t).unwrap_err()
                );
            }

            #[test]
            fn the_keys_the_loader_reads_are_the_keys_each_lists() {
                let t = PROJECT.replace(
                    "limits: { minutes: 90, gate_retries: 2 }",
                    "limits: { minutes: 90, gate_retries: 2, checks_minutes: 5, interruption_resumes: 1, review_rounds: 3, stuck_rounds: 2, stuck_window_hours: 6 }",
                );
                let limits = project(&t).limits;
                let mut listed: Vec<&str> = limits.each().into_iter().map(|(key, _)| key).collect();
                listed.sort_unstable();
                assert_eq!(keys(&t), listed);
                for (key, value) in limits.each() {
                    let bad = t.replace(&format!("{key}: {value}"), &format!("{key}: nope"));
                    let errors = project_err(&bad);
                    assert!(
                        errors
                            .iter()
                            .any(|e| e.field.as_deref() == Some(&format!("factory.limits.{key}"))),
                        "{key}"
                    );
                }
            }
        }

        #[test]
        fn project_ignores_other_top_level_keys() {
            let t = "tracker: 5\nmodels: [a]\nfactory:\n  instructors: [a]\n  base: main\n  provision: []\n  gate: [make]\n  limits: { minutes: 1, gate_retries: 0 }\n  autonomy: pr\n";
            let c = project(t);
            assert!(c.provision.is_empty());
            assert_eq!(c.limits.gate_retries, 0);
        }

        #[test]
        fn project_ignores_unknown_keys_inside_the_factory_block() {
            let t = edit(PROJECT, |tree| set(tree, "factory.something_else", "5"));
            assert_eq!(project(&t), project(PROJECT));
        }

        mod missing_fields {
            use super::*;

            #[test]
            fn project_missing_factory_block() {
                let errs = project_err("tracker: x\n");
                assert_one(&errs, "factory");
                assert_eq!(errs[0].message, "is missing");
                assert_eq!(errs[0].to_string(), ".dw/config.yml: factory: is missing");
            }
            #[test]
            fn project_missing_instructors() {
                project_missing("factory.instructors");
            }
            #[test]
            fn project_missing_base() {
                project_missing("factory.base");
            }
            #[test]
            fn project_missing_provision() {
                project_missing("factory.provision");
            }
            #[test]
            fn project_missing_gate() {
                project_missing("factory.gate");
            }
            #[test]
            fn project_missing_limits() {
                project_missing("factory.limits");
            }
            #[test]
            fn project_limits_minutes_defaults_to_180_when_missing() {
                let t = edit(PROJECT, |tree| remove(tree, "factory.limits.minutes"));
                assert_eq!(project(&t).limits.minutes, 180);
            }
            #[test]
            fn project_missing_limits_gate_retries() {
                project_missing("factory.limits.gate_retries");
            }
            #[test]
            fn project_missing_autonomy() {
                project_missing("factory.autonomy");
            }
        }

        mod wrong_types_and_values {
            use super::*;

            #[test]
            fn project_factory_not_a_mapping() {
                assert_one(&project_err("factory: 3\n"), "factory");
            }
            #[test]
            fn project_instructors_not_a_list() {
                project_bad("factory.instructors", "tomkaczocha");
            }
            #[test]
            fn project_instructors_empty() {
                project_bad("factory.instructors", "[]");
            }
            #[test]
            fn project_instructors_item_not_a_string() {
                let t = edit(PROJECT, |tree| set(tree, "factory.instructors", "[a, 5]"));
                assert_one(&project_err(&t), "factory.instructors[1]");
            }
            #[test]
            fn project_instructors_empty_item() {
                let t = edit(PROJECT, |tree| set(tree, "factory.instructors", "[\"\"]"));
                assert_one(&project_err(&t), "factory.instructors[0]");
            }
            #[test]
            fn project_gate_empty_item() {
                let t = edit(PROJECT, |tree| set(tree, "factory.gate", "[\"\"]"));
                assert_one(&project_err(&t), "factory.gate[0]");
            }
            #[test]
            fn project_base_not_a_string() {
                project_bad("factory.base", "[main]");
            }
            #[test]
            fn project_base_empty() {
                project_bad("factory.base", "\"\"");
            }
            #[test]
            fn project_provision_not_a_list() {
                project_bad("factory.provision", "cargo fetch");
            }
            #[test]
            fn project_provision_item_not_a_string() {
                let t = edit(PROJECT, |tree| set(tree, "factory.provision", "[{a: b}]"));
                assert_one(&project_err(&t), "factory.provision[0]");
            }
            #[test]
            fn project_gate_not_a_list() {
                project_bad("factory.gate", "cargo test");
            }
            #[test]
            fn project_gate_empty() {
                project_bad("factory.gate", "[]");
            }
            #[test]
            fn project_limits_not_a_mapping() {
                project_bad("factory.limits", "90");
            }
            #[test]
            fn project_minutes_not_an_integer() {
                project_bad("factory.limits.minutes", "\"ninety\"");
            }
            #[test]
            fn project_minutes_zero() {
                project_bad("factory.limits.minutes", "0");
            }
            #[test]
            fn project_minutes_negative() {
                project_bad("factory.limits.minutes", "-5");
            }
            #[test]
            fn project_minutes_fractional() {
                project_bad("factory.limits.minutes", "1.5");
            }
            #[test]
            fn project_minutes_written_as_90_0_is_fractional() {
                let errs = project_err(&PROJECT.replace("minutes: 90", "minutes: 90.0"));
                assert_one(&errs, "factory.limits.minutes");
                assert_eq!(errs[0].message, "must be an integer of at least 1");
            }
            #[test]
            fn project_gate_retries_not_an_integer() {
                project_bad("factory.limits.gate_retries", "many");
            }
            #[test]
            fn project_gate_retries_negative() {
                project_bad("factory.limits.gate_retries", "-1");
            }
            #[test]
            fn project_autonomy_merge_without_council_loads_as_pr_with_the_note() {
                let c = project(&edit(PROJECT, |tree| {
                    set(tree, "factory.autonomy", "merge")
                }));
                assert_eq!(c.autonomy, Autonomy::Pr);
                assert_eq!(
                    c.merge_notes,
                    vec![MergeNote {
                        field: "factory.autonomy".to_string(),
                        reason: "merge needs factory.review: council".to_string(),
                    }]
                );
            }
            #[test]
            fn project_autonomy_other_string_names_the_two_values() {
                let errs = project_err(&edit(PROJECT, |tree| {
                    set(tree, "factory.autonomy", "deploy")
                }));
                assert_one(&errs, "factory.autonomy");
                assert_eq!(
                    errs[0].message,
                    "unsupported value `deploy`; it must be `pr` or `merge`"
                );
            }
            #[test]
            fn project_autonomy_deploy_is_rejected() {
                project_bad("factory.autonomy", "deploy");
            }
            #[test]
            fn project_autonomy_not_a_string() {
                let errs = project_err(&edit(PROJECT, |tree| set(tree, "factory.autonomy", "7")));
                assert_one(&errs, "factory.autonomy");
                assert_eq!(errs[0].message, "must be a string, `pr` or `merge`");
            }
            #[test]
            fn project_key_present_with_null_is_a_type_error_not_absent() {
                let errs = project_err(&edit(PROJECT, |tree| set(tree, "factory.base", "null")));
                assert_one(&errs, "factory.base");
                assert_eq!(errs[0].message, "must be a string");
            }
        }

        #[test]
        fn project_reports_all_errors_not_just_the_first() {
            let t = edit(PROJECT, |tree| {
                remove(tree, "factory.base");
                set(tree, "factory.limits.minutes", "0");
                set(tree, "factory.autonomy", "deploy");
            });
            let errs = project_err(&t);
            assert_eq!(errs.len(), 3);
            assert_eq!(
                fields(&errs),
                ["factory.base", "factory.limits.minutes", "factory.autonomy"]
            );
        }

        #[test]
        fn project_error_texts_match_the_runner() {
            let cases: [(&str, &str, &str); 6] = [
                ("factory.limits", "90", "must be a mapping"),
                ("factory.gate", "cargo test", "must be a list of strings"),
                ("factory.gate", "[]", "must not be empty"),
                ("factory.base", "\"\"", "must not be empty"),
                ("factory.instructors", "[\"\"]", "must not be empty"),
                ("factory.limits.minutes", "\"ninety\"", "must be an integer"),
            ];
            for (path, yaml, message) in cases {
                let errs = project_err(&edit(PROJECT, |t| set(t, path, yaml)));
                assert_eq!(errs.len(), 1, "{path}: {errs:?}");
                assert_eq!(errs[0].message, message, "{path}");
                if path == "factory.instructors" {
                    assert_eq!(errs[0].field.as_deref(), Some("factory.instructors[0]"));
                }
            }
            let errs = project_err("factory: 3\n");
            assert_eq!(errs.len(), 1, "{errs:?}");
            assert_eq!(errs[0].message, "must be a mapping");
        }

        #[test]
        fn config_errors_list_each_error_on_its_own_line() {
            let t = edit(PROJECT, |tree| {
                remove(tree, "factory.base");
                set(tree, "factory.limits.minutes", "0");
                set(tree, "factory.autonomy", "deploy");
            });
            let err = parse(&t).unwrap_err();
            assert_eq!(err.file, PATH);
            assert_eq!(
                err.to_string(),
                ".dw/config.yml: factory.base: is missing\n.dw/config.yml: factory.limits.minutes: must be an integer of at least 1\n.dw/config.yml: factory.autonomy: unsupported value `deploy`; it must be `pr` or `merge`"
            );
            assert_eq!(
                parse("tracker: x\n").unwrap_err().to_string(),
                ".dw/config.yml: factory: is missing"
            );
        }

        #[test]
        fn project_errors_follow_the_runners_check_order() {
            let t = edit(PROJECT, |tree| {
                set(tree, "factory.owner", "\"\"");
                set(tree, "factory.autonomy", "deploy");
                set(tree, "factory.limits.interruption_resumes", "-1");
                set(tree, "factory.limits.checks_minutes", "0");
                remove(tree, "factory.limits.gate_retries");
                set(tree, "factory.limits.minutes", "0");
                set(tree, "factory.required_checks", "5");
                set(tree, "factory.gate", "[]");
                set(tree, "factory.provision", "5");
                set(tree, "factory.base", "\"\"");
                set(tree, "factory.instructors", "[]");
            });
            assert_eq!(
                fields(&project_err(&t)),
                [
                    "factory.instructors",
                    "factory.base",
                    "factory.provision",
                    "factory.gate",
                    "factory.required_checks",
                    "factory.limits.minutes",
                    "factory.limits.gate_retries",
                    "factory.limits.checks_minutes",
                    "factory.limits.interruption_resumes",
                    "factory.autonomy",
                    "factory.owner"
                ]
            );
        }

        #[test]
        fn project_invalid_yaml_names_the_file() {
            assert_file_level(&project_err("factory: [unclosed\n"), "not valid YAML");
        }

        #[test]
        fn project_document_not_a_mapping() {
            assert_file_level(&project_err("- a\n- b\n"), "top level must be a mapping");
            assert_file_level(&project_err(""), "top level must be a mapping");
            assert_file_level(&project_err("5\n"), "top level must be a mapping");
        }
    }

    mod format_config_error {
        use super::*;

        #[test]
        fn names_the_file_the_field_and_the_message() {
            let e = ConfigError {
                file: "/m/c.yml".into(),
                field: Some("model".into()),
                message: "is missing".into(),
            };
            assert_eq!(e.to_string(), "/m/c.yml: model: is missing");
        }

        #[test]
        fn leaves_the_field_out_of_a_file_level_error() {
            let e = ConfigError {
                file: "/m/c.yml".into(),
                field: None,
                message: "top level must be a mapping".into(),
            };
            assert_eq!(e.to_string(), "/m/c.yml: top level must be a mapping");
        }
    }

    mod foundrys_own_config {
        use super::*;

        const CONFIG: &str = include_str!("../../../../.dw/config.yml");
        const CHECK: &str = include_str!("../../../../.github/workflows/check.yml");

        fn check_names(workflow: &str) -> Vec<String> {
            let tree: Value = serde_yaml_ng::from_str(workflow).unwrap();
            let mut names = Vec::new();
            for (id, job) in tree["jobs"].as_mapping().unwrap() {
                let id = id.as_str().unwrap();
                assert!(job.get("name").is_none(), "job {id} sets a name");
                match job["strategy"]["matrix"].as_mapping() {
                    None => names.push(id.to_string()),
                    Some(matrix) => {
                        assert_eq!(
                            matrix.len(),
                            1,
                            "job {id} has a matrix of more than one key"
                        );
                        for entry in matrix.values().next().unwrap().as_sequence().unwrap() {
                            let entry = match entry {
                                Value::Number(n) => n.to_string(),
                                Value::String(s) => s.clone(),
                                other => panic!("job {id} has a matrix entry {other:?}"),
                            };
                            names.push(format!("{id} ({entry})"));
                        }
                    }
                }
            }
            names.sort();
            names
        }

        #[test]
        fn gates_in_ci_on_every_check_the_check_workflow_posts() {
            let config = parse(CONFIG).unwrap();
            assert!(config.gate_in_ci);
            let mut required = config.required_checks;
            required.sort();
            assert_eq!(required, check_names(CHECK));
        }

        fn job_of(check: &str) -> &str {
            check.split(" (").next().unwrap()
        }

        #[test]
        fn no_other_workflow_has_a_job_named_like_a_required_check() {
            let required = parse(CONFIG).unwrap().required_checks;
            let dir =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows");
            for file in std::fs::read_dir(dir).unwrap() {
                let path = file.unwrap().path();
                if path.file_name().unwrap() == "check.yml" {
                    continue;
                }
                let tree: Value =
                    serde_yaml_ng::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                for (id, job) in tree["jobs"].as_mapping().unwrap() {
                    for name in [id.as_str(), job["name"].as_str()].into_iter().flatten() {
                        assert!(
                            !required.iter().any(|r| job_of(r) == job_of(name)),
                            "{} has a job named {name}",
                            path.display()
                        );
                    }
                }
            }
        }

        const SETUP: &str = include_str!("../../../../.github/actions/setup/action.yml");
        const NEXTEST_INSTALL: &str = "cargo install cargo-nextest";

        #[test]
        fn only_a_run_on_main_saves_the_cargo_cache() {
            let tree: Value = serde_yaml_ng::from_str(SETUP).unwrap();
            let caches: Vec<&Value> = tree["runs"]["steps"]
                .as_sequence()
                .unwrap()
                .iter()
                .filter(|step| {
                    step["uses"]
                        .as_str()
                        .is_some_and(|uses| uses.starts_with("Swatinem/rust-cache@"))
                })
                .collect();
            assert_eq!(caches.len(), 1, "steps that use rust-cache");
            assert_eq!(
                caches[0]["with"]["save-if"].as_str(),
                Some("${{ inputs.save-cache == 'true' && github.ref == 'refs/heads/main' }}")
            );
        }

        fn check_steps() -> Vec<Value> {
            let tree: Value = serde_yaml_ng::from_str(CHECK).unwrap();
            tree["jobs"]
                .as_mapping()
                .unwrap()
                .values()
                .flat_map(|job| job["steps"].as_sequence().cloned().unwrap_or_default())
                .collect()
        }

        fn runs_of(steps: &[Value]) -> Vec<String> {
            steps
                .iter()
                .filter_map(|step| step["run"].as_str().map(str::to_string))
                .collect()
        }

        #[test]
        fn every_gate_command_runs_in_the_check_workflow() {
            let runs = runs_of(&check_steps());
            for command in parse(CONFIG).unwrap().gate {
                assert!(
                    runs_the_gate_command(&runs, &command),
                    "no step in check.yml runs the gate command {command}"
                );
            }
        }

        #[test]
        fn every_gate_test_run_is_built_by_the_command_before_it() {
            let gate = parse(CONFIG).unwrap().gate;
            let test_runs: Vec<usize> = (0..gate.len())
                .filter(|&at| {
                    gate[at].starts_with("cargo nextest run ") && !gate[at].ends_with(" --no-run")
                })
                .collect();
            assert!(!test_runs.is_empty(), "no gate command runs the tests");
            for at in test_runs {
                let build = format!("{} --no-run", gate[at]);
                assert_eq!(
                    at.checked_sub(1).map(|before| gate[before].as_str()),
                    Some(build.as_str()),
                    "the gate command before {}",
                    gate[at]
                );
            }
        }

        fn runs_the_gate_command(runs: &[String], command: &str) -> bool {
            let partitioned = format!("{command} --partition ");
            if runs
                .iter()
                .any(|run| run == command || run.starts_with(&partitioned))
            {
                return true;
            }
            let Some(selection) = command.strip_prefix("cargo nextest run ") else {
                return false;
            };
            if let Some(built) = selection.strip_suffix(" --no-run") {
                let build = format!("cargo nextest archive {built} --archive-file ");
                return runs.iter().any(|run| run.starts_with(&build));
            }
            let build = format!("cargo nextest archive {selection} --archive-file ");
            runs.iter()
                .filter_map(|run| run.strip_prefix(&build))
                .any(|archive| {
                    let from_it = format!("cargo nextest run --archive-file {archive} ");
                    runs.iter().any(|run| run.starts_with(&from_it))
                })
        }

        mod the_test_archive {
            use super::*;

            const COMMAND: &str = "cargo nextest run --workspace --locked";
            const BUILD: &str =
                "cargo nextest archive --workspace --locked --archive-file nextest.tar.zst";
            const RUN: &str = "cargo nextest run --archive-file nextest.tar.zst --workspace-remap . --extract-to . --extract-overwrite --partition hash:${{ matrix.partition }}/4";

            fn steps_of(job: &str) -> Vec<Value> {
                let tree: Value = serde_yaml_ng::from_str(CHECK).unwrap();
                tree["jobs"][job]["steps"]
                    .as_sequence()
                    .unwrap_or_else(|| panic!("check.yml has a {job} job"))
                    .clone()
            }

            fn commands_of(job: &str) -> Vec<String> {
                runs_of(&steps_of(job))
                    .into_iter()
                    .filter(|run| !run.starts_with("echo "))
                    .collect()
            }

            fn artifact_step(job: &str, action: &str) -> (usize, Value) {
                let steps = steps_of(job);
                let mut found = steps.iter().enumerate().filter(|(_, step)| {
                    step["uses"]
                        .as_str()
                        .is_some_and(|uses| uses.starts_with(action))
                });
                let (at, step) = found
                    .next()
                    .unwrap_or_else(|| panic!("no step of {job} uses {action}"));
                assert!(found.next().is_none(), "{job} uses {action} twice");
                (at, step["with"].clone())
            }

            fn position(job: &str, command: &str) -> usize {
                steps_of(job)
                    .iter()
                    .position(|step| step["run"].as_str() == Some(command))
                    .unwrap_or_else(|| panic!("no step of {job} runs {command}"))
            }

            #[test]
            fn a_gate_command_counts_as_run_whole_split_or_from_an_archive_of_the_same_tests() {
                let split = format!("{COMMAND} --partition hash:1/4");
                for runs in [
                    &[COMMAND][..],
                    &[split.as_str()][..],
                    &[BUILD, RUN][..],
                    &[RUN, BUILD][..],
                ] {
                    let runs: Vec<String> = runs.iter().map(ToString::to_string).collect();
                    assert!(runs_the_gate_command(&runs, COMMAND), "{runs:?}");
                }
            }

            #[test]
            fn a_gate_command_that_no_step_runs_in_either_form_is_missing() {
                let one_crate =
                    "cargo nextest archive -p foundryd --locked --archive-file nextest.tar.zst";
                let other_archive = "cargo nextest run --archive-file other.tar.zst --extract-to .";
                for runs in [
                    &[][..],
                    &["cargo nextest run -p foundryd --locked"][..],
                    &[BUILD][..],
                    &[RUN][..],
                    &[one_crate, RUN][..],
                    &[BUILD, other_archive][..],
                ] {
                    let runs: Vec<String> = runs.iter().map(ToString::to_string).collect();
                    assert!(!runs_the_gate_command(&runs, COMMAND), "{runs:?}");
                }
                let runs = [BUILD.to_string(), RUN.to_string()];
                assert!(!runs_the_gate_command(
                    &runs,
                    "cargo test --workspace --doc --locked"
                ));
            }

            #[test]
            fn a_gate_command_that_only_builds_counts_as_run_by_the_archive_of_the_same_tests() {
                let command = format!("{COMMAND} --no-run");
                for runs in [&[BUILD][..], &[BUILD, RUN][..]] {
                    let runs: Vec<String> = runs.iter().map(ToString::to_string).collect();
                    assert!(runs_the_gate_command(&runs, &command), "{runs:?}");
                }
            }

            #[test]
            fn a_gate_command_that_only_builds_is_missing_without_an_archive_of_the_same_tests() {
                let command = format!("{COMMAND} --no-run");
                let one_crate =
                    "cargo nextest archive -p foundryd --locked --archive-file nextest.tar.zst";
                for runs in [&[][..], &[one_crate][..], &[RUN][..], &[one_crate, RUN][..]] {
                    let runs: Vec<String> = runs.iter().map(ToString::to_string).collect();
                    assert!(!runs_the_gate_command(&runs, &command), "{runs:?}");
                }
            }

            #[test]
            fn is_built_once_and_uploaded_by_test_build() {
                assert_eq!(commands_of("test-build"), [BUILD]);
                let built = runs_of(&check_steps())
                    .into_iter()
                    .filter(|run| run.contains("cargo nextest archive"))
                    .count();
                assert_eq!(built, 1, "steps that build an archive");
                let (at, upload) = artifact_step("test-build", "actions/upload-artifact@");
                assert!(at > position("test-build", BUILD), "uploads what it built");
                assert_eq!(upload["path"].as_str(), Some("nextest.tar.zst"));
                assert_eq!(upload["if-no-files-found"].as_str(), Some("error"));
            }

            #[test]
            fn is_all_that_a_test_partition_runs() {
                let commands = commands_of("test");
                assert_eq!(
                    commands,
                    ["rustup toolchain install", "mkdir -p target/tmp", RUN]
                );
                let (_, upload) = artifact_step("test-build", "actions/upload-artifact@");
                let (at, download) = artifact_step("test", "actions/download-artifact@");
                assert!(at < position("test", RUN), "downloads what it runs");
                assert!(upload["name"].as_str().is_some());
                assert_eq!(download["name"], upload["name"]);
                assert!(download.get("path").is_none(), "{download:?}");

                let tree: Value = serde_yaml_ng::from_str(CHECK).unwrap();
                let partitions = tree["jobs"]["test"]["strategy"]["matrix"]["partition"]
                    .as_sequence()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_u64)
                    .collect::<Vec<_>>();
                assert_eq!(partitions, [1, 2, 3, 4]);
            }
        }

        #[test]
        fn every_provision_command_runs_in_the_setup_action() {
            let tree: Value = serde_yaml_ng::from_str(SETUP).unwrap();
            let runs = runs_of(tree["runs"]["steps"].as_sequence().unwrap());
            for command in parse(CONFIG).unwrap().provision {
                if command.starts_with(NEXTEST_INSTALL) {
                    continue;
                }
                assert!(
                    runs.contains(&command),
                    "no step in the setup action runs the provision command {command}"
                );
            }
        }

        #[test]
        fn every_job_installs_the_nextest_version_provision_installs() {
            let provision = parse(CONFIG).unwrap().provision;
            let install = provision
                .iter()
                .find(|c| c.starts_with(NEXTEST_INSTALL))
                .expect("factory.provision installs cargo-nextest");
            let mut words = install.split_whitespace();
            words.by_ref().find(|w| *w == "--version");
            let version = words.next().expect("the nextest install names a --version");
            let tools: Vec<String> = check_steps()
                .iter()
                .filter_map(|step| step["with"]["tool"].as_str())
                .filter(|tool| tool.starts_with("cargo-nextest@"))
                .map(str::to_string)
                .collect();
            assert_eq!(tools.len(), 4, "steps installing cargo-nextest: {tools:?}");
            for tool in tools {
                assert_eq!(
                    tool,
                    format!("cargo-nextest@{version}"),
                    "a check.yml step installs {tool}, factory.provision installs {version}"
                );
            }
        }

        pub(super) fn contains_ident(text: &str, ident: &str) -> bool {
            let bytes = text.as_bytes();
            let mut start = 0;
            while let Some(offset) = text[start..].find(ident) {
                let pos = start + offset;
                let before_ok =
                    pos == 0 || !(bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_');
                let end = pos + ident.len();
                let after_ok = end == bytes.len()
                    || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
                if before_ok && after_ok {
                    return true;
                }
                start = end;
            }
            false
        }

        #[test]
        fn release_cfg_filter_matches_every_src_module_that_checks_release_mode() {
            let needle = concat!("debug_", "assertions");
            let src_modules = src_modules_with(|text| contains_ident(text, needle));

            let tree: Value = serde_yaml_ng::from_str(CHECK).unwrap();
            let steps = tree["jobs"]["release-cfg"]["steps"].as_sequence().unwrap();
            let run = steps
                .iter()
                .filter_map(|step| step["run"].as_str())
                .find(|run| run.contains("cargo nextest run --cargo-profile release-cfg"))
                .expect("release-cfg job runs cargo nextest with --cargo-profile release-cfg");
            let rest = run
                .split_once("-E 'test(/^(")
                .expect("release-cfg nextest filter uses -E 'test(/^(...)::/)'")
                .1;
            let (alternation, _) = rest
                .split_once(")::/)'")
                .expect("release-cfg nextest filter closes with )::/)'");
            let parts: Vec<&str> = alternation.split('|').collect();
            let filtered: std::collections::BTreeSet<String> =
                parts.iter().map(|s| (*s).to_string()).collect();
            assert_eq!(
                parts.len(),
                filtered.len(),
                "release-cfg -E filter contains duplicate modules: {alternation}"
            );
            assert_eq!(
                filtered, src_modules,
                "release-cfg -E filter must match the top-level foundryd/src modules branching on {needle}"
            );
        }
    }

    mod the_tests_macos_check_leaves_out {
        use super::*;

        const CHECK: &str = include_str!("../../../../.github/workflows/check.yml");
        const LEFT_OUT: &str = concat!("not(macos_", "check)");
        const SETS_IT: &str = "--cfg macos_check";
        const LINT_BUILDS: &str = "cargo check -p foundryd --lib --profile test --locked";
        const COMPILED_EVERYWHERE: [(&str, &str); 2] = [
            ("factory/ledger/mod.rs", "testing"),
            ("factory/vims/rules.rs", "testing"),
        ];

        fn leaves_out(text: &str) -> bool {
            text.contains(LEFT_OUT)
        }

        fn module_named_by(item: &str) -> Option<&str> {
            let item = match item.strip_prefix("pub") {
                Some(rest) if rest.starts_with('(') => rest.split_once(')')?.1,
                Some(rest) => rest,
                None => item,
            };
            item.trim_start()
                .strip_prefix("mod ")?
                .split([' ', ';', '{'])
                .next()
        }

        fn test_modules_macos_check_compiles(text: &str) -> Vec<&str> {
            let line_that_leaves_out = format!("#[cfg({LEFT_OUT})]");
            let lines: Vec<&str> = text.lines().map(str::trim).collect();
            let mut compiled = Vec::new();
            for (at, _) in lines
                .iter()
                .enumerate()
                .filter(|(_, line)| **line == "#[cfg(test)]")
            {
                let mut in_attribute = false;
                let mut left_out = false;
                for line in &lines[at + 1..] {
                    left_out |= *line == line_that_leaves_out;
                    if in_attribute || line.starts_with("#[") {
                        in_attribute = !line.ends_with(']');
                    } else if !line.is_empty() && !line.starts_with("//") {
                        compiled.extend(module_named_by(line).filter(|_| !left_out));
                        break;
                    }
                }
            }
            compiled
        }

        pub(super) fn macos_modules() -> BTreeSet<String> {
            let tree: Value = serde_yaml_ng::from_str(CHECK).unwrap();
            let modules = tree["jobs"]["macos-check"]["steps"]
                .as_sequence()
                .unwrap()
                .iter()
                .find_map(|step| step["env"]["MACOS_MODULES"].as_str())
                .expect("a macos-check step sets MACOS_MODULES");
            modules.split('|').map(str::to_string).collect()
        }

        #[test]
        fn none_is_in_a_module_macos_check_runs() {
            let left_out = src_modules_with(leaves_out);
            for module in ["api", "factory"] {
                assert!(
                    left_out.contains(module),
                    "no test in {module} is left out: {left_out:?}"
                );
            }
            let lost: Vec<String> = macos_modules().intersection(&left_out).cloned().collect();
            assert!(
                lost.is_empty(),
                "MACOS_MODULES names {lost:?}, whose tests macos-check does not compile: take the \
                 cfg({LEFT_OUT}) attributes out of them"
            );
        }

        #[test]
        fn none_is_in_the_holder_or_a_test_binary() {
            for dir in ["../foundry-holder", "tests"] {
                let files = rs_files_with(&crate_dir().join(dir), leaves_out);
                assert!(
                    files.is_empty(),
                    "macos-check runs every test under {dir} and does not compile the ones in \
                     {files:?}: take the cfg({LEFT_OUT}) attributes out of them"
                );
            }
        }

        #[test]
        fn each_test_module_in_api_and_factory_is_left_out() {
            let src = crate_dir().join("src");
            let mut compiled = Vec::new();
            for folder in ["api", "factory"] {
                for file in rs_files_with(&src.join(folder), |_| true) {
                    let text = std::fs::read_to_string(&file).unwrap();
                    let path = file.strip_prefix(&src).unwrap().to_str().unwrap();
                    for module in test_modules_macos_check_compiles(&text) {
                        compiled.push((path.to_string(), module.to_string()));
                    }
                }
            }
            for (path, module) in COMPILED_EVERYWHERE {
                let at = compiled
                    .iter()
                    .position(|(p, m)| p == path && m == module)
                    .unwrap_or_else(|| {
                        panic!(
                            "COMPILED_EVERYWHERE names {module} in {path}, which is not there or \
                             has the cfg({LEFT_OUT}) line: take the entry out"
                        )
                    });
                compiled.remove(at);
            }
            compiled.sort();
            assert!(
                compiled.is_empty(),
                "macos-check compiles these test modules and runs none of them: {compiled:?}. Put \
                 #[cfg({LEFT_OUT})] on a line of its own under #[cfg(test)]"
            );
        }

        #[test]
        fn the_scan_sees_each_way_a_test_module_is_written() {
            let line = format!("#[cfg({LEFT_OUT})]\n");
            for (item, compiled) in [
                ("mod plain {\n}", Some("plain")),
                ("pub mod public {\n}", Some("public")),
                ("pub(crate) mod in_crate {\n}", Some("in_crate")),
                ("pub(super) mod in_parent {\n}", Some("in_parent")),
                ("mod in_a_file;", Some("in_a_file")),
                ("#[path = \"a/b.rs\"]\nmod at_a_path;", Some("at_a_path")),
                (
                    "#[cfg_attr(macos_check, allow(dead_code))]\nmod allowed {\n}",
                    Some("allowed"),
                ),
                (
                    "#[cfg_attr(\n    macos_check,\n    allow(dead_code)\n)]\nmod long {\n}",
                    Some("long"),
                ),
                ("/// Doubles.\n\nmod described {\n}", Some("described")),
                ("use super::*;\nmod after_a_use {\n}", None),
                ("fn helper() {}\nmod after_a_fn {\n}", None),
                ("pub(crate) seen: usize,", None),
                ("modules: usize,", None),
            ] {
                for indent in ["", "    "] {
                    let written = |text: &str| {
                        text.lines()
                            .map(|line| format!("{indent}{line}\n"))
                            .collect::<String>()
                    };
                    let without = written(&format!("#[cfg(test)]\n{item}"));
                    assert_eq!(
                        test_modules_macos_check_compiles(&without),
                        Vec::from_iter(compiled),
                        "{without}"
                    );
                    let with = written(&format!("#[cfg(test)]\n{line}{item}"));
                    assert!(
                        test_modules_macos_check_compiles(&with).is_empty(),
                        "{with}"
                    );
                }
            }

            let two = format!("#[cfg(test)]\n{line}mod first {{\n}}\n#[cfg(test)]\nmod second;\n");
            assert_eq!(test_modules_macos_check_compiles(&two), ["second"]);
            let below = format!("#[cfg(test)]\n#[path = \"a.rs\"]\n{line}mod below;\n");
            assert!(test_modules_macos_check_compiles(&below).is_empty());
            assert!(test_modules_macos_check_compiles("mod untested {\n}\n").is_empty());
        }

        fn lint_steps_that_run(command: &str) -> Vec<Value> {
            let tree: Value = serde_yaml_ng::from_str(CHECK).unwrap();
            tree["jobs"]["lint"]["steps"]
                .as_sequence()
                .unwrap()
                .iter()
                .filter(|step| step["run"].as_str() == Some(command))
                .cloned()
                .collect()
        }

        #[test]
        fn lint_builds_the_library_tests_without_them_when_a_rust_file_changed() {
            let steps = lint_steps_that_run(LINT_BUILDS);
            assert_eq!(steps.len(), 1, "lint steps that run {LINT_BUILDS}");
            assert_eq!(
                steps[0]["if"].as_str(),
                Some("needs.changes.outputs.rust == 'true'")
            );
            assert_eq!(steps[0]["env"]["RUSTFLAGS"].as_str(), Some(SETS_IT));
        }

        #[test]
        fn only_macos_check_and_one_lint_step_leave_them_out() {
            let workflows =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows");
            let mut setters = Vec::new();
            for file in std::fs::read_dir(workflows).unwrap() {
                let path = file.unwrap().path();
                let text = std::fs::read_to_string(&path).unwrap();
                let name = path.file_name().unwrap().to_str().unwrap().to_string();
                setters.extend(text.matches(SETS_IT).map(|_| name.clone()));
            }
            assert_eq!(setters, ["check.yml", "check.yml"]);
            let tree: Value = serde_yaml_ng::from_str(CHECK).unwrap();
            assert_eq!(
                tree["jobs"]["macos-check"]["env"]["RUSTFLAGS"].as_str(),
                Some(SETS_IT)
            );
            let lint_sets_it: Vec<Value> = lint_steps_that_run(LINT_BUILDS)
                .into_iter()
                .filter(|step| step["env"]["RUSTFLAGS"].as_str() == Some(SETS_IT))
                .collect();
            assert_eq!(lint_sets_it.len(), 1, "{lint_sets_it:?}");
        }
    }

    mod the_changes_job {
        use super::foundrys_own_config::contains_ident;
        use super::the_tests_macos_check_leaves_out::macos_modules;
        use super::*;
        use std::collections::BTreeMap;
        use std::path::{Path, PathBuf};
        use std::process::Command;

        const CHECK: &str = include_str!("../../../../.github/workflows/check.yml");
        const FLAGS: [&str; 5] = ["rust", "web", "e2e", "release_cfg", "macos"];
        const JOBS: [(&str, &str); 7] = [
            ("lint", "rust"),
            ("test-build", "rust"),
            ("test", "rust"),
            ("release-cfg", "release_cfg"),
            ("e2e", "e2e"),
            ("web", "web"),
            ("macos-check", "macos"),
        ];
        const INDEX_PAGES: [&str; 2] = ["README.md", "docs/specs/README.md"];

        fn jobs() -> Value {
            serde_yaml_ng::from_str::<Value>(CHECK).unwrap()["jobs"].clone()
        }

        fn flags_step() -> Value {
            jobs()["changes"]["steps"]
                .as_sequence()
                .expect("check.yml has a changes job")
                .iter()
                .find(|step| step["id"].as_str() == Some("flags"))
                .expect("a step of the changes job has the id flags")
                .clone()
        }

        fn listed(name: &str) -> BTreeSet<String> {
            flags_step()["env"][name]
                .as_str()
                .unwrap_or_else(|| panic!("the flags step sets {name}"))
                .split('|')
                .map(str::to_string)
                .collect()
        }

        #[test]
        fn names_the_modules_and_test_binaries_macos_check_runs() {
            assert_eq!(listed("MACOS_MODULES"), macos_modules());

            let jobs = jobs();
            let mut runs = 0;
            for step in jobs["macos-check"]["steps"].as_sequence().unwrap() {
                let Some(run) = step["run"].as_str().filter(|run| run.contains("--test ")) else {
                    continue;
                };
                runs += 1;
                let binaries: BTreeSet<String> = run
                    .split("--test ")
                    .skip(1)
                    .map(|rest| rest.split_whitespace().next().unwrap().to_string())
                    .collect();
                assert_eq!(listed("MACOS_TESTS"), binaries, "{run}");
            }
            assert_eq!(runs, 3, "macos-check steps that name test binaries");
        }

        #[test]
        fn names_the_modules_release_cfg_tests() {
            let needle = concat!("debug_", "assertions");
            assert_eq!(
                listed("RELEASE_CFG_MODULES"),
                src_modules_with(|text| contains_ident(text, needle))
            );
        }

        #[test]
        fn names_every_check_the_factory_requires() {
            let required = parse(include_str!("../../../../.dw/config.yml"))
                .unwrap()
                .required_checks;
            assert_eq!(listed("CHECKS"), required.into_iter().collect());
        }

        fn git(dir: &Path, args: &[&str]) -> String {
            let out = Command::new("git")
                .args([
                    "-c",
                    "user.name=Foundry Test",
                    "-c",
                    "user.email=test@foundry.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "init.defaultBranch=main",
                ])
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        }

        fn commit(dir: &Path, path: &str) -> String {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, path).unwrap();
            git(dir, &["add", "--", path]);
            git(dir, &["commit", "-q", "-m", path]);
            git(dir, &["rev-parse", "HEAD"])
        }

        fn repo() -> (tempfile::TempDir, String) {
            let dir = tempfile::tempdir().unwrap();
            git(dir.path(), &["init", "-q"]);
            let base = commit(dir.path(), "LICENSE");
            (dir, base)
        }

        struct Event<'a> {
            name: &'a str,
            git_ref: &'a str,
            base: &'a str,
            head: &'a str,
            sha: &'a str,
        }

        fn pull_request<'a>(base: &'a str, head: &'a str) -> Event<'a> {
            Event {
                name: "pull_request",
                git_ref: "refs/pull/1/merge",
                base,
                head,
                sha: head,
            }
        }

        fn push<'a>(git_ref: &'a str, sha: &'a str) -> Event<'a> {
            Event {
                name: "push",
                git_ref,
                base: "",
                head: "",
                sha,
            }
        }

        const GH: &str = r#"gh() {
            printf '%s\n' "$@" >"$GH_ASKED"
            if [ -n "${GH_ANSWERS_DIR:-}" ]; then
                local rest="${2#*commits/}"
                local sha="${rest%%/*}"
                local file="$GH_ANSWERS_DIR/$sha"
                [ -f "$file" ] || return 1
                local ans
                ans=$(cat "$file")
                [ "$ans" = "none" ] && return 1
                [ -n "$ans" ] && printf '%s\n' "$ans"
                return 0
            fi
            [ "$GH_ANSWER" != none ] && printf '%s\n' "$GH_ANSWER"
        }
        "#;

        fn every_check_but(name: &str, conclusion: Option<&str>) -> String {
            let required = parse(include_str!("../../../../.dw/config.yml"))
                .unwrap()
                .required_checks;
            assert!(name.is_empty() || required.iter().any(|check| check == name));
            required
                .iter()
                .filter_map(|check| match check == name {
                    true => conclusion.map(|conclusion| format!("{conclusion} {check}")),
                    false => Some(format!("success {check}")),
                })
                .collect::<Vec<_>>()
                .join("\n")
        }

        fn every_check_passed() -> String {
            every_check_but("", None)
        }

        fn flags_set(dir: &Path, event: &Event) -> Vec<&'static str> {
            flags_set_on(dir, event, &every_check_passed())
        }

        fn flags_set_on(dir: &Path, event: &Event, checks: &str) -> Vec<&'static str> {
            run_flags_step(dir, event, Some(checks), None)
        }

        fn flags_set_by_commit(
            dir: &Path,
            event: &Event,
            answers: &[(&str, &str)],
        ) -> Vec<&'static str> {
            let answers_dir = dir.join(".git/gh-answers");
            let _ = std::fs::remove_dir_all(&answers_dir);
            std::fs::create_dir_all(&answers_dir).unwrap();
            for (sha, answer) in answers {
                std::fs::write(answers_dir.join(sha), answer).unwrap();
            }
            run_flags_step(dir, event, None, Some(&answers_dir))
        }

        fn run_flags_step(
            dir: &Path,
            event: &Event,
            checks: Option<&str>,
            answers_dir: Option<&Path>,
        ) -> Vec<&'static str> {
            let step = flags_step();
            assert_eq!(step["shell"].as_str(), Some("bash"));
            let output = dir.join(".git/flags");
            std::fs::write(&output, "").unwrap();
            let mut script = Command::new("bash");
            script
                .args(["--noprofile", "--norc", "-eo", "pipefail", "-c"])
                .arg(format!("{GH}{}", step["run"].as_str().unwrap()))
                .current_dir(dir)
                .env("GH_ASKED", dir.join(".git/asked"))
                .env("GITHUB_REPOSITORY", "o/r")
                .env("GITHUB_OUTPUT", &output);
            if let Some(checks) = checks {
                script.env("GH_ANSWER", checks);
            }
            if let Some(answers_dir) = answers_dir {
                script.env("GH_ANSWERS_DIR", answers_dir);
            }
            for (name, value) in step["env"].as_mapping().unwrap() {
                let value = match value.as_str().unwrap() {
                    "${{ github.event_name }}" => event.name,
                    "${{ github.ref }}" => event.git_ref,
                    "${{ github.event.pull_request.base.sha }}" => event.base,
                    "${{ github.event.pull_request.head.sha }}" => event.head,
                    "${{ github.sha }}" => event.sha,
                    "${{ github.token }}" => "not-a-token",
                    value => {
                        assert!(!value.contains("${{"), "no value for {value}");
                        value
                    }
                };
                script.env(name.as_str().unwrap(), value);
            }
            let ran = script.output().unwrap();
            assert!(
                ran.status.success(),
                "{}",
                String::from_utf8_lossy(&ran.stderr)
            );
            let written = std::fs::read_to_string(&output).unwrap();
            let written: BTreeMap<&str, &str> = written
                .lines()
                .map(|line| line.split_once('=').unwrap())
                .collect();
            assert_eq!(
                written.keys().copied().collect::<BTreeSet<_>>(),
                BTreeSet::from(FLAGS)
            );
            FLAGS
                .into_iter()
                .filter(|flag| match written[flag] {
                    "true" => true,
                    "false" => false,
                    other => panic!("{flag} is {other}"),
                })
                .collect()
        }

        #[test]
        fn sets_the_flags_of_the_suites_a_path_can_break() {
            const RUST: &[&str] = &["rust", "e2e"];
            const WEB: &[&str] = &["web", "e2e"];
            const BOTH: &[&str] = &["rust", "web", "e2e"];
            const MACOS: &[&str] = &["rust", "e2e", "macos"];
            const RELEASE_CFG: &[&str] = &["rust", "e2e", "release_cfg", "macos"];
            let cases: [(&str, &[&str]); 52] = [
                ("README.md", BOTH),
                ("docs/specs/README.md", BOTH),
                ("docs/install.md", BOTH),
                ("docs/adr/0001-no-code-comments.md", BOTH),
                ("docs/code-map.md", BOTH),
                ("docs/codex-contract.md", BOTH),
                ("docs/web/notes.md", WEB),
                ("docs/adrift.md", WEB),
                ("docs/guide/images/board.png", WEB),
                ("docs/runbooks/board.png", &[]),
                ("docs/specs/board.html", &[]),
                ("guide/README.md", &[]),
                ("AGENTS.md", &[]),
                (".dw/notes.md", &[]),
                ("docs/specs/ci-gate.md", WEB),
                ("docs/specs/flow-board/flow.html", WEB),
                ("docs/specs/ai-accounts/accounts.png", &["e2e"]),
                ("web/src/App.vue", BOTH),
                ("web/src/caf\u{e9}.ts", BOTH),
                ("web/src/routing.ts", BOTH),
                ("web/src/branch_cases.json", BOTH),
                ("crates/foundryd/src/factory/status.rs", BOTH),
                ("crates/foundryd/src/attention.rs", BOTH),
                ("crates/foundryd/src/raise.rs", BOTH),
                ("crates/foundryd/src/factory/raise.rs", RUST),
                ("crates/foundryd/src/factory/gate.rs", RUST),
                ("crates/foundryd/src/api/director.rs", RUST),
                ("crates/foundryd/src/session_keys.rs", RUST),
                ("crates/foundryd/tests/no_comments.rs", RUST),
                ("crates/foundryd/src/lib.rs", MACOS),
                ("crates/foundryd/src/main.rs", MACOS),
                ("crates/foundryd/src/process.rs", MACOS),
                ("crates/foundryd/src/accounts.rs", MACOS),
                ("crates/foundryd/src/storage.rs", MACOS),
                ("crates/foundryd/src/test_env.rs", MACOS),
                ("crates/foundryd/src/workspaces/writable.rs", MACOS),
                ("crates/foundryd/src/secrets.rs", RELEASE_CFG),
                ("crates/foundryd/src/daemon/listen.rs", RELEASE_CFG),
                ("crates/foundryd/tests/cli.rs", MACOS),
                ("crates/foundryd/tests/update.rs", MACOS),
                ("crates/foundry-proto/src/lib.rs", RELEASE_CFG),
                ("crates/foundry-holder/tests/holder.rs", RELEASE_CFG),
                ("crates/foundry-fake-agent/src/grok.rs", RELEASE_CFG),
                ("Cargo.toml", &FLAGS),
                ("Cargo.lock", &FLAGS),
                ("crates/foundryd/Cargo.toml", &FLAGS),
                ("rust-toolchain.toml", &FLAGS),
                (".config/nextest.toml", &FLAGS),
                (".github/workflows/release.yml", &FLAGS),
                (".github/actions/setup/action.yml", &FLAGS),
                (".dw/config.yml", &FLAGS),
                ("docs/Cargo.toml.md", WEB),
            ];
            let (dir, mut base) = repo();
            for (path, flags) in cases {
                let head = commit(dir.path(), path);
                assert_eq!(
                    flags_set(dir.path(), &pull_request(&base, &head)),
                    flags,
                    "{path}"
                );
                base = head;
            }
        }

        fn delete(dir: &Path, path: &str) -> String {
            git(dir, &["rm", "-q", "--", path]);
            git(dir, &["commit", "-q", "-m", "delete"]);
            git(dir, &["rev-parse", "HEAD"])
        }

        #[test]
        fn a_deleted_file_sets_the_web_and_e2e_flags_whatever_its_path_and_an_edited_one_does_not()
        {
            for (path, edited, deleted) in [
                (
                    "crates/foundryd/src/api/council_settings.rs",
                    &["rust", "e2e"][..],
                    &["rust", "web", "e2e"][..],
                ),
                ("docs/feature-map/launch.sh", &[], &["web", "e2e"]),
                ("AGENTS.md", &[], &["web", "e2e"]),
            ] {
                let (dir, _) = repo();
                let base = commit(dir.path(), path);
                std::fs::write(dir.path().join(path), "edited").unwrap();
                git(dir.path(), &["commit", "-q", "-a", "-m", "edit"]);
                let head = git(dir.path(), &["rev-parse", "HEAD"]);
                let event = pull_request(&base, &head);
                assert_eq!(flags_set(dir.path(), &event), edited, "{path} edited");

                let gone = delete(dir.path(), path);
                for event in [
                    pull_request(&head, &gone),
                    push("refs/heads/foundry-queue/2515-1", &gone),
                ] {
                    let flags = flags_set(dir.path(), &event);
                    assert_eq!(flags, deleted, "{path} deleted, {}", event.name);
                }
            }
        }

        #[test]
        fn every_path_the_readme_and_the_spec_index_name_sets_the_web_flag_when_deleted() {
            let root = root();
            let mut named = BTreeSet::new();
            for page in INDEX_PAGES {
                let text = std::fs::read_to_string(root.join(page)).unwrap();
                for prose in text.split("```").step_by(2) {
                    let spans = prose.split('`').skip(1).step_by(2);
                    named.extend(
                        spans
                            .filter(|name| name.contains('/') && !name.starts_with('/'))
                            .filter(|name| root.join(name).exists())
                            .map(|name| match root.join(name).is_dir() {
                                true => format!("{}/a", name.trim_end_matches('/')),
                                false => name.to_string(),
                            }),
                    );
                }
            }
            for known in [
                "crates/foundryd/src/api/council_settings.rs",
                "docs/feature-map/launch.sh",
            ] {
                assert!(named.contains(known), "{known} is not in {named:?}");
            }
            let (dir, _) = repo();
            for path in &named {
                let file = dir.path().join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, path).unwrap();
            }
            git(dir.path(), &["add", "."]);
            git(dir.path(), &["commit", "-q", "-m", "named"]);
            let mut base = git(dir.path(), &["rev-parse", "HEAD"]);
            for path in &named {
                let head = delete(dir.path(), path);
                let flags = flags_set(dir.path(), &pull_request(&base, &head));
                assert!(flags.contains(&"web"), "{path} deleted sets {flags:?}");
                base = head;
            }
        }

        #[test]
        fn a_module_file_moved_out_of_a_listed_module_still_sets_its_flags() {
            let (dir, _) = repo();
            let base = commit(dir.path(), "crates/foundryd/src/secrets/keys.rs");
            std::fs::create_dir_all(dir.path().join("docs")).unwrap();
            git(
                dir.path(),
                &["mv", "crates/foundryd/src/secrets/keys.rs", "docs/keys.rs"],
            );
            git(dir.path(), &["commit", "-q", "-m", "move"]);
            let head = git(dir.path(), &["rev-parse", "HEAD"]);
            assert_eq!(
                flags_set(dir.path(), &pull_request(&base, &head)),
                ["rust", "web", "e2e", "release_cfg", "macos"]
            );
        }

        #[test]
        fn a_pull_request_counts_its_own_commits_and_not_the_ones_its_base_gained() {
            let (dir, fork) = repo();
            commit(dir.path(), "docs/a.md");
            let head = commit(dir.path(), "web/b.ts");
            git(dir.path(), &["checkout", "-q", "--detach", &fork]);
            let base = commit(dir.path(), "crates/foundryd/src/secrets.rs");
            assert_eq!(
                flags_set(dir.path(), &pull_request(&base, &head)),
                ["rust", "web", "e2e"]
            );
        }

        #[test]
        fn a_queue_candidate_counts_what_it_adds_to_its_parent() {
            let (dir, _) = repo();
            commit(dir.path(), "crates/foundryd/src/secrets.rs");
            let candidate = commit(dir.path(), "web/a.ts");
            let event = push("refs/heads/foundry-queue/2515-1", &candidate);
            assert_eq!(flags_set(dir.path(), &event), ["rust", "web", "e2e"]);
        }

        #[test]
        fn every_flag_is_set_when_a_check_did_not_pass_on_the_commit_a_change_is_built_on() {
            let (dir, fork) = repo();
            let head = commit(dir.path(), "docs/specs/a.png");
            git(dir.path(), &["checkout", "-q", "--detach", &fork]);
            let base = commit(dir.path(), "docs/specs/b.png");
            for event in [
                pull_request(&base, &head),
                push("refs/heads/foundry-queue/2515-1", &head),
            ] {
                for (checks, flags) in [
                    (every_check_passed().as_str(), &[][..]),
                    ("success changes\npending test (1)", &FLAGS[..]),
                    ("success changes", &FLAGS[..]),
                    ("success lint\nfailure web\npending e2e", &FLAGS[..]),
                    ("timed_out lint\nsuccess web", &FLAGS[..]),
                    ("success lint\ncancelled web", &FLAGS[..]),
                    ("skipped lint\nsuccess web", &FLAGS[..]),
                    ("", &FLAGS[..]),
                    ("none", &FLAGS[..]),
                ] {
                    assert_eq!(
                        flags_set_on(dir.path(), &event, checks),
                        flags,
                        "{} on {checks:?}",
                        event.name
                    );
                    assert_eq!(
                        std::fs::read_to_string(dir.path().join(".git/asked")).unwrap(),
                        format!(
                            "api\nrepos/o/r/commits/{fork}/check-runs?per_page=100&filter=latest&app_id=15368\n--jq\n.check_runs[] | (.conclusion // \"pending\") + \" \" + .name\n"
                        )
                    );
                }
            }
        }

        #[test]
        fn every_flag_is_set_when_no_first_parent_has_finished_checks() {
            let (dir, tip) = repo();
            let ahead = commit(dir.path(), "docs/specs/a.png");
            let head = commit(dir.path(), "docs/specs/b.png");
            let candidate = "refs/heads/foundry-queue/2515-1";
            let unfinished = [
                every_check_but("test (3)", Some("pending")),
                every_check_but("test (3)", None),
                every_check_but("changes", None),
                every_check_but("test (3)", None) + "\nsuccess test (3) again\nsuccess test",
                "success changes".to_string(),
                format!("{}\npending lint", every_check_passed()),
            ];

            for event in [pull_request(&tip, &head), push(candidate, &ahead)] {
                let flags = |answer: &str| flags_set_on(dir.path(), &event, answer);
                for answer in &unfinished {
                    assert_eq!(flags(answer), FLAGS, "{} on {answer:?}", event.name);
                }
                assert_eq!(flags(&every_check_passed()), [""; 0], "{}", event.name);
            }

            for answer in &unfinished {
                assert_eq!(
                    flags_set_on(dir.path(), &push(candidate, &head), answer),
                    FLAGS,
                    "a candidate built on the candidate ahead of it, on {answer:?}"
                );
            }
        }

        #[test]
        fn reads_check_runs_and_can_write_nothing() {
            let permissions = serde_yaml_ng::to_string(&jobs()["changes"]["permissions"]).unwrap();
            assert_eq!(permissions, "contents: read\nchecks: read\n");
        }

        fn root() -> PathBuf {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(2)
                .unwrap()
                .to_path_buf()
        }

        fn sources(dir: &Path, kinds: &[&str], found: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let name = entry.file_name();
                if entry.file_type().unwrap().is_dir() {
                    if name != "node_modules" && name != "dist" && name != "target" {
                        sources(&path, kinds, found);
                    }
                } else if kinds
                    .iter()
                    .any(|kind| path.extension() == Some(kind.as_ref()))
                {
                    found.push(path);
                }
            }
        }

        fn repo_file(root: &Path, from: &Path, relative: &str) -> Option<String> {
            let mut path = from.to_path_buf();
            for part in relative.split('/') {
                match part {
                    ".." => {
                        path.pop();
                    }
                    part => path.push(part),
                }
            }
            let inside = path.strip_prefix(root).ok()?.to_str()?.to_string();
            path.is_file().then_some(inside)
        }

        fn quoted<'a>(text: &'a str, start: &'a str) -> impl Iterator<Item = &'a str> {
            text.split('"').filter(move |part| part.starts_with(start))
        }

        fn assert_each_sets(flag: &str, paths: &BTreeSet<String>) {
            let (dir, mut base) = repo();
            for path in paths {
                let head = commit(dir.path(), path);
                let flags = flags_set(dir.path(), &pull_request(&base, &head));
                assert!(flags.contains(&flag), "{path} sets {flags:?}, not {flag}");
                base = head;
            }
        }

        #[test]
        fn every_file_outside_crates_that_a_rust_test_reads_sets_the_rust_flag() {
            let root = root();
            let mut files = Vec::new();
            sources(&root.join("crates"), &["rs"], &mut files);
            let mut read = BTreeSet::from(INDEX_PAGES.map(str::to_string));
            for file in files {
                let inside = file.strip_prefix(root.join("crates")).unwrap();
                let package = root.join("crates").join(inside.iter().next().unwrap());
                let text = std::fs::read_to_string(&file).unwrap();
                for include in ["include_str!(", "include_bytes!("] {
                    for call in text.split(include).skip(1) {
                        let path = call.trim_start().strip_prefix('"');
                        let path = path.and_then(|path| path.split('"').next());
                        let folder = file.parent().unwrap();
                        read.extend(path.and_then(|path| repo_file(&root, folder, path)));
                    }
                }
                for call in text.split("CARGO_MANIFEST_DIR").skip(1) {
                    let call = call.split(';').next().unwrap();
                    for path in quoted(call, "../") {
                        read.extend(repo_file(&root, &package, path));
                    }
                }
            }
            read.retain(|path| !path.starts_with("crates/"));
            for known in [
                "docs/install.md",
                "docs/codex-contract.md",
                "web/src/branch_cases.json",
                "web/src/generated/rest.ts",
            ] {
                assert!(read.contains(known), "{known} is not in {read:?}");
            }
            assert_each_sets("rust", &read);
        }

        #[test]
        fn every_file_outside_crates_the_code_map_and_the_adrs_name_sets_the_rust_flag() {
            let root = root();
            let map = std::fs::read_to_string(root.join("docs/code-map.md")).unwrap();
            let mut named: BTreeSet<String> = map
                .split('`')
                .skip(1)
                .step_by(2)
                .filter(|name| ["web/", "docs/"].iter().any(|top| name.starts_with(top)))
                .map(str::to_string)
                .collect();
            for adr in std::fs::read_dir(root.join("docs/adr")).unwrap() {
                let text = std::fs::read_to_string(adr.unwrap().path()).unwrap();
                let code = text.split_once("\n## Code\n").map_or("", |(_, code)| code);
                named.extend(
                    code.lines()
                        .filter_map(|line| line.strip_prefix("- `")?.split('`').next())
                        .map(str::to_string),
                );
            }
            named.retain(|path| !path.starts_with("crates/") && root.join(path).is_file());
            let web = named.iter().filter(|path| path.starts_with("web/"));
            assert!(web.count() > 40, "the web files are read: {named:?}");
            named.retain(|path| !path.starts_with("web/"));
            assert!(named.contains("docs/specs/grok.md"), "{named:?}");
            assert_each_sets("rust", &named);
        }

        #[test]
        fn every_crates_file_a_web_test_reads_sets_the_web_flag() {
            let root = root();
            let mut files = Vec::new();
            sources(&root.join("web"), &["ts", "tsx", "js"], &mut files);
            let mut read = BTreeSet::new();
            for file in files {
                let text = std::fs::read_to_string(&file).unwrap();
                for literal in quoted(&text, "../").filter(|path| path.contains("../crates/")) {
                    let folder = file.parent().unwrap();
                    if let Some(path) = repo_file(&root, folder, literal) {
                        read.insert(path);
                        continue;
                    }
                    let found: Vec<String> = text
                        .split('"')
                        .filter(|part| part.ends_with(".rs"))
                        .filter_map(|part| repo_file(&root, folder, &format!("{literal}/{part}")))
                        .collect();
                    assert!(!found.is_empty(), "{file:?} reads no file under {literal}");
                    read.extend(found);
                }
            }
            assert!(read.len() >= 3, "{read:?}");
            assert_each_sets("web", &read);
        }

        #[test]
        fn every_daemon_file_with_code_only_macos_builds_or_runs_sets_the_macos_flag() {
            const MACOS_ONLY: [&str; 2] = [
                concat!("target_os", " = \"macos\""),
                concat!("not(target_os", " = \"linux\")"),
            ];
            let files: BTreeSet<String> = rs_files_with(&crate_dir().join("src"), |text| {
                MACOS_ONLY.iter().any(|code| text.contains(code))
            })
            .iter()
            .map(|file| {
                let inside = file.strip_prefix(crate_dir()).unwrap();
                format!("crates/foundryd/{}", inside.display())
            })
            .collect();
            for known in [
                "accounts/tests/antigravity_sign_in",
                "secrets",
                "storage",
                "test_env",
            ] {
                let known = format!("crates/foundryd/src/{known}.rs");
                assert!(files.contains(&known), "{known} is not in {files:?}");
            }
            assert_each_sets("macos", &files);
        }

        #[test]
        fn every_flag_is_set_on_main_and_when_the_base_is_unknown() {
            let (dir, base) = repo();
            let head = commit(dir.path(), "docs/a.md");
            let gone = "0123456789abcdef0123456789abcdef01234567";
            for (what, event) in [
                ("a push to main", push("refs/heads/main", &head)),
                ("a push to another branch", push("refs/heads/x", &head)),
                (
                    "a candidate with no parent",
                    push("refs/heads/foundry-queue/1-1", &base),
                ),
                ("a base git does not have", pull_request(gone, &head)),
                ("no base", pull_request("", &head)),
                ("no head", pull_request(&base, "")),
            ] {
                assert_eq!(flags_set(dir.path(), &event), FLAGS, "{what}");
            }
        }

        #[test]
        fn reads_the_whole_history_and_hands_every_flag_on() {
            let changes = jobs()["changes"].clone();
            assert_eq!(changes["runs-on"].as_str(), Some("ubuntu-latest"));
            let checkout = &changes["steps"][0];
            assert!(
                checkout["uses"]
                    .as_str()
                    .unwrap()
                    .starts_with("actions/checkout@")
            );
            assert_eq!(checkout["with"]["fetch-depth"].as_u64(), Some(0));
            let outputs = changes["outputs"].as_mapping().unwrap();
            assert_eq!(outputs.len(), FLAGS.len());
            for flag in FLAGS {
                assert_eq!(
                    changes["outputs"][flag].as_str(),
                    Some(format!("${{{{ steps.flags.outputs.{flag} }}}}").as_str())
                );
            }
        }

        #[test]
        fn every_other_job_always_runs_and_does_its_work_only_when_its_flag_is_set() {
            let jobs = jobs();
            let others: BTreeSet<&str> = jobs
                .as_mapping()
                .unwrap()
                .keys()
                .filter_map(Value::as_str)
                .filter(|id| *id != "changes")
                .collect();
            assert_eq!(others, JOBS.iter().map(|(id, _)| *id).collect());
            for (id, flag) in JOBS {
                let job = &jobs[id];
                let needs = match id {
                    "test" => serde_yaml_ng::from_str("[changes, test-build]").unwrap(),
                    _ => Value::from("changes"),
                };
                assert_eq!(job["needs"], needs, "{id}");
                assert!(job.get("if").is_none(), "{id} would be skipped");
                let set = format!("needs.changes.outputs.{flag} == 'true'");
                let unset = format!("needs.changes.outputs.{flag} == 'false'");
                let (idle, work): (Vec<&Value>, Vec<&Value>) = job["steps"]
                    .as_sequence()
                    .unwrap()
                    .iter()
                    .partition(|step| step["if"].as_str() == Some(unset.as_str()));
                assert_eq!(idle.len(), 1, "{id} says once that it has nothing to do");
                assert!(idle[0]["run"].as_str().unwrap().starts_with("echo "));
                for step in work {
                    let guard = step["if"].as_str().unwrap_or_default();
                    assert!(
                        guard == set || guard == format!("failure() && {set}"),
                        "a step of {id} runs on {guard:?}: {step:?}"
                    );
                }
            }
        }

        #[test]
        fn only_a_macos_change_takes_a_macos_runner() {
            let jobs = jobs();
            for (id, _) in JOBS {
                let runner = match id {
                    "macos-check" => {
                        "${{ needs.changes.outputs.macos == 'true' && 'macos-15' || 'ubuntu-latest' }}"
                    }
                    _ => "ubuntu-latest",
                };
                assert_eq!(jobs[id]["runs-on"].as_str(), Some(runner), "{id}");
            }
        }

        mod newest_passing_base_commit {
            use super::*;

            #[test]
            fn pull_request_on_untested_commit_includes_its_paths() {
                let (dir, a) = repo();
                let b = commit(dir.path(), "crates/foundryd/src/secrets.rs");
                let pr = commit(dir.path(), "web/a.ts");
                let passed = every_check_passed();
                let answers = [(a.as_str(), passed.as_str()), (b.as_str(), "")];
                assert_eq!(
                    flags_set_by_commit(dir.path(), &pull_request(&b, &pr), &answers),
                    FLAGS
                );
            }

            #[test]
            fn pull_request_on_untested_docs_commit_skips_macos_and_release_cfg() {
                let (dir, a) = repo();
                let b = commit(dir.path(), "docs/specs/b.png");
                let pr = commit(dir.path(), "web/a.ts");
                let passed = every_check_passed();
                let answers = [(a.as_str(), passed.as_str()), (b.as_str(), "")];
                assert_eq!(
                    flags_set_by_commit(dir.path(), &pull_request(&b, &pr), &answers),
                    ["rust", "web", "e2e"]
                );
            }

            #[test]
            fn deleted_file_on_untested_commit_sets_web_and_e2e() {
                let (dir, _) = repo();
                let a = commit(dir.path(), "AGENTS.md");
                let b = delete(dir.path(), "AGENTS.md");
                let pr = commit(dir.path(), "crates/foundryd/src/factory/gate.rs");
                let passed = every_check_passed();
                let answers = [(a.as_str(), passed.as_str()), (b.as_str(), "")];
                assert_eq!(
                    flags_set_by_commit(dir.path(), &pull_request(&b, &pr), &answers),
                    ["rust", "web", "e2e"]
                );
            }

            #[test]
            fn queue_candidate_walks_past_unfinished_parent() {
                let (dir, a) = repo();
                let b = commit(dir.path(), "crates/foundryd/src/secrets.rs");
                let pr = commit(dir.path(), "web/a.ts");
                let passed = every_check_passed();
                let answers = [(a.as_str(), passed.as_str()), (b.as_str(), "")];
                assert_eq!(
                    flags_set_by_commit(
                        dir.path(),
                        &push("refs/heads/foundry-queue/2515-1", &pr),
                        &answers,
                    ),
                    FLAGS
                );

                let (dir2, a2) = repo();
                let b2 = commit(dir2.path(), "docs/specs/b.png");
                let pr2 = commit(dir2.path(), "web/a.ts");
                let pending = every_check_but("test (3)", Some("pending"));
                for b2_checks in ["", pending.as_str()] {
                    let answers2 = [(a2.as_str(), passed.as_str()), (b2.as_str(), b2_checks)];
                    assert_eq!(
                        flags_set_by_commit(
                            dir2.path(),
                            &push("refs/heads/foundry-queue/2515-1", &pr2),
                            &answers2,
                        ),
                        ["rust", "web", "e2e"]
                    );
                }
            }

            #[test]
            fn walks_first_parent_only_on_merge_commit() {
                let (dir, root) = repo();
                let first_parent = commit(dir.path(), "docs/specs/a.png");
                let untested = commit(dir.path(), "docs/specs/untested.png");
                git(dir.path(), &["checkout", "-q", "--detach", &root]);
                let second_parent = commit(dir.path(), "docs/specs/b.png");
                git(dir.path(), &["checkout", "-q", "--detach", &untested]);
                git(
                    dir.path(),
                    &["merge", "--no-ff", "-q", "-m", "merge", &second_parent],
                );
                let merge = git(dir.path(), &["rev-parse", "HEAD"]);
                let pr = commit(dir.path(), "web/a.ts");
                let failed = every_check_but("web", Some("failure"));
                let passed = every_check_passed();
                let answers = [
                    (first_parent.as_str(), failed.as_str()),
                    (untested.as_str(), ""),
                    (second_parent.as_str(), passed.as_str()),
                    (merge.as_str(), ""),
                ];
                assert_eq!(
                    flags_set_by_commit(dir.path(), &pull_request(&merge, &pr), &answers),
                    FLAGS
                );
            }

            #[test]
            fn walks_first_parents_for_each_check_outcome_and_twenty_commit_limit() {
                let (dir, a) = repo();
                let b = commit(dir.path(), "docs/specs/b.png");
                let pr = commit(dir.path(), "web/a.ts");
                let passed = every_check_passed();

                for outcome in [
                    every_check_but("test (3)", Some("pending")),
                    every_check_but("web", Some("cancelled")),
                    every_check_but("test (3)", None),
                ] {
                    let answers = [
                        (a.as_str(), passed.as_str()),
                        (b.as_str(), outcome.as_str()),
                    ];
                    assert_eq!(
                        flags_set_by_commit(dir.path(), &pull_request(&b, &pr), &answers),
                        ["rust", "web", "e2e"],
                        "walk past {outcome:?}"
                    );
                }

                for outcome in [
                    every_check_but("web", Some("failure")),
                    every_check_but("lint", Some("timed_out")),
                    "none".to_string(),
                ] {
                    let answers = [
                        (a.as_str(), passed.as_str()),
                        (b.as_str(), outcome.as_str()),
                    ];
                    assert_eq!(
                        flags_set_by_commit(dir.path(), &pull_request(&b, &pr), &answers),
                        FLAGS,
                        "stop with all suites on {outcome:?}"
                    );
                }

                let (dir20, a20) = repo();
                let mut prev = a20.clone();
                let mut chain = vec![(a20, passed.clone())];
                for i in 1..20 {
                    let c = commit(dir20.path(), &format!("docs/specs/{i}.png"));
                    chain.push((c.clone(), String::new()));
                    prev = c;
                }
                let pr20 = commit(dir20.path(), "web/a.ts");
                let refs20: Vec<(&str, &str)> = chain
                    .iter()
                    .map(|(s, a)| (s.as_str(), a.as_str()))
                    .collect();
                assert_eq!(
                    flags_set_by_commit(dir20.path(), &pull_request(&prev, &pr20), &refs20),
                    ["rust", "web", "e2e"],
                    "passed commit at 20th place"
                );

                git(dir20.path(), &["checkout", "-q", &prev]);
                let c20 = commit(dir20.path(), "docs/specs/20.png");
                let pr21 = commit(dir20.path(), "web/a.ts");
                chain.push((c20.clone(), String::new()));
                let refs21: Vec<(&str, &str)> = chain
                    .iter()
                    .map(|(s, a)| (s.as_str(), a.as_str()))
                    .collect();
                assert_eq!(
                    flags_set_by_commit(dir20.path(), &pull_request(&c20, &pr21), &refs21),
                    FLAGS,
                    "passed commit at 21st place"
                );
            }
        }
    }

    mod a_merge_queue_candidate {
        use super::*;

        const CONFIG: &str = include_str!("../../../../.dw/config.yml");
        const CHECK: &str = include_str!("../../../../.github/workflows/check.yml");

        fn check() -> Value {
            serde_yaml_ng::from_str(CHECK).unwrap()
        }

        fn pushes(workflow: &str, branch: &str) -> bool {
            push_runs_on(&serde_yaml_ng::from_str(workflow).unwrap(), branch)
        }

        #[test]
        fn check_runs_on_a_push_to_main_and_to_a_queue_branch() {
            for branch in [
                "main",
                "foundry-queue/1-1",
                "foundry-queue/2048-17",
                "foundry-queue/x/y",
            ] {
                assert!(push_runs_on(&check(), branch), "{branch}");
            }
        }

        #[test]
        fn check_does_not_run_on_a_push_to_a_queue_build_branch() {
            for branch in QUEUE_BUILD_BRANCHES {
                assert!(!push_runs_on(&check(), branch), "{branch}");
            }
            for branch in ["foundry-queue-build/1-1", "feature", "foundry-queue"] {
                assert!(!push_runs_on(&check(), branch), "{branch}");
            }
        }

        #[test]
        fn check_still_runs_on_every_pull_request() {
            let tree = check();
            let on = &tree["on"];
            assert!(on.as_mapping().unwrap().contains_key("pull_request"));
            assert!(on["pull_request"].is_null(), "{:?}", on["pull_request"]);
        }

        #[test]
        fn main_shares_one_non_cancelling_group_and_a_pull_request_keeps_its_number() {
            let tree = check();
            assert_eq!(
                tree["concurrency"]["group"].as_str(),
                Some(
                    "check-${{ github.event.pull_request.number || (github.ref == 'refs/heads/main' && !startsWith(github.event.head_commit.message, 'chore(release): ') && github.ref) || format('{0}-{1}', github.ref, github.sha) }}"
                )
            );
            assert_eq!(
                tree["concurrency"]["cancel-in-progress"].as_str(),
                Some("${{ github.event_name == 'pull_request' }}")
            );
        }

        #[test]
        fn nothing_is_added_for_a_deleted_branch() {
            let tree = check();
            let on = tree["on"].as_mapping().unwrap();
            assert!(!on.contains_key("delete"), "{on:?}");
            assert_eq!(on.len(), 2, "{on:?}");
        }

        pub(super) fn jobs_behind(tree: &Value, job: &str, seen: &mut BTreeSet<String>) {
            if !seen.insert(job.to_string()) {
                return;
            }
            let needs = &tree["jobs"][job]["needs"];
            let needs: Vec<&str> = match needs {
                Value::String(one) => vec![one.as_str()],
                Value::Sequence(many) => many.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            for need in needs {
                jobs_behind(tree, need, seen);
            }
        }

        #[test]
        fn no_job_a_required_check_names_or_needs_has_an_if() {
            let tree = check();
            let mut jobs = BTreeSet::new();
            for check in parse(CONFIG).unwrap().required_checks {
                let job = check.split(" (").next().unwrap().to_string();
                assert!(
                    tree["jobs"].get(job.as_str()).is_some(),
                    "check.yml has no job {job}"
                );
                jobs_behind(&tree, &job, &mut jobs);
            }
            for job in jobs {
                assert!(
                    tree["jobs"][job.as_str()].get("if").is_none(),
                    "job {job} has an if, so a push to foundry-queue/ may skip it"
                );
            }
        }

        #[test]
        fn a_bare_push_and_a_list_or_map_naming_push_run_on_every_branch() {
            for workflow in [
                "on: push",
                "on: [pull_request, push]",
                "on:\n  push:\n  pull_request:",
                "on: { push: { paths: ['src/**'] } }",
                "'on': push",
                "true: push",
            ] {
                assert!(pushes(workflow, "foundry-queue-build/1-1"), "{workflow}");
            }
        }

        #[test]
        fn a_workflow_with_no_push_runs_on_no_push() {
            for workflow in [
                "on: pull_request",
                "on: [pull_request, workflow_dispatch]",
                "on: { schedule: [{ cron: '0 0 * * *' }] }",
                "name: x",
                "on: 7",
            ] {
                assert!(!pushes(workflow, "main"), "{workflow}");
            }
        }

        #[test]
        fn branch_filters_are_globs_where_the_last_match_wins() {
            let cases = [
                ("['**']", "foundry-queue-build/1-1", true),
                ("'**'", "foundry-queue-build/1-1", true),
                (
                    "[main, 'foundry-queue*/**']",
                    "foundry-queue-build/1-1",
                    true,
                ),
                ("['*/*']", "foundry-queue-build/1-1", true),
                ("['*']", "foundry-queue-build/1-1", false),
                ("['*']", "main", true),
                (
                    "[main, 'foundry-queue/**']",
                    "foundry-queue-build/1-1",
                    false,
                ),
                (
                    "['foundry-queue.build/**']",
                    "foundry-queue-build/1-1",
                    false,
                ),
                (
                    "['foundry-queue-build/**/x']",
                    "foundry-queue-build/1-1",
                    false,
                ),
                (
                    "['foundry-queue-build/\\**']",
                    "foundry-queue-build/1-1",
                    false,
                ),
                (
                    "['foundry-queue-build/\\**']",
                    "foundry-queue-build/*1",
                    true,
                ),
                (
                    "['x?foundry-queue-[a-z]+/[0-9]+-1']",
                    "foundry-queue-build/1-1",
                    true,
                ),
                (
                    "['x?foundry-queue-[a-z]+/[0-9]+-1']",
                    "xfoundry-queue-build/12-1",
                    true,
                ),
                (
                    "['x?foundry-queue-[a-z]+/[0-9]+-1']",
                    "foundry-queue-/1-1",
                    false,
                ),
                (
                    "['x?foundry-queue-[a-z]+/[0-9]+-1']",
                    "foundry-queue-build/1-1-tip",
                    false,
                ),
                (
                    "['foundry-queue-build/1-1-ti?']",
                    "foundry-queue-build/1-1-t",
                    true,
                ),
                (
                    "['!foundry-queue-build/**', '**']",
                    "foundry-queue-build/1-1",
                    true,
                ),
                (
                    "['**', '!foundry-queue-build/**']",
                    "foundry-queue-build/1-1",
                    false,
                ),
                ("['**', '!foundry-queue-build/**']", "main", true),
                ("['[']", "[", true),
            ];
            for (filter, branch, runs) in cases {
                let workflow = format!("on:\n  push:\n    branches: {filter}\n");
                assert_eq!(pushes(&workflow, branch), runs, "{filter} on {branch}");
            }
        }

        #[test]
        fn branches_ignore_runs_on_every_branch_it_leaves_in() {
            let cases = [
                (
                    "[main, 'foundry-queue/**']",
                    "foundry-queue-build/1-1",
                    true,
                ),
                ("['*']", "foundry-queue-build/1-1", true),
                ("['*']", "main", false),
                (
                    "['foundry-queue-build/**']",
                    "foundry-queue-build/1-1",
                    false,
                ),
                ("['foundry-queue-build/**']", "main", true),
            ];
            for (filter, branch, runs) in cases {
                let workflow = format!("on:\n  push:\n    branches-ignore: {filter}\n");
                assert_eq!(pushes(&workflow, branch), runs, "{filter} on {branch}");
            }
        }

        #[test]
        fn a_push_filtered_only_by_tags_runs_on_no_branch() {
            for workflow in [
                "on:\n  push:\n    tags: ['v*']\n",
                "on:\n  push:\n    tags-ignore: ['v*']\n",
            ] {
                assert!(!pushes(workflow, "main"), "{workflow}");
            }
            assert!(pushes(
                "on:\n  push:\n    branches: ['**']\n    tags: ['v*']\n",
                "foundry-queue-build/1-1"
            ));
        }

        #[test]
        fn the_queue_build_branches_have_both_shapes_the_queue_builds_on() {
            let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            let shape = |branch: &str| {
                let rest = branch.strip_prefix("foundry-queue-build/")?;
                let (rest, tip) = match rest.strip_suffix("-tip") {
                    Some(rest) => (rest, true),
                    None => (rest, false),
                };
                let (n, k) = rest.split_once('-')?;
                (number(n) && number(k)).then_some(tip)
            };
            let shapes: Vec<Option<bool>> = QUEUE_BUILD_BRANCHES.iter().map(|b| shape(b)).collect();
            assert!(
                shapes.iter().all(Option::is_some),
                "{QUEUE_BUILD_BRANCHES:?}"
            );
            assert!(shapes.contains(&Some(false)), "{QUEUE_BUILD_BRANCHES:?}");
            assert!(shapes.contains(&Some(true)), "{QUEUE_BUILD_BRANCHES:?}");
        }
    }

    mod required_check_failures {
        use super::a_merge_queue_candidate::jobs_behind;
        use super::*;

        const CONFIG: &str = include_str!("../../../../.dw/config.yml");
        const CHECK: &str = include_str!("../../../../.github/workflows/check.yml");
        const SETUP: &str = include_str!("../../../../.github/actions/setup/action.yml");

        fn hides_failure(node: &Value) -> bool {
            node.get("continue-on-error")
                .is_some_and(|value| value.as_bool() != Some(false))
        }

        fn hidden_steps(owner: &str, steps: &Value) -> Vec<String> {
            let steps = steps
                .as_sequence()
                .unwrap_or_else(|| panic!("{owner} has no steps"));
            let hidden = steps
                .iter()
                .enumerate()
                .filter(|(_, step)| hides_failure(step));
            hidden
                .map(|(index, step)| {
                    let name = ["name", "run", "uses"]
                        .iter()
                        .find_map(|key| step[*key].as_str());
                    format!("{owner}: {}", name.unwrap_or(&index.to_string()))
                })
                .collect()
        }

        fn hidden_in_setup(action: &str) -> Vec<String> {
            let tree: Value = serde_yaml_ng::from_str(action).unwrap();
            hidden_steps("setup", &tree["runs"]["steps"])
        }

        fn hidden_failures(workflow: &str) -> Vec<String> {
            let tree: Value = serde_yaml_ng::from_str(workflow).unwrap();
            let mut jobs = BTreeSet::new();
            for check in parse(CONFIG).unwrap().required_checks {
                jobs_behind(&tree, check.split(" (").next().unwrap(), &mut jobs);
            }
            let mut found = Vec::new();
            for job in jobs {
                let node = &tree["jobs"][job.as_str()];
                if hides_failure(node) {
                    found.push(job.clone());
                }
                found.extend(hidden_steps(&job, &node["steps"]));
            }
            found
        }

        fn with_a_prerequisite(needs: &str) -> String {
            let workflow = mutated(
                "\n  lint:\n    needs: changes\n",
                &format!("\n  lint:\n    needs: {needs}\n"),
            );
            workflow.replacen(
                "\njobs:\n",
                "\njobs:\n  extra:\n    runs-on: ubuntu-latest\n    continue-on-error: true\n    steps:\n      - run: exit 1\n",
                1,
            )
        }

        fn mutated(from: &str, to: &str) -> String {
            assert_eq!(CHECK.matches(from).count(), 1, "{from}");
            CHECK.replacen(from, to, 1)
        }

        #[test]
        fn no_required_check_goes_green_over_a_failure() {
            assert_eq!(hidden_failures(CHECK), Vec::<String>::new());
        }

        #[test]
        fn no_step_of_the_setup_action_goes_green_over_a_failure() {
            assert_eq!(hidden_in_setup(SETUP), Vec::<String>::new());
            let step = "\n      run: cargo fetch --locked";
            assert_eq!(SETUP.matches(step).count(), 1);
            let action = SETUP.replacen(step, &format!("\n      continue-on-error: true{step}"), 1);
            assert_eq!(hidden_in_setup(&action), ["setup: cargo fetch --locked"]);
        }

        #[test]
        fn the_setup_action_is_the_only_local_one() {
            let tree: Value = serde_yaml_ng::from_str(CHECK).unwrap();
            let jobs = tree["jobs"].as_mapping().unwrap();
            let steps = jobs
                .values()
                .flat_map(|job| job["steps"].as_sequence().into_iter().flatten());
            let local: BTreeSet<&str> = steps
                .filter_map(|step| step["uses"].as_str())
                .filter(|uses| uses.starts_with("./"))
                .collect();
            assert_eq!(local, BTreeSet::from(["./.github/actions/setup"]));
        }

        #[test]
        fn a_job_only_a_required_check_needs_is_read_too() {
            for needs in ["extra", "[changes, extra]"] {
                assert_eq!(
                    hidden_failures(&with_a_prerequisite(needs)),
                    ["extra"],
                    "{needs}"
                );
            }
        }

        #[test]
        fn a_job_that_continues_on_error_is_found() {
            for job in ["changes", "lint", "test", "macos-check"] {
                let header = format!("\n  {job}:\n");
                let workflow = mutated(&header, &format!("{header}    continue-on-error: true\n"));
                assert_eq!(hidden_failures(&workflow), [job]);
            }
        }

        #[test]
        fn a_work_step_that_continues_on_error_is_found() {
            let step = "\n        run: cargo fmt --all --check\n";
            for value in ["true", "${{ github.event_name == 'push' }}", "'false'"] {
                let workflow =
                    mutated(step, &format!("{step}        continue-on-error: {value}\n"));
                assert_eq!(
                    hidden_failures(&workflow),
                    ["lint: cargo fmt --all --check"],
                    "{value}"
                );
            }
        }

        #[test]
        fn a_step_that_says_it_stops_on_error_is_allowed() {
            let step = "\n        run: cargo fmt --all --check\n";
            let workflow = mutated(step, &format!("{step}        continue-on-error: false\n"));
            assert_eq!(hidden_failures(&workflow), Vec::<String>::new());
        }
    }

    mod macos_check_execution {
        use super::*;
        use std::process::Command;

        const CHECK: &str = include_str!("../../../../.github/workflows/check.yml");
        const WHEN: &str = "needs.changes.outputs.macos == 'true'";
        const PACKAGES: &str = "-p foundryd -p foundry-holder";
        const TARGETS: &str = "--lib --bins --test daemon --test cli --test service --test update \
                               --test holder";
        const HELPERS: &str = "cargo build -p foundry-holder -p foundry-fake-agent --locked";
        const FIRST: &str = "cargo test --no-run -p foundryd -p foundry-holder --locked --bins";
        const FRESH: &str = "cargo nextest list";
        const SOURCE: &str = "crates/foundryd/src/lib.rs";
        const PAGE: &str = "web/dist/index.html";
        const ASSET: &str = "web/dist/assets/app.js";
        const EMBEDDED: &str = "\u{1}<p>new page</p>\u{2}new script\u{3}";
        const UNIT: &str = "target/debug/deps/foundryd-1";
        const DAEMON: &str = "target/debug/deps/daemon-1";
        const BINARIES: [&str; 5] = [
            UNIT,
            DAEMON,
            "target/debug/foundryd",
            "target/debug/foundry-holder",
            "target/debug/foundry-fake-agent",
        ];
        const CARGO: &str = "cargo() {\n\
                             (IFS=$'\\x1f'; printf '%s\\n' \"$*\") >> \"$CALLS\"\n\
                             [ \"$2\" != list ] || printf '%s' \"$LISTED\"\n\
                             [ \"$1\" != \"$FAILS\" ]\n\
                             }\n";

        fn workflow() -> Value {
            serde_yaml_ng::from_str(CHECK).unwrap()
        }

        fn steps(tree: &mut Value) -> &mut Vec<Value> {
            tree["jobs"]["macos-check"]["steps"]
                .as_sequence_mut()
                .unwrap()
        }

        fn at(tree: &mut Value, command: &str) -> usize {
            let found: Vec<usize> = steps(tree)
                .iter()
                .enumerate()
                .filter(|(_, step)| {
                    step["run"]
                        .as_str()
                        .is_some_and(|run| run.starts_with(command))
                })
                .map(|(at, _)| at)
                .collect();
            assert_eq!(found.len(), 1, "macos-check steps that run {command}");
            found[0]
        }

        fn put(root: &Path, file: &str, text: &str, age: u64) {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_000_000 - age);
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(time).unwrap();
        }

        fn fresh_tree(root: &Path) -> String {
            put(root, SOURCE, "source", 100);
            put(root, PAGE, "<p>new page</p>", 90);
            put(root, ASSET, "new script", 90);
            for binary in BINARIES {
                put(root, binary, EMBEDDED, 50);
            }
            for args in [&["init", "-q"][..], &["add", "crates"]] {
                let git = Command::new("git").args(args).current_dir(root).status();
                assert!(git.unwrap().success());
            }
            serde_json::json!({
                "rust-build-meta": { "target-directory": root.join("target") },
                "rust-binaries": {
                    "foundryd": { "binary-path": root.join(UNIT) },
                    "foundryd::daemon": { "binary-path": root.join(DAEMON) },
                },
            })
            .to_string()
        }

        struct Ran {
            passed: bool,
            calls: Vec<Vec<String>>,
            said: String,
        }

        fn run_step(tree: &Value, step: &Value, fails: &str, change: impl FnOnce(&Path)) -> Ran {
            let (root, temp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let listed = fresh_tree(root.path());
            change(root.path());
            let calls = temp.path().join("calls");
            std::fs::write(&calls, "").unwrap();
            let mut script = Command::new("bash");
            script.args(["--noprofile", "--norc", "-e", "-c"]);
            script.arg(format!("{CARGO}{}", step["run"].as_str().unwrap()));
            for env in [
                &tree["env"],
                &tree["jobs"]["macos-check"]["env"],
                &step["env"],
            ] {
                for (name, value) in env.as_mapping().into_iter().flatten() {
                    script.env(name.as_str().unwrap(), value.as_str().unwrap());
                }
            }
            let ran = script
                .current_dir(root.path())
                .env("RUNNER_TEMP", temp.path())
                .env("CALLS", &calls)
                .env("FAILS", fails)
                .env("LISTED", listed)
                .output()
                .unwrap();
            Ran {
                passed: ran.status.success(),
                calls: std::fs::read_to_string(calls)
                    .unwrap()
                    .lines()
                    .map(|call| call.split('\u{1f}').map(str::to_string).collect())
                    .collect(),
                said: String::from_utf8_lossy(&ran.stderr).into_owned(),
            }
        }

        fn words(line: &str) -> Vec<String> {
            line.split_whitespace().map(str::to_string).collect()
        }

        fn contract(tree: &Value) -> Result<(), String> {
            let job = &tree["jobs"]["macos-check"];
            if job["continue-on-error"] != Value::Null || job["defaults"] != Value::Null {
                return Err("the job changes how a failed step counts".to_string());
            }
            let set: Vec<&str> = [&tree["env"], &job["env"]]
                .into_iter()
                .chain(
                    job["steps"]
                        .as_sequence()
                        .unwrap()
                        .iter()
                        .map(|s| &s["env"]),
                )
                .filter_map(Value::as_mapping)
                .flat_map(|env| env.keys().filter_map(Value::as_str))
                .filter(|name| name.starts_with("NEXTEST") || name.starts_with("CARGO_BUILD"))
                .collect();
            if !set.is_empty() {
                return Err(format!("the environment changes the commands: {set:?}"));
            }
            let mut calls = Vec::new();
            for step in job["steps"].as_sequence().unwrap() {
                let Some(run) = step["run"].as_str().filter(|run| run.contains("cargo")) else {
                    continue;
                };
                if step["if"].as_str() != Some(WHEN) {
                    return Err(format!("the condition of: {run}"));
                }
                if step["continue-on-error"] != Value::Null || step["shell"] != Value::Null {
                    return Err(format!("a failure may not count in: {run}"));
                }
                let ran = run_step(tree, step, "", |_| ());
                if !ran.passed {
                    return Err(format!("the step fails when nothing does: {}", ran.said));
                }
                for call in ran.calls {
                    if run_step(tree, step, &call[0], |_| ()).passed {
                        return Err(format!("the step passes when this fails: {call:?}"));
                    }
                    calls.push(call);
                }
            }
            let modules = job["steps"]
                .as_sequence()
                .unwrap()
                .iter()
                .find_map(|step| step["env"]["MACOS_MODULES"].as_str())
                .ok_or("no step sets MACOS_MODULES")?;
            let mut tests = words(&format!("nextest run {PACKAGES} --locked {TARGETS} -E"));
            tests.push(format!("not binary_id(foundryd) or test(/^({modules})::/)"));
            let expected = [
                words(&format!(
                    "clippy {PACKAGES} {TARGETS} --locked -- -D warnings"
                )),
                words(HELPERS.strip_prefix("cargo ").unwrap()),
                words(FIRST.strip_prefix("cargo ").unwrap()),
                words(&format!(
                    "nextest list {PACKAGES} --locked {TARGETS} --list-type binaries-only \
                     --message-format json"
                )),
                tests,
            ];
            if calls != expected {
                return Err(format!("macos-check runs {calls:?}, not {expected:?}"));
            }
            Ok(())
        }

        #[test]
        fn lints_builds_the_helpers_and_the_library_then_runs_every_selected_test() {
            contract(&workflow()).unwrap();
        }

        fn refused(what: &str, change: impl FnOnce(&mut Value)) {
            let mut tree = workflow();
            assert_eq!(contract(&tree), Ok(()), "before {what}");
            change(&mut tree);
            assert_ne!(tree, workflow(), "{what} changes the workflow");
            assert!(contract(&tree).is_err(), "the contract accepts {what}");
        }

        #[test]
        fn a_lost_or_late_helper_build_is_refused() {
            for package in ["foundry-holder", "foundry-fake-agent"] {
                refused(&format!("no build of {package}"), |tree| {
                    let at = at(tree, HELPERS);
                    let run = HELPERS.replace(&format!(" -p {package}"), "");
                    steps(tree)[at]["run"] = run.into();
                });
            }
            refused("no helper build", |tree| {
                let at = at(tree, HELPERS);
                steps(tree).remove(at);
            });
            refused("a helper build after the tests", |tree| {
                let at = at(tree, HELPERS);
                let step = steps(tree).remove(at);
                steps(tree).push(step);
            });
            refused("a helper build that never runs", |tree| {
                let at = at(tree, HELPERS);
                steps(tree)[at]["if"] = "false".into();
            });
        }

        #[test]
        fn a_lost_or_late_library_build_is_refused() {
            refused("no library build", |tree| {
                let at = at(tree, FIRST);
                steps(tree).remove(at);
            });
            refused("a library build after the tests", |tree| {
                let at = at(tree, FIRST);
                let step = steps(tree).remove(at);
                steps(tree).push(step);
            });
        }

        #[test]
        fn settings_from_the_environment_are_refused() {
            for name in ["NEXTEST_RETRIES", "CARGO_BUILD_TARGET"] {
                refused(name, |tree| {
                    tree["jobs"]["macos-check"]["env"][name] = "2".into();
                });
            }
        }

        #[test]
        fn the_right_modules_on_a_command_that_runs_no_test_are_refused() {
            for (from, to) in [
                ("cargo nextest run", "cargo nextest list"),
                ("cargo nextest run", "cargo nextest run --no-run"),
                ("cargo nextest run", "echo cargo nextest run"),
                ("cargo nextest run", "true || cargo nextest run"),
                ("cargo nextest run", "cargo nextest run --no-tests=pass"),
                ("cargo nextest run", "cargo nextest run --retries 2"),
                (" --lib", ""),
                (" --test holder", ""),
                ("$MACOS_MODULES", "secrets"),
                ("not binary_id(foundryd) or ", ""),
            ] {
                refused(&format!("{to:?} for {from:?}"), |tree| {
                    let at = at(tree, "cargo nextest run");
                    let run = steps(tree)[at]["run"].as_str().unwrap().replace(from, to);
                    steps(tree)[at]["run"] = run.into();
                });
            }
        }

        #[test]
        fn a_failure_that_does_not_fail_the_job_is_refused() {
            refused("a job with continue-on-error", |tree| {
                tree["jobs"]["macos-check"]["continue-on-error"] = true.into();
            });
            refused("another default shell", |tree| {
                tree["jobs"]["macos-check"]["defaults"]["run"]["shell"] = "bash {0}".into();
            });
            for command in ["cargo clippy", HELPERS, FIRST, FRESH, "cargo nextest run"] {
                refused(&format!("{command} || true"), |tree| {
                    let at = at(tree, command);
                    let run = steps(tree)[at]["run"].as_str().unwrap();
                    let run = format!("{{ {run}\n}} || true");
                    steps(tree)[at]["run"] = run.into();
                });
                refused(&format!("{command} with continue-on-error"), |tree| {
                    let at = at(tree, command);
                    steps(tree)[at]["continue-on-error"] = true.into();
                });
                refused(&format!("{command} in another shell"), |tree| {
                    let at = at(tree, command);
                    steps(tree)[at]["shell"] = "bash {0}".into();
                });
            }
        }

        fn checks_fresh(change: impl FnOnce(&Path)) -> Ran {
            let mut tree = workflow();
            let at = at(&mut tree, FRESH);
            let step = steps(&mut tree)[at].clone();
            run_step(&tree, &step, "", change)
        }

        fn stale(names: &[&str], change: impl FnOnce(&Path)) {
            let ran = checks_fresh(change);
            assert!(!ran.passed, "a stale {names:?} passes");
            for name in names {
                assert!(ran.said.contains(name), "{name} is not in: {}", ran.said);
            }
        }

        #[test]
        fn binaries_built_from_the_current_sources_and_web_files_pass() {
            let ran = checks_fresh(|_| ());
            assert!(ran.passed, "{}", ran.said);
        }

        #[test]
        fn a_binary_older_than_a_source_or_web_change_fails_the_job() {
            for binary in BINARIES {
                stale(&[binary], |root| put(root, binary, EMBEDDED, 95));
                stale(&[binary, SOURCE], |root| {
                    put(root, binary, EMBEDDED, 110);
                    put(root, PAGE, "<p>new page</p>", 120);
                    put(root, ASSET, "new script", 120);
                });
            }
            stale(&[SOURCE], |root| put(root, SOURCE, "changed", 10));
            stale(&[PAGE], |root| put(root, PAGE, "<p>new page</p>", 10));
            stale(&[ASSET], |root| put(root, ASSET, "new script", 10));
        }

        #[test]
        fn a_new_binary_that_embeds_an_old_web_file_fails_the_job() {
            for binary in [UNIT, "target/debug/foundryd"] {
                for (file, current) in [(PAGE, "new page"), (ASSET, "new script")] {
                    stale(&[binary, file], |root| {
                        put(root, binary, &EMBEDDED.replace(current, "old"), 50);
                    });
                }
            }
        }

        #[test]
        fn a_missing_binary_or_web_build_fails_the_job() {
            for file in BINARIES.into_iter().chain([PAGE]) {
                stale(&[file], |root| {
                    std::fs::remove_file(root.join(file)).unwrap()
                });
            }
        }

        #[test]
        fn a_failed_list_that_leaves_usable_output_is_refused() {
            refused("a list command whose failure is ignored", |tree| {
                let at = at(tree, FRESH);
                let run = steps(tree)[at]["run"].as_str().unwrap();
                let run = run.replace("binaries.json\"\n", "binaries.json\" || true\n");
                steps(tree)[at]["run"] = run.into();
            });
        }

        #[test]
        fn a_lost_or_late_freshness_check_is_refused() {
            refused("no freshness check", |tree| {
                let at = at(tree, FRESH);
                steps(tree).remove(at);
            });
            refused("a freshness check after the tests", |tree| {
                let at = at(tree, FRESH);
                let step = steps(tree).remove(at);
                steps(tree).push(step);
            });
        }
    }
}
