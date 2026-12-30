use std::path::PathBuf;

const MACOS_USER_TEMP: &str = "/var/folders";

pub(crate) fn test_temp_root() -> PathBuf {
    match std::env::var_os("TMPDIR").map(PathBuf::from) {
        Some(root) if !root.as_os_str().is_empty() && !root.starts_with(MACOS_USER_TEMP) => root,
        _ => PathBuf::from("/tmp"),
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn this_test_process_prints_its_temp_root() {
        println!("root={}", test_temp_root().display());
    }

    fn root_with(tmpdir: Option<&str>) -> String {
        let probe = "test_temp::tests::this_test_process_prints_its_temp_root";
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([probe, "--exact", "--nocapture", "--test-threads=1"])
            .env_remove("TMPDIR");
        if let Some(value) = tmpdir {
            child.env("TMPDIR", value);
        }
        let out = child.output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}");
        let (_, rest) = stdout.split_once("root=").expect(&stdout);
        rest.lines().next().unwrap().to_owned()
    }

    #[test]
    fn a_set_tmpdir_is_the_root() {
        assert_eq!(root_with(Some("/tmp/foundry-abc")), "/tmp/foundry-abc");
        assert_eq!(root_with(Some("/scratch/t")), "/scratch/t");
    }

    #[test]
    fn an_unset_or_empty_tmpdir_gives_tmp() {
        assert_eq!(root_with(None), "/tmp");
        assert_eq!(root_with(Some("")), "/tmp");
    }

    #[test]
    fn the_folder_macos_gives_each_user_is_too_long_for_a_socket_and_gives_tmp() {
        assert_eq!(root_with(Some("/var/folders/zz/zyxvpx/T/")), "/tmp");
    }
}
