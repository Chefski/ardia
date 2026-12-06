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
    let Ok(absolute) = std::path::absolute(dir) else {
        return false;
    };
    let named = absolute.components().collect::<std::path::PathBuf>();
    if named.file_name().is_none()
        || named
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        || swappable_by_others(&named)
        || crate::ipc::socket::ancestor_problem(&named).is_some()
    {
        return false;
    }
    let Ok(name) = std::ffi::CString::new(named.as_os_str().as_bytes()) else {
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

#[cfg(unix)]
fn swappable_by_others(named: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let me = unsafe { libc::geteuid() };
    named.ancestors().skip(1).any(|ancestor| {
        let Ok(meta) = std::fs::symlink_metadata(ancestor) else {
            return true;
        };
        let trusted_owner = meta.uid() == 0 || meta.uid() == me;
        let sticky = meta.is_dir() && meta.mode() & 0o1000 != 0;
        let writable_by_others = !meta.file_type().is_symlink() && meta.mode() & 0o022 != 0;
        !trusted_owner || (writable_by_others && !sticky)
    })
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    use super::*;

    const UMASK_CASE: &str = "ARDIA_PRIVATE_FOLDER_UMASK_CASE";

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }

    fn real_temp() -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(root.path()).unwrap();
        (root, real)
    }

    #[test]
    fn under_umask_case() {
        let Some(mask) = std::env::var(UMASK_CASE)
            .ok()
            .and_then(|mask| u32::from_str_radix(&mask, 8).ok())
        else {
            return;
        };
        unsafe { libc::umask(mask as libc::mode_t) };
        let (_root, real) = real_temp();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
        let fresh = real.join("share/ardia-gpui");
        ensure(&fresh).unwrap();
        assert_eq!(mode(&fresh), 0o700);
        let data = ardia_state::persistence::DataDir::new(&fresh);
        data.write_atomic("session.json", b"{}").unwrap();
        assert_eq!(mode(&fresh.join("session.json")), 0o600);
        let earlier = real.join("earlier");
        std::fs::create_dir(&earlier).unwrap();
        assert_eq!(mode(&earlier), 0o777 & !mask);
        ensure(&earlier).unwrap();
        assert_eq!(mode(&earlier), 0o700);
    }

    #[test]
    fn the_data_folder_and_session_are_private_under_umask_0002_and_0000() {
        for mask in ["0002", "0000"] {
            let ran = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "private_folder::tests::under_umask_case",
                    "--test-threads=1",
                ])
                .env(UMASK_CASE, mask)
                .output()
                .unwrap();
            let report = String::from_utf8_lossy(&ran.stdout).into_owned()
                + &String::from_utf8_lossy(&ran.stderr);
            assert!(ran.status.success(), "umask {mask}: {report}");
            assert!(report.contains("1 passed"), "umask {mask}: {report}");
        }
    }

    #[test]
    fn an_owned_data_folder_left_open_by_an_older_ardia_is_tightened() {
        let (_root, real) = real_temp();
        let dir = real.join("ardia-gpui");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).unwrap();
        ensure(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
        ensure(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
    }

    #[test]
    fn a_linked_data_folder_is_left_for_the_safety_checks_to_refuse() {
        let (_root, real) = real_temp();
        let target = real.join("real");
        std::fs::create_dir(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o777)).unwrap();
        let link = real.join("ardia-gpui");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        for named in [link.clone(), link.join(""), link.join(".")] {
            ensure(&named).unwrap();
            assert_eq!(mode(&target), 0o777, "{}", named.display());
        }
    }

    #[test]
    fn a_folder_reached_through_a_link_others_can_swap_is_left_alone() {
        let (_root, real) = real_temp();
        let mine = real.join("mine");
        std::fs::create_dir(&mine).unwrap();
        let target = mine.join("ardia-gpui");
        std::fs::create_dir(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o775)).unwrap();
        let shared = real.join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).unwrap();
        std::os::unix::fs::symlink(&mine, shared.join("alias")).unwrap();
        ensure(&shared.join("alias/ardia-gpui")).unwrap();
        assert_eq!(mode(&target), 0o775);
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure(&shared.join("alias/ardia-gpui")).unwrap();
        assert_eq!(mode(&target), 0o700);
    }

    #[test]
    fn a_folder_under_an_ancestor_others_can_swap_is_left_alone() {
        let (_root, real) = real_temp();
        let shared = real.join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).unwrap();
        let dir = shared.join("ardia-gpui");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).unwrap();
        ensure(&dir).unwrap();
        assert_eq!(mode(&dir), 0o775);
    }
}
