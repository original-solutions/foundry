use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::MachineHeld;
use foundry_proto::ids::{LessonId, MachineId, ProjectId, SessionId};
use foundry_proto::settings::{
    Edit, LESSON_MAX_BYTES, Lesson, SettingKey, SharedSettings, Stamp, StampKey, skill_name_ok,
};
use futures::future::BoxFuture;
use tokio::sync::mpsc;

use crate::lock::lock;
use crate::private_folder;
use crate::skills::HubSkillText;
use crate::skills::deliver::plugin;
use crate::skills::hub::Found;

pub const DELIVERED: &str = "lessons-delivered";
pub const LESSONS: &str = "lessons";
pub const LESSONS_FILE: &str = "references/field-lessons.md";
pub const PROMPT_FILE: &str = "lessons-prompt.md";
pub const LESSONS_BEGIN: &str = "FOUNDRY-LESSONS-BEGIN";
pub const LESSONS_END: &str = "FOUNDRY-LESSONS-END";
pub const DELIVERED_BEGIN: &str = "FOUNDRY-DELIVERED-BEGIN";
pub const DELIVERED_END: &str = "FOUNDRY-DELIVERED-END";
pub const READ_MORE: u64 = 256 * 1024;
pub const RETRY_AFTER: Duration = Duration::from_secs(30);
pub const TRIES: u32 = 10;

pub fn lessons_file(folder: &Path, skill: &str) -> PathBuf {
    folder.join(LESSONS).join(format!("{skill}.md"))
}

pub fn uploaded_file(folder: &Path, skill: &str) -> PathBuf {
    plugin(folder).join("skills").join(skill).join(LESSONS_FILE)
}

pub const BUNDLE_PROMPT: &str = "Each skill loaded from `<skills folder>/foundry` keeps its \
     field lessons in one file, `<skills folder>/lessons/<skill name>.md`. Before you run such a \
     skill, read that file in full if it exists, and apply it. When the skill's run ends, append \
     a lesson there only if it will improve the next run of this skill on any project. A lesson \
     about this repo, its product or its stack does not belong there. Write each lesson as one \
     dated bullet starting at column 0 with `- `, at the end of the file. Do not edit or delete \
     lines already in the file. This file is the skill's lessons path even where the skill's own \
     text names `references/field-lessons.md` or any other path.";

pub fn bundle_prompt(folder: &Path) -> String {
    BUNDLE_PROMPT.replace("<skills folder>", &folder.to_string_lossy())
}

pub const LESSONS_PROMPT: &str = "For any skill `<name>` that has a file \
     `<session folder>/lessons/<name>.md`, that file is its field lessons. Before you run such a \
     skill, read it in full if it exists, and apply it. When the skill's run ends, append a \
     lesson there only if it will improve the next run of this skill on any project. A lesson \
     about this repo, its product or its stack does not belong there. Write each lesson as one \
     dated bullet starting at column 0 with `- `, at the end of the file. Append it with the Edit \
     tool, or the Write tool when the file does not exist yet, never with a shell command. Do not \
     edit or delete lines already in the file. This file is the skill's lessons path even where \
     the skill's own text names `references/field-lessons.md` or any other path.";

pub fn lessons_prompt(folder: &Path) -> String {
    LESSONS_PROMPT.replace("<session folder>", &folder.to_string_lossy())
}

pub const READ_LESSONS_PROMPT: &str = "For any skill `<name>` that has a file \
     `<session folder>/lessons/<name>.md`, that file is its field lessons. Before you run such a \
     skill, read it in full if it exists, and apply it. This session may only read the file. Where \
     the skill's own text says to add a lesson, leave that step out and go on: it is no reason to \
     stop. This file is the skill's lessons path even where the skill's own text names \
     `references/field-lessons.md` or any other path.";

pub fn read_lessons_prompt(folder: &Path) -> String {
    READ_LESSONS_PROMPT.replace("<session folder>", &folder.to_string_lossy())
}

pub fn prepare_hub(folder: &Path, skills: &[Found], settings: &SharedSettings) -> io::Result<()> {
    if skills.is_empty() {
        return Ok(());
    }
    let grouped = held_by_skill(settings);
    private_folder::make(&folder.join(DELIVERED))?;
    private_folder::make(&folder.join(LESSONS))?;
    for found in skills {
        let name = found.skill.name.as_str();
        let lessons = lessons_for(&grouped, name, found.skill.alias.as_deref());
        if let Err(e) = prepare_hub_one(folder, found, &lessons) {
            tracing::warn!("lessons: {name} gets no lessons file: {e}");
        }
    }
    Ok(())
}

struct VimsLessons<'a> {
    settings: &'a SharedSettings,
    shown_as: &'a str,
}

impl crate::skills::TarLessons for VimsLessons<'_> {
    fn source_file(&self) -> &str {
        LESSONS_FILE
    }

    fn folders(&self) -> [&str; 2] {
        [LESSONS, DELIVERED]
    }

    fn prompt_file(&self) -> &str {
        PROMPT_FILE
    }

    fn prompt(&self) -> String {
        lessons_prompt(Path::new(self.shown_as))
    }

    fn texts(&self, skills: &[HubSkillText]) -> Vec<(String, String)> {
        hub_lessons(self.settings, skills)
    }
}

pub fn vims_tar(
    listing: &crate::skills::hub::Listing,
    builder: &str,
    settings: &SharedSettings,
    shown_as: &str,
) -> Result<crate::skills::HubTar, crate::skills::HubRefusal> {
    crate::skills::hub_tar(listing, builder, &VimsLessons { settings, shown_as })
}

fn hub_lessons(settings: &SharedSettings, skills: &[HubSkillText]) -> Vec<(String, String)> {
    let grouped = held_by_skill(settings);
    skills
        .iter()
        .map(|(name, alias, uploaded)| {
            let lessons = lessons_for(&grouped, name, *alias);
            ((*name).to_owned(), delivered(name, *uploaded, &lessons))
        })
        .collect()
}

fn lessons_for<'a>(
    grouped: &HashMap<&'a str, Vec<&'a str>>,
    name: &str,
    alias: Option<&str>,
) -> Vec<&'a str> {
    let mut lessons: Vec<&'a str> = grouped.get(name).cloned().unwrap_or_default();
    if let Some(alias) = alias.filter(|alias| *alias != name) {
        lessons.extend(grouped.get(alias).into_iter().flatten().copied());
    }
    lessons
}

fn prepare_hub_one(folder: &Path, found: &Found, lessons: &[&str]) -> io::Result<()> {
    let name = found.skill.name.as_str();
    let path = found.source.join(LESSONS_FILE);
    let uploaded = match fs::metadata(&path) {
        Ok(meta) if meta.is_file() => Some(fs::read(&path)?),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("its {LESSONS_FILE} is not a file"),
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let text = delivered(name, uploaded.as_deref(), lessons);
    let copy = delivered_copy(folder, name);
    fs::write(&copy, &text)?;
    let written = fs::write(lessons_file(folder, name), &text);
    if written.is_err() {
        let _ = fs::remove_file(&copy);
    }
    written
}

pub fn write_prompt(folder: &Path, shown_as: &str) -> io::Result<()> {
    fs::write(folder.join(PROMPT_FILE), bundle_prompt(Path::new(shown_as)))
}

pub fn delivered_copy(folder: &Path, skill: &str) -> PathBuf {
    folder.join(DELIVERED).join(format!("{skill}.md"))
}

pub fn prepare(
    folder: &Path,
    skills: &[(String, String)],
    settings: &SharedSettings,
) -> io::Result<()> {
    prepare_counted(folder, skills, settings).map(drop)
}

fn prepare_counted(
    folder: &Path,
    skills: &[(String, String)],
    settings: &SharedSettings,
) -> io::Result<bool> {
    if skills.is_empty() {
        return Ok(true);
    }
    let grouped = held_by_skill(settings);
    let delivered_dir = folder.join(DELIVERED);
    let lessons_dir = folder.join(LESSONS);
    let _ = private_folder::make(&delivered_dir);
    let _ = private_folder::make(&lessons_dir);
    let mut every = true;
    for (name, _) in skills {
        let lessons = grouped.get(name.as_str()).map(Vec::as_slice).unwrap_or(&[]);
        if let Err(e) = prepare_one(folder, name, lessons) {
            tracing::warn!("lessons: {name} gets no lessons file: {e}");
            every = false;
        }
    }
    Ok(every)
}

fn prepare_one(folder: &Path, name: &str, lessons: &[&str]) -> io::Result<()> {
    let path = uploaded_file(folder, name);
    let uploaded = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => {
            let bytes = fs::read(&path)?;
            fs::remove_file(&path)?;
            Some(bytes)
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("its {LESSONS_FILE} is not a file"),
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let text = delivered(name, uploaded.as_deref(), lessons);
    let copy = delivered_copy(folder, name);
    private_folder::make(&folder.join(DELIVERED))?;
    fs::write(&copy, &text)?;
    let written = private_folder::make(&folder.join(LESSONS))
        .and_then(|()| fs::write(lessons_file(folder, name), &text));
    if written.is_err() {
        let _ = fs::remove_file(&copy);
    }
    written
}

fn held_by_skill<'a>(settings: &'a SharedSettings) -> HashMap<&'a str, Vec<&'a str>> {
    let mut grouped: HashMap<&'a str, Vec<&'a Lesson>> = HashMap::new();
    for lesson in settings.lessons.values() {
        grouped
            .entry(lesson.skill.as_str())
            .or_default()
            .push(lesson);
    }
    let mut out = HashMap::with_capacity(grouped.len());
    for (skill, mut lessons) in grouped {
        lessons.sort_by_key(|lesson| {
            let seq = settings
                .stamps
                .get(&StampKey::Setting(SettingKey::Lesson(lesson.id)))
                .map_or(0, |stamp| stamp.seq);
            (seq, lesson.id)
        });
        out.insert(
            skill,
            lessons
                .into_iter()
                .map(|lesson| lesson.text.as_str())
                .collect(),
        );
    }
    out
}

fn delivered(name: &str, uploaded: Option<&[u8]>, lessons: &[&str]) -> String {
    let mut text = uploaded.map_or_else(
        || format!("# {name} field lessons"),
        |bytes| String::from_utf8_lossy(bytes).into_owned(),
    );
    for lesson in lessons {
        if holds(&text, lesson) {
            continue;
        }
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push('\n');
        text.push_str(lesson);
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

pub fn holds(file: &str, lesson: &str) -> bool {
    LessonsFile::read(file).holds(lesson)
}

pub struct LessonsFile {
    text: String,
    lines: Vec<Range<usize>>,
    entries: BTreeSet<String>,
}

impl LessonsFile {
    pub fn read(file: &str) -> Self {
        let text = file
            .strip_prefix('\u{feff}')
            .unwrap_or(file)
            .replace("\r\n", "\n");
        let mut from = 0;
        let lines = text
            .split('\n')
            .map(|line| {
                let range = from..from + line.len();
                from = range.end + 1;
                range
            })
            .collect();
        Self {
            entries: split(&text).into_iter().collect(),
            lines,
            text,
        }
    }

    fn line(&self, at: usize) -> Option<&str> {
        self.lines.get(at).map(|range| &self.text[range.clone()])
    }

    pub fn holds(&self, lesson: &str) -> bool {
        self.entries.contains(lesson) || self.stands_alone(lesson)
    }

    fn stands_alone(&self, lesson: &str) -> bool {
        let want: Vec<&str> = lesson.split('\n').collect();
        let mut back = vec![0; want.len()];
        let mut matched = 0;
        for at in 1..want.len() {
            while matched > 0 && want[at] != want[matched] {
                matched = back[matched - 1];
            }
            if want[at] == want[matched] {
                matched += 1;
            }
            back[at] = matched;
        }
        let blank = |at: Option<usize>| at.and_then(|at| self.line(at)).is_none_or(is_blank);
        let mut matched = 0;
        for (at, range) in self.lines.iter().enumerate() {
            let line = &self.text[range.clone()];
            while matched > 0 && line != want[matched] {
                matched = back[matched - 1];
            }
            if line == want[matched] {
                matched += 1;
            }
            if matched == want.len() {
                if blank((at + 1 - matched).checked_sub(1)) && blank(Some(at + 1)) {
                    return true;
                }
                matched = back[matched - 1];
            }
        }
        false
    }
}

pub fn split(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut pieces = Vec::new();
    let mut from = 0;
    for (at, line) in lines.iter().enumerate() {
        if at > from && starts_entry(line) {
            pieces.extend(trimmed(&lines[from..at]));
            from = at;
        }
    }
    pieces.extend(trimmed(&lines[from..]));
    pieces
}

fn starts_entry(line: &str) -> bool {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    line.starts_with("- ")
        || line.starts_with("* ")
        || line.starts_with('#')
        || (digits > 0 && line[digits..].starts_with(". "))
}

fn is_blank(line: &str) -> bool {
    line.chars()
        .all(|c| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn trimmed(piece: &[&str]) -> Option<String> {
    let from = piece.iter().position(|line| !is_blank(line))?;
    let to = piece.iter().rposition(|line| !is_blank(line))?;
    Some(piece[from..=to].join("\n"))
}

fn added(copy: &str, file: &str) -> String {
    if let Some(rest) = file.strip_prefix(copy) {
        return rest.to_owned();
    }
    let known: HashSet<&str> = copy.split('\n').collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut blanks = 0;
    let mut after_new = false;
    for line in file.split('\n') {
        if is_blank(line) {
            blanks += 1;
        } else if known.contains(line) {
            after_new = false;
            blanks = 0;
        } else {
            if after_new {
                kept.extend(std::iter::repeat_n("", blanks));
            }
            kept.push(line);
            after_new = true;
            blanks = 0;
        }
    }
    kept.join("\n")
}

pub fn harvest<E>(
    folder: &Path,
    hide: impl Fn(&str) -> Result<String, E>,
) -> Result<Vec<(String, String)>, E> {
    harvest_texts(changed(folder), hide)
}

pub fn harvest_texts<E>(
    files: Vec<(String, String, String)>,
    hide: impl Fn(&str) -> Result<String, E>,
) -> Result<Vec<(String, String)>, E> {
    let mut found = Vec::new();
    for (skill, copy, file) in files {
        let text = added(&copy.replace("\r\n", "\n"), &file.replace("\r\n", "\n"));
        for piece in split(&text) {
            let hidden = hide(&piece)?;
            let Some(lesson) = trimmed(&hidden.split('\n').collect::<Vec<_>>()) else {
                continue;
            };
            if lesson.len() > LESSON_MAX_BYTES {
                tracing::warn!(
                    "lessons: a lesson for {skill} of {} bytes is over {LESSON_MAX_BYTES} and is dropped",
                    lesson.len()
                );
                continue;
            }
            found.push((skill.clone(), lesson));
        }
    }
    Ok(found)
}

#[derive(Debug, PartialEq, Eq)]
pub struct Unreadable;

pub fn checked(hide: impl Fn(&str) -> String) -> impl Fn(&str) -> Result<String, Unreadable> {
    move |text| crate::secrets::if_read(text, hide(text)).ok_or(Unreadable)
}

pub fn read_harvest(output: &str) -> Option<Vec<(String, String, String)>> {
    let bytes = output.as_bytes();
    let (files, at) = read_block(bytes, 0, LESSONS_BEGIN, LESSONS_END)?;
    let (copies, _) = read_block(bytes, at, DELIVERED_BEGIN, DELIVERED_END)?;
    let mut found = Vec::new();
    for (name, file) in files {
        if !skill_name_ok(&name) {
            continue;
        }
        let Some((_, copy)) = copies.iter().find(|(held, _)| *held == name) else {
            continue;
        };
        if file.len() as u64 > copy.len() as u64 + READ_MORE {
            continue;
        }
        found.push((
            name,
            String::from_utf8_lossy(copy).into_owned(),
            String::from_utf8_lossy(file).into_owned(),
        ));
    }
    Some(found)
}

type Block<'a> = Vec<(String, &'a [u8])>;

fn read_block<'a>(
    bytes: &'a [u8],
    from: usize,
    begin: &str,
    end: &str,
) -> Option<(Block<'a>, usize)> {
    let mut at = from;
    loop {
        let (line, next) = take_line(bytes, at)?;
        at = next;
        if line == begin.as_bytes() {
            break;
        }
    }
    let mut entries = Vec::new();
    loop {
        let (line, next) = take_line(bytes, at)?;
        if line == end.as_bytes() {
            return Some((entries, next));
        }
        let (name, length) = std::str::from_utf8(line).ok()?.rsplit_once(' ')?;
        let length: usize = length.parse().ok()?;
        let stop = next.checked_add(length)?;
        let body = bytes.get(next..stop)?;
        if bytes.get(stop) != Some(&b'\n') {
            return None;
        }
        entries.push((name.to_owned(), body));
        at = stop + 1;
    }
}

fn take_line(bytes: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let rest = bytes.get(at..).filter(|rest| !rest.is_empty())?;
    match rest.iter().position(|byte| *byte == b'\n') {
        Some(len) => Some((&rest[..len], at + len + 1)),
        None => Some((rest, bytes.len())),
    }
}

fn changed(folder: &Path) -> Vec<(String, String, String)> {
    let mut names: Vec<String> = match fs::read_dir(folder.join(DELIVERED)) {
        Ok(entries) => entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                Some(name.strip_suffix(".md")?.to_owned())
            })
            .filter(|name| skill_name_ok(name))
            .collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            tracing::warn!(
                "lessons: cannot read {}: {e}",
                folder.join(DELIVERED).display()
            );
            return Vec::new();
        }
    };
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let copy = read_regular(&delivered_copy(folder, &name), u64::MAX)?;
            let cap = copy.len() as u64 + READ_MORE;
            let file = read_regular(&lessons_file(folder, &name), cap)?;
            if file == copy {
                return None;
            }
            Some((
                name,
                String::from_utf8_lossy(&copy).into_owned(),
                String::from_utf8_lossy(&file).into_owned(),
            ))
        })
        .collect()
}

fn read_regular(path: &Path, cap: u64) -> Option<Vec<u8>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            tracing::warn!(
                "lessons: {} is not a regular file, so it is not read",
                path.display()
            );
            return None;
        }
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                tracing::warn!("lessons: cannot read {}: {e}", path.display());
            }
            return None;
        }
    }
    let mut bytes = Vec::new();
    let read =
        File::open(path).and_then(|file| file.take(cap.saturating_add(1)).read_to_end(&mut bytes));
    if let Err(e) = read {
        tracing::warn!("lessons: cannot read {}: {e}", path.display());
        return None;
    }
    if bytes.len() as u64 > cap {
        tracing::warn!(
            "lessons: {} is over {cap} bytes, so it is not read",
            path.display()
        );
        return None;
    }
    Some(bytes)
}

pub fn id(session: SessionId, skill: &str, text: &str) -> LessonId {
    let mut input = Vec::with_capacity(24 + skill.len() + text.len());
    input.extend_from_slice(session.0.as_bytes());
    for field in [skill, text] {
        input.extend_from_slice(&(field.len() as u32).to_be_bytes());
        input.extend_from_slice(field.as_bytes());
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, &input);
    let mut id = [0; 16];
    id.copy_from_slice(&digest.as_ref()[..16]);
    LessonId(id)
}

pub fn adds(
    session: SessionId,
    project: Option<ProjectId>,
    at: u64,
    found: Vec<(String, String)>,
    settings: &SharedSettings,
) -> Vec<Lesson> {
    let mut seen = BTreeSet::new();
    found
        .into_iter()
        .filter_map(|(skill, text)| {
            let id = id(session, &skill, &text);
            let stamped = settings
                .stamps
                .contains_key(&StampKey::Setting(SettingKey::Lesson(id)));
            (!stamped && seen.insert(id)).then_some(Lesson {
                id,
                skill,
                text,
                session,
                project,
                at,
                exported: false,
            })
        })
        .collect()
}

pub trait Edits: Send + Sync {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<Stamp, NotAdded>>;
}

#[derive(Debug, thiserror::Error)]
pub enum NotAdded {
    #[error("{0}")]
    Again(String),
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Failed(String),
}

struct Queued {
    lesson: Lesson,
    tries: u32,
}

#[derive(Clone)]
pub struct Sender {
    queue: mpsc::UnboundedSender<Queued>,
    pending: Arc<Mutex<HashSet<LessonId>>>,
}

impl Sender {
    pub fn add(&self, lesson: Lesson) {
        if !lock(&self.pending).insert(lesson.id) {
            return;
        }
        let id = lesson.id;
        if self.queue.send(Queued { lesson, tries: 0 }).is_err() {
            lock(&self.pending).remove(&id);
        }
    }

    fn settled(&self, id: LessonId) {
        lock(&self.pending).remove(&id);
    }
}

pub struct Queue {
    sender: Sender,
    receiver: mpsc::UnboundedReceiver<Queued>,
}

impl Default for Queue {
    fn default() -> Self {
        Self::new()
    }
}

impl Queue {
    pub fn new() -> Self {
        let (queue, receiver) = mpsc::unbounded_channel();
        Self {
            sender: Sender {
                queue,
                pending: Arc::default(),
            },
            receiver,
        }
    }

    pub fn sender(&self) -> Sender {
        self.sender.clone()
    }

    #[cfg(test)]
    #[cfg_attr(macos_check, allow(dead_code))]
    pub(crate) fn drain(&mut self) -> Vec<Lesson> {
        std::iter::from_fn(|| self.receiver.try_recv().ok())
            .map(|queued| queued.lesson)
            .collect()
    }

    pub async fn run(self, edits: Arc<dyn Edits>) {
        let Self {
            sender,
            mut receiver,
        } = self;
        while let Some(queued) = receiver.recv().await {
            let skill = queued.lesson.skill.clone();
            let sent = edits
                .edit(Edit::AddLesson {
                    lesson: queued.lesson.clone(),
                })
                .await;
            let id = queued.lesson.id;
            match sent {
                Ok(_) => sender.settled(id),
                Err(error @ NotAdded::Again(_)) if queued.tries + 1 < TRIES => {
                    tracing::debug!(%skill, %error, "lessons: a lesson was not added; trying again");
                    let again = sender.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(RETRY_AFTER).await;
                        let requeued = Queued {
                            lesson: queued.lesson,
                            tries: queued.tries + 1,
                        };
                        if again.queue.send(requeued).is_err() {
                            again.settled(id);
                        }
                    });
                }
                Err(error @ NotAdded::Refused(_)) => {
                    sender.settled(id);
                    tracing::debug!(%skill, %error, "lessons: a lesson was refused");
                }
                Err(error @ (NotAdded::Again(_) | NotAdded::Failed(_))) => {
                    sender.settled(id);
                    tracing::warn!(%skill, %error, tries = queued.tries + 1, "lessons: a lesson was not added and is given up");
                }
            }
        }
    }
}

pub const WRITE_HERE: &str = "lessons-write-here";
pub const APPEND_BESIDE: &str = ".field-lessons.md.foundry";
pub const APPEND_EVERY: Duration = Duration::from_secs(30);
pub const APPEND_TRIES: u32 = 3;

pub fn writes_here(data: &Path) -> bool {
    fs::symlink_metadata(data.join(WRITE_HERE)).is_ok_and(|meta| meta.is_file())
}

pub fn set_write_here(data: &Path, on: bool) -> io::Result<()> {
    let switch = data.join(WRITE_HERE);
    if on {
        return fs::write(switch, "on\n");
    }
    crate::removal::gone(fs::remove_file(switch))
}

pub fn write_here_command(on: bool) -> std::process::ExitCode {
    let Some(data) = crate::home::for_command("lessons write-here") else {
        return std::process::ExitCode::FAILURE;
    };
    match private_folder::make(&data).and_then(|()| set_write_here(&data, on)) {
        Ok(()) if on => {
            println!(
                "foundryd lessons write-here: automatic writing is on. This machine now writes each new lesson to references/field-lessons.md in its skills source folders. It never commits. To turn it off, run: foundryd lessons write-here off"
            );
            if let Some(warning) = unwritten(std::env::var_os("HOME")) {
                eprintln!("foundryd lessons write-here: warning: {warning}");
            }
            std::process::ExitCode::SUCCESS
        }
        Ok(()) => {
            println!(
                "foundryd lessons write-here: automatic writing is off. This machine no longer writes lessons."
            );
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("foundryd lessons write-here: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn unwritten(home: Option<std::ffi::OsString>) -> Option<String> {
    let hub = crate::skills::hub::path(home)?;
    let skills = crate::skills::hub::list(&hub).unwrap_or_default().skills;
    if skills.is_empty() {
        return Some(format!(
            "{} holds no skills, so this machine writes no lessons until it does.",
            hub.display()
        ));
    }
    let loose: Vec<String> = skills
        .into_iter()
        .filter(|found| !in_git(&found.source))
        .map(|found| found.skill.name)
        .collect();
    (!loose.is_empty()).then(|| {
        format!(
            "these skills are not in a git clone, so their lessons are not written: {}",
            loose.join(", ")
        )
    })
}

type Hook = Arc<dyn Fn(&Path) + Send + Sync>;
type Between = Option<Hook>;

pub struct Appender {
    hub: PathBuf,
    edits: Arc<dyn Edits>,
    appended: HashMap<LessonId, bool>,
    logged: HashSet<LessonId>,
    #[cfg(test)]
    pub between: Between,
}

enum Appended {
    Done,
    NoGit,
    Changing,
}

impl Appender {
    pub fn new(hub: PathBuf, edits: Arc<dyn Edits>) -> Self {
        Self {
            hub,
            edits,
            appended: HashMap::new(),
            logged: HashSet::new(),
            #[cfg(test)]
            between: None,
        }
    }

    fn between(&self) -> Between {
        #[cfg(test)]
        return self.between.clone();
        #[cfg(not(test))]
        None
    }

    async fn remove(&self, id: LessonId) -> bool {
        match self.edits.edit(Edit::RemoveLesson { id }).await {
            Ok(_) => true,
            Err(error) => {
                tracing::debug!(lesson = %id, %error, "lessons: a lesson's removal did not land; it is sent again on the next pass");
                false
            }
        }
    }

    pub async fn pass(
        &mut self,
        settings: &SharedSettings,
        held: &std::collections::BTreeMap<MachineId, MachineHeld>,
    ) {
        self.appended
            .retain(|id, _| settings.lessons.contains_key(id));
        self.logged.retain(|id| settings.lessons.contains_key(id));
        for lesson in settings.lessons.values().filter(|lesson| lesson.exported) {
            self.remove(lesson.id).await;
        }
        let unlanded: Vec<LessonId> = self
            .appended
            .iter()
            .filter(|(_, landed)| !**landed)
            .map(|(id, _)| *id)
            .collect();
        for id in unlanded {
            let landed = self.remove(id).await;
            self.appended.insert(id, landed);
        }

        let hub = self.hub.clone();
        let Ok(Some(listing)) =
            tokio::task::spawn_blocking(move || crate::skills::hub::list(&hub)).await
        else {
            return;
        };
        let sources: HashMap<&str, &Path> = listing
            .skills
            .iter()
            .map(|found| (found.skill.name.as_str(), found.source.as_path()))
            .collect();
        let mut aliases: HashMap<&str, &str> = HashMap::new();
        let reported = held
            .values()
            .flat_map(|machine| machine.hub.iter().flatten());
        for skill in listing
            .skills
            .iter()
            .map(|found| &found.skill)
            .chain(reported)
        {
            if let Some(alias) = skill.alias.as_deref()
                && sources.contains_key(skill.name.as_str())
            {
                aliases.entry(alias).or_insert(skill.name.as_str());
            }
        }

        let mut by_skill: std::collections::BTreeMap<&str, Vec<&Lesson>> =
            std::collections::BTreeMap::new();
        for lesson in settings.lessons.values() {
            if lesson.exported || self.appended.contains_key(&lesson.id) {
                continue;
            }
            let skill = lesson.skill.as_str();
            let name = if sources.contains_key(skill) {
                Some(skill)
            } else {
                aliases.get(skill).copied()
            };
            if let Some(name) = name {
                by_skill.entry(name).or_default().push(lesson);
            }
        }

        for (name, mut lessons) in by_skill {
            lessons.sort_by_key(|lesson| {
                let seq = settings
                    .stamps
                    .get(&StampKey::Setting(SettingKey::Lesson(lesson.id)))
                    .map_or(0, |stamp| stamp.seq);
                (seq, lesson.id)
            });
            let source = sources[name].to_path_buf();
            let skill = name.to_owned();
            let texts: Vec<String> = lessons.iter().map(|lesson| lesson.text.clone()).collect();
            let between = self.between();
            let done = tokio::task::spawn_blocking(move || {
                let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
                append_to(&source, &skill, &texts, between.as_ref())
            })
            .await
            .unwrap_or_else(|_| Err(io::Error::other("the append stopped")));
            match done {
                Ok(Appended::Done) => {
                    for lesson in lessons {
                        let landed = self.remove(lesson.id).await;
                        self.appended.insert(lesson.id, landed);
                    }
                }
                Ok(Appended::NoGit) => {}
                Ok(Appended::Changing) => {
                    tracing::debug!(
                        skill = name,
                        "lessons: the lessons file kept changing; its lessons stay held"
                    );
                }
                Err(error) => {
                    for lesson in lessons {
                        if self.logged.insert(lesson.id) {
                            tracing::warn!(skill = name, lesson = %lesson.id, %error, "lessons: a lesson could not be appended to its skill; it stays held and is tried again");
                        }
                    }
                }
            }
        }
    }
}

fn in_git(source: &Path) -> bool {
    source
        .ancestors()
        .any(|dir| fs::symlink_metadata(dir.join(".git")).is_ok())
}

fn append_to(
    source: &Path,
    name: &str,
    lessons: &[&str],
    between: Option<&Hook>,
) -> io::Result<Appended> {
    if !in_git(source) {
        return Ok(Appended::NoGit);
    }
    let file = source.join(LESSONS_FILE);
    let references = file.parent().unwrap_or(source).to_path_buf();
    match fs::symlink_metadata(&references) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(io::Error::other("references is a symlink"));
        }
        Ok(meta) if !meta.is_dir() => {
            return Err(io::Error::other("references is not a folder"));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => private_folder::make(&references)?,
        Err(error) => return Err(error),
    }
    if !fs::canonicalize(&references)?.starts_with(fs::canonicalize(source)?) {
        return Err(io::Error::other(
            "references resolves outside the skill's folder",
        ));
    }
    match fs::symlink_metadata(&file) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(io::Error::other("the lessons file is a symlink"));
        }
        Ok(meta) if !meta.is_file() => {
            return Err(io::Error::other("the lessons file is not a file"));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&file)
            {
                Ok(mut stub) => {
                    io::Write::write_all(&mut stub, format!("# {name} field lessons\n").as_bytes())?
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(error) => return Err(error),
    }
    let beside = references.join(APPEND_BESIDE);
    for _ in 0..APPEND_TRIES {
        let before = fs::read(&file)?;
        let text = std::str::from_utf8(&before)
            .map_err(|_| io::Error::other("the lessons file is not UTF-8"))?;
        if lessons.iter().all(|lesson| holds(text, lesson)) {
            return Ok(Appended::Done);
        }
        let mut after = delivered(name, Some(&before), lessons);
        if text.contains("\r\n") {
            let added = after.split_off(text.len());
            after.push_str(&added.replace("\r\n", "\n").replace('\n', "\r\n"));
        }
        let _ = fs::remove_file(&beside);
        if let Err(error) = write_beside(&beside, &file, after.as_bytes()) {
            let _ = fs::remove_file(&beside);
            return Err(error);
        }
        if let Some(between) = between {
            between(&file);
        }
        if fs::read(&file)? == before {
            if let Err(error) = fs::rename(&beside, &file) {
                let _ = fs::remove_file(&beside);
                return Err(error);
            }
            fs::File::open(&references)?.sync_all()?;
            return Ok(Appended::Done);
        }
        let _ = fs::remove_file(&beside);
    }
    Ok(Appended::Changing)
}

fn write_beside(beside: &Path, file: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(beside)?;
    io::Write::write_all(&mut out, bytes)?;
    out.set_permissions(fs::metadata(file)?.permissions())?;
    out.sync_all()
}

pub async fn append(
    store: Arc<Mutex<crate::store::Store>>,
    data: PathBuf,
    hub: Option<PathBuf>,
    edits: Arc<dyn Edits>,
) {
    let Some(hub) = hub else {
        return std::future::pending().await;
    };
    let mut changes = lock(&store).changes();
    let mut appender = Appender::new(hub, edits);
    loop {
        let seen = lock(&store).settings_seq().ok();
        let switch = data.clone();
        if tokio::task::spawn_blocking(move || writes_here(&switch))
            .await
            .unwrap_or(false)
        {
            let read = {
                let store = lock(&store);
                store.settings().ok().zip(store.helds().ok())
            };
            if let Some((settings, held)) = read {
                appender.pass(&settings, &held).await;
            }
        }
        let deadline = tokio::time::Instant::now() + APPEND_EVERY;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => break,
                changed = changes.changed() => {
                    if changed.is_err() {
                        tokio::time::sleep_until(deadline).await;
                        break;
                    }
                    if lock(&store).settings_seq().ok() != seen {
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod fixture {
    use std::sync::Mutex;

    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::{Edit, Lesson, Stamp};
    use futures::future::BoxFuture;

    use super::{DELIVERED_BEGIN, DELIVERED_END, Edits, LESSONS_BEGIN, LESSONS_END, NotAdded};

    pub(crate) fn harvest_output(lessons: &[(&str, &str)], delivered: &[(&str, &str)]) -> String {
        format!(
            "{}{}",
            harvest_block(LESSONS_BEGIN, LESSONS_END, lessons),
            harvest_block(DELIVERED_BEGIN, DELIVERED_END, delivered),
        )
    }

    fn harvest_block(begin: &str, end: &str, entries: &[(&str, &str)]) -> String {
        let mut text = format!("{begin}\n");
        for (name, body) in entries {
            text.push_str(&format!("{name} {}\n{body}\n", body.len()));
        }
        text.push_str(end);
        text.push('\n');
        text
    }

    pub(crate) fn triple(name: &str, copy: &str, file: &str) -> (String, String, String) {
        (name.to_owned(), copy.to_owned(), file.to_owned())
    }

    #[derive(Default)]
    pub(crate) struct Recorder(Mutex<Vec<Lesson>>);

    impl Recorder {
        pub(crate) fn sent(&self) -> Vec<Lesson> {
            self.0.lock().unwrap().clone()
        }

        pub(crate) fn texts(&self) -> Vec<String> {
            self.sent().into_iter().map(|lesson| lesson.text).collect()
        }
    }

    impl Edits for Recorder {
        fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<Stamp, NotAdded>> {
            if let Edit::AddLesson { lesson } = edit {
                self.0.lock().unwrap().push(lesson);
            }
            Box::pin(async {
                Ok(Stamp {
                    seq: 1,
                    by: MachineId(uuid::Uuid::nil()),
                })
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::ids::{LessonId, MachineId, ProjectId, SessionId, SkillId};
    use foundry_proto::settings::{
        Edit, LESSON_MAX_BYTES, Lesson, SettingKey, SharedSettings, Skill, Stamp, StampKey,
    };
    use futures::future::BoxFuture;

    use super::*;
    use crate::test_log::Logged;

    const SESSION: SessionId = SessionId(uuid::Uuid::from_u128(7));

    fn skill(name: &str) -> Skill {
        Skill {
            id: SkillId::random(),
            name: name.to_owned(),
            description: format!("Does {name}."),
            digest: "0".repeat(64),
            size: 1,
            files: 1,
        }
    }

    fn held(skills: &[&str], lessons: &[(&str, &str, u64, bool)]) -> SharedSettings {
        let by = MachineId(uuid::Uuid::from_u128(1));
        let mut settings = SharedSettings {
            seq: 1,
            ..SharedSettings::default()
        };
        for name in skills {
            let made = skill(name);
            settings.skills.insert(made.id, made);
        }
        for (n, (name, text, seq, exported)) in lessons.iter().enumerate() {
            let lesson = Lesson {
                id: LessonId([n as u8 + 1; 16]),
                skill: (*name).to_owned(),
                text: (*text).to_owned(),
                session: SessionId::random(),
                project: None,
                at: 1,
                exported: *exported,
            };
            settings.stamps.insert(
                StampKey::Setting(SettingKey::Lesson(lesson.id)),
                Stamp { seq: *seq, by },
            );
            settings.lessons.insert(lesson.id, lesson);
        }
        settings
    }

    fn delivered_pair(name: &str) -> (String, String) {
        (name.to_owned(), "0".repeat(64))
    }

    struct Folder {
        dir: tempfile::TempDir,
    }

    impl Folder {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
            }
        }

        fn path(&self) -> &Path {
            self.dir.path()
        }

        fn skill(&self, name: &str, lessons: Option<&str>) {
            let dir = self.path().join("foundry/skills").join(name);
            std::fs::create_dir_all(dir.join("references")).unwrap();
            std::fs::write(dir.join("SKILL.md"), format!("# {name}\n")).unwrap();
            if let Some(text) = lessons {
                std::fs::write(dir.join("references/field-lessons.md"), text).unwrap();
            }
        }

        fn lessons_file(&self, name: &str) -> PathBuf {
            self.path().join("lessons").join(format!("{name}.md"))
        }

        fn uploaded(&self, name: &str) -> PathBuf {
            self.path()
                .join("foundry/skills")
                .join(name)
                .join("references/field-lessons.md")
        }

        fn copy(&self, name: &str) -> PathBuf {
            self.path()
                .join("lessons-delivered")
                .join(format!("{name}.md"))
        }

        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.lessons_file(name)).unwrap()
        }

        fn append(&self, name: &str, text: &str) {
            let now = self.read(name);
            std::fs::write(self.lessons_file(name), format!("{now}{text}")).unwrap();
        }

        fn write(&self, name: &str, file: &str) {
            std::fs::create_dir_all(self.path().join("lessons")).unwrap();
            std::fs::write(self.lessons_file(name), file).unwrap();
        }

        fn deliver(&self, name: &str, file: &str) {
            self.skill(name, None);
            self.write(name, file);
            std::fs::create_dir_all(self.path().join("lessons-delivered")).unwrap();
            std::fs::write(self.copy(name), file).unwrap();
        }
    }

    fn plain(text: &str) -> Result<String, ()> {
        Ok(text.to_owned())
    }

    fn found(folder: &Path) -> Vec<(String, String)> {
        harvest(folder, plain).unwrap()
    }

    fn texts(found: &[(String, String)]) -> Vec<&str> {
        found.iter().map(|(_, text)| text.as_str()).collect()
    }

    mod harvest_of_a_lessons_file {
        use super::*;

        #[test]
        fn a_rewritten_file_keeps_the_blank_lines_inside_a_new_lesson() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n\n- a\n\n- b\n");
            std::fs::write(
                folder.lessons_file("x"),
                "# x field lessons\n\n- a\n## h\n\nbody\n\n- b\n",
            )
            .unwrap();

            assert_eq!(texts(&found(folder.path())), ["## h\n\nbody"]);
        }

        #[test]
        fn a_lesson_over_the_cap_before_hiding_and_under_it_after_is_kept() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n");
            let secret = "s".repeat(LESSON_MAX_BYTES);
            folder.append("x", &format!("- the key {secret} is held\n"));

            let hidden = harvest(folder.path(), |text: &str| {
                Ok::<_, ()>(text.replace(&secret, "***"))
            })
            .unwrap();

            assert_eq!(texts(&hidden), ["- the key *** is held"]);
        }

        #[test]
        fn one_appended_bullet_gives_one_lesson() {
            let folder = Folder::new();
            folder.deliver("triage", "# triage field lessons\n");
            folder.append("triage", "- 2026-12-04: check the labels first\n");

            assert_eq!(
                found(folder.path()),
                [(
                    "triage".to_owned(),
                    "- 2026-12-04: check the labels first".to_owned()
                )]
            );
        }

        #[test]
        fn a_second_bullet_in_a_later_turn_gives_the_first_id_again_and_one_new_id() {
            let folder = Folder::new();
            folder.deliver("triage", "# triage field lessons\n");
            folder.append("triage", "- first\n");
            let turn_one: Vec<LessonId> = found(folder.path())
                .iter()
                .map(|(skill, text)| id(SESSION, skill, text))
                .collect();
            folder.append("triage", "- second\n");

            let turn_two: Vec<LessonId> = found(folder.path())
                .iter()
                .map(|(skill, text)| id(SESSION, skill, text))
                .collect();

            assert_eq!(turn_one.len(), 1);
            assert_eq!(turn_two.len(), 2);
            assert_eq!(turn_two[0], turn_one[0]);
            assert_ne!(turn_two[1], turn_one[0]);
            assert_eq!(texts(&found(folder.path())), ["- first", "- second"]);
        }

        #[test]
        fn a_heading_with_a_paragraph_and_a_blank_line_inside_stays_one_lesson() {
            let folder = Folder::new();
            folder.deliver("triage", "# triage field lessons\n");
            folder.append(
                "triage",
                "\n## 2026-12-04 labels\n\nRead the labels first.\n  They say the state.\n\n",
            );

            assert_eq!(
                texts(&found(folder.path())),
                ["## 2026-12-04 labels\n\nRead the labels first.\n  They say the state."]
            );
        }

        #[test]
        fn a_file_rewritten_in_another_order_gives_only_the_lines_the_copy_lacks() {
            let folder = Folder::new();
            folder.deliver("triage", "# triage field lessons\n\n- a\n\n- b\n");
            std::fs::write(
                folder.lessons_file("triage"),
                "# triage field lessons\n\n- b\n- new one\n\n- another\n- a\n",
            )
            .unwrap();

            assert_eq!(texts(&found(folder.path())), ["- new one", "- another"]);
        }

        #[test]
        fn the_worked_example_gives_exactly_old_edited_and_new() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n- old\n");
            std::fs::write(
                folder.lessons_file("x"),
                "# x field lessons\n- old edited\n- new\n",
            )
            .unwrap();

            assert_eq!(texts(&found(folder.path())), ["- old edited", "- new"]);
        }

        #[test]
        fn a_deleted_delivered_line_gives_nothing() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n\n- old\n\n- older\n");
            std::fs::write(folder.lessons_file("x"), "# x field lessons\n\n- older\n").unwrap();

            assert!(found(folder.path()).is_empty());
        }

        #[test]
        fn a_file_equal_to_its_copy_gives_nothing() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n\n- old\n");

            assert!(found(folder.path()).is_empty());
        }

        #[test]
        fn crlf_lines_read_as_their_lf_form() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\r\n- old\r\n");
            std::fs::write(
                folder.lessons_file("x"),
                "# x field lessons\r\n- old\r\n- new\r\n",
            )
            .unwrap();

            assert_eq!(texts(&found(folder.path())), ["- new"]);
        }

        #[test]
        fn a_file_over_the_read_cap_is_skipped() {
            let folder = Folder::new();
            let copy = "# x field lessons\n";
            folder.deliver("x", copy);
            folder.deliver("y", copy);
            let over = copy.len() + READ_MORE as usize + 1;
            let big = format!("{copy}- {}\n", "z".repeat(over));
            std::fs::write(folder.lessons_file("x"), big).unwrap();
            folder.append("y", "- kept\n");

            assert_eq!(
                found(folder.path()),
                [("y".to_owned(), "- kept".to_owned())]
            );
        }

        #[test]
        fn a_symlinked_lessons_file_is_skipped() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n");
            let outside = folder.path().join("outside.md");
            std::fs::write(&outside, "# x field lessons\n- planted\n").unwrap();
            std::fs::remove_file(folder.lessons_file("x")).unwrap();
            std::os::unix::fs::symlink(&outside, folder.lessons_file("x")).unwrap();

            assert!(found(folder.path()).is_empty());
        }

        #[test]
        fn a_lessons_file_with_no_delivered_copy_is_not_read() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n");
            folder.write("other", "# other field lessons\n- not delivered\n");

            assert!(found(folder.path()).is_empty());
        }

        #[test]
        fn a_bullet_appended_to_the_lessons_file_is_harvested_and_one_inside_the_plugin_is_not() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n");
            std::fs::write(
                folder.uploaded("x"),
                "# x field lessons\n- written inside the plugin\n",
            )
            .unwrap();
            assert!(found(folder.path()).is_empty());

            folder.append("x", "- appended\n");

            assert_eq!(
                found(folder.path()),
                [("x".to_owned(), "- appended".to_owned())]
            );
            assert_eq!(folder.lessons_file("x"), lessons_file(folder.path(), "x"));
        }

        #[test]
        fn a_folder_with_no_delivered_copies_gives_nothing() {
            let folder = Folder::new();

            assert!(found(folder.path()).is_empty());
            assert!(found(&folder.path().join("gone")).is_empty());
        }

        #[test]
        fn a_lesson_over_4096_bytes_is_dropped_and_logged_without_its_text() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n");
            let long = format!("- {}", "q".repeat(LESSON_MAX_BYTES));
            folder.append("x", &format!("{long}\n- short\n"));

            assert_eq!(texts(&found(folder.path())), ["- short"]);
            let lines = logged.warnings();
            assert!(
                lines
                    .iter()
                    .any(|line| line.contains("x") && line.contains(&long.len().to_string())),
                "{lines:?}"
            );
            assert!(!logged.text().contains("qqqq"), "{lines:?}");
        }

        #[test]
        fn a_lesson_of_exactly_4096_bytes_is_kept() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n");
            let most = format!("- {}", "q".repeat(LESSON_MAX_BYTES - 2));
            folder.append("x", &format!("{most}\n"));

            assert_eq!(texts(&found(folder.path())), [most.as_str()]);
        }

        #[test]
        fn each_lesson_is_hidden_before_its_length_and_id_are_taken() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n");
            folder.append("x", "- the key is gw-secret-1 and sk-token\n");

            let hidden = harvest(folder.path(), |text: &str| {
                Ok::<_, ()>(
                    text.replace("gw-secret-1", "***")
                        .replace("sk-token", "***"),
                )
            })
            .unwrap();

            assert_eq!(texts(&hidden), ["- the key is *** and ***"]);
        }

        #[test]
        fn a_hide_that_fails_adds_nothing() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n");
            folder.deliver("y", "# y field lessons\n");
            folder.append("x", "- one\n");
            folder.append("y", "- two\n");

            let failed = harvest(folder.path(), |text: &str| {
                if text.contains("two") {
                    Err("unreadable")
                } else {
                    Ok(text.to_owned())
                }
            });

            assert_eq!(failed, Err("unreadable"));
        }
    }

    mod lesson_id {
        use super::*;

        #[test]
        fn the_id_is_sha256_over_the_session_bytes_then_each_length_prefixed_field() {
            let session = SessionId(uuid::Uuid::from_u128(0x0102));
            let mut input = Vec::new();
            input.extend_from_slice(session.0.as_bytes());
            input.extend_from_slice(&5u32.to_be_bytes());
            input.extend_from_slice(b"skill");
            input.extend_from_slice(&4u32.to_be_bytes());
            input.extend_from_slice(b"- hi");
            let digest = ring::digest::digest(&ring::digest::SHA256, &input);
            let mut want = [0; 16];
            want.copy_from_slice(&digest.as_ref()[..16]);

            assert_eq!(id(session, "skill", "- hi"), LessonId(want));
        }

        #[test]
        fn the_id_is_stable_for_one_session_skill_and_text_and_differs_for_another_session() {
            let one = id(SESSION, "triage", "- a");

            assert_eq!(id(SESSION, "triage", "- a"), one);
            assert_ne!(id(SessionId::random(), "triage", "- a"), one);
            assert_ne!(id(SESSION, "triage", "- b"), one);
            assert_ne!(id(SESSION, "triagE", "- a"), one);
            assert_ne!(id(SESSION, "tri", "age- a"), id(SESSION, "triage", "- a"));
        }
    }

    mod what_is_sent {
        use super::*;

        #[test]
        fn a_lesson_is_sent_with_its_session_project_and_time_and_never_as_exported() {
            let project = ProjectId::random();
            let settings = held(&["triage"], &[]);

            let sent = adds(
                SESSION,
                Some(project),
                42,
                vec![("triage".to_owned(), "- a".to_owned())],
                &settings,
            );

            assert_eq!(
                sent,
                [Lesson {
                    id: id(SESSION, "triage", "- a"),
                    skill: "triage".to_owned(),
                    text: "- a".to_owned(),
                    session: SESSION,
                    project: Some(project),
                    at: 42,
                    exported: false,
                }]
            );
        }

        #[test]
        fn an_id_the_local_copy_holds_live_or_removed_is_not_sent() {
            let by = MachineId(uuid::Uuid::from_u128(1));
            let mut settings = held(&["triage"], &[]);
            let live = Lesson {
                id: id(SESSION, "triage", "- live"),
                skill: "triage".to_owned(),
                text: "- live".to_owned(),
                session: SESSION,
                project: None,
                at: 1,
                exported: false,
            };
            settings.lessons.insert(live.id, live.clone());
            for gone in [live.id, id(SESSION, "triage", "- removed")] {
                settings.stamps.insert(
                    StampKey::Setting(SettingKey::Lesson(gone)),
                    Stamp { seq: 3, by },
                );
            }

            let sent = adds(
                SESSION,
                None,
                1,
                vec![
                    ("triage".to_owned(), "- live".to_owned()),
                    ("triage".to_owned(), "- removed".to_owned()),
                    ("triage".to_owned(), "- new".to_owned()),
                    ("triage".to_owned(), "- new".to_owned()),
                ],
                &settings,
            );

            assert_eq!(
                sent.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
                ["- new"]
            );
        }
    }

    mod delivered_file {
        use super::*;

        #[test]
        fn a_self_overlapping_block_after_a_false_start_is_held() {
            let folder = Folder::new();
            folder.skill("x", Some("# x field lessons\n\na\n\na\n\na\n\nb\n"));
            let settings = held(&["x"], &[("x", "a\n\na\n\nb", 1, false)]);

            prepared(&folder, &["x"], &settings);

            assert_eq!(folder.read("x"), "# x field lessons\n\na\n\na\n\na\n\nb\n");
        }

        #[test]
        fn a_block_held_only_where_it_overlaps_an_earlier_match_not_set_off_is_held() {
            let folder = Folder::new();
            folder.skill("x", Some("# x field lessons\nq\nq\nq\n"));
            let settings = held(&["x"], &[("x", "q\nq", 1, false), ("x", "q", 2, false)]);

            prepared(&folder, &["x"], &settings);

            assert_eq!(
                folder.read("x"),
                "# x field lessons\nq\nq\nq\n\nq\nq\n\nq\n"
            );
        }

        #[test]
        fn a_skill_whose_copy_cannot_be_written_gets_no_lessons_file_and_none_in_the_plugin() {
            let folder = Folder::new();
            folder.skill("x", Some("# x field lessons\n- uploaded"));
            folder.skill("y", None);
            std::fs::write(folder.path().join(DELIVERED), "a file, not a folder").unwrap();
            let settings = held(&["x", "y"], &[("x", "- held", 1, false)]);

            prepared(&folder, &["x", "y"], &settings);

            assert!(!folder.lessons_file("x").exists());
            assert!(!folder.lessons_file("y").exists());
            assert!(!folder.uploaded("x").exists());
        }

        #[test]
        fn a_skill_whose_lessons_file_cannot_be_written_has_no_copy_left() {
            let folder = Folder::new();
            folder.skill("x", Some("# x field lessons\n- uploaded\n"));
            std::fs::write(folder.path().join(LESSONS), "a file, not a folder").unwrap();

            prepared(&folder, &["x"], &held(&["x"], &[]));

            assert!(!folder.copy("x").exists());
            assert!(!folder.uploaded("x").exists());
        }

        #[test]
        fn the_file_and_its_copy_are_written_outside_the_plugin_and_the_uploaded_one_is_removed() {
            let folder = Folder::new();
            folder.skill("x", Some("# x field lessons\n\n- uploaded\n"));
            folder.skill("y", None);

            prepared(&folder, &["x", "y"], &held(&["x", "y"], &[]));

            for name in ["x", "y"] {
                assert_eq!(
                    folder.lessons_file(name),
                    folder.path().join("lessons").join(format!("{name}.md"))
                );
                assert!(folder.lessons_file(name).is_file());
                assert!(folder.copy(name).is_file());
                assert!(!folder.uploaded(name).exists());
            }
            assert_eq!(folder.read("x"), "# x field lessons\n\n- uploaded\n");
            assert!(folder.path().join("foundry/skills/x/SKILL.md").is_file());
        }

        #[test]
        fn a_skill_whose_uploaded_lessons_file_cannot_be_read_is_skipped_and_the_rest_are_prepared()
        {
            let folder = Folder::new();
            let bad = folder.path().join("foundry/skills/bad");
            std::fs::create_dir_all(&bad).unwrap();
            std::fs::write(bad.join("references"), "a file, not a folder").unwrap();
            folder.skill("good", None);
            let settings = held(&["bad", "good"], &[("bad", "- held", 1, false)]);
            let delivered: Vec<(String, String)> =
                ["bad", "good"].iter().map(|n| delivered_pair(n)).collect();

            prepare(folder.path(), &delivered, &settings).unwrap();

            assert_eq!(
                std::fs::read_to_string(bad.join("references")).unwrap(),
                "a file, not a folder"
            );
            assert!(!folder.copy("bad").exists());
            assert_eq!(folder.read("good"), "# good field lessons\n");
            assert!(folder.copy("good").is_file());
        }

        #[test]
        fn held_lessons_at_the_size_cap_are_looked_for_in_time_linear_in_the_file() {
            let lessons: Vec<(&str, String, u64, bool)> = (0..3u8)
                .map(|n| {
                    let text = format!("{}{}", "a\n\n".repeat(1364), char::from(b'b' + n));
                    assert!(text.len() <= LESSON_MAX_BYTES);
                    ("x", text, u64::from(n) + 1, false)
                })
                .collect();
            let refs: Vec<(&str, &str, u64, bool)> = lessons
                .iter()
                .map(|(skill, text, seq, exported)| (*skill, text.as_str(), *seq, *exported))
                .collect();
            let folder = Folder::new();
            folder.skill("x", Some(&"a\n\n".repeat(400_000)));
            let started = std::time::Instant::now();

            prepared(&folder, &["x"], &held(&["x"], &refs));

            assert!(
                started.elapsed() < Duration::from_secs(5),
                "{:?}",
                started.elapsed()
            );
            assert!(folder.read("x").ends_with("\nd\n"));
        }

        fn prepared(folder: &Folder, skills: &[&str], settings: &SharedSettings) {
            let delivered: Vec<(String, String)> =
                skills.iter().map(|name| delivered_pair(name)).collect();
            prepare(folder.path(), &delivered, settings).unwrap();
        }

        #[test]
        fn files_are_written_only_for_delivered_skills() {
            let folder = Folder::new();
            folder.skill("triage", None);
            let settings = held(
                &["triage", "weekly-deps"],
                &[("weekly-deps", "- held but not delivered", 3, false)],
            );

            prepared(&folder, &["triage"], &settings);

            assert_eq!(folder.read("triage"), "# triage field lessons\n");
            assert_eq!(
                std::fs::read_to_string(folder.copy("triage")).unwrap(),
                "# triage field lessons\n"
            );
            assert!(!folder.path().join("foundry/skills/weekly-deps").exists());
            assert!(!folder.copy("weekly-deps").exists());
        }

        #[test]
        fn the_stub_stands_when_there_is_no_file_and_no_lesson() {
            let folder = Folder::new();
            folder.skill("x", None);
            std::fs::remove_dir(folder.path().join("foundry/skills/x/references")).unwrap();

            prepared(&folder, &["x"], &held(&["x"], &[]));

            assert_eq!(folder.read("x"), "# x field lessons\n");
        }

        #[test]
        fn held_lessons_new_and_written_follow_the_upload_in_lesson_order() {
            let folder = Folder::new();
            folder.skill("x", Some("# x field lessons\n\n- uploaded\n"));
            let settings = held(
                &["x"],
                &[
                    ("x", "- third", 9, false),
                    ("x", "- first", 2, true),
                    ("x", "- second", 5, false),
                    ("y", "- other skill", 1, false),
                ],
            );

            prepared(&folder, &["x"], &settings);

            let want = "# x field lessons\n\n- uploaded\n\n- first\n\n- second\n\n- third\n";
            assert_eq!(folder.read("x"), want);
            assert_eq!(std::fs::read_to_string(folder.copy("x")).unwrap(), want);
        }

        #[test]
        fn lessons_with_one_stamp_seq_follow_their_id() {
            let folder = Folder::new();
            folder.skill("x", None);
            let settings = held(&["x"], &[("x", "- b", 4, false), ("x", "- a", 4, false)]);

            prepared(&folder, &["x"], &settings);

            assert_eq!(folder.read("x"), "# x field lessons\n\n- b\n\n- a\n");
        }

        #[test]
        fn a_lesson_the_upload_holds_as_an_entry_or_block_is_not_appended() {
            let folder = Folder::new();
            folder.skill(
                "x",
                Some("\u{feff}# x field lessons\r\n- entry\r\n## notes\r\n\r\nblock line one\r\nblock line two\r\n"),
            );
            let settings = held(
                &["x"],
                &[
                    ("x", "- entry", 1, false),
                    ("x", "block line one\nblock line two", 2, true),
                ],
            );

            prepared(&folder, &["x"], &settings);

            assert_eq!(
                folder.read("x"),
                "\u{feff}# x field lessons\r\n- entry\r\n## notes\r\n\r\nblock line one\r\nblock line two\r\n"
            );
        }

        #[test]
        fn a_lesson_that_is_only_part_of_an_entry_or_block_is_appended() {
            let folder = Folder::new();
            folder.skill(
                "x",
                Some("# x field lessons\n- entry and more\n\nblock line one\nblock line two\n"),
            );
            let settings = held(
                &["x"],
                &[
                    ("x", "- entry", 1, false),
                    ("x", "block line one", 2, false),
                ],
            );

            prepared(&folder, &["x"], &settings);

            assert_eq!(
                folder.read("x"),
                "# x field lessons\n- entry and more\n\nblock line one\nblock line two\n\n- entry\n\nblock line one\n"
            );
        }

        #[test]
        fn two_lessons_with_one_text_are_written_once() {
            let folder = Folder::new();
            folder.skill("x", None);
            let settings = held(
                &["x"],
                &[
                    ("x", "- same", 1, false),
                    ("x", "- same", 2, true),
                    ("x", "para one\n\n- same", 3, false),
                ],
            );

            prepared(&folder, &["x"], &settings);

            assert_eq!(
                folder.read("x"),
                "# x field lessons\n\n- same\n\npara one\n\n- same\n"
            );
        }

        #[test]
        fn a_lesson_held_by_one_appended_earlier_in_the_same_file_is_not_appended() {
            let folder = Folder::new();
            folder.skill("x", None);
            let settings = held(
                &["x"],
                &[
                    ("x", "## heading\n- part", 1, false),
                    ("x", "- part", 2, false),
                ],
            );

            prepared(&folder, &["x"], &settings);

            assert_eq!(
                folder.read("x"),
                "# x field lessons\n\n## heading\n- part\n"
            );
        }

        #[test]
        fn a_file_without_a_trailing_newline_gets_one_before_the_blank_line() {
            let folder = Folder::new();
            folder.skill("x", Some("# x field lessons\n- old"));
            let settings = held(&["x"], &[("x", "- new", 1, false)]);

            prepared(&folder, &["x"], &settings);

            assert_eq!(folder.read("x"), "# x field lessons\n- old\n\n- new\n");
        }

        #[test]
        fn the_harvest_of_a_prepared_folder_finds_only_what_the_session_appended() {
            let folder = Folder::new();
            folder.skill("x", Some("# x field lessons\n- old"));
            let settings = held(&["x"], &[("x", "- held", 1, false)]);
            prepared(&folder, &["x"], &settings);

            folder.append("x", "\n- appended\n");

            assert_eq!(texts(&found(folder.path())), ["- appended"]);
        }
    }

    mod lessons_queue {
        use super::*;

        #[tokio::test(start_paused = true)]
        async fn an_add_already_queued_or_in_flight_is_not_queued_again_until_it_settles() {
            let acting = MachineId::random();
            let queue = Queue::new();
            let sender = queue.sender();
            sender.add(lesson("- one"));
            sender.add(lesson("- one"));
            let edits = Recorded::new(vec![Err(NotAdded::Again(format!(
                "no answer from {acting}"
            )))]);
            tokio::spawn(queue.run(edits.clone()));
            settle().await;
            assert_eq!(edits.seen(), 1);

            sender.add(lesson("- one"));
            tokio::time::sleep(RETRY_AFTER + Duration::from_secs(1)).await;
            settle().await;
            assert_eq!(edits.seen(), 2);

            sender.add(lesson("- one"));
            settle().await;
            assert_eq!(edits.seen(), 3);
        }

        #[tokio::test(start_paused = true)]
        async fn an_add_given_up_after_its_last_try_or_on_a_store_error_is_warned_without_its_text()
        {
            let logged = Logged::default();
            let _capture = logged.capture();
            let acting = MachineId::random();
            let mut answers: Vec<Result<Stamp, NotAdded>> = (0..TRIES)
                .map(|_| Err(NotAdded::Again(format!("no link to {acting}"))))
                .collect();
            answers.push(Err(NotAdded::Failed("the store could not be read".into())));
            let queue = Queue::new();
            let sender = queue.sender();
            let edits = Recorded::new(answers);
            tokio::spawn(queue.run(edits.clone()));

            sender.add(lesson("- secret-ish one"));
            for _ in 0..TRIES {
                tokio::time::sleep(RETRY_AFTER).await;
                settle().await;
            }
            sender.add(lesson("- secret-ish two"));
            settle().await;
            assert_eq!(edits.seen(), TRIES as usize + 1);
            sender.add(lesson("- secret-ish one"));
            sender.add(lesson("- secret-ish two"));
            settle().await;

            assert_eq!(edits.seen(), TRIES as usize + 3);
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 2, "{warnings:?}");
            assert!(
                warnings.iter().all(|line| line.contains("x")),
                "{warnings:?}"
            );
            assert!(!logged.text().contains("secret-ish"), "{}", logged.text());
        }

        struct Recorded {
            seen: Mutex<Vec<Edit>>,
            answers: Mutex<Vec<Result<Stamp, NotAdded>>>,
        }

        impl Recorded {
            fn new(answers: Vec<Result<Stamp, NotAdded>>) -> Arc<Self> {
                Arc::new(Self {
                    seen: Mutex::default(),
                    answers: Mutex::new(answers),
                })
            }

            fn seen(&self) -> usize {
                self.seen.lock().unwrap().len()
            }
        }

        impl Edits for Recorded {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<Stamp, NotAdded>> {
                self.seen.lock().unwrap().push(edit);
                let mut answers = self.answers.lock().unwrap();
                let answer = if answers.is_empty() {
                    Ok(Stamp {
                        seq: 1,
                        by: MachineId(uuid::Uuid::nil()),
                    })
                } else {
                    answers.remove(0)
                };
                Box::pin(async move { answer })
            }
        }

        fn lesson(text: &str) -> Lesson {
            Lesson {
                id: id(SESSION, "x", text),
                skill: "x".to_owned(),
                text: text.to_owned(),
                session: SESSION,
                project: None,
                at: 1,
                exported: false,
            }
        }

        async fn settle() {
            for _ in 0..50 {
                tokio::task::yield_now().await;
            }
        }

        #[tokio::test(start_paused = true)]
        async fn an_add_queued_before_the_coordinator_exists_is_sent_once_it_does() {
            let queue = Queue::new();
            let sender = queue.sender();
            sender.add(lesson("- early"));
            let edits = Recorded::new(Vec::new());

            tokio::spawn(queue.run(edits.clone()));
            settle().await;

            assert_eq!(
                *edits.seen.lock().unwrap(),
                [Edit::AddLesson {
                    lesson: lesson("- early")
                }]
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_final_refusal_drops_the_add_and_the_next_is_sent() {
            for reason in [
                "holds a lesson with that id, or held one that was removed",
                "the skill already holds 50 lessons",
            ] {
                a_final_refusal_drops_the_add(NotAdded::Refused(format!(
                    "{} {reason}",
                    MachineId::random()
                )))
                .await;
            }
            a_final_refusal_drops_the_add(NotAdded::Refused(format!(
                "{} speaks protocol {}",
                MachineId::random(),
                foundry_proto::messages::LESSONS_SINCE - 1
            )))
            .await;
        }

        async fn a_final_refusal_drops_the_add(refusal: NotAdded) {
            let logged = Logged::default();
            let _capture = logged.capture();
            let queue = Queue::new();
            let sender = queue.sender();
            let edits = Recorded::new(vec![Err(refusal)]);
            tokio::spawn(queue.run(edits.clone()));

            sender.add(lesson("- one"));
            sender.add(lesson("- two"));
            settle().await;
            tokio::time::sleep(RETRY_AFTER * 3).await;
            settle().await;
            assert_eq!(edits.seen(), 2);
            sender.add(lesson("- one"));
            settle().await;

            assert_eq!(edits.seen(), 3);
            assert!(logged.warnings().is_empty(), "{:?}", logged.warnings());
        }

        #[tokio::test(start_paused = true)]
        async fn no_answer_or_no_link_puts_the_add_back_after_30_seconds_up_to_10_tries() {
            assert_eq!(RETRY_AFTER, Duration::from_secs(30));
            assert_eq!(TRIES, 10);
            let acting = MachineId::random();
            let failures = (0..20)
                .map(|n| {
                    Err(NotAdded::Again(if n % 2 == 0 {
                        format!("no answer from {acting}")
                    } else {
                        format!("no link to {acting}")
                    }))
                })
                .collect();
            let queue = Queue::new();
            let sender = queue.sender();
            let edits = Recorded::new(failures);
            tokio::spawn(queue.run(edits.clone()));

            sender.add(lesson("- one"));
            settle().await;
            assert_eq!(edits.seen(), 1);
            tokio::time::sleep(RETRY_AFTER - Duration::from_secs(1)).await;
            settle().await;
            assert_eq!(edits.seen(), 1);
            tokio::time::sleep(Duration::from_secs(2)).await;
            settle().await;
            assert_eq!(edits.seen(), 2);
            for _ in 0..20 {
                tokio::time::sleep(RETRY_AFTER).await;
                settle().await;
            }

            assert_eq!(edits.seen(), 10);
        }

        fn to_wait_out() -> NotAdded {
            NotAdded::Again(format!(
                "{} the edit waits for machine {} to speak the lessons protocol",
                MachineId::random(),
                MachineId::random()
            ))
        }

        #[tokio::test(start_paused = true)]
        async fn an_add_to_wait_out_is_sent_again_after_30_seconds_and_accepted() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let queue = Queue::new();
            let sender = queue.sender();
            let edits = Recorded::new(vec![Err(to_wait_out())]);
            tokio::spawn(queue.run(edits.clone()));

            sender.add(lesson("- one"));
            settle().await;
            assert_eq!(edits.seen(), 1);
            tokio::time::sleep(RETRY_AFTER - Duration::from_secs(1)).await;
            settle().await;
            assert_eq!(edits.seen(), 1);
            tokio::time::sleep(Duration::from_secs(2)).await;
            settle().await;
            assert_eq!(edits.seen(), 2);
            tokio::time::sleep(RETRY_AFTER * 3).await;
            settle().await;

            assert_eq!(edits.seen(), 2);
            assert!(logged.warnings().is_empty(), "{:?}", logged.warnings());
        }

        #[tokio::test(start_paused = true)]
        async fn an_add_waited_out_10_times_is_given_up_and_warned_without_its_text() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let queue = Queue::new();
            let sender = queue.sender();
            let edits = Recorded::new((0..TRIES + 5).map(|_| Err(to_wait_out())).collect());
            tokio::spawn(queue.run(edits.clone()));

            sender.add(lesson("- secret-ish refused"));
            settle().await;
            for _ in 0..TRIES + 5 {
                tokio::time::sleep(RETRY_AFTER).await;
                settle().await;
            }

            assert_eq!(edits.seen(), TRIES as usize);
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(!logged.text().contains("secret-ish"), "{}", logged.text());
            sender.add(lesson("- secret-ish refused"));
            settle().await;
            assert_eq!(edits.seen(), TRIES as usize + 1);
        }

        #[tokio::test(start_paused = true)]
        async fn an_add_to_wait_out_stays_pending_while_it_waits_so_it_is_not_queued_twice() {
            let queue = Queue::new();
            let sender = queue.sender();
            let edits = Recorded::new(vec![Err(to_wait_out())]);
            tokio::spawn(queue.run(edits.clone()));

            sender.add(lesson("- one"));
            settle().await;
            tokio::time::sleep(RETRY_AFTER / 2).await;
            sender.add(lesson("- one"));
            settle().await;
            assert_eq!(edits.seen(), 1);
            for _ in 0..3 {
                tokio::time::sleep(RETRY_AFTER).await;
                settle().await;
            }

            assert_eq!(edits.seen(), 2);
        }

        #[tokio::test(start_paused = true)]
        async fn an_add_that_goes_through_on_a_retry_is_not_sent_again() {
            let acting = MachineId::random();
            let queue = Queue::new();
            let sender = queue.sender();
            let edits = Recorded::new(vec![Err(NotAdded::Again(format!("no link to {acting}")))]);
            tokio::spawn(queue.run(edits.clone()));

            sender.add(lesson("- one"));
            for _ in 0..5 {
                tokio::time::sleep(RETRY_AFTER).await;
                settle().await;
            }

            assert_eq!(edits.seen(), 2);
        }
    }

    mod lessons_prompt_text {
        use super::*;

        #[test]
        fn the_prompt_is_the_specs_text_with_the_skills_folder_filled_in() {
            assert_eq!(
                bundle_prompt(Path::new("/d/sessions/x/skills")),
                "Each skill loaded from `/d/sessions/x/skills/foundry` keeps its field lessons in \
                 one file, `/d/sessions/x/skills/lessons/<skill name>.md`. Before you run such a \
                 skill, read that file in full if it exists, and apply it. When the skill's run \
                 ends, append a lesson there only if it will improve the next run of this skill on \
                 any project. A lesson about this repo, its product or its stack does not belong \
                 there. Write each lesson as one dated bullet starting at column 0 with `- `, at the \
                 end of the file. Do not edit or delete lines already in the file. This file is the \
                 skill's lessons path even where the skill's own text names \
                 `references/field-lessons.md` or any other path."
            );
            assert!(BUNDLE_PROMPT.contains("<skills folder>"));
        }
    }

    mod vims {
        use super::*;
        use crate::lessons::fixture::{harvest_output as output, triple};
        use crate::secrets::HIDDEN_UNREADABLE;

        #[test]
        fn the_prompt_is_written_with_the_path_it_is_shown_as_and_not_the_folder_it_is_in() {
            let folder = tempfile::tempdir().unwrap();

            write_prompt(folder.path(), "/workspace/.foundry/s/skills").unwrap();

            let text = std::fs::read_to_string(folder.path().join(PROMPT_FILE)).unwrap();
            assert_eq!(
                text,
                bundle_prompt(Path::new("/workspace/.foundry/s/skills"))
            );
            assert!(text.contains("/workspace/.foundry/s/skills"));
            assert!(!text.contains(&folder.path().to_string_lossy().into_owned()));
            assert_eq!(PROMPT_FILE, "lessons-prompt.md");
        }

        #[test]
        fn no_changed_file_reads_as_an_empty_harvest() {
            assert_eq!(read_harvest(&output(&[], &[])), Some(Vec::new()));
        }

        #[test]
        fn one_changed_file_reads_with_its_copy_and_its_text() {
            let read = read_harvest(&output(&[("triage", "# t\n- a\n")], &[("triage", "# t\n")]));

            assert_eq!(read, Some(vec![triple("triage", "# t\n", "# t\n- a\n")]));
        }

        #[test]
        fn several_files_read_in_the_order_printed_each_with_its_own_copy() {
            let read = read_harvest(&output(
                &[("a", "A\n- 1"), ("b", "B\n- 2")],
                &[("a", "A\n"), ("b", "B\n")],
            ));

            assert_eq!(
                read,
                Some(vec![
                    triple("a", "A\n", "A\n- 1"),
                    triple("b", "B\n", "B\n- 2")
                ])
            );
        }

        #[test]
        fn login_noise_before_the_marker_and_text_after_the_end_are_ignored() {
            let text = format!(
                "Welcome back\nFOUNDRY-LESSONS-END\n{}trailing words\n",
                output(&[("a", "x")], &[("a", "y")])
            );

            assert_eq!(read_harvest(&text), Some(vec![triple("a", "y", "x")]));
        }

        #[test]
        fn a_file_that_holds_the_marker_text_reads_by_its_length() {
            let body = "- note\nFOUNDRY-LESSONS-END\nFOUNDRY-DELIVERED-BEGIN\nb 3\n";

            let read = read_harvest(&output(&[("a", body)], &[("a", "c\n")]));

            assert_eq!(read, Some(vec![triple("a", "c\n", body)]));
        }

        #[test]
        fn a_file_with_multibyte_text_reads_by_its_byte_length() {
            let read = read_harvest(&output(&[("a", "- caf\u{e9} \u{1f600}")], &[("a", "")]));

            assert_eq!(read, Some(vec![triple("a", "", "- caf\u{e9} \u{1f600}")]));
        }

        #[test]
        fn a_failed_read_is_none_and_not_an_empty_harvest() {
            let good = output(&[("a", "xyz")], &[("a", "x")]);
            let cases = [
                (String::new(), "nothing printed"),
                ("login noise only\n".to_owned(), "no begin line"),
                (good.replace("a 3\nxyz", "a 9\nxyz"), "length overruns"),
                (
                    good.replace("a 3\nxyz", "a 4\nxyz"),
                    "length past the newline",
                ),
                (
                    good.replace("a 3\nxyz", "a 2\nxyz"),
                    "length short of the text",
                ),
                (good.replace("a 3", "a three"), "bad length"),
                (good.replace("a 3", "a"), "no length"),
                (good.replace("FOUNDRY-LESSONS-END\n", ""), "no end line"),
                (
                    good.replace(
                        "FOUNDRY-DELIVERED-BEGIN\na 1\nx\nFOUNDRY-DELIVERED-END\n",
                        "",
                    ),
                    "no delivered block",
                ),
                (
                    good.replace("FOUNDRY-DELIVERED-END\n", ""),
                    "no delivered end",
                ),
                (good[..good.len() - 30].to_owned(), "cut short"),
            ];
            for (text, why) in cases {
                assert_eq!(read_harvest(&text), None, "{why}");
            }
        }

        #[test]
        fn a_short_length_whose_leftover_bytes_form_a_valid_header_is_a_failed_read() {
            let text = "FOUNDRY-LESSONS-BEGIN\na 1\nxyb 1\nz\nFOUNDRY-LESSONS-END\nFOUNDRY-DELIVERED-BEGIN\na 0\n\nb 0\n\nFOUNDRY-DELIVERED-END\n";

            assert_eq!(read_harvest(text), None);
        }

        #[test]
        fn a_file_with_no_delivered_copy_is_dropped_and_the_rest_read() {
            let read = read_harvest(&output(&[("a", "1"), ("b", "2")], &[("b", "3")]));

            assert_eq!(read, Some(vec![triple("b", "3", "2")]));
        }

        #[test]
        fn a_name_that_is_not_a_skill_name_is_dropped() {
            let read = read_harvest(&output(
                &[("../x", "1"), ("Bad Name", "1"), ("ok", "2")],
                &[("../x", "0"), ("Bad Name", "0"), ("ok", "0")],
            ));

            assert_eq!(read, Some(vec![triple("ok", "0", "2")]));
        }

        #[test]
        fn a_file_over_its_copy_plus_the_read_cap_is_dropped() {
            let big = "x".repeat(READ_MORE as usize + 3);
            let read = read_harvest(&output(
                &[("a", &big), ("b", "ok")],
                &[("a", "12"), ("b", "")],
            ));

            assert_eq!(read, Some(vec![triple("b", "", "ok")]));
        }

        #[test]
        fn what_the_parser_reads_is_harvested_as_a_host_folder_is() {
            let folder = Folder::new();
            folder.deliver("x", "# x field lessons\n\n- a\n");
            folder.append("x", "- new one\n- another\n");
            let on_disk = found(folder.path());
            let files = read_harvest(&output(
                &[("x", "# x field lessons\n\n- a\n- new one\n- another\n")],
                &[("x", "# x field lessons\n\n- a\n")],
            ))
            .unwrap();

            let from_text = harvest_texts(files, plain).unwrap();

            assert_eq!(from_text, on_disk);
            assert_eq!(texts(&from_text), ["- new one", "- another"]);
        }

        #[test]
        fn text_harvested_from_a_windows_file_has_its_line_breaks_normalised() {
            let from_text = harvest_texts(
                vec![triple("x", "# x\r\n", "# x\r\n- a\r\n  more\r\n")],
                plain,
            )
            .unwrap();

            assert_eq!(texts(&from_text), ["- a\n  more"]);
        }

        #[test]
        fn text_harvested_is_hidden_and_a_lesson_over_the_cap_is_dropped_without_its_text() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let huge = "z".repeat(LESSON_MAX_BYTES + 1);

            let from_text = harvest_texts(
                vec![triple("x", "", &format!("- key hunter2\n- {huge}\n"))],
                |text: &str| Ok::<_, ()>(text.replace("hunter2", "***")),
            )
            .unwrap();

            assert_eq!(texts(&from_text), ["- key ***"]);
            assert!(!logged.text().contains("zzzz"), "{}", logged.text());
        }

        #[test]
        fn a_hide_that_gives_the_placeholder_for_other_text_fails_and_adds_nothing() {
            let hide = checked(|text: &str| {
                if text.contains("token") {
                    HIDDEN_UNREADABLE.to_owned()
                } else {
                    text.to_owned()
                }
            });

            assert!(hide("- has a token").is_err());
            assert_eq!(hide("- fine").unwrap(), "- fine");
            let harvested = harvest_texts(vec![triple("x", "", "- fine\n- has a token\n")], &hide);
            assert!(harvested.is_err());
        }

        #[test]
        fn a_lesson_that_is_the_placeholder_itself_passes_the_check() {
            let hide = checked(|text: &str| text.to_owned());

            assert_eq!(hide(HIDDEN_UNREADABLE).unwrap(), HIDDEN_UNREADABLE);
        }
    }

    #[test]
    fn delivered_skips_a_lesson_the_text_already_holds_as_an_entry_or_a_block() {
        let uploaded = b"- uploaded one\n- uploaded two\n\nstandalone block\nsecond line\n";
        let lessons = [
            "- uploaded one",
            "standalone block\nsecond line",
            "- new one",
            "- new one",
            "multi line\n\nparagraph",
            "paragraph",
            "- new two",
        ];
        let expected = "- uploaded one\n- uploaded two\n\nstandalone block\nsecond line\n\n- new one\n\nmulti line\n\nparagraph\n\n- new two\n";
        assert_eq!(delivered("demo", Some(uploaded), &lessons), expected);
    }

    #[test]
    fn a_lesson_that_is_only_the_first_line_of_an_earlier_lesson_is_still_delivered() {
        let lessons = ["Build tips\n- use nextest", "Build tips"];
        let text = delivered("alpha", None, &lessons);
        assert_eq!(
            text,
            "# alpha field lessons\n\nBuild tips\n- use nextest\n\nBuild tips\n"
        );
    }

    mod skills_hub {
        use foundry_proto::factory::HubSkill;

        use super::*;
        use crate::skills::hub::Found;

        fn hub_skill(root: &Path, name: &str, alias: Option<&str>, lessons: Option<&str>) -> Found {
            let source = root.join(name);
            std::fs::create_dir_all(source.join("references")).unwrap();
            std::fs::write(source.join("SKILL.md"), format!("# {name}\n")).unwrap();
            if let Some(text) = lessons {
                std::fs::write(source.join("references/field-lessons.md"), text).unwrap();
            }
            Found {
                skill: HubSkill {
                    name: name.to_owned(),
                    description: String::new(),
                    alias: alias.map(str::to_owned),
                },
                source,
            }
        }

        #[test]
        fn a_skill_with_a_source_lessons_file_starts_its_file_and_copy_from_it() {
            let (hub, folder) = (Folder::new(), Folder::new());
            let one = hub_skill(
                hub.path(),
                "triage",
                None,
                Some("# triage field lessons\n- a\n"),
            );

            prepare_hub(folder.path(), &[one], &held(&[], &[])).unwrap();

            assert_eq!(folder.read("triage"), "# triage field lessons\n- a\n");
            assert_eq!(
                std::fs::read_to_string(folder.copy("triage")).unwrap(),
                "# triage field lessons\n- a\n"
            );
        }

        #[test]
        fn a_skill_without_one_starts_from_the_stub_and_one_no_setting_names_still_gets_a_file() {
            let (hub, folder) = (Folder::new(), Folder::new());
            let one = hub_skill(hub.path(), "triage", None, None);
            let two = hub_skill(hub.path(), "other", None, None);

            prepare_hub(
                folder.path(),
                &[one, two],
                &held(&["triage"], &[("triage", "- held", 2, true)]),
            )
            .unwrap();

            assert_eq!(folder.read("triage"), "# triage field lessons\n\n- held\n");
            assert_eq!(folder.read("other"), "# other field lessons\n");
            assert_eq!(
                std::fs::read_to_string(folder.copy("other")).unwrap(),
                "# other field lessons\n"
            );
        }

        #[test]
        fn a_held_lesson_the_text_holds_is_not_added_again_and_one_it_does_not_is() {
            let (hub, folder) = (Folder::new(), Folder::new());
            let one = hub_skill(hub.path(), "triage", None, Some("# t\n\n- a\n"));

            prepare_hub(
                folder.path(),
                &[one],
                &held(
                    &[],
                    &[("triage", "- a", 2, true), ("triage", "- b", 3, true)],
                ),
            )
            .unwrap();

            assert_eq!(folder.read("triage"), "# t\n\n- a\n\n- b\n");
        }

        #[test]
        fn a_lesson_named_by_the_alias_is_added_after_the_ones_named_by_the_folder() {
            let (hub, folder) = (Folder::new(), Folder::new());
            let one = hub_skill(hub.path(), "triage-tool", Some("triage"), None);

            prepare_hub(
                folder.path(),
                &[one],
                &held(
                    &[],
                    &[
                        ("triage", "- by alias", 1, true),
                        ("triage-tool", "- by name", 2, true),
                    ],
                ),
            )
            .unwrap();

            assert_eq!(
                folder.read("triage-tool"),
                "# triage-tool field lessons\n\n- by name\n\n- by alias\n"
            );
        }

        #[test]
        fn the_source_file_keeps_its_bytes_and_its_mtime() {
            let (hub, folder) = (Folder::new(), Folder::new());
            let one = hub_skill(hub.path(), "triage", None, Some("# t\n"));
            let file = one.source.join("references/field-lessons.md");
            let before = std::fs::metadata(&file).unwrap().modified().unwrap();

            prepare_hub(
                folder.path(),
                std::slice::from_ref(&one),
                &held(&[], &[("triage", "- new", 2, true)]),
            )
            .unwrap();

            assert_eq!(std::fs::read_to_string(&file).unwrap(), "# t\n");
            assert_eq!(
                std::fs::metadata(&file).unwrap().modified().unwrap(),
                before
            );
        }

        #[test]
        fn a_source_that_is_not_a_file_leaves_that_skill_out_and_the_rest_go_on() {
            let (hub, folder) = (Folder::new(), Folder::new());
            let bad = hub_skill(hub.path(), "bad", None, None);
            std::fs::create_dir(bad.source.join("references/field-lessons.md")).unwrap();
            let good = hub_skill(hub.path(), "good", None, None);

            prepare_hub(folder.path(), &[bad.clone(), good], &held(&[], &[])).unwrap();

            assert!(!folder.lessons_file("bad").exists());
            assert!(!folder.copy("bad").exists());
            assert!(folder.lessons_file("good").is_file());
            assert!(bad.source.join("references/field-lessons.md").is_dir());
        }

        #[test]
        fn a_source_reached_through_a_symlinked_folder_is_read() {
            let (hub, folder) = (Folder::new(), Folder::new());
            let real = hub_skill(hub.path(), "real", None, Some("# r\n- x\n"));
            let linked = hub.path().join("linked");
            std::os::unix::fs::symlink(&real.source, &linked).unwrap();
            let found = Found {
                skill: HubSkill {
                    name: "linked".into(),
                    description: String::new(),
                    alias: None,
                },
                source: linked,
            };

            prepare_hub(folder.path(), &[found], &held(&[], &[])).unwrap();

            assert_eq!(folder.read("linked"), "# r\n- x\n");
        }

        #[test]
        fn the_host_prompt_names_the_file_by_the_skills_name_and_has_no_load_path() {
            let text = lessons_prompt(Path::new("/d/sessions/x/skills"));

            assert_eq!(
                text,
                "For any skill `<name>` that has a file `/d/sessions/x/skills/lessons/<name>.md`, \
                 that file is its field lessons. Before you run such a skill, read it in full if it \
                 exists, and apply it. When the skill's run ends, append a lesson there only if it \
                 will improve the next run of this skill on any project. A lesson about this repo, \
                 its product or its stack does not belong there. Write each lesson as one dated \
                 bullet starting at column 0 with `- `, at the end of the file. Append it with the \
                 Edit tool, or the Write tool when the file does not exist yet, never with a shell \
                 command. Do not edit or delete lines already in the file. This file is the skill's \
                 lessons path even where the skill's own text names `references/field-lessons.md` \
                 or any other path."
            );
            assert!(!text.contains("/foundry"));
            assert!(!text.contains('\n'));
        }

        #[test]
        fn the_bundle_prompt_keeps_the_foundry_load_path_for_vims() {
            let text = bundle_prompt(Path::new("/d/sessions/x/skills"));

            assert!(text.contains("`/d/sessions/x/skills/foundry`"));
        }
    }

    mod appending {
        use std::collections::BTreeMap;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        use foundry_proto::factory::{HubSkill, MachineHeld};

        use super::*;

        const ID: LessonId = LessonId([1; 16]);

        #[derive(Default)]
        struct Removals {
            sent: Mutex<Vec<LessonId>>,
            fail: AtomicBool,
        }

        impl Removals {
            fn sent(&self) -> Vec<LessonId> {
                self.sent.lock().unwrap().clone()
            }
        }

        impl Edits for Removals {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<Stamp, NotAdded>> {
                let Edit::RemoveLesson { id } = edit else {
                    panic!("only removals are sent: {edit:?}");
                };
                self.sent.lock().unwrap().push(id);
                let fail = self.fail.load(Ordering::SeqCst);
                Box::pin(async move {
                    if fail {
                        return Err(NotAdded::Failed("the coordinator is away".into()));
                    }
                    Ok(Stamp {
                        seq: 2,
                        by: MachineId(uuid::Uuid::nil()),
                    })
                })
            }
        }

        struct Source {
            root: tempfile::TempDir,
        }

        impl Source {
            fn new(git: bool) -> Self {
                let root = tempfile::tempdir().unwrap();
                if git {
                    std::fs::create_dir(root.path().join(".git")).unwrap();
                }
                std::fs::create_dir_all(root.path().join("hub")).unwrap();
                Self { root }
            }

            fn hub(&self) -> PathBuf {
                self.root.path().join("hub")
            }

            fn skill(&self, name: &str, lessons: Option<&str>) -> PathBuf {
                let dir = self.hub().join(name);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("SKILL.md"), format!("# {name}\n")).unwrap();
                if let Some(text) = lessons {
                    std::fs::create_dir_all(dir.join("references")).unwrap();
                    std::fs::write(dir.join(LESSONS_FILE), text).unwrap();
                }
                dir
            }

            fn file(&self, name: &str) -> Option<String> {
                std::fs::read_to_string(self.hub().join(name).join(LESSONS_FILE)).ok()
            }
        }

        fn appender(source: &Source) -> (Appender, Arc<Removals>) {
            let removals = Arc::new(Removals::default());
            (Appender::new(source.hub(), removals.clone()), removals)
        }

        fn no_held() -> BTreeMap<MachineId, MachineHeld> {
            BTreeMap::new()
        }

        #[tokio::test]
        async fn a_lesson_the_file_does_not_hold_is_appended_then_removed() {
            let source = Source::new(true);
            source.skill("triage", Some("# triage field lessons\n- old\n"));
            let (mut appender, removals) = appender(&source);

            appender
                .pass(&held(&[], &[("triage", "- new", 1, false)]), &no_held())
                .await;

            assert_eq!(
                source.file("triage").unwrap(),
                "# triage field lessons\n- old\n\n- new\n"
            );
            assert_eq!(removals.sent(), [ID]);
        }

        #[tokio::test]
        async fn a_windows_file_keeps_its_bom_and_crlf_lines_when_a_lesson_is_appended() {
            let source = Source::new(true);
            source.skill(
                "triage",
                Some("\u{feff}# triage field lessons\r\n- old\r\n"),
            );
            let (mut appender, removals) = appender(&source);

            appender
                .pass(
                    &held(&[], &[("triage", "- new\n  more", 1, false)]),
                    &no_held(),
                )
                .await;

            assert_eq!(
                source.file("triage").unwrap(),
                "\u{feff}# triage field lessons\r\n- old\r\n\r\n- new\r\n  more\r\n"
            );
            assert_eq!(removals.sent(), [ID]);
        }

        #[tokio::test]
        async fn lessons_are_appended_in_the_order_they_were_added() {
            let source = Source::new(true);
            source.skill("triage", Some("# triage field lessons\n"));
            let (mut appender, removals) = appender(&source);

            appender
                .pass(
                    &held(
                        &[],
                        &[
                            ("triage", "- second", 5, false),
                            ("triage", "- first", 2, false),
                        ],
                    ),
                    &no_held(),
                )
                .await;

            assert_eq!(
                source.file("triage").unwrap(),
                "# triage field lessons\n\n- first\n\n- second\n"
            );
            let mut sent = removals.sent();
            sent.sort();
            assert_eq!(sent, [LessonId([1; 16]), LessonId([2; 16])]);
        }

        #[tokio::test]
        async fn one_the_file_already_holds_is_removed_without_appending() {
            let source = Source::new(true);
            let text = "# triage field lessons\n\n- new\n\n- other\n";
            source.skill("triage", Some(text));
            let (mut appender, removals) = appender(&source);

            appender
                .pass(&held(&[], &[("triage", "- new", 1, false)]), &no_held())
                .await;

            assert_eq!(source.file("triage").unwrap(), text);
            assert_eq!(removals.sent(), [ID]);
        }

        #[tokio::test]
        async fn a_missing_references_folder_is_made_with_the_stub() {
            let source = Source::new(true);
            let dir = source.skill("triage", None);
            let (mut appender, removals) = appender(&source);

            appender
                .pass(&held(&[], &[("triage", "- new", 1, false)]), &no_held())
                .await;

            assert!(dir.join("references").is_dir());
            assert_eq!(
                source.file("triage").unwrap(),
                "# triage field lessons\n\n- new\n"
            );
            assert_eq!(removals.sent(), [ID]);
        }

        #[tokio::test]
        async fn a_file_changed_between_read_and_rename_is_redone() {
            let source = Source::new(true);
            source.skill("triage", Some("# triage field lessons\n"));
            let (mut appender, removals) = appender(&source);
            let calls = Arc::new(AtomicUsize::new(0));
            let seen = calls.clone();
            appender.between = Some(Arc::new(move |file: &Path| {
                if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                    std::fs::write(file, "# triage field lessons\n- drained\n").unwrap();
                }
            }));

            appender
                .pass(&held(&[], &[("triage", "- new", 1, false)]), &no_held())
                .await;

            assert_eq!(calls.load(Ordering::SeqCst), 2);
            assert_eq!(
                source.file("triage").unwrap(),
                "# triage field lessons\n- drained\n\n- new\n"
            );
            assert_eq!(removals.sent(), [ID]);
        }

        #[tokio::test]
        async fn one_that_keeps_changing_leaves_the_lesson_held() {
            let source = Source::new(true);
            source.skill("triage", Some("# triage field lessons\n"));
            let (mut appender, removals) = appender(&source);
            let calls = Arc::new(AtomicUsize::new(0));
            let seen = calls.clone();
            appender.between = Some(Arc::new(move |file: &Path| {
                let n = seen.fetch_add(1, Ordering::SeqCst);
                std::fs::write(file, format!("# triage field lessons\n- change {n}\n")).unwrap();
            }));

            appender
                .pass(&held(&[], &[("triage", "- new", 1, false)]), &no_held())
                .await;

            assert_eq!(calls.load(Ordering::SeqCst), 3);
            assert!(!source.file("triage").unwrap().contains("- new"));
            assert!(removals.sent().is_empty());
            let names: Vec<String> = std::fs::read_dir(source.hub().join("triage/references"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(names, ["field-lessons.md"]);
        }

        #[tokio::test]
        async fn a_failed_write_sends_no_removal_and_is_logged_once_without_the_text() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let source = Source::new(true);
            let dir = source.skill("triage", Some("# triage field lessons\n"));
            std::fs::create_dir_all(dir.join("references").join(APPEND_BESIDE)).unwrap();
            std::fs::write(
                dir.join("references")
                    .join(APPEND_BESIDE)
                    .join("in-the-way"),
                "x",
            )
            .unwrap();
            let (mut appender, removals) = appender(&source);
            let settings = held(&[], &[("triage", "- secret lesson text", 1, false)]);

            appender.pass(&settings, &no_held()).await;
            appender.pass(&settings, &no_held()).await;

            assert_eq!(source.file("triage").unwrap(), "# triage field lessons\n");
            assert!(removals.sent().is_empty());
            let text = logged.text();
            let lines: Vec<&str> = text
                .lines()
                .filter(|line| line.contains(&ID.to_string()))
                .collect();
            assert_eq!(lines.len(), 1, "{text}");
            assert!(lines[0].contains("triage"), "{text}");
            assert!(!text.contains("secret lesson text"), "{text}");
        }

        #[tokio::test]
        async fn an_appended_lesson_whose_removal_fails_is_not_appended_again_and_its_removal_is_sent_again()
         {
            let source = Source::new(true);
            source.skill("triage", Some("# triage field lessons\n"));
            let (mut appender, removals) = appender(&source);
            removals.fail.store(true, Ordering::SeqCst);
            let settings = held(&[], &[("triage", "- new", 1, false)]);

            appender.pass(&settings, &no_held()).await;
            assert_eq!(
                source.file("triage").unwrap(),
                "# triage field lessons\n\n- new\n"
            );
            assert_eq!(removals.sent(), [ID]);

            std::fs::write(
                source.hub().join("triage").join(LESSONS_FILE),
                "# triage field lessons\n",
            )
            .unwrap();
            removals.fail.store(false, Ordering::SeqCst);
            appender.pass(&settings, &no_held()).await;

            assert_eq!(source.file("triage").unwrap(), "# triage field lessons\n");
            assert_eq!(removals.sent(), [ID, ID]);
        }

        #[tokio::test]
        async fn a_source_folder_outside_a_git_work_tree_leaves_the_lesson_held() {
            let source = Source::new(false);
            let dir = source.skill("triage", None);
            let (mut appender, removals) = appender(&source);

            appender
                .pass(&held(&[], &[("triage", "- new", 1, false)]), &no_held())
                .await;

            assert!(!dir.join("references").exists());
            assert!(removals.sent().is_empty());
        }

        #[tokio::test]
        async fn a_symlinked_references_leaves_the_lesson_held() {
            let source = Source::new(true);
            let dir = source.skill("triage", None);
            let elsewhere = source.root.path().join("elsewhere");
            std::fs::create_dir_all(&elsewhere).unwrap();
            std::os::unix::fs::symlink(&elsewhere, dir.join("references")).unwrap();
            let (mut appender, removals) = appender(&source);

            appender
                .pass(&held(&[], &[("triage", "- new", 1, false)]), &no_held())
                .await;

            assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
            assert!(removals.sent().is_empty());
        }

        #[tokio::test]
        async fn a_symlinked_lessons_file_leaves_the_lesson_held() {
            let source = Source::new(true);
            let dir = source.skill("triage", None);
            std::fs::create_dir_all(dir.join("references")).unwrap();
            let elsewhere = source.root.path().join("elsewhere.md");
            std::fs::write(&elsewhere, "# elsewhere\n").unwrap();
            std::os::unix::fs::symlink(&elsewhere, dir.join(LESSONS_FILE)).unwrap();
            let (mut appender, removals) = appender(&source);

            appender
                .pass(&held(&[], &[("triage", "- new", 1, false)]), &no_held())
                .await;

            assert_eq!(
                std::fs::read_to_string(&elsewhere).unwrap(),
                "# elsewhere\n"
            );
            assert!(removals.sent().is_empty());
        }

        #[tokio::test]
        async fn a_lesson_for_build_matches_factory_build_through_the_alias_another_machine_reports()
         {
            let source = Source::new(true);
            source.skill("factory-build", None);
            let (mut appender, removals) = appender(&source);
            let other = MachineHeld {
                hub: Some(vec![HubSkill {
                    name: "factory-build".into(),
                    description: String::new(),
                    alias: Some("build".into()),
                }]),
                ..MachineHeld::default()
            };
            let held_by = BTreeMap::from([(MachineId::random(), other)]);

            appender
                .pass(&held(&[], &[("build", "- new", 1, false)]), &held_by)
                .await;

            assert_eq!(
                source.file("factory-build").unwrap(),
                "# factory-build field lessons\n\n- new\n"
            );
            assert_eq!(removals.sent(), [ID]);
        }

        #[tokio::test]
        async fn a_folder_name_wins_over_an_alias() {
            let source = Source::new(true);
            source.skill("factory-build", None);
            source.skill("build", None);
            let (mut appender, _) = appender(&source);
            let other = MachineHeld {
                hub: Some(vec![HubSkill {
                    name: "factory-build".into(),
                    description: String::new(),
                    alias: Some("build".into()),
                }]),
                ..MachineHeld::default()
            };
            let held_by = BTreeMap::from([(MachineId::random(), other)]);

            appender
                .pass(&held(&[], &[("build", "- new", 1, false)]), &held_by)
                .await;

            assert_eq!(
                source.file("build").unwrap(),
                "# build field lessons\n\n- new\n"
            );
            assert_eq!(source.file("factory-build"), None);
        }

        #[tokio::test]
        async fn a_lesson_for_a_skill_this_hub_does_not_hold_stays_held() {
            let source = Source::new(true);
            source.skill("triage", None);
            let (mut appender, removals) = appender(&source);

            appender
                .pass(&held(&[], &[("elsewhere", "- new", 1, false)]), &no_held())
                .await;

            assert!(removals.sent().is_empty());
            assert_eq!(source.file("triage"), None);
        }

        #[tokio::test]
        async fn every_pass_removes_exported_lessons_without_appending_including_one_that_arrives_later()
         {
            let source = Source::new(true);
            source.skill("triage", Some("# triage field lessons\n"));
            let (mut appender, removals) = appender(&source);

            appender
                .pass(&held(&[], &[("triage", "- drained", 1, true)]), &no_held())
                .await;
            assert_eq!(removals.sent(), [ID]);

            appender
                .pass(
                    &held(
                        &[],
                        &[
                            ("triage", "- drained", 1, true),
                            ("triage", "- late", 2, true),
                        ],
                    ),
                    &no_held(),
                )
                .await;

            assert_eq!(source.file("triage").unwrap(), "# triage field lessons\n");
            assert_eq!(removals.sent(), [ID, ID, LessonId([2; 16])]);
        }

        #[derive(serde::Deserialize)]
        struct HoldsCases {
            cases: Vec<HoldsCase>,
        }

        #[derive(serde::Deserialize)]
        struct HoldsCase {
            file: String,
            lesson: String,
            holds: bool,
        }

        #[tokio::test]
        async fn every_shared_holds_case_is_appended_only_when_the_file_does_not_hold_it() {
            let HoldsCases { cases } =
                serde_json::from_str(include_str!("../../../web/src/lesson_holds_cases.json"))
                    .unwrap();
            assert!(!cases.is_empty());
            for HoldsCase {
                file,
                lesson: text,
                holds: held_already,
            } in cases
            {
                let source = Source::new(true);
                source.skill("triage", Some(&file));
                let (mut appender, removals) = appender(&source);

                appender
                    .pass(&held(&[], &[("triage", &text, 1, false)]), &no_held())
                    .await;

                assert_eq!(removals.sent(), [ID], "{text:?} in {file:?}");
                let after = source.file("triage").unwrap();
                assert_eq!(
                    after == file,
                    held_already,
                    "{text:?} in {file:?}: {after:?}"
                );
            }
        }

        #[test]
        fn the_switch_is_kept_in_the_data_dir() {
            let data = tempfile::tempdir().unwrap();
            assert!(!writes_here(data.path()));

            set_write_here(data.path(), true).unwrap();
            assert!(writes_here(data.path()));
            set_write_here(data.path(), true).unwrap();
            assert!(writes_here(data.path()));

            set_write_here(data.path(), false).unwrap();
            assert!(!writes_here(data.path()));
            set_write_here(data.path(), false).unwrap();
            assert!(!writes_here(data.path()));
        }

        mod the_loop {
            use std::sync::Mutex as StdMutex;

            use super::*;
            use crate::store::Store;

            async fn until(what: &str, done: impl Fn() -> bool) {
                for _ in 0..100 {
                    if done() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                panic!("{what} within 5 s");
            }

            fn store(dir: &Path) -> Arc<StdMutex<Store>> {
                Arc::new(StdMutex::new(
                    Store::open(dir.join("store.sqlite")).unwrap(),
                ))
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn with_the_switch_on_a_lesson_that_arrives_is_appended_and_removed() {
                let source = Source::new(true);
                source.skill("triage", Some("# triage field lessons\n"));
                let data = tempfile::tempdir().unwrap();
                set_write_here(data.path(), true).unwrap();
                let store = store(data.path());
                let removals = Arc::new(Removals::default());
                let task = tokio::spawn(append(
                    store.clone(),
                    data.path().to_owned(),
                    Some(source.hub()),
                    removals.clone(),
                ));
                tokio::time::sleep(Duration::from_millis(200)).await;

                let mut settings = held(&[], &[("triage", "- new", 1, false)]);
                settings.seq = 5;
                assert!(lock(&store).apply_settings(settings).unwrap());

                until("the lesson is appended and removed", || {
                    removals.sent() == [ID]
                })
                .await;
                assert_eq!(
                    source.file("triage").unwrap(),
                    "# triage field lessons\n\n- new\n"
                );
                task.abort();
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn with_the_switch_off_nothing_is_appended_or_removed() {
                let source = Source::new(true);
                source.skill("triage", Some("# triage field lessons\n"));
                let data = tempfile::tempdir().unwrap();
                let store = store(data.path());
                let removals = Arc::new(Removals::default());
                let mut settings = held(
                    &[],
                    &[("triage", "- new", 1, false), ("triage", "- old", 2, true)],
                );
                settings.seq = 5;
                assert!(lock(&store).apply_settings(settings).unwrap());
                let task = tokio::spawn(append(
                    store.clone(),
                    data.path().to_owned(),
                    Some(source.hub()),
                    removals.clone(),
                ));
                tokio::time::sleep(Duration::from_millis(500)).await;

                assert!(removals.sent().is_empty());
                assert_eq!(source.file("triage").unwrap(), "# triage field lessons\n");
                task.abort();
            }
        }
    }
}
