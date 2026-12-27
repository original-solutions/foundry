use std::io;

pub fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_not_there_is_gone_and_another_error_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        std::fs::write(&file, "").unwrap();
        assert!(gone(std::fs::remove_file(&file)).is_ok());
        assert!(gone(std::fs::remove_file(&file)).is_ok());
        assert!(gone(std::fs::remove_dir_all(dir.path().join("none"))).is_ok());
        let kept = gone(Err(io::ErrorKind::PermissionDenied.into())).unwrap_err();
        assert_eq!(kept.kind(), io::ErrorKind::PermissionDenied);
    }
}
