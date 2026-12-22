use std::collections::{BTreeSet, VecDeque};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use foundry_proto::ids::SessionId;
use foundry_proto::settings::{
    SKILL_MAX_BYTES, SKILL_MAX_FILES, SharedSettings, Skill, skill_name_ok,
};
use tokio::time::Instant;

use crate::factory::vims::{Exec, LIMIT};
use crate::file_stamp::FileStamp;
use crate::skills::bundle;
use crate::skills::fetch::Fetcher;
use crate::skills::hub::{self, Listing};

pub const WAIT: Duration = Duration::from_secs(30);
pub const PLUGIN: &str = "foundry";

pub const SCRIPT: &str = concat!(
    "# foundry:skills\n",
    crate::factory::vims::stdin_take!(),
    r#"dir=$1; tag=$(printf %s "$2" | tr / -); len=$3
umask 077
[ -d "$dir/.claude" ] && exit 0
[ -d "$dir/foundry" ] && exit 0
digits "$len" "the length of standard input"
p="$dir.part.$tag"
rm -rf "$p" "$p.tar"
mkdir -p "$p" || exit 1
take "$len" "$p.tar" || { rm -rf "$p" "$p.tar"; exit 1; }
tar -x -f "$p.tar" -C "$p" && mv "$p" "$dir"
rm -rf "$p" "$p.tar" "$dir/${p##*/}"
[ -d "$dir/.claude" ]
"#
);

const MANIFEST: &[u8] = br#"{"name":"foundry"}"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub folder: PathBuf,
    pub skills: Vec<(String, String)>,
}

impl Delivery {
    pub fn plugin(&self) -> PathBuf {
        plugin(&self.folder)
    }
}

struct VerifiedEntry {
    path: String,
    mode: u32,
    data: Vec<u8>,
}

struct CachedBundle {
    path: PathBuf,
    digest: String,
    stamp: FileStamp,
    entries: Arc<Vec<VerifiedEntry>>,
    bytes: usize,
}

const BUNDLE_CACHE_CAP: usize = 128;
const BUNDLE_CACHE_BYTES: usize = 32 << 20;

fn bundle_cache() -> &'static Mutex<VecDeque<CachedBundle>> {
    static CACHE: OnceLock<Mutex<VecDeque<CachedBundle>>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

fn cached_entries(path: &Path, digest: &str, stamp: FileStamp) -> Option<Arc<Vec<VerifiedEntry>>> {
    let mut cache = bundle_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let pos = cache
        .iter()
        .position(|entry| entry.path == path && entry.digest == digest && entry.stamp == stamp)?;
    let hit = cache.remove(pos)?;
    let entries = Arc::clone(&hit.entries);
    cache.push_front(hit);
    Some(entries)
}

fn remember_entries(
    path: PathBuf,
    digest: String,
    stamp: FileStamp,
    entries: Arc<Vec<VerifiedEntry>>,
) {
    let mut cache = bundle_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    cache.retain(|entry| !(entry.path == path && entry.digest == digest));
    let bytes = entries.iter().fold(0usize, |total, entry| {
        total
            .saturating_add(entry.path.len())
            .saturating_add(entry.data.len())
    });
    if bytes > BUNDLE_CACHE_BYTES {
        return;
    }
    let mut held: usize = cache.iter().map(|entry| entry.bytes).sum();
    while cache.len() >= BUNDLE_CACHE_CAP || held.saturating_add(bytes) > BUNDLE_CACHE_BYTES {
        let Some(dropped) = cache.pop_back() else {
            break;
        };
        held = held.saturating_sub(dropped.bytes);
    }
    cache.push_front(CachedBundle {
        path,
        digest,
        stamp,
        entries,
        bytes,
    });
}

enum Opened {
    File {
        skill: Skill,
        path: PathBuf,
        file: File,
    },
    Cached {
        skill: Skill,
        entries: Arc<Vec<VerifiedEntry>>,
    },
}

impl Opened {
    fn name(&self) -> &str {
        match self {
            Self::File { skill, .. } | Self::Cached { skill, .. } => &skill.name,
        }
    }
}

pub fn folder(data_dir: &Path, id: SessionId) -> PathBuf {
    data_dir
        .join("sessions")
        .join(id.to_string())
        .join("skills")
}

pub fn plugin(folder: &Path) -> PathBuf {
    folder.join(PLUGIN)
}

pub async fn deliver(
    data_dir: &Path,
    into: &Path,
    settings: &SharedSettings,
    fetcher: Option<&Fetcher>,
    wait: Duration,
) -> io::Result<Option<Delivery>> {
    let skills = live(settings);
    if skills.is_empty() {
        return Ok(None);
    }
    let deadline = Instant::now() + wait;
    let data = data_dir.to_path_buf();
    let (mut opened, missing) = pool(move || open(&data, skills)).await?;
    if let Some(fetcher) = fetcher
        && !missing.is_empty()
    {
        fetcher.wait(&digests(&missing), deadline).await;
        let data = data_dir.to_path_buf();
        let (arrived, _) = pool(move || open(&data, missing)).await?;
        opened.extend(arrived);
    }
    let into = into.to_path_buf();
    pool(move || unpack(&into, opened)).await?.map(Some)
}

pub fn deliver_now(
    data_dir: &Path,
    into: &Path,
    settings: &SharedSettings,
    fetcher: Option<&Fetcher>,
) -> io::Result<Option<Delivery>> {
    let skills = live(settings);
    if skills.is_empty() {
        return Ok(None);
    }
    let (opened, missing) = open(data_dir, skills);
    if let Some(fetcher) = fetcher
        && !missing.is_empty()
    {
        fetcher.want(&digests(&missing));
    }
    unpack(into, opened).map(Some)
}

pub fn end(data_dir: &Path, id: SessionId) {
    let folder = folder(data_dir, id);
    match fs::remove_dir_all(&folder) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            tracing::warn!(session = %id, "skills: cannot remove {}: {e}", folder.display());
        }
    }
    if let Some(parent) = folder.parent() {
        let _ = fs::remove_dir(parent);
    }
}

pub fn tar_folder(dir: &Path) -> io::Result<Vec<u8>> {
    let mut builder = tar::Builder::new(Vec::new());
    append_children(&mut builder, dir, Path::new(""))?;
    builder.into_inner()
}

pub fn vims_exec(dir: &str, key: &str, tar: Vec<u8>) -> Exec {
    Exec::script_with_stdin(
        SCRIPT,
        "foundry-skills",
        [dir.to_owned(), key.to_owned()],
        tar,
        [],
    )
    .timeout(Some(LIMIT.as_secs()))
}

fn append_children(builder: &mut tar::Builder<Vec<u8>>, dir: &Path, at: &Path) -> io::Result<()> {
    let mut children = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    children.sort_by_key(fs::DirEntry::file_name);
    for child in children {
        let name = at.join(child.file_name());
        let kind = child.file_type()?;
        let mut header = tar::Header::new_gnu();
        header.set_mtime(0);
        if kind.is_dir() {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_mode(0o755);
            header.set_size(0);
            builder.append_data(&mut header, &name, io::empty())?;
            append_children(builder, &child.path(), &name)?;
        } else if kind.is_file() {
            let data = fs::read(child.path())?;
            let executable = child.metadata()?.permissions().mode() & 0o111 != 0;
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(if executable { 0o755 } else { 0o644 });
            header.set_size(data.len() as u64);
            builder.append_data(&mut header, &name, data.as_slice())?;
        }
    }
    Ok(())
}

pub const IGNORED: [&str; 5] = [".git", "node_modules", ".venv", "__pycache__", ".DS_Store"];
pub const TAR_MAX_BYTES: usize = 25_000_000;

#[derive(Debug)]
pub struct HubTar {
    pub tar: Vec<u8>,
    pub skills: Vec<String>,
    pub left_out: Vec<String>,
}

macro_rules! hub_not_reached {
    () => {
        "the skills hub did not reach the Vims workspace"
    };
}

pub(crate) use hub_not_reached;

pub const HUB_NOT_REACHED: &str = hub_not_reached!();

macro_rules! install_there {
    () => {
        concat!(
            "; if the placing machine's hub has no factory-build, run this there as the user foundryd runs as: ",
            crate::skills::hub::factory_build_install!()
        )
    };
}

pub(crate) use install_there;

pub const INSTALL_THERE: &str = install_there!();

pub fn hub_not_reached_because(why: &str) -> String {
    format!("{HUB_NOT_REACHED}{INSTALL_THERE} ({why})")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HubRefusal {
    NoFactoryBuild,
    FactoryBuildUnreadable { file: String, left_out: Vec<String> },
    FactoryBuildOutside,
    TooLarge { bytes: u64, files: u32 },
}

fn size_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

fn size(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
}

impl HubRefusal {
    pub fn left_out(&self) -> &[String] {
        match self {
            Self::FactoryBuildUnreadable { left_out, .. } => left_out,
            _ => &[],
        }
    }

    pub fn says(&self) -> String {
        match self {
            Self::NoFactoryBuild => {
                hub_not_reached_because("this machine's skills hub has no factory-build")
            }
            Self::FactoryBuildUnreadable { file, .. } => {
                hub_not_reached_because(&format!("{file} could not be read"))
            }
            Self::FactoryBuildOutside => hub_not_reached_because(&format!(
                "{}/SKILL.md links outside the skills hub",
                hub::FACTORY_BUILD
            )),
            Self::TooLarge { bytes, files } => format!(
                "{} is {} and {files} files, over the Vims limit",
                hub::FACTORY_BUILD,
                size(*bytes)
            ),
        }
    }
}

enum Item {
    Dir(String),
    File {
        rel: String,
        path: PathBuf,
        executable: bool,
    },
}

struct Gathered {
    name: String,
    alias: Option<String>,
    items: Vec<Item>,
    bytes: u64,
    files: u32,
    lessons: Option<Vec<u8>>,
    skill_file_outside: bool,
}

pub type HubSkillText<'a> = (&'a str, Option<&'a str>, Option<&'a [u8]>);

pub trait TarLessons {
    fn source_file(&self) -> &str;
    fn folders(&self) -> [&str; 2];
    fn prompt_file(&self) -> &str;
    fn prompt(&self) -> String;
    fn texts(&self, skills: &[HubSkillText]) -> Vec<(String, String)>;
}

struct Walk<'a> {
    lessons_file: &'a str,
    name: &'a str,
    sources: &'a [PathBuf],
    stack: Vec<PathBuf>,
    gathered: Gathered,
    left_out: Vec<String>,
}

impl Walk<'_> {
    fn leave(&mut self, rel: &str, why: &str) {
        self.left_out
            .push(format!("{}/{rel} is left out: {why}", self.name));
    }

    fn walk(&mut self, dir: &Path, prefix: &str) {
        let mut children =
            match fs::read_dir(dir).and_then(|read| read.collect::<io::Result<Vec<_>>>()) {
                Ok(children) => children,
                Err(e) => {
                    self.leave(
                        prefix.trim_end_matches('/'),
                        &format!("it cannot be read ({e})"),
                    );
                    return;
                }
            };
        children.sort_by_key(fs::DirEntry::file_name);
        for child in children {
            let os_name = child.file_name();
            let Some(name) = os_name.to_str() else {
                let lossy = format!("{prefix}{}", os_name.to_string_lossy());
                self.leave(&lossy, "its name is not UTF-8");
                continue;
            };
            if IGNORED.contains(&name) {
                continue;
            }
            let rel = format!("{prefix}{name}");
            self.entry(&child.path(), &rel);
        }
    }

    fn entry(&mut self, path: &Path, rel: &str) {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) => return self.leave(rel, &format!("it cannot be read ({e})")),
        };
        let mut real = path.to_path_buf();
        let mut meta = meta;
        if meta.file_type().is_symlink() {
            let Ok(target) = fs::canonicalize(path) else {
                return self.leave(rel, "the link points at nothing");
            };
            if !self.sources.iter().any(|source| target.starts_with(source)) {
                if rel == "SKILL.md" {
                    self.gathered.skill_file_outside = true;
                }
                return self.leave(rel, "the link points outside the hub skills");
            }
            let into_ignored = self
                .sources
                .iter()
                .filter_map(|source| target.strip_prefix(source).ok())
                .any(|within| {
                    within
                        .components()
                        .any(|part| IGNORED.iter().any(|name| part.as_os_str() == *name))
                });
            if into_ignored {
                return;
            }
            if self.stack.iter().any(|folder| folder.starts_with(&target)) {
                return self.leave(rel, "the link loops back into a folder being copied");
            }
            meta = match fs::metadata(&target) {
                Ok(meta) => meta,
                Err(e) => return self.leave(rel, &format!("it cannot be read ({e})")),
            };
            real = target;
        }
        let tar_path = format!(".claude/skills/{}/{rel}", self.name);
        if let Some(why) = bundle::path_refusal(&tar_path) {
            return self.leave(rel, &why);
        }
        if meta.is_dir() {
            self.gathered.items.push(Item::Dir(rel.to_owned()));
            self.stack.push(real.clone());
            self.walk(&real, &format!("{rel}/"));
            self.stack.pop();
        } else if meta.is_file() {
            if rel == self.lessons_file {
                self.gathered.lessons = fs::read(&real).ok();
                return;
            }
            self.gathered.bytes += meta.len();
            self.gathered.files += 1;
            self.gathered.items.push(Item::File {
                rel: rel.to_owned(),
                path: real,
                executable: meta.permissions().mode() & 0o111 != 0,
            });
        } else {
            self.leave(rel, "it is neither a file nor a folder");
        }
    }
}

fn gather(found: &hub::Found, sources: &[PathBuf], lessons_file: &str) -> (Gathered, Vec<String>) {
    let name = found.skill.name.as_str();
    let mut walk = Walk {
        lessons_file,
        name,
        sources,
        stack: vec![found.source.clone()],
        gathered: Gathered {
            name: name.to_owned(),
            alias: found.skill.alias.clone(),
            items: Vec::new(),
            bytes: 0,
            files: 0,
            lessons: None,
            skill_file_outside: false,
        },
        left_out: Vec::new(),
    };
    walk.walk(&found.source, "");
    (walk.gathered, walk.left_out)
}

fn append_file(
    builder: &mut tar::Builder<Vec<u8>>,
    path: &str,
    mode: u32,
    data: &[u8],
) -> io::Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_mtime(0);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_mode(mode);
    header.set_size(data.len() as u64);
    builder.append_data(&mut header, path, data)
}

fn append_dir(builder: &mut tar::Builder<Vec<u8>>, path: &str) -> io::Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_mtime(0);
    header.set_entry_type(tar::EntryType::Directory);
    header.set_mode(0o755);
    header.set_size(0);
    builder.append_data(&mut header, path, io::empty())
}

fn build(
    kept: &[Gathered],
    lessons: &[(String, String)],
    prompt: &str,
    carrier: &dyn TarLessons,
    issues: &mut Vec<String>,
) -> (Vec<u8>, Option<String>) {
    let mut builder = tar::Builder::new(Vec::new());
    let mut factory_failed: Option<String> = None;
    let mut put = |result: io::Result<()>, what: &str, factory: Option<String>| {
        if let Err(e) = result {
            issues.push(format!("{what} is left out: {e}"));
            if factory_failed.is_none() {
                factory_failed = factory;
            }
        }
    };
    put(append_dir(&mut builder, ".claude"), ".claude", None);
    put(
        append_dir(&mut builder, ".claude/skills"),
        ".claude/skills",
        None,
    );
    for skill in kept {
        let root = format!(".claude/skills/{}", skill.name);
        let factory = skill.name == hub::FACTORY_BUILD;
        let shown = |rel: &str| {
            factory.then(|| {
                if rel.is_empty() {
                    skill.name.clone()
                } else {
                    format!("{}/{rel}", skill.name)
                }
            })
        };
        put(append_dir(&mut builder, &root), &root, shown(""));
        for item in &skill.items {
            match item {
                Item::Dir(rel) => {
                    let path = format!("{root}/{rel}");
                    put(append_dir(&mut builder, &path), &path, shown(rel));
                }
                Item::File {
                    rel,
                    path,
                    executable,
                } => {
                    let tar_path = format!("{root}/{rel}");
                    let result = fs::read(path).and_then(|data| {
                        append_file(
                            &mut builder,
                            &tar_path,
                            if *executable { 0o755 } else { 0o644 },
                            &data,
                        )
                    });
                    put(result, &format!("{}/{rel}", skill.name), shown(rel));
                }
            }
        }
    }
    for folder in carrier.folders() {
        put(append_dir(&mut builder, folder), folder, None);
        for skill in kept {
            if let Some((_, text)) = lessons.iter().find(|(name, _)| *name == skill.name) {
                let path = format!("{folder}/{}.md", skill.name);
                put(
                    append_file(&mut builder, &path, 0o644, text.as_bytes()),
                    &path,
                    None,
                );
            }
        }
    }
    put(
        append_file(
            &mut builder,
            carrier.prompt_file(),
            0o644,
            prompt.as_bytes(),
        ),
        carrier.prompt_file(),
        None,
    );
    (builder.into_inner().unwrap_or_default(), factory_failed)
}

pub fn hub_has_factory_build(listing: &Listing) -> Result<(), HubRefusal> {
    if listing.has(hub::FACTORY_BUILD) {
        Ok(())
    } else {
        Err(HubRefusal::NoFactoryBuild)
    }
}

pub fn hub_tar(listing: &Listing, carrier: &dyn TarLessons) -> Result<HubTar, HubRefusal> {
    hub_has_factory_build(listing)?;
    let sources: Vec<PathBuf> = listing
        .skills
        .iter()
        .map(|found| found.source.clone())
        .collect();
    let mut left_out = Vec::new();
    let mut kept = Vec::new();
    for found in &listing.skills {
        let (gathered, lines) = gather(found, &sources, carrier.source_file());
        left_out.extend(lines);
        if gathered.name == hub::FACTORY_BUILD
            && !gathered
                .items
                .iter()
                .any(|item| matches!(item, Item::File { rel, .. } if rel == "SKILL.md"))
        {
            return Err(if gathered.skill_file_outside {
                HubRefusal::FactoryBuildOutside
            } else {
                HubRefusal::FactoryBuildUnreadable {
                    file: format!("{}/SKILL.md", hub::FACTORY_BUILD),
                    left_out,
                }
            });
        }
        if gathered.bytes > SKILL_MAX_BYTES || gathered.files > SKILL_MAX_FILES {
            if gathered.name == hub::FACTORY_BUILD {
                return Err(HubRefusal::TooLarge {
                    bytes: gathered.bytes,
                    files: gathered.files,
                });
            }
            left_out.push(format!(
                "the skill {} is {} and {} files, over the Vims limit",
                gathered.name,
                size(gathered.bytes),
                gathered.files
            ));
            continue;
        }
        kept.push(gathered);
    }
    kept.sort_by(|a, b| a.name.cmp(&b.name));
    let inputs: Vec<HubSkillText> = kept
        .iter()
        .map(|skill| {
            (
                skill.name.as_str(),
                skill.alias.as_deref(),
                skill.lessons.as_deref(),
            )
        })
        .collect();
    let texts = carrier.texts(&inputs);
    let prompt = carrier.prompt();
    loop {
        let total: u64 = kept.iter().map(|skill| skill.bytes).sum();
        let mut issues = Vec::new();
        if total <= TAR_MAX_BYTES as u64 {
            let (tar, factory_failed) = build(&kept, &texts, &prompt, carrier, &mut issues);
            if let Some(file) = factory_failed {
                left_out.extend(issues);
                return Err(HubRefusal::FactoryBuildUnreadable { file, left_out });
            }
            if tar.len() <= TAR_MAX_BYTES {
                left_out.extend(issues);
                return Ok(HubTar {
                    tar,
                    skills: kept.iter().map(|skill| skill.name.clone()).collect(),
                    left_out,
                });
            }
        }
        let biggest = kept
            .iter()
            .enumerate()
            .filter(|(_, skill)| skill.name != hub::FACTORY_BUILD)
            .max_by(|(_, a), (_, b)| a.bytes.cmp(&b.bytes).then_with(|| b.name.cmp(&a.name)))
            .map(|(at, _)| at);
        let Some(at) = biggest else {
            let factory = kept.iter().find(|skill| skill.name == hub::FACTORY_BUILD);
            return Err(HubRefusal::TooLarge {
                bytes: factory.map_or(0, |skill| skill.bytes),
                files: factory.map_or(0, |skill| skill.files),
            });
        };
        let gone = kept.remove(at);
        left_out.push(format!(
            "the skill {} ({}) is left out: the tar passed 25 MB",
            gone.name,
            size_mb(gone.bytes)
        ));
    }
}

pub fn live(settings: &SharedSettings) -> Vec<Skill> {
    let names: BTreeSet<&str> = settings.skills.values().map(|s| s.name.as_str()).collect();
    names
        .into_iter()
        .filter_map(|name| settings.skill_named(name))
        .cloned()
        .collect()
}

fn digests(skills: &[Skill]) -> Vec<String> {
    skills.iter().map(|skill| skill.digest.clone()).collect()
}

async fn pool<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)
}

fn open(data_dir: &Path, skills: Vec<Skill>) -> (Vec<Opened>, Vec<Skill>) {
    let (mut opened, mut missing) = (Vec::new(), Vec::new());
    for skill in skills {
        if !bundle::is_digest(&skill.digest) {
            tracing::warn!(
                "skills: {} is not delivered: {:?} is not a bundle digest",
                skill.name,
                skill.digest
            );
            continue;
        }
        let path = bundle::path(data_dir, &skill.digest);
        if skill_name_ok(&skill.name)
            && let Ok(meta) = fs::metadata(&path)
            && meta.is_file()
            && let Some(entries) = cached_entries(&path, &skill.digest, FileStamp::of(&meta))
        {
            opened.push(Opened::Cached { skill, entries });
            continue;
        }
        match File::open(&path) {
            Ok(file) => opened.push(Opened::File { skill, path, file }),
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    tracing::warn!("skills: cannot open {}: {e}", path.display());
                }
                missing.push(skill);
            }
        }
    }
    (opened, missing)
}

fn unpack(into: &Path, mut opened: Vec<Opened>) -> io::Result<Delivery> {
    let root = plugin(into);
    make_dir(&root.join(".claude-plugin"))?;
    make_dir(&root.join("skills"))?;
    write_new(
        &root.join(".claude-plugin").join("plugin.json"),
        MANIFEST,
        0o600,
    )?;
    opened.sort_by(|a, b| a.name().cmp(b.name()));
    let mut skills = Vec::new();
    for item in opened {
        match item {
            Opened::Cached { skill, entries } => {
                write_entries(&root.join("skills").join(&skill.name), &entries)?;
                skills.push((skill.name, skill.digest));
            }
            Opened::File {
                skill,
                path,
                mut file,
            } => {
                let stamp = file.metadata().ok().map(|meta| FileStamp::of(&meta));
                let mut tar = Vec::new();
                file.read_to_end(&mut tar)?;
                if let Some(why) = refusal(&skill, &tar) {
                    tracing::warn!("skills: {} is not delivered: {why}", skill.name);
                    continue;
                }
                let entries = Arc::new(read_entries(&tar)?);
                if let Some(stamp) = stamp {
                    remember_entries(path, skill.digest.clone(), stamp, Arc::clone(&entries));
                }
                write_entries(&root.join("skills").join(&skill.name), &entries)?;
                skills.push((skill.name, skill.digest));
            }
        }
    }
    Ok(Delivery {
        folder: into.to_path_buf(),
        skills,
    })
}

fn read_entries(tar: &[u8]) -> io::Result<Vec<VerifiedEntry>> {
    let mut entries = Vec::new();
    let mut archive = tar::Archive::new(tar);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = String::from_utf8(entry.path_bytes().into_owned())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a path is not UTF-8"))?;
        if let Some(why) = bundle::path_refusal(&path) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, why));
        }
        let mode = if entry.header().mode()? & 0o111 == 0 {
            0o644
        } else {
            0o755
        };
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        entries.push(VerifiedEntry { path, mode, data });
    }
    Ok(entries)
}

fn write_entries(dir: &Path, entries: &[VerifiedEntry]) -> io::Result<()> {
    make_dir(dir)?;
    let mut made_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    made_dirs.insert(dir.to_path_buf());
    for entry in entries {
        let target = dir.join(&entry.path);
        if let Some(parent) = target.parent()
            && !made_dirs.contains(parent)
        {
            make_dir(parent)?;
            made_dirs.insert(parent.to_path_buf());
        }
        write_new(&target, &entry.data, entry.mode)?;
    }
    Ok(())
}

fn refusal(skill: &Skill, tar: &[u8]) -> Option<String> {
    if !skill_name_ok(&skill.name) {
        return Some(format!("{:?} is not a skill name", skill.name));
    }
    match bundle::canonical(tar) {
        Err(refused) => Some(refused.to_string()),
        Ok(made) if made.digest != skill.digest => Some(format!(
            "the bundle held for {} is not that canonical archive",
            skill.digest
        )),
        Ok(_) => None,
    }
}

fn make_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

fn write_new(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?;
    file.write_all(data)
}

#[cfg(test)]
pub(crate) mod fixture {
    use std::path::Path;
    use std::sync::Mutex;

    use foundry_proto::ids::{MachineId, SkillId};
    use foundry_proto::settings::{SettingKey, SharedSettings, Skill, Stamp, StampKey};

    use futures::future::BoxFuture;

    use crate::lock::lock;
    use crate::skills::bundle::{self, Bundle};
    use crate::skills::fetch::{Chunk, Chunks};
    use crate::store::Store;

    pub struct NoPeer;

    impl Chunks for NoPeer {
        fn chunk(&self, _: MachineId, _: &str, _: u64, _: u64) -> BoxFuture<'_, Chunk> {
            Box::pin(async { Chunk::NotHeld })
        }
    }

    pub fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, data) in files {
            let mut header = tar::Header::new_ustar();
            header.as_ustar_mut().unwrap().name[..path.len()].copy_from_slice(path.as_bytes());
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(data.len() as u64);
            header.set_mode(0o600);
            header.set_cksum();
            builder.append(&header, *data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    pub fn skill_md(name: &str, body: &str) -> Vec<u8> {
        format!("---\nname: {name}\ndescription: Checks the {name} chores.\n---\n{body}\n")
            .into_bytes()
    }

    pub fn bundle(name: &str, body: &str, more: &[(&str, &str)]) -> Bundle {
        let skill = skill_md(name, body);
        let mut files: Vec<(&str, &[u8])> = vec![("SKILL.md", &skill)];
        files.extend(more.iter().map(|(path, text)| (*path, text.as_bytes())));
        bundle::canonical(&archive(&files)).unwrap()
    }

    pub fn skill_of(made: &Bundle) -> Skill {
        Skill {
            id: SkillId::random(),
            name: made.name.clone(),
            description: made.description.clone(),
            digest: made.digest.clone(),
            size: made.size,
            files: made.files,
        }
    }

    pub fn hold(data_dir: &Path, made: &Bundle) -> Skill {
        bundle::store(data_dir, &made.digest, &made.tar).unwrap();
        skill_of(made)
    }

    pub fn settings(skills: &[(&Skill, u64)]) -> SharedSettings {
        let by = MachineId(uuid::Uuid::from_u128(1));
        SharedSettings {
            seq: 1,
            skills: skills.iter().map(|(s, _)| (s.id, (*s).clone())).collect(),
            stamps: skills
                .iter()
                .map(|(s, seq)| {
                    (
                        StampKey::Setting(SettingKey::Skill(s.id)),
                        Stamp { seq: *seq, by },
                    )
                })
                .collect(),
            ..SharedSettings::default()
        }
    }

    pub fn live(store: &Mutex<Store>, skills: &[&Skill]) {
        let mut store = lock(store);
        let held = store.settings().unwrap();
        let mut next = settings(&skills.iter().map(|s| (*s, 1)).collect::<Vec<_>>());
        next.seq = held.seq + 1;
        assert!(store.apply_settings(next).unwrap());
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::ids::{MachineId, SessionId};
    use foundry_proto::settings::SharedSettings;
    use tempfile::TempDir;
    use tokio::time::Instant;

    use super::fixture::{NoPeer, bundle, hold, settings, skill_of};
    use super::{Delivery, WAIT, deliver, deliver_now, end, folder};
    use crate::raise::{Fleet, Kind, Source as _};
    use crate::skills::bundle as stored;
    use crate::skills::fetch::Fetcher;
    use crate::store::Store;

    struct Rig {
        data: TempDir,
        me: MachineId,
        fetcher: Arc<Fetcher>,
    }

    impl Rig {
        fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let store = Arc::new(Mutex::new(
                Store::open(data.path().join("foundry.db")).unwrap(),
            ));
            let fetcher = Arc::new(Fetcher::new(
                me,
                data.path().to_owned(),
                store,
                Arc::new(NoPeer),
            ));
            Self { data, me, fetcher }
        }

        fn data(&self) -> &Path {
            self.data.path()
        }

        fn target(&self) -> PathBuf {
            self.data.path().join("delivered")
        }
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn names(delivery: &Delivery) -> Vec<&str> {
        delivery
            .skills
            .iter()
            .map(|(name, _)| name.as_str())
            .collect()
    }

    fn listed(dir: &Path) -> BTreeSet<String> {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn the_folder_is_the_sessions_own_skills_folder_under_the_data_dir() {
        let id = SessionId::random();
        assert_eq!(
            folder(Path::new("/d"), id),
            PathBuf::from(format!("/d/sessions/{id}/skills"))
        );
    }

    #[tokio::test]
    async fn the_plugin_holds_plugin_json_and_each_live_skill_unpacked_with_its_modes() {
        let rig = Rig::new();
        let weekly = bundle(
            "weekly-deps",
            "# Deps",
            &[
                ("references/notes.md", "the notes"),
                ("scripts/run.sh", "#!/bin/sh\necho run\n"),
            ],
        );
        let triage = bundle("triage", "# Triage", &[]);
        let (a, b) = (hold(rig.data(), &weekly), hold(rig.data(), &triage));

        let delivery = deliver(
            rig.data(),
            &rig.target(),
            &settings(&[(&a, 1), (&b, 1)]),
            None,
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(delivery.folder, rig.target());
        assert_eq!(
            delivery.skills,
            vec![
                ("triage".to_owned(), triage.digest.clone()),
                ("weekly-deps".to_owned(), weekly.digest.clone()),
            ]
        );
        let plugin = rig.target().join("foundry");
        let json: serde_json::Value =
            serde_json::from_str(&read(&plugin.join(".claude-plugin/plugin.json"))).unwrap();
        assert_eq!(json, serde_json::json!({"name": "foundry"}));
        assert_eq!(
            listed(&rig.target()),
            BTreeSet::from(["foundry".to_owned()])
        );
        assert_eq!(
            listed(&plugin),
            BTreeSet::from([".claude-plugin".to_owned(), "skills".to_owned()])
        );
        let skills = plugin.join("skills");
        assert_eq!(
            listed(&skills),
            BTreeSet::from(["triage".to_owned(), "weekly-deps".to_owned()])
        );
        assert!(read(&skills.join("weekly-deps/SKILL.md")).contains("# Deps"));
        assert!(read(&skills.join("triage/SKILL.md")).contains("# Triage"));
        assert_eq!(
            read(&skills.join("weekly-deps/references/notes.md")),
            "the notes"
        );
        assert_eq!(mode(&skills.join("weekly-deps/scripts/run.sh")), 0o755);
        assert_eq!(mode(&skills.join("weekly-deps/references/notes.md")), 0o644);
    }

    #[tokio::test]
    async fn of_two_skills_with_one_name_the_higher_stamp_is_delivered() {
        let rig = Rig::new();
        let old = bundle("weekly-deps", "the old text", &[]);
        let new = bundle("weekly-deps", "the new text", &[]);
        let (old_skill, new_skill) = (hold(rig.data(), &old), hold(rig.data(), &new));

        for (old_seq, new_seq, kept, text) in
            [(2, 5, &new, "the new text"), (7, 5, &old, "the old text")]
        {
            let into = rig.data().join(format!("into-{old_seq}"));
            let delivery = deliver(
                rig.data(),
                &into,
                &settings(&[(&old_skill, old_seq), (&new_skill, new_seq)]),
                None,
                WAIT,
            )
            .await
            .unwrap()
            .unwrap();

            assert_eq!(
                delivery.skills,
                vec![("weekly-deps".to_owned(), kept.digest.clone())]
            );
            assert!(read(&into.join("foundry/skills/weekly-deps/SKILL.md")).contains(text));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_digest_still_missing_after_the_wait_is_left_out_and_the_wait_ends_at_its_deadline() {
        let rig = Rig::new();
        let held = hold(rig.data(), &bundle("triage", "# Triage", &[]));
        let missing = skill_of(&bundle("weekly-deps", "# Deps", &[]));
        let began = Instant::now();

        let delivery = deliver(
            rig.data(),
            &rig.target(),
            &settings(&[(&held, 1), (&missing, 1)]),
            Some(&rig.fetcher),
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(WAIT, Duration::from_secs(30));
        let waited = began.elapsed();
        assert!(
            waited >= WAIT && waited < WAIT + Duration::from_secs(2),
            "{waited:?}"
        );
        assert_eq!(names(&delivery), ["triage"]);
        assert!(!rig.target().join("foundry/skills/weekly-deps").exists());
    }

    #[tokio::test(start_paused = true)]
    async fn a_digest_that_lands_during_the_wait_is_delivered_without_waiting_out_the_deadline() {
        let rig = Rig::new();
        let late = bundle("weekly-deps", "# Deps", &[]);
        let skill = skill_of(&late);
        let landing = {
            let data = rig.data().to_owned();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(5)).await;
                stored::store(&data, &late.digest, &late.tar).unwrap();
            })
        };
        let began = Instant::now();

        let delivery = deliver(
            rig.data(),
            &rig.target(),
            &settings(&[(&skill, 1)]),
            Some(&rig.fetcher),
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();

        landing.await.unwrap();
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(names(&delivery), ["weekly-deps"]);
        assert!(
            rig.target()
                .join("foundry/skills/weekly-deps/SKILL.md")
                .is_file()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn with_no_fetcher_what_is_held_is_delivered_at_once() {
        let rig = Rig::new();
        let held = hold(rig.data(), &bundle("triage", "# Triage", &[]));
        let missing = skill_of(&bundle("weekly-deps", "# Deps", &[]));
        let began = Instant::now();

        let delivery = deliver(
            rig.data(),
            &rig.target(),
            &settings(&[(&held, 1), (&missing, 1)]),
            None,
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(began.elapsed(), Duration::ZERO);
        assert_eq!(names(&delivery), ["triage"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_replace_landing_during_the_wait_keeps_the_bundle_opened_before_it() {
        let rig = Rig::new();
        let first = bundle("triage", "the first text", &[]);
        let held = hold(rig.data(), &first);
        let late = bundle("weekly-deps", "# Deps", &[]);
        let missing = skill_of(&late);
        let replacing = {
            let data = rig.data().to_owned();
            let gone = stored::path(&data, &first.digest);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                std::fs::remove_file(gone).unwrap();
                stored::store(&data, &late.digest, &late.tar).unwrap();
            })
        };

        let delivery = deliver(
            rig.data(),
            &rig.target(),
            &settings(&[(&held, 1), (&missing, 1)]),
            Some(&rig.fetcher),
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();

        replacing.await.unwrap();
        assert!(!stored::path(rig.data(), &first.digest).exists());
        assert_eq!(names(&delivery), ["triage", "weekly-deps"]);
        assert!(
            read(&rig.target().join("foundry/skills/triage/SKILL.md")).contains("the first text")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_delivery_that_does_not_wait_starts_with_what_is_held_and_wants_the_rest() {
        let rig = Rig::new();
        let held = hold(rig.data(), &bundle("triage", "# Triage", &[]));
        let missing = skill_of(&bundle("weekly-deps", "# Deps", &[]));
        let now = settings(&[(&held, 1), (&missing, 1)]);
        let began = Instant::now();

        let delivery = deliver_now(rig.data(), &rig.target(), &now, Some(&rig.fetcher))
            .unwrap()
            .unwrap();

        assert_eq!(began.elapsed(), Duration::ZERO);
        assert_eq!(names(&delivery), ["triage"]);
        assert!(
            rig.target()
                .join("foundry/.claude-plugin/plugin.json")
                .is_file()
        );
        let fleet = Fleet {
            me: rig.me,
            records: Vec::new(),
            settings: now,
            online: BTreeSet::from([rig.me]),
        };
        let raised: Vec<String> = rig
            .fetcher
            .items(&fleet)
            .into_iter()
            .filter(|item| item.kind == Kind::SkillMissing)
            .map(|item| item.id)
            .collect();
        assert_eq!(raised, [format!("skill_missing:{}", missing.id)]);
    }

    #[tokio::test]
    async fn no_live_skills_make_no_folder() {
        let rig = Rig::new();
        let none = SharedSettings::default();

        let waited = deliver(rig.data(), &rig.target(), &none, Some(&rig.fetcher), WAIT)
            .await
            .unwrap();
        let now = deliver_now(rig.data(), &rig.target(), &none, Some(&rig.fetcher)).unwrap();

        assert!(waited.is_none() && now.is_none());
        assert!(!rig.target().exists());
    }

    #[tokio::test]
    async fn a_bundle_that_fails_the_recheck_is_left_out_and_writes_nothing_outside_the_folder() {
        let rig = Rig::new();
        let good = hold(rig.data(), &bundle("triage", "# Triage", &[]));
        let skill = super::fixture::skill_md("weekly-deps", "# Deps");
        let bad =
            super::fixture::archive(&[("SKILL.md", &skill), ("../escaped.md", b"out".as_slice())]);
        let digest =
            foundry_proto::hex::Hex::of(ring::digest::digest(&ring::digest::SHA256, &bad).as_ref())
                .to_string();
        stored::make_dir(rig.data()).unwrap();
        std::fs::write(stored::path(rig.data(), &digest), &bad).unwrap();
        let mut refused = skill_of(&bundle("weekly-deps", "# Deps", &[]));
        refused.digest = digest;

        let delivery = deliver_now(
            rig.data(),
            &rig.target(),
            &settings(&[(&good, 1), (&refused, 1)]),
            None,
        )
        .unwrap()
        .unwrap();

        assert_eq!(names(&delivery), ["triage"]);
        assert!(!rig.target().join("foundry/skills/weekly-deps").exists());
        assert!(!rig.target().join("foundry/skills/escaped.md").exists());
        assert!(!rig.target().join("foundry/escaped.md").exists());
    }

    #[tokio::test]
    async fn a_skill_whose_name_is_not_a_skill_name_is_left_out_and_writes_nothing_outside() {
        let rig = Rig::new();
        let good = hold(rig.data(), &bundle("triage", "# Triage", &[]));
        let mut escaping = hold(rig.data(), &bundle("weekly-deps", "# Deps", &[]));
        escaping.name = "../../../escape".to_owned();

        let delivery = deliver_now(
            rig.data(),
            &rig.target(),
            &settings(&[(&good, 1), (&escaping, 1)]),
            None,
        )
        .unwrap()
        .unwrap();

        assert_eq!(names(&delivery), ["triage"]);
        assert!(!rig.data().join("escape").exists());
        assert!(!rig.target().join("escape").exists());
        assert!(!rig.target().join("foundry/escape").exists());
    }

    #[tokio::test]
    async fn a_bundle_held_under_another_skills_digest_is_left_out() {
        let rig = Rig::new();
        let other = bundle("triage", "the other text", &[]);
        let skill = skill_of(&bundle("weekly-deps", "# Deps", &[]));
        stored::make_dir(rig.data()).unwrap();
        std::fs::write(stored::path(rig.data(), &skill.digest), &other.tar).unwrap();

        let delivery = deliver_now(rig.data(), &rig.target(), &settings(&[(&skill, 1)]), None)
            .unwrap()
            .unwrap();

        assert!(delivery.skills.is_empty(), "{:?}", delivery.skills);
        assert!(!rig.target().join("foundry/skills/weekly-deps").exists());
        assert!(!rig.target().join("foundry/skills/triage").exists());
    }

    #[test]
    fn end_removes_the_folder_and_its_empty_parent() {
        let data = tempfile::tempdir().unwrap();
        let id = SessionId::random();
        std::fs::create_dir_all(folder(data.path(), id).join("foundry/skills/x")).unwrap();
        std::fs::write(
            folder(data.path(), id).join("foundry/skills/x/SKILL.md"),
            "x",
        )
        .unwrap();

        end(data.path(), id);

        assert!(!data.path().join("sessions").join(id.to_string()).exists());
        assert!(data.path().join("sessions").exists());
    }

    #[test]
    fn end_keeps_a_parent_that_holds_other_files() {
        let data = tempfile::tempdir().unwrap();
        let id = SessionId::random();
        std::fs::create_dir_all(folder(data.path(), id).join("foundry")).unwrap();
        let parent = data.path().join("sessions").join(id.to_string());
        std::fs::write(parent.join("factory"), "mark").unwrap();

        end(data.path(), id);

        assert!(!folder(data.path(), id).exists());
        assert_eq!(read(&parent.join("factory")), "mark");
    }

    #[test]
    fn end_with_no_folder_does_nothing() {
        let data = tempfile::tempdir().unwrap();

        end(data.path(), SessionId::random());

        assert!(listed(data.path()).is_empty());
    }
}

#[cfg(test)]
mod vims {
    use std::collections::BTreeSet;
    use std::fs;
    use std::io::{Read as _, Write as _};
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Output, Stdio};

    use tempfile::TempDir;

    use super::fixture::{bundle, hold, settings};
    use super::{SCRIPT, deliver_now, tar_folder, vims_exec};
    use crate::factory::vims::LIMIT;

    const KEY: &str = "foundry:acme__widgets__7__1:build:skills:1";
    const TAG: &str = KEY;
    const OTHER_KEY: &str = "foundry:acme__widgets__7__1:build:skills:2";

    const TAR: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$TAR_LOG"
count() {
  set -- "$1"/*
  [ -e "$1" ] || { echo 0; return; }
  echo $#
}
if [ -n "$TAR_BARRIER" ]; then
  : > "$TAR_BARRIER/$$"
  i=0
  while [ "$(count "$TAR_BARRIER")" -lt 2 ] && [ "$i" -lt 400 ]; do
    sleep 0.05
    i=$((i + 1))
  done
fi
exec "$REAL_TAR" "$@"
"#;

    struct Rig {
        root: TempDir,
    }

    impl Rig {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            fs::create_dir(root.path().join("bin")).unwrap();
            fs::create_dir(root.path().join("barrier")).unwrap();
            let tar = root.path().join("bin/tar");
            fs::write(&tar, TAR).unwrap();
            fs::set_permissions(&tar, fs::Permissions::from_mode(0o755)).unwrap();
            Self { root }
        }

        fn session(&self) -> PathBuf {
            self.root.path().join("session")
        }

        fn dir(&self) -> PathBuf {
            self.session().join("skills")
        }

        fn log(&self) -> String {
            fs::read_to_string(self.root.path().join("tar.log")).unwrap_or_default()
        }

        fn tar(&self) -> Vec<u8> {
            let data = self.root.path().join("data");
            let weekly = bundle(
                "weekly-deps",
                "# Deps",
                &[
                    ("references/notes.md", "the notes"),
                    ("scripts/run.sh", "#!/bin/sh\necho run\n"),
                ],
            );
            let review = bundle("review", "# Review", &[]);
            let held = [hold(&data, &weekly), hold(&data, &review)];
            let into = data.join(format!("skills/tmp/s.{}", uuid::Uuid::new_v4()));
            deliver_now(
                &data,
                &into,
                &settings(&[(&held[0], 1), (&held[1], 1)]),
                None,
            )
            .unwrap()
            .expect("a delivery");
            fs::create_dir(into.join(".claude")).unwrap();
            tar_folder(&into).unwrap()
        }

        fn spawn(&self, key: &str, len: usize, barrier: bool) -> Child {
            self.spawn_with(key, &len.to_string(), barrier)
        }

        fn spawn_with(&self, key: &str, len: &str, barrier: bool) -> Child {
            let mut path = vec![self.root.path().join("bin")];
            path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
            Command::new("bash")
                .arg("-c")
                .arg(SCRIPT)
                .arg("foundry-skills")
                .arg(self.dir())
                .arg(key)
                .arg(len)
                .env("PATH", std::env::join_paths(path).unwrap())
                .env("REAL_TAR", real_tar())
                .env("TAR_LOG", self.root.path().join("tar.log"))
                .env(
                    "TAR_BARRIER",
                    if barrier {
                        self.root.path().join("barrier")
                    } else {
                        PathBuf::new()
                    },
                )
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        }

        fn run(&self, key: &str, stdin: &[u8]) -> Output {
            self.run_in_order(key, stdin, false)
        }

        fn run_with_length(&self, key: &str, len: &str, stdin: &[u8]) -> Output {
            let mut child = self.spawn_with(key, len, false);
            let mut input = child.stdin.take().unwrap();
            match input.write_all(stdin) {
                Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
                    panic!("stdin: {error}")
                }
                _ => {}
            }
            drop(input);
            child.wait_with_output().unwrap()
        }

        fn run_after_exit(&self, key: &str, stdin: &[u8]) -> Output {
            self.run_in_order(key, stdin, true)
        }

        fn run_in_order(&self, key: &str, stdin: &[u8], exit_first: bool) -> Output {
            let mut child = self.spawn(key, stdin.len(), false);
            let mut input = child.stdin.take().unwrap();
            if exit_first {
                child.wait().unwrap();
            }
            match input.write_all(stdin) {
                Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
                    panic!("stdin: {error}")
                }
                _ => {}
            }
            drop(input);
            child.wait_with_output().unwrap()
        }
    }

    fn real_tar() -> PathBuf {
        std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("tar"))
            .find(|tar| tar.is_file())
            .expect("a tar on the PATH")
    }

    fn listed(dir: &Path) -> BTreeSet<String> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect()
    }

    fn entries(tar: &[u8]) -> Vec<String> {
        tar::Archive::new(tar)
            .entries()
            .unwrap()
            .map(|entry| String::from_utf8(entry.unwrap().path_bytes().into_owned()).unwrap())
            .collect()
    }

    #[test]
    fn the_tar_is_rooted_at_the_folder_s_children_so_its_paths_start_at_foundry() {
        let rig = Rig::new();
        let tar = rig.tar();
        let paths = entries(&tar);
        assert!(!paths.is_empty());
        for path in &paths {
            assert!(
                path.starts_with("foundry/") || path == "foundry" || path == ".claude",
                "{path}"
            );
        }
        for wanted in [
            "foundry/.claude-plugin/plugin.json",
            "foundry/skills/weekly-deps/SKILL.md",
            "foundry/skills/weekly-deps/references/notes.md",
            "foundry/skills/review/SKILL.md",
        ] {
            assert!(
                paths.iter().any(|path| path == wanted),
                "{wanted}: {paths:?}"
            );
        }
        assert_eq!(rig.tar(), tar, "the same folder gives the same bytes");
        let modes: Vec<(String, u32)> = tar::Archive::new(tar.as_slice())
            .entries()
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    String::from_utf8(entry.path_bytes().into_owned()).unwrap(),
                    entry.header().mode().unwrap(),
                )
            })
            .filter(|(path, _)| path.contains("weekly-deps/"))
            .collect();
        assert_eq!(
            modes,
            [
                ("foundry/skills/weekly-deps/SKILL.md".to_owned(), 0o644),
                ("foundry/skills/weekly-deps/references".to_owned(), 0o755),
                (
                    "foundry/skills/weekly-deps/references/notes.md".to_owned(),
                    0o644
                ),
                ("foundry/skills/weekly-deps/scripts".to_owned(), 0o755),
                (
                    "foundry/skills/weekly-deps/scripts/run.sh".to_owned(),
                    0o755
                ),
            ]
        );
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_an_error() {
        let rig = Rig::new();
        assert!(tar_folder(&rig.root.path().join("absent")).is_err());
    }

    #[test]
    fn the_exec_runs_the_script_with_the_folder_and_the_key_and_the_tar_on_stdin_within_the_cli_limit()
     {
        let exec = vims_exec("/workspace/.foundry/s/skills", KEY, b"tar bytes".to_vec());
        assert_eq!(
            exec.argv,
            [
                "bash",
                "-lc",
                SCRIPT,
                "foundry-skills",
                "/workspace/.foundry/s/skills",
                KEY,
                "9"
            ]
        );
        assert_eq!(exec.stdin, b"tar bytes");
        assert_eq!(exec.timeout_seconds, Some(LIMIT.as_secs()));
        assert!(!exec.no_wait);
        assert_eq!(exec.cwd, None);
        assert_eq!(SCRIPT.lines().next(), Some("# foundry:skills"));
    }

    #[test]
    fn a_successful_extract_leaves_plugin_json_through_a_flat_staging_folder_named_by_its_key() {
        let rig = Rig::new();
        let out = rig.run(KEY, &rig.tar());
        assert!(out.status.success(), "{out:?}");
        let plugin = rig.dir().join("foundry/.claude-plugin/plugin.json");
        assert_eq!(fs::read_to_string(plugin).unwrap(), r#"{"name":"foundry"}"#);
        let mut notes = String::new();
        fs::File::open(
            rig.dir()
                .join("foundry/skills/weekly-deps/references/notes.md"),
        )
        .unwrap()
        .read_to_string(&mut notes)
        .unwrap();
        assert_eq!(notes, "the notes");
        let run = rig.dir().join("foundry/skills/weekly-deps/scripts/run.sh");
        assert_ne!(fs::metadata(run).unwrap().permissions().mode() & 0o100, 0);
        let staging = format!("{}.part.{TAG}", rig.dir().display());
        assert!(
            rig.log().contains(&format!("-C {staging}")),
            "{}",
            rig.log()
        );
        assert!(!Path::new(&staging).exists());
        assert_eq!(
            listed(&rig.dir()),
            BTreeSet::from([".claude".to_owned(), "foundry".to_owned()])
        );
        assert_eq!(
            listed(&rig.session()),
            BTreeSet::from(["skills".to_owned()])
        );
    }

    #[test]
    fn the_script_exits_0_and_unpacks_nothing_when_the_folder_is_there() {
        let rig = Rig::new();
        fs::create_dir_all(rig.dir().join("foundry")).unwrap();
        let out = rig.run(KEY, b"not a tar");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(rig.log(), "");
        assert_eq!(listed(&rig.dir()), BTreeSet::from(["foundry".to_owned()]));
    }

    #[test]
    fn the_script_exits_0_and_unpacks_nothing_when_the_folder_is_there_and_it_exited_before_its_stdin_is_written()
     {
        let rig = Rig::new();
        fs::create_dir_all(rig.dir().join("foundry")).unwrap();
        let out = rig.run_after_exit(KEY, b"not a tar");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(rig.log(), "");
        assert_eq!(listed(&rig.dir()), BTreeSet::from(["foundry".to_owned()]));
    }

    #[test]
    fn a_stdin_that_is_no_tar_fails_and_leaves_no_staging_folder() {
        let rig = Rig::new();
        let out = rig.run(KEY, b"not a tar");
        assert!(!out.status.success(), "{out:?}");
        assert!(!rig.dir().exists());
        assert_eq!(listed(&rig.session()), BTreeSet::new());
    }

    #[test]
    fn two_overlapping_execs_publish_one_complete_folder_and_leave_no_staging_folder() {
        let rig = Rig::new();
        let tar = rig.tar();
        let mut one = rig.spawn(KEY, tar.len(), true);
        let mut two = rig.spawn(OTHER_KEY, tar.len(), true);
        let feed = |child: &mut Child| {
            let mut stdin = child.stdin.take().unwrap();
            let tar = tar.clone();
            std::thread::spawn(move || stdin.write_all(&tar).unwrap())
        };
        let (a, b) = (feed(&mut one), feed(&mut two));
        let one = one.wait_with_output().unwrap();
        let two = two.wait_with_output().unwrap();
        a.join().unwrap();
        b.join().unwrap();
        assert!(one.status.success(), "{one:?}");
        assert!(two.status.success(), "{two:?}");
        assert_eq!(rig.log().lines().count(), 2, "both unpacked: {}", rig.log());
        assert_eq!(
            listed(&rig.dir()),
            BTreeSet::from([".claude".to_owned(), "foundry".to_owned()])
        );
        assert_eq!(
            listed(&rig.session()),
            BTreeSet::from(["skills".to_owned()])
        );
        assert!(
            rig.dir()
                .join("foundry/.claude-plugin/plugin.json")
                .is_file()
        );
        for skill in ["weekly-deps", "review"] {
            assert!(
                rig.dir()
                    .join(format!("foundry/skills/{skill}/SKILL.md"))
                    .is_file()
            );
        }
        assert_eq!(
            listed(&rig.dir().join("foundry/skills")),
            BTreeSet::from(["review".to_owned(), "weekly-deps".to_owned()])
        );
    }

    mod stdin_length {
        use std::time::{Duration, Instant};

        use super::*;

        fn run_open(rig: &Rig, len: &str, stdin: &[u8]) -> Output {
            let mut path = vec![rig.root.path().join("bin")];
            path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
            let mut child = Command::new("bash")
                .arg("-c")
                .arg(SCRIPT)
                .arg("foundry-skills")
                .arg(rig.dir())
                .arg(KEY)
                .arg(len)
                .env("PATH", std::env::join_paths(path).unwrap())
                .env("REAL_TAR", real_tar())
                .env("TAR_LOG", rig.root.path().join("tar.log"))
                .env("TAR_BARRIER", "")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut input = child.stdin.take().unwrap();
            input.write_all(stdin).unwrap();
            input.flush().unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while child.try_wait().unwrap().is_none() {
                if Instant::now() > deadline {
                    child.kill().unwrap();
                    let _ = child.wait();
                    panic!("the script did not finish while its standard input stayed open");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let out = child.wait_with_output().unwrap();
            drop(input);
            out
        }

        #[test]
        fn the_exec_passes_the_length_of_its_tar() {
            let tar = b"tar bytes".to_vec();
            let exec = vims_exec("/workspace/.foundry/s/skills", KEY, tar.clone());
            assert_eq!(exec.argv.len(), 7, "{:?}", exec.argv);
            assert_eq!(exec.argv[6], tar.len().to_string());
            assert_eq!(exec.argv[6], exec.stdin.len().to_string());
        }

        #[test]
        fn an_extract_finishes_and_publishes_the_folder_while_standard_input_stays_open() {
            let rig = Rig::new();
            let tar = rig.tar();
            let out = run_open(&rig, &tar.len().to_string(), &tar);
            assert!(out.status.success(), "{out:?}");
            assert_eq!(
                fs::read_to_string(rig.dir().join("foundry/.claude-plugin/plugin.json")).unwrap(),
                r#"{"name":"foundry"}"#
            );
            assert_eq!(
                listed(&rig.dir()),
                BTreeSet::from([".claude".to_owned(), "foundry".to_owned()])
            );
            assert_eq!(
                listed(&rig.session()),
                BTreeSet::from(["skills".to_owned()])
            );
        }

        #[test]
        fn a_tar_that_falls_short_of_its_length_is_refused_and_publishes_nothing() {
            let rig = Rig::new();
            let tar = rig.tar();
            let out = rig.run_with_length(KEY, &(tar.len() + 10).to_string(), &tar);
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            assert!(
                String::from_utf8_lossy(&out.stdout).contains(&format!(
                    "standard input ended after {} of {} bytes",
                    tar.len(),
                    tar.len() + 10
                )),
                "{out:?}"
            );
            assert_eq!(rig.log(), "");
            assert!(!rig.dir().exists());
            assert_eq!(listed(&rig.session()), BTreeSet::new());
            let again = rig.run(KEY, &tar);
            assert!(again.status.success(), "{again:?}");
            assert!(
                rig.dir()
                    .join("foundry/.claude-plugin/plugin.json")
                    .is_file()
            );
        }

        #[test]
        fn a_length_that_is_not_a_number_is_refused_and_publishes_nothing() {
            let rig = Rig::new();
            let tar = rig.tar();
            let out = rig.run_with_length(KEY, "12x", &tar);
            assert_eq!(out.status.code(), Some(2), "{out:?}");
            assert_eq!(rig.log(), "");
            assert!(!rig.session().exists());
        }
    }
}

#[cfg(test)]
mod deliver_cache {
    use std::fs;

    use super::fixture;

    #[test]
    fn deliver_cache_reuses_verified_bundle_and_catches_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let made = fixture::bundle("alpha", "body text", &[("references/a.md", "ref a")]);
        let skill = fixture::hold(&data, &made);
        let settings = fixture::settings(&[(&skill, 1)]);

        let out1 = dir.path().join("s1");
        let d1 = super::deliver_now(&data, &out1, &settings, None)
            .unwrap()
            .unwrap();
        assert_eq!(d1.skills.len(), 1);
        assert_eq!(
            fs::read_to_string(out1.join("foundry/skills/alpha/references/a.md")).unwrap(),
            "ref a"
        );

        let out2 = dir.path().join("s2");
        let d2 = super::deliver_now(&data, &out2, &settings, None)
            .unwrap()
            .unwrap();
        assert_eq!(d2.skills, d1.skills);
        assert_eq!(
            fs::read_to_string(out2.join("foundry/skills/alpha/references/a.md")).unwrap(),
            "ref a"
        );

        let bundle_path = crate::skills::bundle::path(&data, &skill.digest);
        let tampered = fixture::bundle("alpha", "tampered", &[("references/a.md", "bad")]);
        fs::write(&bundle_path, &tampered.tar).unwrap();
        let out3 = dir.path().join("s3");
        let d3 = super::deliver_now(&data, &out3, &settings, None)
            .unwrap()
            .unwrap();
        assert!(d3.skills.is_empty());
    }
}

#[cfg(test)]
mod bundle_cache_bytes {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use super::{
        BUNDLE_CACHE_BYTES, BUNDLE_CACHE_CAP, FileStamp, VerifiedEntry, bundle_cache,
        cached_entries, remember_entries,
    };

    static SERIAL: Mutex<()> = Mutex::new(());

    fn stamp() -> FileStamp {
        FileStamp::of(&std::fs::metadata(std::env::current_exe().unwrap()).unwrap())
    }

    fn entries(len: usize) -> Arc<Vec<VerifiedEntry>> {
        Arc::new(vec![VerifiedEntry {
            path: "SKILL.md".into(),
            mode: 0o644,
            data: vec![0; len],
        }])
    }

    fn held() -> usize {
        bundle_cache()
            .lock()
            .unwrap()
            .iter()
            .map(|held| held.bytes)
            .sum()
    }

    #[test]
    fn the_bundle_cache_holds_at_most_its_byte_cap_and_drops_the_least_recently_used_first() {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        bundle_cache().lock().unwrap().clear();
        let third = BUNDLE_CACHE_BYTES / 3 - 1024;
        for n in 0..3 {
            remember_entries(
                PathBuf::from(format!("/b/{n}")),
                format!("d{n}"),
                stamp(),
                entries(third),
            );
            assert!(held() <= BUNDLE_CACHE_BYTES);
        }
        assert!(cached_entries(&PathBuf::from("/b/0"), "d0", stamp()).is_some());
        remember_entries(PathBuf::from("/b/3"), "d3".into(), stamp(), entries(third));
        assert!(held() <= BUNDLE_CACHE_BYTES);
        assert!(cached_entries(&PathBuf::from("/b/0"), "d0", stamp()).is_some());
        assert!(cached_entries(&PathBuf::from("/b/1"), "d1", stamp()).is_none());
        assert!(cached_entries(&PathBuf::from("/b/2"), "d2", stamp()).is_some());
        assert!(cached_entries(&PathBuf::from("/b/3"), "d3", stamp()).is_some());
    }

    #[test]
    fn a_bundle_larger_than_the_cap_is_not_cached_and_keeps_existing_entries() {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        bundle_cache().lock().unwrap().clear();
        remember_entries(
            PathBuf::from("/small"),
            "small".into(),
            stamp(),
            entries(64),
        );
        remember_entries(
            PathBuf::from("/big"),
            "big".into(),
            stamp(),
            entries(BUNDLE_CACHE_BYTES + 1),
        );
        assert!(cached_entries(&PathBuf::from("/big"), "big", stamp()).is_none());
        assert!(cached_entries(&PathBuf::from("/small"), "small", stamp()).is_some());
    }

    #[test]
    fn the_bundle_cache_also_caps_its_entry_count_for_empty_bundles() {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        bundle_cache().lock().unwrap().clear();
        for n in 0..BUNDLE_CACHE_CAP + 5 {
            remember_entries(
                PathBuf::from(format!("/empty/{n}")),
                format!("e{n}"),
                stamp(),
                Arc::new(Vec::new()),
            );
        }
        assert_eq!(bundle_cache().lock().unwrap().len(), BUNDLE_CACHE_CAP);
        assert!(cached_entries(&PathBuf::from("/empty/0"), "e0", stamp()).is_none());
        let last = BUNDLE_CACHE_CAP + 4;
        assert!(
            cached_entries(
                &PathBuf::from(format!("/empty/{last}")),
                &format!("e{last}"),
                stamp()
            )
            .is_some()
        );
    }
}

#[cfg(test)]
mod hub_tar {
    use std::collections::BTreeSet;
    use std::fs::{self, File};
    use std::io::Write as _;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use foundry_proto::ids::{LessonId, SessionId};
    use foundry_proto::settings::{Lesson, SharedSettings};

    use super::{HubRefusal, HubTar, SCRIPT, TAR_MAX_BYTES};
    use crate::lessons::{lessons_prompt, vims_tar as hub_tar};
    use crate::skills::hub::{self, FACTORY_BUILD, Listing};

    const MIB: u64 = 1024 * 1024;

    struct Rig {
        root: tempfile::TempDir,
    }

    impl Rig {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            fs::create_dir_all(root.path().join("src")).unwrap();
            fs::create_dir_all(root.path().join("skills")).unwrap();
            let root = Self { root };
            root.skill(FACTORY_BUILD, &[]);
            root
        }

        fn base(&self) -> PathBuf {
            self.root.path().canonicalize().unwrap()
        }

        fn source(&self, name: &str) -> PathBuf {
            self.base().join("src").join(name)
        }

        fn skill(&self, name: &str, files: &[(&str, &[u8])]) {
            let source = self.source(name);
            fs::create_dir_all(&source).unwrap();
            fs::write(
                source.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: d\n---\n"),
            )
            .unwrap();
            for (path, data) in files {
                let file = source.join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, data).unwrap();
            }
            let link = self.base().join("skills").join(name);
            if fs::symlink_metadata(&link).is_err() {
                symlink(&source, link).unwrap();
            }
        }

        fn sparse(&self, name: &str, path: &str, len: u64) {
            let file = self.source(name).join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            File::create(file).unwrap().set_len(len).unwrap();
        }

        fn listing(&self) -> Listing {
            hub::list(&self.base().join("skills")).unwrap()
        }

        fn tar(&self) -> Result<HubTar, HubRefusal> {
            hub_tar(
                &self.listing(),
                &SharedSettings::default(),
                "/ws/.foundry/s",
            )
        }
    }

    fn lesson(skill: &str, text: &str) -> Lesson {
        Lesson {
            id: LessonId([1; 16]),
            skill: skill.to_owned(),
            text: text.to_owned(),
            session: SessionId::random(),
            project: None,
            at: 1,
            exported: false,
        }
    }

    fn extract(tar: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hub.tar");
        fs::write(&file, tar).unwrap();
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let status = Command::new("tar")
            .arg("-x")
            .arg("-f")
            .arg(&file)
            .arg("-C")
            .arg(&out)
            .status()
            .unwrap();
        assert!(status.success());
        (dir, out)
    }

    fn listed(tar: &[u8]) -> BTreeSet<String> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hub.tar");
        fs::write(&file, tar).unwrap();
        let out = Command::new("tar")
            .arg("-t")
            .arg("-f")
            .arg(&file)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(|line| line.trim_end_matches('/').to_owned())
            .collect()
    }

    fn tree(root: &Path) -> BTreeSet<String> {
        fn walk(dir: &Path, root: &Path, out: &mut BTreeSet<String>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                out.insert(
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
                if path.is_dir() {
                    walk(&path, root, out);
                }
            }
        }
        let mut out = BTreeSet::new();
        walk(root, root, &mut out);
        out
    }

    #[test]
    fn the_tar_holds_each_hub_skill_with_nested_files_and_the_exec_bit_and_a_real_tar_extracts_every_entry()
     {
        let rig = Rig::new();
        rig.skill(
            "alpha",
            &[("scripts/deep/run.sh", b"#!/bin/sh\n"), ("notes.md", b"n")],
        );
        let run = rig.source("alpha").join("scripts/deep/run.sh");
        fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
        let built = rig.tar().unwrap();
        assert_eq!(built.skills, ["alpha", "factory-build"]);
        assert!(built.left_out.is_empty(), "{:?}", built.left_out);
        let (_keep, out) = extract(&built.tar);
        assert_eq!(
            fs::read(out.join(".claude/skills/alpha/notes.md")).unwrap(),
            b"n"
        );
        assert!(out.join(".claude/skills/factory-build/SKILL.md").is_file());
        let mode = |path: &str| fs::metadata(out.join(path)).unwrap().permissions().mode() & 0o111;
        assert_ne!(mode(".claude/skills/alpha/scripts/deep/run.sh"), 0);
        assert_eq!(mode(".claude/skills/alpha/notes.md"), 0);
        assert_eq!(listed(&built.tar), tree(&out));
    }

    #[test]
    fn lessons_start_from_the_source_file_or_a_stub_and_add_held_lessons_and_the_prompt_is_in_the_tar()
     {
        let rig = Rig::new();
        rig.skill(
            "alpha",
            &[(
                "references/field-lessons.md",
                b"# alpha field lessons\n\n- old lesson\n",
            )],
        );
        let mut settings = SharedSettings::default();
        let held = lesson("alpha", "- new lesson");
        settings.lessons.insert(held.id, held);
        let built = hub_tar(&rig.listing(), &settings, "/ws/.foundry/s").unwrap();
        let (_keep, out) = extract(&built.tar);
        let expected = "# alpha field lessons\n\n- old lesson\n\n- new lesson\n";
        for folder in ["lessons", "lessons-delivered"] {
            assert_eq!(
                fs::read_to_string(out.join(format!("{folder}/alpha.md"))).unwrap(),
                expected
            );
            assert_eq!(
                fs::read_to_string(out.join(format!("{folder}/factory-build.md"))).unwrap(),
                "# factory-build field lessons\n"
            );
        }
        assert_eq!(
            fs::read_to_string(out.join("lessons-prompt.md")).unwrap(),
            lessons_prompt(Path::new("/ws/.foundry/s"))
        );
    }

    #[test]
    fn git_and_node_modules_at_any_depth_and_the_skills_own_lessons_file_are_left_out_silently() {
        let rig = Rig::new();
        rig.skill(
            "alpha",
            &[
                (".git/config", b"x"),
                ("node_modules/a/index.js", b"x"),
                ("sub/node_modules/b.js", b"x"),
                ("sub/.git/HEAD", b"x"),
                ("sub/__pycache__/c.pyc", b"x"),
                (".DS_Store", b"x"),
                ("sub/keep.txt", b"keep"),
                ("references/field-lessons.md", b"# own\n"),
                ("references/other.md", b"other"),
            ],
        );
        let built = rig.tar().unwrap();
        assert!(built.left_out.is_empty(), "{:?}", built.left_out);
        let (_keep, out) = extract(&built.tar);
        let held = tree(&out.join(".claude/skills/alpha"));
        assert_eq!(
            held,
            BTreeSet::from(
                [
                    "SKILL.md",
                    "sub",
                    "sub/keep.txt",
                    "references",
                    "references/other.md"
                ]
                .map(str::to_owned)
            )
        );
        assert_eq!(
            fs::read_to_string(out.join("lessons/alpha.md")).unwrap(),
            "# own\n"
        );
        assert_eq!(
            fs::read(rig.source("alpha").join("references/field-lessons.md")).unwrap(),
            b"# own\n"
        );
    }

    #[test]
    fn a_skill_over_ten_mib_is_left_out_by_name_with_no_lessons_files() {
        let rig = Rig::new();
        rig.skill("big", &[]);
        rig.sparse("big", "blob.bin", 10 * MIB + 1);
        rig.skill("small", &[]);
        let built = rig.tar().unwrap();
        assert_eq!(built.skills, ["factory-build", "small"]);
        assert_eq!(built.left_out.len(), 1, "{:?}", built.left_out);
        assert!(
            built.left_out[0].contains("the skill big is"),
            "{:?}",
            built.left_out
        );
        assert!(built.left_out[0].contains("over the Vims limit"));
        let names = listed(&built.tar);
        assert!(!names.iter().any(|name| name.contains("big")), "{names:?}");
    }

    #[test]
    fn a_skill_over_two_thousand_files_is_left_out_by_name() {
        let rig = Rig::new();
        rig.skill("many", &[]);
        for n in 0..2000 {
            fs::write(rig.source("many").join(format!("f{n}")), b"x").unwrap();
        }
        let built = rig.tar().unwrap();
        assert_eq!(built.skills, ["factory-build"]);
        assert!(
            built.left_out[0].contains("the skill many is"),
            "{:?}",
            built.left_out
        );
        assert!(
            built.left_out[0].contains("2001 files"),
            "{:?}",
            built.left_out
        );
    }

    #[test]
    fn past_twenty_five_mb_the_largest_other_skills_go_first_until_the_tar_fits() {
        let rig = Rig::new();
        for (name, mib) in [("a", 9), ("b", 8), ("c", 7), ("d", 1)] {
            rig.skill(name, &[]);
            rig.sparse(name, "blob.bin", mib * MIB);
        }
        let built = rig.tar().unwrap();
        assert_eq!(built.skills, ["b", "c", "d", "factory-build"]);
        assert!(built.tar.len() <= TAR_MAX_BYTES);
        assert_eq!(built.left_out.len(), 1, "{:?}", built.left_out);
        assert!(built.left_out[0].contains('a'));
        assert_eq!(
            built.left_out[0],
            "the skill a (9.4 MB) is left out: the tar passed 25 MB"
        );
        let names = listed(&built.tar);
        assert!(!names.contains("lessons/a.md"));
        assert!(names.contains("lessons/b.md"));
    }

    #[test]
    fn content_just_under_twenty_five_mb_whose_tar_passes_it_leaves_the_largest_other_skill_out() {
        let rig = Rig::new();
        for name in ["a", "b", "c"] {
            rig.skill(name, &[]);
        }
        rig.sparse("a", "blob.bin", 9 * MIB);
        rig.sparse("b", "blob.bin", 9 * MIB);
        let manuals: u64 = [FACTORY_BUILD, "a", "b", "c"]
            .iter()
            .map(|name| {
                fs::metadata(rig.source(name).join("SKILL.md"))
                    .unwrap()
                    .len()
            })
            .sum();
        let rest = TAR_MAX_BYTES as u64 - 18 * MIB - manuals;
        rig.sparse("c", "blob.bin", rest);
        assert!(rest < 9 * MIB);
        let built = rig.tar().unwrap();
        assert_eq!(built.skills, ["b", "c", "factory-build"]);
        assert!(built.tar.len() <= TAR_MAX_BYTES);
        assert_eq!(
            built.left_out,
            ["the skill a (9.4 MB) is left out: the tar passed 25 MB"]
        );
    }

    #[test]
    fn a_link_into_another_hub_skill_is_followed() {
        let rig = Rig::new();
        rig.skill("alpha", &[]);
        rig.skill("beta", &[("shared.md", b"shared")]);
        symlink(rig.source("beta"), rig.source("alpha").join("beta-dir")).unwrap();
        symlink(
            rig.source("beta").join("shared.md"),
            rig.source("alpha").join("shared-link.md"),
        )
        .unwrap();
        let built = rig.tar().unwrap();
        assert!(built.left_out.is_empty(), "{:?}", built.left_out);
        let (_keep, out) = extract(&built.tar);
        assert_eq!(
            fs::read(out.join(".claude/skills/alpha/beta-dir/shared.md")).unwrap(),
            b"shared"
        );
        assert_eq!(
            fs::read(out.join(".claude/skills/alpha/shared-link.md")).unwrap(),
            b"shared"
        );
    }

    #[test]
    fn a_link_into_another_skills_git_folder_is_left_out_silently() {
        let rig = Rig::new();
        rig.skill("alpha", &[]);
        rig.skill("beta", &[]);
        fs::create_dir_all(rig.source("beta").join(".git")).unwrap();
        fs::write(rig.source("beta").join(".git/config"), b"token").unwrap();
        symlink(
            rig.source("beta").join(".git/config"),
            rig.source("alpha").join("config-link"),
        )
        .unwrap();
        symlink(
            rig.source("beta").join(".git"),
            rig.source("alpha").join("git-link"),
        )
        .unwrap();
        let built = rig.tar().unwrap();
        let (_keep, out) = extract(&built.tar);
        assert_eq!(
            tree(&out.join(".claude/skills/alpha")),
            BTreeSet::from(["SKILL.md"].map(str::to_owned))
        );
        assert!(
            built.left_out.iter().all(|line| !line.contains("alpha/")),
            "{:?}",
            built.left_out
        );
        let names = listed(&built.tar);
        assert!(
            names.iter().all(|name| !name.contains("config")),
            "{names:?}"
        );
    }

    #[test]
    fn a_link_outside_every_source_a_dangling_link_and_a_cycle_are_left_out_and_logged() {
        let rig = Rig::new();
        rig.skill("alpha", &[("sub/keep.txt", b"k")]);
        fs::create_dir_all(rig.base().join("elsewhere")).unwrap();
        fs::write(rig.base().join("elsewhere/secret"), b"s").unwrap();
        symlink(
            rig.base().join("elsewhere"),
            rig.source("alpha").join("out"),
        )
        .unwrap();
        symlink(
            rig.base().join("nothing"),
            rig.source("alpha").join("dangling"),
        )
        .unwrap();
        symlink(rig.source("alpha"), rig.source("alpha").join("sub/loop")).unwrap();
        symlink(rig.source("alpha"), rig.source("alpha").join("self")).unwrap();
        let built = rig.tar().unwrap();
        let (_keep, out) = extract(&built.tar);
        assert_eq!(
            tree(&out.join(".claude/skills/alpha")),
            BTreeSet::from(["SKILL.md", "sub", "sub/keep.txt"].map(str::to_owned))
        );
        for name in [
            "alpha/out",
            "alpha/dangling",
            "alpha/sub/loop",
            "alpha/self",
        ] {
            assert!(
                built.left_out.iter().any(|line| line.contains(name)),
                "{name}: {:?}",
                built.left_out
            );
        }
    }

    #[test]
    fn a_listing_without_factory_build_is_refused() {
        let rig = Rig::new();
        rig.skill("alpha", &[]);
        let mut listing = rig.listing();
        listing
            .skills
            .retain(|found| found.skill.name != FACTORY_BUILD);
        let refused = hub_tar(&listing, &SharedSettings::default(), "/ws").unwrap_err();
        assert_eq!(refused, HubRefusal::NoFactoryBuild);
        assert_eq!(
            refused.says(),
            format!(
                "{}{} (this machine's skills hub has no factory-build)",
                super::HUB_NOT_REACHED,
                factory_build_install::HINT
            )
        );
    }

    #[test]
    fn a_factory_build_whose_skill_file_links_outside_the_hub_is_refused() {
        let rig = Rig::new();
        let outside = rig.base().join("elsewhere");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("SKILL.md"), b"---\nname: factory-build\n---\n").unwrap();
        let skill_file = rig.source(FACTORY_BUILD).join("SKILL.md");
        fs::remove_file(&skill_file).unwrap();
        symlink(outside.join("SKILL.md"), &skill_file).unwrap();
        let refused = rig.tar().expect_err("refused");
        assert_eq!(refused, HubRefusal::FactoryBuildOutside);
        assert_eq!(
            refused.says(),
            format!(
                "{}{} (factory-build/SKILL.md links outside the skills hub)",
                super::HUB_NOT_REACHED,
                factory_build_install::HINT
            )
        );
    }

    #[test]
    fn a_factory_build_file_that_cannot_be_read_refuses_the_tar() {
        let rig = Rig::new();
        rig.skill(FACTORY_BUILD, &[("helper.txt", b"h")]);
        let helper = rig.source(FACTORY_BUILD).join("helper.txt");
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&helper).is_ok() {
            return;
        }
        let refused = rig.tar().expect_err("refused");
        assert_eq!(
            refused.says(),
            format!(
                "{}{} (factory-build/helper.txt could not be read)",
                super::HUB_NOT_REACHED,
                factory_build_install::HINT
            )
        );
    }

    #[test]
    fn a_refusal_for_an_unreadable_factory_build_file_carries_the_lines_collected_so_far() {
        let rig = Rig::new();
        rig.skill(FACTORY_BUILD, &[("helper.txt", b"h")]);
        rig.skill("alpha", &[]);
        symlink(
            rig.base().join("nothing"),
            rig.source("alpha").join("dangling"),
        )
        .unwrap();
        let helper = rig.source(FACTORY_BUILD).join("helper.txt");
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&helper).is_ok() {
            return;
        }
        let refused = rig.tar().expect_err("refused");
        let lines = refused.left_out();
        assert!(
            lines.iter().any(|line| line.contains("helper.txt")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|line| line.contains("alpha/dangling")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_factory_build_skill_file_that_cannot_be_read_refuses_the_tar() {
        let rig = Rig::new();
        let skill_file = rig.source(FACTORY_BUILD).join("SKILL.md");
        fs::set_permissions(&skill_file, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&skill_file).is_ok() {
            return;
        }
        let refused = rig.tar().expect_err("refused");
        assert_eq!(
            refused.says(),
            format!(
                "{}{} (factory-build/SKILL.md could not be read)",
                super::HUB_NOT_REACHED,
                factory_build_install::HINT
            )
        );
    }

    #[test]
    fn a_factory_build_over_ten_mib_is_refused_with_its_size_and_file_count() {
        let rig = Rig::new();
        rig.sparse(FACTORY_BUILD, "blob.bin", 10 * MIB + 1);
        let refused = rig.tar().unwrap_err();
        assert_eq!(
            refused,
            HubRefusal::TooLarge {
                bytes: 10 * MIB
                    + 1
                    + fs::metadata(rig.source(FACTORY_BUILD).join("SKILL.md"))
                        .unwrap()
                        .len(),
                files: 2
            }
        );
        let says = refused.says();
        assert!(
            says.starts_with("factory-build is 10.0 MiB and 2 files"),
            "{says}"
        );
        assert!(says.ends_with("over the Vims limit"), "{says}");
        assert!(!says.contains(factory_build_install::HINT), "{says}");
    }

    mod factory_build_install {
        pub(super) const HINT: &str = "; if the placing machine's hub has no factory-build, run this there as the user foundryd runs as: git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh";

        #[test]
        fn the_bare_reason_names_the_hub_and_ends_with_the_command_to_run_on_the_placing_machine() {
            assert_eq!(
                format!(
                    "{}{}",
                    super::super::HUB_NOT_REACHED,
                    super::super::INSTALL_THERE
                ),
                format!(
                    "the skills hub did not reach the Vims workspace; if the placing machine's hub has no factory-build, run this there as the user foundryd runs as: {}",
                    crate::skills::hub::FACTORY_BUILD_INSTALL
                )
            );
            assert_eq!(super::super::INSTALL_THERE, HINT);
        }

        #[test]
        fn the_bare_reason_fits_under_the_cap_on_a_run_reason() {
            let bare = format!(
                "{}{}",
                super::super::HUB_NOT_REACHED,
                super::super::INSTALL_THERE
            );
            assert!(
                bare.chars().count() <= crate::factory::ledger::list::REASON_MAX_CHARS,
                "{} characters: {bare}",
                bare.chars().count()
            );
        }

        #[test]
        fn a_reason_with_a_detail_gives_the_detail_after_the_command_in_brackets() {
            assert_eq!(
                super::super::hub_not_reached_because("this machine has no skills hub"),
                format!(
                    "the skills hub did not reach the Vims workspace{HINT} (this machine has no skills hub)"
                )
            );
        }

        #[test]
        fn the_macros_the_box_scripts_echo_say_the_bare_reason() {
            assert_eq!(
                concat!(
                    crate::skills::hub_not_reached!(),
                    crate::skills::deliver::install_there!()
                ),
                format!(
                    "{}{}",
                    super::super::HUB_NOT_REACHED,
                    super::super::INSTALL_THERE
                )
            );
        }
    }

    fn run_script(dir: &Path, stdin: &[u8]) -> std::process::Output {
        let mut child = Command::new("bash")
            .arg("-c")
            .arg(SCRIPT)
            .arg("foundry-skills")
            .arg(dir)
            .arg("hub-key")
            .arg(stdin.len().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(stdin).unwrap();
        drop(input);
        child.wait_with_output().unwrap()
    }

    #[test]
    fn the_script_exits_clean_when_the_folder_already_holds_foundry_or_claude() {
        let rig = Rig::new();
        let built = rig.tar().unwrap();
        for held in ["foundry", ".claude"] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path().join("s");
            fs::create_dir_all(dir.join(held)).unwrap();
            let sentinel = root.path().join("s.part.hub-key");
            fs::create_dir_all(&sentinel).unwrap();
            let out = run_script(&dir, &built.tar);
            assert!(out.status.success(), "{held}: {out:?}");
            assert!(sentinel.is_dir(), "{held}: the script cleaned up a folder");
            let mut children: Vec<String> = fs::read_dir(&dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            children.sort();
            assert_eq!(children, [held], "{held}");
            assert_eq!(fs::read_dir(dir.join(held)).unwrap().count(), 0, "{held}");
        }
    }

    #[test]
    fn the_script_delivers_the_hub_tar_into_an_empty_folder_and_ends_with_factory_build_in_place() {
        let rig = Rig::new();
        let built = rig.tar().unwrap();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("s");
        let out = run_script(&dir, &built.tar);
        assert!(out.status.success(), "{out:?}");
        assert!(dir.join(".claude/skills/factory-build/SKILL.md").is_file());
        assert!(dir.join("lessons/factory-build.md").is_file());
    }
}
