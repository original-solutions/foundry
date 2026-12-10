use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use foundry_proto::ids::SessionId;
use foundry_proto::settings::{SharedSettings, Skill, skill_name_ok};
use tokio::time::Instant;

use crate::factory::vims::{Exec, LIMIT};
use crate::file_stamp::FileStamp;
use crate::skills::bundle;
use crate::skills::fetch::Fetcher;

pub const WAIT: Duration = Duration::from_secs(30);
pub const PLUGIN: &str = "foundry";

pub const SCRIPT: &str = concat!(
    "# foundry:skills\n",
    crate::factory::vims::stdin_take!(),
    r#"dir=$1; tag=$(printf %s "$2" | tr / -); len=$3
umask 077
[ -d "$dir/foundry" ] && exit 0
digits "$len" "the length of standard input"
p="$dir.part.$tag"
rm -rf "$p" "$p.tar"
mkdir -p "$p" || exit 1
take "$len" "$p.tar" || { rm -rf "$p" "$p.tar"; exit 1; }
tar -x -f "$p.tar" -C "$p" && mv "$p" "$dir"
rm -rf "$p" "$p.tar" "$dir/${p##*/}"
[ -d "$dir/foundry" ]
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

#[cfg(target_os = "macos")]
// SAFETY: macOS libSystem provides `clonefile(2)` with this exact C signature.
unsafe extern "C" {
    fn clonefile(
        src: *const std::ffi::c_char,
        dst: *const std::ffi::c_char,
        flags: u32,
    ) -> std::ffi::c_int;
}

#[cfg(target_os = "macos")]
fn clone_tree(src: &Path, dst: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;

    let src_c = CString::new(src.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path holds NUL"))?;
    let dst_c = CString::new(dst.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path holds NUL"))?;
    // SAFETY: `src_c` and `dst_c` are valid NUL-terminated C strings alive for the call.
    let rc = unsafe { clonefile(src_c.as_ptr(), dst_c.as_ptr(), 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
fn clone_tree(_src: &Path, _dst: &Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

pub type PrepareFn = fn(&Path, &[(String, String)], &SharedSettings) -> io::Result<bool>;

pub type HeldFn = fn(&SharedSettings) -> Vec<(&str, Vec<&str>)>;

#[derive(Clone, Copy)]
pub struct Prepare {
    pub run: PrepareFn,
    pub held: HeldFn,
}

struct Template {
    skills: Vec<(String, String)>,
    stamps: Vec<(PathBuf, FileStamp)>,
}

#[derive(Default)]
struct PreparedCache {
    templates: BTreeMap<(PathBuf, String), Template>,
    no_clone: BTreeSet<PathBuf>,
}

fn prepared_cache() -> &'static Mutex<PreparedCache> {
    static CACHE: OnceLock<Mutex<PreparedCache>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

fn prepared_key(
    data_dir: &Path,
    skills: &[Skill],
    settings: &SharedSettings,
    prepare: Prepare,
) -> Option<String> {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    ctx.update(concat!("prepared-v2 ", env!("CARGO_PKG_VERSION"), "\0").as_bytes());
    let mut sorted_skills: Vec<&Skill> = skills.iter().collect();
    sorted_skills.sort_by(|a, b| a.name.cmp(&b.name));
    for skill in sorted_skills {
        if !bundle::is_digest(&skill.digest) || !skill_name_ok(&skill.name) {
            continue;
        }
        let path = bundle::path(data_dir, &skill.digest);
        let meta = fs::metadata(&path).ok()?;
        if !meta.is_file() {
            return None;
        }
        ctx.update(skill.name.as_bytes());
        ctx.update(b"\0");
        ctx.update(skill.digest.as_bytes());
        ctx.update(b"\0");
        ctx.update(&FileStamp::of(&meta).bytes());
    }
    ctx.update(b"\x01lessons\0");
    for (skill, lessons) in (prepare.held)(settings) {
        ctx.update(skill.as_bytes());
        ctx.update(b"\0");
        ctx.update(&(lessons.len() as u64).to_le_bytes());
        for text in lessons {
            ctx.update(&(text.len() as u64).to_le_bytes());
            ctx.update(text.as_bytes());
        }
    }
    let digest = ctx.finish();
    let mut hex = String::with_capacity(64);
    for b in digest.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Some(hex)
}

fn tree_stamps(root: &Path) -> io::Result<Vec<(PathBuf, FileStamp)>> {
    let mut stamps = Vec::new();
    let mut dirs = vec![PathBuf::new()];
    while let Some(rel) = dirs.pop() {
        let dir = root.join(&rel);
        stamps.push((rel.clone(), FileStamp::of(&fs::symlink_metadata(&dir)?)));
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = rel.join(entry.file_name());
            let meta = entry.metadata()?;
            if meta.is_dir() {
                dirs.push(path);
            } else {
                stamps.push((path, FileStamp::of(&meta)));
            }
        }
    }
    stamps.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(stamps)
}

fn build_template(
    data_dir: &Path,
    cache_root: &Path,
    template: &Path,
    skills: &[Skill],
    settings: &SharedSettings,
    prepare: Prepare,
) -> io::Result<Option<Template>> {
    let (opened, missing) = open(data_dir, skills.to_vec());
    if !missing.is_empty() {
        return Ok(None);
    }
    make_dir(cache_root)?;
    let tmp = cache_root.join(format!(".tmp-{}", uuid::Uuid::new_v4()));
    let built = (|| -> io::Result<Option<Template>> {
        let delivery = unpack(&tmp, opened)?;
        if !(prepare.run)(&tmp, &delivery.skills, settings)? {
            return Ok(None);
        }
        match fs::remove_dir_all(template) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        fs::rename(&tmp, template)?;
        Ok(Some(Template {
            skills: delivery.skills,
            stamps: tree_stamps(template)?,
        }))
    })();
    if !matches!(built, Ok(Some(_))) {
        let _ = fs::remove_dir_all(&tmp);
    }
    built
}

fn try_clone_prepared(
    data_dir: &Path,
    into: &Path,
    skills: &[Skill],
    settings: &SharedSettings,
    prepare: Prepare,
) -> Option<Delivery> {
    if !cfg!(target_os = "macos") || fs::symlink_metadata(into).is_ok() {
        return None;
    }
    let mut cache = prepared_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if cache.no_clone.contains(data_dir) {
        return None;
    }
    let key = prepared_key(data_dir, skills, settings, prepare)?;
    let cache_root = data_dir.join("skills-cache");
    let template = cache_root.join(&key);
    let id = (data_dir.to_path_buf(), key.clone());
    let unchanged = |cache: &PreparedCache| {
        cache
            .templates
            .get(&id)
            .is_some_and(|known| tree_stamps(&template).is_ok_and(|now| now == known.stamps))
    };
    if !unchanged(&cache) {
        cache.templates.remove(&id);
        match build_template(data_dir, &cache_root, &template, skills, settings, prepare) {
            Ok(Some(built)) => {
                cache.templates.insert(id.clone(), built);
            }
            Ok(None) => return None,
            Err(e) => {
                tracing::warn!("skills: cannot prepare {}: {e}", template.display());
                return None;
            }
        }
        cache
            .templates
            .retain(|(dir, held), _| dir != data_dir || *held == key);
        if let Ok(entries) = fs::read_dir(&cache_root) {
            for entry in entries.flatten() {
                if entry.file_name() != key.as_str() {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
    }
    let cloned = into
        .parent()
        .map_or(Ok(()), make_dir)
        .and_then(|()| clone_tree(&template, into));
    if let Err(e) = cloned {
        tracing::warn!("skills: cannot clone {}: {e}", template.display());
        if fs::symlink_metadata(into).is_ok_and(|meta| meta.is_dir()) {
            let _ = fs::remove_dir_all(into);
        }
        cache.no_clone.insert(data_dir.to_path_buf());
        return None;
    }
    if !unchanged(&cache) {
        let _ = fs::remove_dir_all(into);
        cache.templates.remove(&id);
        return None;
    }
    let skills = cache.templates.get(&id)?.skills.clone();
    let folder = fs::canonicalize(into).ok()?;
    Some(Delivery { folder, skills })
}

pub async fn deliver_prepared(
    data_dir: &Path,
    into: &Path,
    settings: Arc<SharedSettings>,
    fetcher: Option<Arc<Fetcher>>,
    wait: Option<Duration>,
    prepare: Prepare,
) -> io::Result<Option<Delivery>> {
    let skills = live(&settings);
    if skills.is_empty() {
        return Ok(None);
    }
    {
        let data = data_dir.to_path_buf();
        let target = into.to_path_buf();
        let held = Arc::clone(&settings);
        let live_skills = skills.clone();
        if let Some(delivery) =
            pool(move || try_clone_prepared(&data, &target, &live_skills, &held, prepare)).await?
        {
            return Ok(Some(delivery));
        }
    }
    let delivery = match wait {
        Some(wait) => deliver(data_dir, into, &settings, fetcher.as_deref(), wait).await?,
        None => {
            let data = data_dir.to_path_buf();
            let target = into.to_path_buf();
            let held = Arc::clone(&settings);
            pool(move || deliver_now(&data, &target, &held, fetcher.as_deref())).await??
        }
    };
    let Some(mut delivery) = delivery else {
        return Ok(None);
    };
    let folder = delivery.folder.clone();
    let delivered_skills = delivery.skills.clone();
    let held = settings;
    delivery.folder = pool(move || {
        let canonical = fs::canonicalize(folder)?;
        (prepare.run)(&canonical, &delivered_skills, &held)?;
        Ok::<_, io::Error>(canonical)
    })
    .await??;
    Ok(Some(delivery))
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
    Exec {
        cwd: None,
        timeout_seconds: Some(LIMIT.as_secs()),
        no_wait: true,
        argv: vec![
            "bash".to_owned(),
            "-lc".to_owned(),
            SCRIPT.to_owned(),
            "foundry-skills".to_owned(),
            dir.to_owned(),
            key.to_owned(),
            tar.len().to_string(),
        ],
        stdin: tar,
    }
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

    use crate::skills::bundle::{self, Bundle};
    use crate::skills::fetch::{Chunk, Chunks};
    use crate::store::Store;
    use crate::sync::lock;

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
    use crate::attention::{Fleet, Kind, Source as _};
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
            assert!(path.starts_with("foundry/") || path == "foundry", "{path}");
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
        assert!(exec.no_wait);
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
        assert_eq!(listed(&rig.dir()), BTreeSet::from(["foundry".to_owned()]));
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
        assert_eq!(listed(&rig.dir()), BTreeSet::from(["foundry".to_owned()]));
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
            assert_eq!(listed(&rig.dir()), BTreeSet::from(["foundry".to_owned()]));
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
mod prepared {
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use foundry_proto::ids::{LessonId, SessionId};
    use foundry_proto::settings::{Lesson, SharedSettings};

    use super::{Delivery, deliver_prepared, fixture};

    struct Rig {
        dir: tempfile::TempDir,
        data: PathBuf,
        settings: SharedSettings,
        digest: String,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let made = fixture::bundle("alpha", "body text", &[("references/a.md", "ref a")]);
        let skill = fixture::hold(&data, &made);
        let settings = fixture::settings(&[(&skill, 1)]);
        Rig {
            dir,
            data,
            settings,
            digest: skill.digest,
        }
    }

    fn with_lesson(settings: &SharedSettings, n: u8, text: &str) -> SharedSettings {
        let mut next = settings.clone();
        let id = LessonId([n; 16]);
        next.lessons.insert(
            id,
            Lesson {
                id,
                skill: "alpha".into(),
                text: text.into(),
                session: SessionId::random(),
                project: None,
                at: 1,
                exported: false,
            },
        );
        next
    }

    async fn deliver(rig: &Rig, into: &Path, settings: &SharedSettings) -> Option<Delivery> {
        deliver_prepared(
            &rig.data,
            into,
            Arc::new(settings.clone()),
            None,
            None,
            crate::lessons::PREPARE,
        )
        .await
        .unwrap()
    }

    fn templates(rig: &Rig) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(rig.data.join("skills-cache"))
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn skill_md(delivery: &Delivery) -> String {
        fs::read_to_string(delivery.folder.join("foundry/skills/alpha/SKILL.md")).unwrap()
    }

    #[tokio::test]
    async fn a_template_whose_lessons_could_not_be_written_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let made = fixture::bundle(
            "alpha",
            "body text",
            &[(
                "references/field-lessons.md/inside.md",
                "not a lessons file",
            )],
        );
        let skill = fixture::hold(&data, &made);
        let rig = Rig {
            settings: fixture::settings(&[(&skill, 1)]),
            digest: skill.digest,
            data,
            dir,
        };
        let delivery = deliver(&rig, &rig.dir.path().join("s1"), &rig.settings)
            .await
            .unwrap();
        assert_eq!(delivery.skills.len(), 1);
        assert!(templates(&rig).is_empty(), "{:?}", templates(&rig));
    }

    #[tokio::test]
    async fn a_transient_lessons_failure_does_not_cache_a_partial_template() {
        fn fail_prepare(
            _folder: &Path,
            _skills: &[(String, String)],
            _settings: &SharedSettings,
        ) -> io::Result<bool> {
            Ok(false)
        }

        let rig = rig();
        let settings = with_lesson(&rig.settings, 1, "- transient lesson");
        let failing = super::Prepare {
            run: fail_prepare,
            held: crate::lessons::PREPARE.held,
        };
        let first = deliver_prepared(
            &rig.data,
            &rig.dir.path().join("s1"),
            Arc::new(settings.clone()),
            None,
            None,
            failing,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(first.skills.len(), 1);
        assert!(templates(&rig).is_empty(), "{:?}", templates(&rig));

        let second = deliver(&rig, &rig.dir.path().join("s2"), &settings)
            .await
            .unwrap();
        let lessons =
            fs::read_to_string(crate::lessons::lessons_file(&second.folder, "alpha")).unwrap();
        assert!(lessons.contains("- transient lesson"), "{lessons}");
        if cfg!(target_os = "macos") {
            assert_eq!(templates(&rig).len(), 1);
        }
    }

    #[tokio::test]
    async fn a_bundle_tampered_after_a_prepared_delivery_is_refused_on_the_next() {
        let rig = rig();
        let first = deliver(&rig, &rig.dir.path().join("s1"), &rig.settings)
            .await
            .unwrap();
        assert_eq!(first.skills.len(), 1);

        let tampered = fixture::bundle("alpha", "tampered", &[("references/a.md", "bad")]);
        fs::write(
            crate::skills::bundle::path(&rig.data, &rig.digest),
            &tampered.tar,
        )
        .unwrap();
        let second = deliver(&rig, &rig.dir.path().join("s2"), &rig.settings).await;
        let second = second.unwrap();
        assert!(second.skills.is_empty());
        assert!(!second.folder.join("foundry/skills/alpha").exists());
        assert!(!crate::lessons::lessons_file(&second.folder, "alpha").exists());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn an_edit_to_the_prepared_template_never_reaches_a_later_session() {
        let rig = rig();
        let first = deliver(&rig, &rig.dir.path().join("s1"), &rig.settings)
            .await
            .unwrap();
        let original = skill_md(&first);
        let [template] = templates(&rig).try_into().unwrap();
        let planted = rig
            .data
            .join("skills-cache")
            .join(template)
            .join("foundry/skills/alpha/SKILL.md");
        fs::write(&planted, "planted").unwrap();

        let second = deliver(&rig, &rig.dir.path().join("s2"), &rig.settings)
            .await
            .unwrap();
        assert_eq!(skill_md(&second), original);
        assert_eq!(second.skills, first.skills);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_template_left_by_an_earlier_process_is_rebuilt_not_cloned() {
        let rig = rig();
        let first = deliver(&rig, &rig.dir.path().join("s1"), &rig.settings)
            .await
            .unwrap();
        let original = skill_md(&first);
        let [template] = templates(&rig).try_into().unwrap();
        super::prepared_cache()
            .lock()
            .unwrap()
            .templates
            .retain(|(dir, _), _| *dir != rig.data);
        fs::write(
            rig.data
                .join("skills-cache")
                .join(&template)
                .join("foundry/skills/alpha/SKILL.md"),
            "left by an older build",
        )
        .unwrap();

        let second = deliver(&rig, &rig.dir.path().join("s2"), &rig.settings)
            .await
            .unwrap();
        assert_eq!(skill_md(&second), original);
        assert_eq!(templates(&rig), std::slice::from_ref(&template));
        assert_eq!(
            fs::read_to_string(
                rig.data
                    .join("skills-cache")
                    .join(&template)
                    .join("foundry/skills/alpha/SKILL.md")
            )
            .unwrap(),
            original
        );
    }

    #[tokio::test]
    async fn starts_with_different_lessons_at_once_each_get_every_file() {
        let rig = rig();
        let mut starts = Vec::new();
        for n in 0..8u8 {
            let settings = with_lesson(&rig.settings, n + 1, &format!("- lesson {n}"));
            let into = rig.dir.path().join(format!("s{n}"));
            let data = rig.data.clone();
            starts.push(tokio::spawn(async move {
                let delivery = deliver_prepared(
                    &data,
                    &into,
                    Arc::new(settings),
                    None,
                    None,
                    crate::lessons::PREPARE,
                )
                .await
                .unwrap()
                .unwrap();
                (n, delivery)
            }));
        }
        for start in starts {
            let (n, delivery) = start.await.unwrap();
            assert_eq!(delivery.skills.len(), 1);
            assert!(!skill_md(&delivery).is_empty());
            let lessons =
                fs::read_to_string(crate::lessons::lessons_file(&delivery.folder, "alpha"))
                    .unwrap();
            assert!(lessons.contains(&format!("- lesson {n}")), "{lessons}");
        }
    }

    #[tokio::test]
    async fn a_data_dir_whose_clone_failed_skips_the_template_and_still_delivers() {
        let rig = rig();
        let into = rig.dir.path().join("s1");
        super::prepared_cache()
            .lock()
            .unwrap()
            .no_clone
            .insert(rig.data.clone());

        let delivery = deliver(&rig, &into, &rig.settings).await.unwrap();
        assert_eq!(delivery.skills.len(), 1);
        assert!(templates(&rig).is_empty());
    }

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

    #[tokio::test]
    async fn deliver_prepared_clones_independently_and_invalidates_on_lesson_change() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let made = fixture::bundle(
            "alpha",
            "body text",
            &[("references/field-lessons.md", "- uploaded lesson\n")],
        );
        let skill = fixture::hold(&data, &made);
        let settings = Arc::new(fixture::settings(&[(&skill, 1)]));

        let s1 = dir.path().join("sessions/1/skills");
        let d1 = deliver_prepared(
            &data,
            &s1,
            Arc::clone(&settings),
            None,
            None,
            crate::lessons::PREPARE,
        )
        .await
        .unwrap()
        .unwrap();
        let s2 = dir.path().join("sessions/2/skills");
        let d2 = deliver_prepared(
            &data,
            &s2,
            Arc::clone(&settings),
            None,
            None,
            crate::lessons::PREPARE,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(d1.skills, d2.skills);

        let f1 = crate::lessons::lessons_file(&d1.folder, "alpha");
        let f2 = crate::lessons::lessons_file(&d2.folder, "alpha");
        fs::write(&f1, "mutated in session 1\n").unwrap();
        assert!(
            fs::read_to_string(&f2)
                .unwrap()
                .contains("- uploaded lesson")
        );

        let mut updated = settings.as_ref().clone();
        let lid = foundry_proto::ids::LessonId([9u8; 16]);
        updated.lessons.insert(
            lid,
            foundry_proto::settings::Lesson {
                id: lid,
                skill: "alpha".into(),
                text: "- newly added lesson".into(),
                session: SessionId::random(),
                project: None,
                at: 1,
                exported: false,
            },
        );
        let s3 = dir.path().join("sessions/3/skills");
        let d3 = deliver_prepared(
            &data,
            &s3,
            Arc::new(updated),
            None,
            None,
            crate::lessons::PREPARE,
        )
        .await
        .unwrap()
        .unwrap();
        let f3 = crate::lessons::lessons_file(&d3.folder, "alpha");
        assert!(
            fs::read_to_string(&f3)
                .unwrap()
                .contains("- newly added lesson")
        );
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
        FileStamp::of(&std::fs::metadata(std::env::temp_dir()).unwrap())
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
