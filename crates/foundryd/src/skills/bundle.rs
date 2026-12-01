#[cfg(test)]
mod tests {
    use std::io::Read as _;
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
            assert!(refusal.contains("100") && refusal.contains("155"), "{refusal}");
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
        assert!(refusal.contains("\"a.md\"") && refusal.contains("twice"), "{refusal}");
        for order in [["a", "a/b"], ["a/b", "a"]] {
            let bytes = upload(&[("SKILL.md", &good()), (order[0], b"1"), (order[1], b"2")]);
            let refusal = refused(&bytes);
            assert!(refusal.contains("\"a\"") && refusal.contains("\"a/b\""), "{refusal}");
        }
        let deep = upload(&[("SKILL.md", &good()), ("x/y", b"1"), ("x/y/z/w", b"2")]);
        assert!(refused(&deep).contains("\"x/y\""));
    }

    #[test]
    fn an_archive_with_no_skill_md_at_its_root_is_refused() {
        for files in [
            vec![("README.md", good())],
            vec![("inner/SKILL.md", good())],
            vec![("skill.md", good())],
            vec![],
        ] {
            let files: Vec<(&str, &[u8])> =
                files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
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
        let text = format!(
            "---\r\nname: \"weekly-deps\"\r\ndescription: {description}\r\n---\r\nbody\n"
        );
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
        files.extend(names.iter().take(1999).map(|n| (n.as_str(), b"x".as_slice())));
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
        for bad in ["", "/a", "a/", "/", "a//b", ".", "..", "a/./b", "a/../b"] {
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
        assert_eq!(names, [std::ffi::OsString::from(format!("{}.tar", bundle.digest))]);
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
        let error = store(data.path(), "../escape", b"x").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(!data.path().join("escape.tar").exists());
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
        let held = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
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
        assert_eq!(lessons_file(&path(data.path(), &without.digest)).unwrap(), None);
        let missing = lessons_file(&path(data.path(), &"e".repeat(64))).unwrap_err();
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn the_ustar_fields_are_100_and_155_bytes() {
        assert_eq!((NAME_FIELD, PREFIX_FIELD), (100, 155));
    }
}
