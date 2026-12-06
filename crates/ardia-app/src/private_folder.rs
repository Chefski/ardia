use std::io;
use std::path::Path;

#[cfg(unix)]
pub fn ensure(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if let Some(parent) = dir.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new()
        .mode(ardia_state::persistence::PRIVATE_FOLDER_MODE)
        .create(dir)
    {
        Ok(()) => {}
        Err(problem) if problem.kind() == io::ErrorKind::AlreadyExists => {}
        Err(problem) => return Err(problem),
    }
    if tighten(dir) {
        ardia_telemetry::counts::count("data_folders_tightened");
        log::info!(
            "{} was open to other users, so only you can use it now",
            dir.display()
        );
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn ensure(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(unix)]
fn tighten(dir: &Path) -> bool {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let Ok(name) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    let fd = unsafe {
        libc::open(
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return false;
    }
    let folder = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    let Ok(meta) = folder.metadata() else {
        return false;
    };
    let open_to_others = meta.mode() & 0o077;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || open_to_others == 0 {
        return false;
    }
    let private = (meta.mode() & 0o7777 & !0o077) as libc::mode_t;
    unsafe { libc::fchmod(folder.as_raw_fd(), private) == 0 }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    use super::*;

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }

    #[test]
    fn a_new_data_folder_is_private_whatever_the_umask_allows() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("share/ardia-gpui");
        ensure(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
    }

    #[test]
    fn an_owned_data_folder_left_open_by_an_older_ardia_is_tightened() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("ardia-gpui");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).unwrap();
        ensure(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
        ensure(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
    }

    #[test]
    fn a_linked_data_folder_is_left_for_the_safety_checks_to_refuse() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o777)).unwrap();
        let link = root.path().join("ardia-gpui");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        ensure(&link).unwrap();
        assert_eq!(mode(&real), 0o777);
    }
}
