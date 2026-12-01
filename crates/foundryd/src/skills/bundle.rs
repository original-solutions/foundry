use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufReader, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use foundry_proto::hex::Hex;
use foundry_proto::settings::{
    SKILL_DESCRIPTION_MAX, SKILL_MAX_BYTES, SKILL_MAX_FILES, SKILL_NAME_MAX, SharedSettings,
    skill_name_ok,
};

pub static LOCK: Mutex<()> = Mutex::new(());

pub const NAME_FIELD: usize = 100;
pub const PREFIX_FIELD: usize = 155;
pub const GRACE: Duration = Duration::from_secs(60 * 60);
pub const LESSONS_PATH: &str = "references/field-lessons.md";

const SKILL_FILE: &str = "SKILL.md";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bundle {
    pub name: String,
    pub description: String,
    pub digest: String,
    pub size: u64,
    pub files: u32,
    pub tar: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused(pub String);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

pub fn canonical(upload: &[u8]) -> Result<Bundle, Refused> {
    let files = read_upload(upload)?;
    let Some(skill) = files.get(SKILL_FILE) else {
        return Err(Refused(
            "there is no SKILL.md at the root of the archive".to_owned(),
        ));
    };
    let (name, description) = frontmatter(skill)?;
    let size = files.values().map(|data| data.len() as u64).sum();
    let count = u32::try_from(files.len()).unwrap_or(u32::MAX);
    let tar =
        write(&files).map_err(|e| Refused(format!("the archive cannot be rewritten: {e}")))?;
    Ok(Bundle {
        name,
        description,
        digest: sha256(&tar),
        size,
        files: count,
        tar,
    })
}

fn read_upload(upload: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, Refused> {
    let unparsed = |e: io::Error| Refused(format!("the archive does not parse: {e}"));
    let mut archive = tar::Archive::new(upload);
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut size: u64 = 0;
    for entry in archive.entries().map_err(unparsed)? {
        let mut entry = entry.map_err(unparsed)?;
        let raw = entry.path_bytes().into_owned();
        let Ok(path) = String::from_utf8(raw) else {
            return Err(Refused("a path in the archive is not UTF-8".to_owned()));
        };
        let kind = entry.header().entry_type();
        if kind != tar::EntryType::Regular {
            return Err(Refused(format!(
                "{path:?} is {}, and a skill's archive holds only regular files",
                kind_name(kind)
            )));
        }
        if let Some(refusal) = path_refusal(&path) {
            return Err(Refused(refusal));
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(unparsed)?;
        size += data.len() as u64;
        if size > SKILL_MAX_BYTES {
            return Err(Refused(format!(
                "the files total more than {} MiB",
                SKILL_MAX_BYTES >> 20
            )));
        }
        if files.insert(path.clone(), data).is_some() {
            return Err(Refused(format!("{path:?} is in the archive twice")));
        }
        if files.len() > SKILL_MAX_FILES as usize {
            return Err(Refused(format!(
                "there are more than {SKILL_MAX_FILES} files"
            )));
        }
    }
    let mut folded: BTreeMap<String, &str> = BTreeMap::new();
    for path in files.keys() {
        if let Some(other) = folded.insert(canonical_caseless(path), path) {
            return Err(Refused(format!(
                "{other:?} and {path:?} are one path after Unicode normalization and case folding"
            )));
        }
    }
    for (key, path) in &folded {
        for (at, _) in key.match_indices('/') {
            if let Some(folder) = folded.get(&key[..at]) {
                return Err(Refused(format!(
                    "{folder:?} is a file and also a folder of {path:?}"
                )));
            }
        }
    }
    Ok(files)
}

fn canonical_caseless(path: &str) -> String {
    let nfd = icu_normalizer::DecomposingNormalizerBorrowed::new_nfd();
    let folded = unicase::UniCase::unicode(nfd.normalize(path)).to_folded_case();
    nfd.normalize(&folded).into_owned()
}

fn kind_name(kind: tar::EntryType) -> &'static str {
    match kind {
        tar::EntryType::Symlink | tar::EntryType::Link => "a link",
        tar::EntryType::Directory => "a directory",
        tar::EntryType::Char | tar::EntryType::Block => "a device",
        tar::EntryType::Fifo => "a FIFO",
        _ => "not a regular file",
    }
}

pub fn path_refusal(path: &str) -> Option<String> {
    if path.contains('\0') {
        return Some(format!("{path:?} holds a NUL byte"));
    }
    if path.starts_with('/') {
        return Some(format!("{path:?} is not a relative path"));
    }
    if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Some(format!(
            "{path:?} has a part that is empty, \".\" or \"..\""
        ));
    }
    if !fits_ustar(path) {
        return Some(format!(
            "{path:?} does not fit ustar's fields: a name of at most {NAME_FIELD} bytes, \
             after a folder of at most {PREFIX_FIELD} bytes"
        ));
    }
    None
}

fn fits_ustar(path: &str) -> bool {
    path.len() <= NAME_FIELD
        || path
            .match_indices('/')
            .any(|(at, _)| at <= PREFIX_FIELD && path.len() - at - 1 <= NAME_FIELD)
}

fn frontmatter(skill: &[u8]) -> Result<(String, String), Refused> {
    let no_name = || {
        Refused(format!(
            "SKILL.md's frontmatter has no name of 1 to {SKILL_NAME_MAX} lowercase letters, \
             digits and hyphens, starting with a letter or digit"
        ))
    };
    let text = std::str::from_utf8(skill).map_err(|_| no_name())?;
    let mut lines = text.lines().map(|line| line.trim_end_matches('\r'));
    if lines.next() != Some("---") {
        return Err(no_name());
    }
    let mut yaml = Vec::new();
    let mut closed = false;
    for line in lines {
        if line == "---" {
            closed = true;
            break;
        }
        yaml.push(line);
    }
    if !closed {
        return Err(no_name());
    }
    let value: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&yaml.join("\n")).map_err(|_| no_name())?;
    let field = |key: &str| value.get(key).and_then(serde_yaml_ng::Value::as_str);
    let name = field("name")
        .filter(|name| skill_name_ok(name))
        .ok_or_else(no_name)?;
    let description = field("description")
        .filter(|d| (1..=SKILL_DESCRIPTION_MAX).contains(&d.chars().count()))
        .ok_or_else(|| {
            Refused(format!(
                "SKILL.md's frontmatter has no description of 1 to {SKILL_DESCRIPTION_MAX} \
                 characters"
            ))
        })?;
    Ok((name.to_owned(), description.to_owned()))
}

fn write(files: &BTreeMap<String, Vec<u8>>) -> io::Result<Vec<u8>> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, data) in files {
        let mut header = tar::Header::new_ustar();
        header.set_path(path)?;
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(data.len() as u64);
        header.set_mode(if data.starts_with(b"#!") {
            0o755
        } else {
            0o644
        });
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        header.set_cksum();
        builder.append(&header, data.as_slice())?;
    }
    builder.into_inner()
}

fn sha256(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

fn hex(bytes: &[u8]) -> String {
    Hex::of(bytes).to_string()
}

pub fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn no_digest(digest: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{digest:?} is not a bundle digest"),
    )
}

pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("skills")
}

pub fn path(data_dir: &Path, digest: &str) -> PathBuf {
    dir(data_dir).join(format!("{digest}.tar"))
}

pub fn part(data_dir: &Path, digest: &str) -> PathBuf {
    dir(data_dir).join(format!("{digest}.{}.part", uuid::Uuid::new_v4().simple()))
}

pub fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn settle(data_dir: &Path, part: &Path, digest: &str) -> io::Result<()> {
    if !is_digest(digest) {
        return Err(no_digest(digest));
    }
    let held = match hash_file(part) {
        Ok(held) => held,
        Err(e) => {
            let _ = fs::remove_file(part);
            return Err(e);
        }
    };
    if held != digest {
        let _ = fs::remove_file(part);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("the bundle's sha256 is {held}, not its digest {digest}"),
        ));
    }
    {
        let _held = lock();
        fs::rename(part, path(data_dir, digest))?;
    }
    File::open(dir(data_dir))?.sync_all()
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(hex(context.finish().as_ref()));
        }
        context.update(&buffer[..read]);
    }
}

pub fn make_dir(data_dir: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir(data_dir))
}

pub fn store(data_dir: &Path, digest: &str, tar: &[u8]) -> io::Result<()> {
    if !is_digest(digest) {
        return Err(no_digest(digest));
    }
    make_dir(data_dir)?;
    let part = part(data_dir, digest);
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)
        .and_then(|mut file| {
            file.write_all(tar)?;
            file.sync_all()
        });
    if let Err(e) = written {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    settle(data_dir, &part, digest)
}

pub fn cleanup(data_dir: &Path, settings: &SharedSettings, now: SystemTime) -> io::Result<()> {
    let dir = dir(data_dir);
    let _held = lock();
    let old = |path: &Path| {
        fs::symlink_metadata(path)
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age > GRACE))
    };
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let path = entry.path();
        let gone = if name.ends_with(".part") {
            old(&path)
        } else if let Some(digest) = name.strip_suffix(".tar") {
            !settings.skills.values().any(|s| s.digest == digest) && old(&path)
        } else {
            false
        };
        if gone {
            remove_quietly(&path, false);
        }
    }
    if let Ok(entries) = fs::read_dir(dir.join("tmp")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if old(&path) {
                let folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
                remove_quietly(&path, folder);
            }
        }
    }
    Ok(())
}

fn remove_quietly(path: &Path, folder: bool) {
    let removed = if folder {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    if let Err(e) = removed {
        tracing::warn!("skills: cannot remove {}: {e}", path.display());
    }
}

pub fn lessons_file(bundle: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut archive = tar::Archive::new(BufReader::new(File::open(bundle)?));
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.path_bytes().as_ref() == LESSONS_PATH.as_bytes() {
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            return Ok(Some(data));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    use foundry_proto::ids::SkillId;
    use foundry_proto::settings::{SKILL_MAX_BYTES, SKILL_MAX_FILES, SharedSettings, Skill};

    use super::*;

    fn skill_md(name: &str, description: &str) -> Vec<u8> {
        format!("---\nname: {name}\ndescription: {description}\n---\n# Use it well\n").into_bytes()
    }

    fn upload(files: &[(&str, &[u8])]) -> Vec<u8> {
        upload_at(files, 1_700_000_000)
    }

    fn upload_at(files: &[(&str, &[u8])], mtime: u64) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(data.len() as u64);
            header.set_mode(0o600);
            header.set_mtime(mtime);
            header.set_uid(501);
            header.set_gid(20);
            builder.append_data(&mut header, path, *data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    fn raw(entries: &[(&[u8], tar::EntryType, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, kind, data) in entries {
            let mut header = tar::Header::new_ustar();
            header.as_ustar_mut().unwrap().name[..path.len()].copy_from_slice(path);
            header.set_entry_type(*kind);
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append(&header, *data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    fn good() -> Vec<u8> {
        skill_md("weekly-deps", "Updates the dependencies every week.")
    }

    struct Read {
        path: String,
        mode: u32,
        mtime: u64,
        uid: u64,
        gid: u64,
        ustar: bool,
        kind: tar::EntryType,
        user: Vec<u8>,
        group: Vec<u8>,
        data: Vec<u8>,
    }

    fn read(tar: &[u8]) -> Vec<Read> {
        let mut archive = tar::Archive::new(tar);
        archive
            .entries()
            .unwrap()
            .map(|entry| {
                let mut entry = entry.unwrap();
                let header = entry.header().clone();
                let mut data = Vec::new();
                entry.read_to_end(&mut data).unwrap();
                Read {
                    path: String::from_utf8(entry.path_bytes().into_owned()).unwrap(),
                    mode: header.mode().unwrap(),
                    mtime: header.mtime().unwrap(),
                    uid: header.uid().unwrap(),
                    gid: header.gid().unwrap(),
                    ustar: header.as_ustar().is_some(),
                    kind: header.entry_type(),
                    user: header.username_bytes().unwrap_or_default().to_vec(),
                    group: header.groupname_bytes().unwrap_or_default().to_vec(),
                    data,
                }
            })
            .collect()
    }

    fn refused(upload: &[u8]) -> String {
        match canonical(upload) {
            Ok(bundle) => panic!("accepted as {}", bundle.name),
            Err(refused) => refused.to_string(),
        }
    }

    fn hex_sha256(bytes: &[u8]) -> String {
        ring::digest::digest(&ring::digest::SHA256, bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn live(digest: &str) -> SharedSettings {
        let id = SkillId::random();
        let mut settings = SharedSettings::default();
        settings.skills.insert(
            id,
            Skill {
                id,
                name: "weekly-deps".into(),
                description: "d".into(),
                digest: digest.into(),
                size: 1,
                files: 1,
            },
        );
        settings
    }

    fn aged(path: &Path, by: Duration) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - by)
            .unwrap();
    }

    fn modified(path: &Path) -> SystemTime {
        std::fs::metadata(path).unwrap().modified().unwrap()
    }

    const HOUR: Duration = Duration::from_secs(3600);

    #[test]
    fn the_same_files_in_another_order_with_other_times_give_one_digest() {
        let script: &[u8] = b"#!/bin/sh\necho hi\n";
        let first = canonical(&upload_at(
            &[
                ("SKILL.md", &good()),
                ("scripts/run.sh", script),
                ("references/a.md", b"a"),
            ],
            1_700_000_000,
        ))
        .unwrap();
        let second = canonical(&upload_at(
            &[
                ("references/a.md", b"a"),
                ("scripts/run.sh", script),
                ("SKILL.md", &good()),
            ],
            1_600_000_000,
        ))
        .unwrap();
        assert_eq!(first.tar, second.tar);
        assert_eq!(first.digest, second.digest);
        assert_eq!(first.digest, hex_sha256(&first.tar));
        assert_eq!(first.name, "weekly-deps");
        assert_eq!(first.description, "Updates the dependencies every week.");
        assert_eq!(first.files, 3);
        assert_eq!(
            first.size,
            (good().len() + script.len() + 1) as u64,
            "the size counts file content only"
        );
    }

    #[test]
    fn the_stored_archive_is_sorted_ustar_with_no_owner_or_time_and_runnable_scripts() {
        let bundle = canonical(&upload(&[
            ("scripts/run.sh", b"#!/bin/sh\n"),
            ("SKILL.md", &good()),
            ("notes/#!.md", b"# not a script"),
            ("Z.md", b"#"),
            ("a.md", b"!#"),
        ]))
        .unwrap();
        let entries = read(&bundle.tar);
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            ["SKILL.md", "Z.md", "a.md", "notes/#!.md", "scripts/run.sh"]
        );
        for entry in &entries {
            let want = if entry.path == "scripts/run.sh" {
                0o755
            } else {
                0o644
            };
            assert_eq!(entry.mode, want, "{}", entry.path);
            assert_eq!((entry.mtime, entry.uid, entry.gid), (0, 0, 0));
            assert!(entry.ustar, "{}", entry.path);
            assert_eq!(entry.kind, tar::EntryType::Regular);
            assert!(entry.user.is_empty() && entry.group.is_empty());
        }
        assert_eq!(entries[4].data, b"#!/bin/sh\n");
    }

    #[test]
    fn a_path_that_fills_the_ustar_fields_is_kept_whole() {
        let name = "n".repeat(NAME_FIELD);
        let split = format!("{}/{}", "p".repeat(PREFIX_FIELD), "n".repeat(NAME_FIELD));
        let bundle = canonical(&upload(&[
            ("SKILL.md", &good()),
            (name.as_str(), b"1"),
            (split.as_str(), b"2"),
        ]))
        .unwrap();
        let paths: Vec<String> = read(&bundle.tar).into_iter().map(|e| e.path).collect();
        assert_eq!(paths, ["SKILL.md".to_owned(), name, split]);
    }

    #[test]
    fn an_archive_that_does_not_parse_is_refused() {
        let mut broken = upload(&[("SKILL.md", &good())]);
        broken[148] ^= 0x01;
        for bytes in [b"not a tar".to_vec(), broken] {
            assert!(refused(&bytes).contains("does not parse"));
        }
    }

    #[test]
    fn a_path_with_a_dot_part_two_dots_or_an_empty_part_is_refused() {
        for path in [
            b"../SKILL.md".as_slice(),
            b"a/../b",
            b"./SKILL.md",
            b"a/./b",
            b"a//b",
            b"a/",
        ] {
            let bytes = raw(&[
                (b"SKILL.md", tar::EntryType::Regular, &good()),
                (path, tar::EntryType::Regular, b"x"),
            ]);
            let refusal = refused(&bytes);
            assert!(
                refusal.contains(&format!("{:?}", String::from_utf8_lossy(path))),
                "{refusal}"
            );
        }
    }

    #[test]
    fn a_path_a_pax_header_gives_is_judged_by_the_same_rules() {
        for path in ["../SKILL.md", "/etc/passwd", "a//b", "SKILL.md\0x"] {
            let mut builder = tar::Builder::new(Vec::new());
            let mut header = tar::Header::new_ustar();
            header.set_size(good().len() as u64);
            header.set_mode(0o644);
            builder
                .append_data(&mut header, "SKILL.md", good().as_slice())
                .unwrap();
            builder
                .append_pax_extensions([("path", path.as_bytes())])
                .unwrap();
            let mut header = tar::Header::new_ustar();
            header.set_size(1);
            header.set_mode(0o644);
            builder
                .append_data(&mut header, "fine.md", b"x".as_slice())
                .unwrap();
            let refusal = refused(&builder.into_inner().unwrap());
            assert!(refusal.contains(&format!("{path:?}")), "{path}: {refusal}");
        }
    }

    #[test]
    fn a_path_that_is_not_utf8_is_refused() {
        let bytes = raw(&[
            (b"SKILL.md", tar::EntryType::Regular, &good()),
            (b"bad\xff.md", tar::EntryType::Regular, b"x"),
        ]);
        assert!(refused(&bytes).contains("not UTF-8"));
    }

    #[test]
    fn an_absolute_path_is_refused() {
        let bytes = raw(&[
            (b"SKILL.md", tar::EntryType::Regular, &good()),
            (b"/etc/passwd", tar::EntryType::Regular, b"x"),
        ]);
        let refusal = refused(&bytes);
        assert!(refusal.contains("\"/etc/passwd\""), "{refusal}");
        assert!(refusal.contains("relative"), "{refusal}");
    }

    #[test]
    fn a_path_too_long_for_the_ustar_fields_is_refused() {
        let long = "n".repeat(NAME_FIELD + 1);
        let prefix = format!("{}/{}", "p".repeat(PREFIX_FIELD + 1), "n".repeat(10));
        let name = format!("{}/{}", "p".repeat(10), "n".repeat(NAME_FIELD + 1));
        for path in [long, prefix, name] {
            let refusal = refused(&upload(&[("SKILL.md", &good()), (path.as_str(), b"x")]));
            assert!(refusal.contains(&format!("{path:?}")), "{refusal}");
            assert!(
                refusal.contains("100") && refusal.contains("155"),
                "{refusal}"
            );
        }
    }

    #[test]
    fn a_link_a_folder_a_device_or_a_fifo_is_refused() {
        for kind in [
            tar::EntryType::Symlink,
            tar::EntryType::Link,
            tar::EntryType::Directory,
            tar::EntryType::Char,
            tar::EntryType::Block,
            tar::EntryType::Fifo,
        ] {
            let bytes = raw(&[
                (b"SKILL.md", tar::EntryType::Regular, &good()),
                (b"other", kind, b""),
            ]);
            let refusal = refused(&bytes);
            assert!(refusal.contains("\"other\""), "{kind:?}: {refusal}");
            assert!(refusal.contains("regular file"), "{kind:?}: {refusal}");
        }
    }

    #[test]
    fn a_path_held_twice_or_a_file_that_is_another_files_folder_is_refused() {
        let twice = raw(&[
            (b"SKILL.md", tar::EntryType::Regular, &good()),
            (b"a.md", tar::EntryType::Regular, b"1"),
            (b"a.md", tar::EntryType::Regular, b"2"),
        ]);
        let refusal = refused(&twice);
        assert!(
            refusal.contains("\"a.md\"") && refusal.contains("twice"),
            "{refusal}"
        );
        for order in [["a", "a/b"], ["a/b", "a"]] {
            let bytes = upload(&[("SKILL.md", &good()), (order[0], b"1"), (order[1], b"2")]);
            let refusal = refused(&bytes);
            assert!(
                refusal.contains("\"a\"") && refusal.contains("\"a/b\""),
                "{refusal}"
            );
        }
        let deep = upload(&[("SKILL.md", &good()), ("x/y", b"1"), ("x/y/z/w", b"2")]);
        assert!(refused(&deep).contains("\"x/y\""));
    }

    #[test]
    fn two_paths_that_differ_only_in_case_or_a_file_that_is_a_folder_in_another_case_are_refused() {
        let both = upload(&[("SKILL.md", &good()), ("skill.md", b"other")]);
        let refusal = refused(&both);
        assert!(
            refusal.contains("\"SKILL.md\"") && refusal.contains("\"skill.md\""),
            "{refusal}"
        );
        let folder = upload(&[("SKILL.md", &good()), ("A", b"1"), ("a/b.md", b"2")]);
        let refusal = refused(&folder);
        assert!(
            refusal.contains("\"A\"") && refusal.contains("\"a/b.md\""),
            "{refusal}"
        );
    }

    mod folded_paths {
        use super::*;

        fn clash(first: &str, second: &str) {
            for pair in [[first, second], [second, first]] {
                let bytes = upload(&[("SKILL.md", &good()), (pair[0], b"1"), (pair[1], b"2")]);
                let refusal = refused(&bytes);
                assert!(
                    refusal.contains(&format!("{:?}", pair[0]))
                        && refusal.contains(&format!("{:?}", pair[1])),
                    "{pair:?}: {refusal}"
                );
            }
        }

        #[test]
        fn a_name_in_nfc_beside_the_same_name_in_nfd_is_refused() {
            clash("\u{e9}.md", "e\u{301}.md");
            clash(
                "docs/\u{c5}ngstr\u{f6}m.md",
                "docs/A\u{30a}ngstro\u{308}m.md",
            );
        }

        #[test]
        fn names_whose_combining_marks_differ_only_in_order_are_refused() {
            clash("a\u{301}\u{323}.md", "a\u{323}\u{301}.md");
            clash("\u{e1}\u{323}.md", "\u{1ea1}\u{301}.md");
        }

        #[test]
        fn names_equal_after_full_case_folding_are_refused() {
            let long_s = upload(&[("SKILL.md", &good()), ("\u{17f}KILL.md", b"2")]);
            let refusal = refused(&long_s);
            assert!(
                refusal.contains("\"SKILL.md\"") && refusal.contains("\"\u{17f}KILL.md\""),
                "{refusal}"
            );
            clash("stra\u{df}e.md", "STRASSE.md");
            clash("\u{1e9e}.md", "ss.md");
            clash("\u{1e9e}.md", "\u{df}.md");
            clash("\u{3a3}.md", "\u{3c2}.md");
        }

        #[test]
        fn names_equal_after_folding_and_normalizing_together_are_refused() {
            clash("\u{c9}.md", "e\u{301}.md");
            clash("\u{3aa}\u{301}.md", "\u{390}.md");
            clash("\u{1fb4}.md", "\u{3b1}\u{345}\u{301}.md");
        }

        #[test]
        fn a_file_that_is_a_folder_of_another_after_folding_is_refused() {
            clash("\u{e9}", "E\u{301}/b.md");
            clash("\u{17f}", "S/b.md");
        }

        #[test]
        fn names_that_stay_apart_after_folding_are_kept() {
            let bytes = upload(&[
                ("SKILL.md", &good()),
                ("\u{e9}.md", b"1"),
                ("e.md", b"2"),
                ("s.md", b"3"),
                ("ss/\u{df}.md", b"4"),
                ("\u{f1}/a.md", b"5"),
            ]);
            let bundle = canonical(&bytes).unwrap();
            assert_eq!(bundle.files, 6);
        }
    }

    #[test]
    fn an_archive_with_no_skill_md_at_its_root_is_refused() {
        for files in [
            vec![("README.md", good())],
            vec![("inner/SKILL.md", good())],
            vec![("skill.md", good())],
            vec![],
        ] {
            let files: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
            assert!(refused(&upload(&files)).contains("no SKILL.md"));
        }
    }

    #[test]
    fn a_skill_md_whose_frontmatter_has_no_good_name_is_refused() {
        for text in [
            "---\nname: Weekly-Deps\ndescription: d\n---\n".to_owned(),
            "---\nname: -deps\ndescription: d\n---\n".to_owned(),
            "---\nname: weekly_deps\ndescription: d\n---\n".to_owned(),
            format!("---\nname: {}\ndescription: d\n---\n", "a".repeat(65)),
            "---\nname: 42\ndescription: d\n---\n".to_owned(),
            "---\ndescription: d\n---\n".to_owned(),
            "name: weekly-deps\ndescription: d\n".to_owned(),
            "---\nname: weekly-deps\ndescription: d\n".to_owned(),
            "# Title\n---\nname: weekly-deps\ndescription: d\n---\n".to_owned(),
            "---\n[not, a, map]\n---\n".to_owned(),
            "---\nname: [weekly\n---\n".to_owned(),
        ] {
            let refusal = refused(&upload(&[("SKILL.md", text.as_bytes())]));
            assert!(refusal.contains("name"), "{text:?}: {refusal}");
        }
    }

    #[test]
    fn a_skill_md_whose_frontmatter_has_no_good_description_is_refused() {
        for text in [
            "---\nname: weekly-deps\n---\n".to_owned(),
            "---\nname: weekly-deps\ndescription: ''\n---\n".to_owned(),
            "---\nname: weekly-deps\ndescription: 7\n---\n".to_owned(),
            format!(
                "---\nname: weekly-deps\ndescription: {}\n---\n",
                "\u{e9}".repeat(1025)
            ),
        ] {
            let refusal = refused(&upload(&[("SKILL.md", text.as_bytes())]));
            assert!(refusal.contains("description"), "{text:?}: {refusal}");
        }
    }

    #[test]
    fn a_frontmatter_name_may_be_quoted_and_a_description_may_be_1024_characters() {
        let description = "\u{e9}".repeat(1024);
        let text =
            format!("---\r\nname: \"weekly-deps\"\r\ndescription: {description}\r\n---\r\nbody\n");
        let bundle = canonical(&upload(&[("SKILL.md", text.as_bytes())])).unwrap();
        assert_eq!(bundle.name, "weekly-deps");
        assert_eq!(bundle.description, description);
        let longest = "a".repeat(64);
        let bundle = canonical(&upload(&[("SKILL.md", &skill_md(&longest, "d"))])).unwrap();
        assert_eq!(bundle.name, longest);
    }

    #[test]
    fn files_over_10_mib_in_all_are_refused_and_10_mib_is_taken() {
        let md = good();
        let at_most = SKILL_MAX_BYTES as usize - md.len();
        let fits = vec![b'x'; at_most];
        let bundle = canonical(&upload(&[("SKILL.md", &md), ("big.bin", &fits)])).unwrap();
        assert_eq!(bundle.size, SKILL_MAX_BYTES);
        let over = vec![b'x'; at_most + 1];
        let refusal = refused(&upload(&[("SKILL.md", &md), ("big.bin", &over)]));
        assert!(refusal.contains("10 MiB"), "{refusal}");
    }

    #[test]
    fn more_than_2000_files_are_refused_and_2000_are_taken() {
        let names: Vec<String> = (1..=SKILL_MAX_FILES).map(|n| format!("f/{n:04}")).collect();
        let md = good();
        let mut files: Vec<(&str, &[u8])> = vec![("SKILL.md", &md)];
        files.extend(
            names
                .iter()
                .take(1999)
                .map(|n| (n.as_str(), b"x".as_slice())),
        );
        assert_eq!(canonical(&upload(&files)).unwrap().files, SKILL_MAX_FILES);
        files.push((names[1999].as_str(), b"x"));
        let refusal = refused(&upload(&files));
        assert!(refusal.contains("2000"), "{refusal}");
    }

    #[test]
    fn a_path_is_judged_by_the_ustar_rules() {
        for good in ["SKILL.md", "a/b/c.md", "a\\b", ".hidden", "a..b"] {
            assert_eq!(path_refusal(good), None, "{good}");
        }
        for bad in [
            "", "/a", "a/", "/", "a//b", ".", "..", "a/./b", "a/../b", "a\0b", "\0",
        ] {
            assert!(path_refusal(bad).is_some(), "{bad:?}");
        }
    }

    #[test]
    fn a_digest_is_64_lowercase_hex_characters() {
        assert!(is_digest(&"0123456789abcdef".repeat(4)));
        for bad in [
            "0123456789ABCDEF".repeat(4),
            "a".repeat(63),
            "a".repeat(65),
            format!("{}g", "a".repeat(63)),
            format!("../{}", "a".repeat(61)),
        ] {
            assert!(!is_digest(&bad), "{bad}");
        }
    }

    #[test]
    fn a_bundle_is_at_its_digest_under_the_data_dirs_skills_folder() {
        let digest = "ab".repeat(32);
        assert_eq!(
            path(Path::new("/data"), &digest),
            Path::new("/data/skills").join(format!("{digest}.tar"))
        );
    }

    #[test]
    fn a_stored_bundle_is_private_and_leaves_no_part() {
        let data = tempfile::tempdir().unwrap();
        let bundle = canonical(&upload(&[("SKILL.md", &good())])).unwrap();
        store(data.path(), &bundle.digest, &bundle.tar).unwrap();
        let stored = path(data.path(), &bundle.digest);
        assert_eq!(std::fs::read(&stored).unwrap(), bundle.tar);
        let mode = std::fs::metadata(&stored).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let names: Vec<_> = std::fs::read_dir(data.path().join("skills"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            names,
            [std::ffi::OsString::from(format!("{}.tar", bundle.digest))]
        );
    }

    #[test]
    fn a_store_is_an_error_when_its_folder_cannot_be_opened_to_sync_the_rename() {
        let data = tempfile::tempdir().unwrap();
        let bundle = canonical(&upload(&[("SKILL.md", &good())])).unwrap();
        make_dir(data.path()).unwrap();
        let folder = dir(data.path());
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o300)).unwrap();
        let stored = store(data.path(), &bundle.digest, &bundle.tar);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(stored.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert!(path(data.path(), &bundle.digest).exists());
    }

    #[test]
    fn a_held_digest_stored_again_is_renamed_over_and_its_time_refreshed() {
        let data = tempfile::tempdir().unwrap();
        let bundle = canonical(&upload(&[("SKILL.md", &good())])).unwrap();
        store(data.path(), &bundle.digest, &bundle.tar).unwrap();
        let stored = path(data.path(), &bundle.digest);
        aged(&stored, 2 * HOUR);
        let old = modified(&stored);
        let inode = {
            use std::os::unix::fs::MetadataExt as _;
            std::fs::metadata(&stored).unwrap().ino()
        };
        store(data.path(), &bundle.digest, &bundle.tar).unwrap();
        assert!(modified(&stored) > old + HOUR);
        use std::os::unix::fs::MetadataExt as _;
        assert_ne!(std::fs::metadata(&stored).unwrap().ino(), inode);
        assert_eq!(std::fs::read(&stored).unwrap(), bundle.tar);
    }

    #[test]
    fn a_part_whose_sha256_is_not_its_digest_is_deleted_and_nothing_is_stored() {
        let data = tempfile::tempdir().unwrap();
        let wrong = "0".repeat(64);
        let error = store(data.path(), &wrong, b"not those bytes").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(!path(data.path(), &wrong).exists());
        let left: Vec<_> = std::fs::read_dir(data.path().join("skills"))
            .unwrap()
            .collect();
        assert!(left.is_empty(), "{left:?}");
        let part = part(data.path(), &wrong);
        std::fs::write(&part, b"other bytes").unwrap();
        assert!(settle(data.path(), &part, &wrong).is_err());
        assert!(!part.exists());
    }

    #[test]
    fn a_digest_that_is_not_one_is_never_a_path_to_write() {
        let data = tempfile::tempdir().unwrap();
        let names = || -> Vec<std::ffi::OsString> {
            let mut names: Vec<_> = std::fs::read_dir(data.path())
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        let error = store(data.path(), "../escape", b"x").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(names().is_empty(), "{:?}", names());
        std::fs::create_dir_all(data.path().join("skills")).unwrap();
        let held = data.path().join("skills/held.part");
        std::fs::write(&held, b"x").unwrap();
        let error = settle(data.path(), &held, "../escape").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(names(), [std::ffi::OsString::from("skills")]);
        assert!(held.exists());
    }

    #[test]
    fn two_parts_of_one_digest_have_their_own_names() {
        let data = tempfile::tempdir().unwrap();
        let digest = "a".repeat(64);
        let (first, second) = (part(data.path(), &digest), part(data.path(), &digest));
        assert_ne!(first, second);
        for part in [first, second] {
            assert_eq!(part.parent().unwrap(), data.path().join("skills"));
            let name = part.file_name().unwrap().to_str().unwrap();
            assert!(name.starts_with(&format!("{digest}.")) && name.ends_with(".part"));
        }
    }

    #[test]
    fn cleanup_deletes_an_old_unnamed_tar_and_keeps_a_named_one_and_a_young_one() {
        let data = tempfile::tempdir().unwrap();
        let skills = data.path().join("skills");
        std::fs::create_dir_all(&skills).unwrap();
        let (named, unnamed, young) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
        for (digest, age) in [(&named, 2 * HOUR), (&unnamed, 2 * HOUR), (&young, HOUR / 2)] {
            let tar = path(data.path(), digest);
            std::fs::write(&tar, b"x").unwrap();
            aged(&tar, age);
        }
        cleanup(data.path(), &live(&named), SystemTime::now()).unwrap();
        assert!(path(data.path(), &named).exists());
        assert!(!path(data.path(), &unnamed).exists());
        assert!(path(data.path(), &young).exists());
    }

    #[test]
    fn cleanup_deletes_an_old_part_of_a_live_digest_and_old_things_under_tmp() {
        let data = tempfile::tempdir().unwrap();
        let named = "a".repeat(64);
        std::fs::create_dir_all(data.path().join("skills")).unwrap();
        let (old_part, young_part) = (part(data.path(), &named), part(data.path(), &named));
        std::fs::write(&old_part, b"x").unwrap();
        std::fs::write(&young_part, b"x").unwrap();
        aged(&old_part, 2 * HOUR);
        let tmp = data.path().join("skills/tmp");
        let (old_folder, young_folder) = (tmp.join("s1.u1"), tmp.join("s2.u2"));
        std::fs::create_dir_all(old_folder.join("foundry/skills")).unwrap();
        std::fs::create_dir_all(&young_folder).unwrap();
        std::fs::write(old_folder.join("foundry/skills/f"), b"x").unwrap();
        let old_file = tmp.join("stray");
        std::fs::write(&old_file, b"x").unwrap();
        aged(&old_file, 2 * HOUR);
        std::fs::File::open(&old_folder)
            .unwrap()
            .set_modified(SystemTime::now() - 2 * HOUR)
            .unwrap();
        cleanup(data.path(), &live(&named), SystemTime::now()).unwrap();
        assert!(!old_part.exists());
        assert!(young_part.exists());
        assert!(!old_folder.exists());
        assert!(!old_file.exists());
        assert!(young_folder.exists());
    }

    #[test]
    fn cleanup_with_no_skills_folder_does_nothing() {
        let data = tempfile::tempdir().unwrap();
        cleanup(data.path(), &SharedSettings::default(), SystemTime::now()).unwrap();
        assert!(!data.path().join("skills").exists());
    }

    #[test]
    fn cleanup_waits_on_the_lock_a_writer_holds_while_it_renames() {
        let data = tempfile::tempdir().unwrap();
        let skills = data.path().join("skills");
        std::fs::create_dir_all(&skills).unwrap();
        let digest = "d".repeat(64);
        let tar = path(data.path(), &digest);
        std::fs::write(&tar, b"x").unwrap();
        aged(&tar, 2 * HOUR);
        let held = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (done, finished) = std::sync::mpsc::channel();
        let dir = data.path().to_owned();
        let cleaning = std::thread::spawn(move || {
            cleanup(&dir, &SharedSettings::default(), SystemTime::now()).unwrap();
            done.send(()).unwrap();
        });
        assert!(
            finished.recv_timeout(Duration::from_millis(300)).is_err(),
            "cleanup ran while the lock was held"
        );
        assert!(tar.exists());
        drop(held);
        finished.recv_timeout(Duration::from_secs(20)).unwrap();
        cleaning.join().unwrap();
        assert!(!tar.exists());
    }

    #[test]
    fn a_fresh_bundle_renamed_while_cleanup_waits_on_the_lock_is_kept() {
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(data.path().join("skills")).unwrap();
        let digest = "f".repeat(64);
        let tar = path(data.path(), &digest);
        std::fs::write(&tar, b"old").unwrap();
        aged(&tar, 2 * HOUR);
        let held = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (done, finished) = std::sync::mpsc::channel();
        let dir = data.path().to_owned();
        let cleaning = std::thread::spawn(move || {
            cleanup(&dir, &SharedSettings::default(), SystemTime::now()).unwrap();
            done.send(()).unwrap();
        });
        assert!(finished.recv_timeout(Duration::from_millis(300)).is_err());
        let fresh = part(data.path(), &digest);
        std::fs::write(&fresh, b"fresh").unwrap();
        std::fs::rename(&fresh, &tar).unwrap();
        drop(held);
        finished.recv_timeout(Duration::from_secs(20)).unwrap();
        cleaning.join().unwrap();
        assert_eq!(std::fs::read(&tar).unwrap(), b"fresh");
    }

    #[test]
    fn a_store_renames_only_once_it_holds_the_lock() {
        let data = tempfile::tempdir().unwrap();
        let bundle = canonical(&upload(&[("SKILL.md", &good())])).unwrap();
        let stored = path(data.path(), &bundle.digest);
        let held = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (done, finished) = std::sync::mpsc::channel();
        let (dir, digest, tar) = (
            data.path().to_owned(),
            bundle.digest.clone(),
            bundle.tar.clone(),
        );
        let storing = std::thread::spawn(move || {
            store(&dir, &digest, &tar).unwrap();
            done.send(()).unwrap();
        });
        assert!(
            finished.recv_timeout(Duration::from_millis(300)).is_err(),
            "the store renamed while the lock was held"
        );
        assert!(!stored.exists());
        drop(held);
        finished.recv_timeout(Duration::from_secs(20)).unwrap();
        storing.join().unwrap();
        assert_eq!(std::fs::read(&stored).unwrap(), bundle.tar);
    }

    #[test]
    fn the_lessons_file_is_read_from_a_stored_bundle_when_it_has_one() {
        let data = tempfile::tempdir().unwrap();
        let lessons = b"- keep the lockfile\n".as_slice();
        let with = canonical(&upload(&[
            ("SKILL.md", &good()),
            ("references/field-lessons.md", lessons),
            ("references/other.md", b"no"),
        ]))
        .unwrap();
        let without = canonical(&upload(&[
            ("SKILL.md", &good()),
            ("field-lessons.md", b"not here"),
            ("references/field-lessons.md.bak", b"nor here"),
        ]))
        .unwrap();
        for bundle in [&with, &without] {
            store(data.path(), &bundle.digest, &bundle.tar).unwrap();
        }
        assert_eq!(
            lessons_file(&path(data.path(), &with.digest)).unwrap(),
            Some(lessons.to_vec())
        );
        assert_eq!(
            lessons_file(&path(data.path(), &without.digest)).unwrap(),
            None
        );
        let missing = lessons_file(&path(data.path(), &"e".repeat(64))).unwrap_err();
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn the_ustar_fields_are_100_and_155_bytes() {
        assert_eq!((NAME_FIELD, PREFIX_FIELD), (100, 155));
    }
}
