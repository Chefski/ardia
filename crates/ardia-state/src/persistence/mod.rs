pub mod documents;
pub mod guard;
pub mod migrations;
pub mod pin_guard;
pub mod session;

use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const PRIVATE_FILE_MODE: u32 = 0o600;
pub const PRIVATE_FOLDER_MODE: u32 = 0o700;

pub use guard::{JsonProblem, Limits};

pub const DATA_DIR_ENV: &str = "ARDIA_DATA_DIR";

#[derive(Debug, thiserror::Error)]
pub enum PersistError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("the document isn't usable: {}", .0.code())]
    Json(JsonProblem),
    #[error("{0} is not a plain document name")]
    BadName(String),
    #[error("the folder is closed to writes: the app no longer owns it")]
    Fenced,
}

#[derive(Debug, Default)]
pub struct WriteFence {
    closed: parking_lot::Mutex<bool>,
}

impl WriteFence {
    pub fn commit<T>(&self, write: impl FnOnce() -> io::Result<T>) -> Result<T, PersistError> {
        let closed = self.closed.lock();
        if *closed {
            return Err(PersistError::Fenced);
        }
        write().map_err(PersistError::from)
    }

    pub fn close(&self, wait: std::time::Duration) -> bool {
        match self.closed.try_lock_for(wait) {
            Some(mut closed) => {
                *closed = true;
                true
            }
            None => false,
        }
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.lock()
    }
}

#[cfg(any(test, feature = "test-hooks"))]
type RenamePause = (
    PathBuf,
    std::sync::mpsc::Sender<()>,
    std::sync::mpsc::Receiver<()>,
);

#[cfg(any(test, feature = "test-hooks"))]
static PAUSE_BEFORE_RENAME: parking_lot::Mutex<Vec<RenamePause>> =
    parking_lot::Mutex::new(Vec::new());

#[cfg(any(test, feature = "test-hooks"))]
static PAUSE_AFTER_ADMISSION: parking_lot::Mutex<Vec<RenamePause>> =
    parking_lot::Mutex::new(Vec::new());

#[cfg(any(test, feature = "test-hooks"))]
fn arm_pause(
    slot: &parking_lot::Mutex<Vec<RenamePause>>,
    root: &Path,
) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel();
    let mut pauses = slot.lock();
    pauses.retain(|(paused, _, _)| paused != root);
    pauses.push((root.to_path_buf(), reached_tx, resume_rx));
    (reached_rx, resume_tx)
}

#[cfg(any(test, feature = "test-hooks"))]
pub fn pause_next_rename_in(
    root: &Path,
) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
    arm_pause(&PAUSE_BEFORE_RENAME, root)
}

#[cfg(any(test, feature = "test-hooks"))]
pub fn pause_next_admitted_rename_in(
    root: &Path,
) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
    arm_pause(&PAUSE_AFTER_ADMISSION, root)
}

#[cfg(any(test, feature = "test-hooks"))]
fn pause_here(slot: &parking_lot::Mutex<Vec<RenamePause>>, root: &Path) {
    let pause = {
        let mut pauses = slot.lock();
        pauses
            .iter()
            .position(|(paused, _, _)| paused == root)
            .map(|found| pauses.swap_remove(found))
    };
    if let Some((_, reached, resume)) = pause {
        let _ = reached.send(());
        let _ = resume.recv();
    }
}

#[derive(Clone, Debug)]
pub struct DataDir {
    root: PathBuf,
    fence: std::sync::Arc<WriteFence>,
}

impl PartialEq for DataDir {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
    }
}

impl Eq for DataDir {}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static ASIDE_COUNTER: AtomicU64 = AtomicU64::new(0);
const ASIDE_ATTEMPTS: usize = 16;

fn not_regular() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")
}

fn open_regular(path: &Path) -> io::Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    match options.open(path) {
        Ok(file) if file.metadata()?.is_file() => Ok(Some(file)),
        Ok(_) => Err(not_regular()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn aside_name(name: &str, now: i64, n: u64) -> String {
    format!(
        "{}-unreadable-{now}-{n}.json",
        name.strip_suffix(".json").unwrap_or(name)
    )
}

fn private_new_file() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(PRIVATE_FILE_MODE);
    }
    options
}

fn create_private_root(root: &Path) -> io::Result<()> {
    if root.is_dir() {
        return Ok(());
    }
    if let Some(parent) = root
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(PRIVATE_FOLDER_MODE);
        builder
    };
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    match builder.create(root) {
        Err(problem) if problem.kind() != io::ErrorKind::AlreadyExists => Err(problem),
        _ => Ok(()),
    }
}

fn plain_name(name: &str) -> Result<&str, PersistError> {
    let ok = !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0'])
        && !name.starts_with('.');
    if ok {
        Ok(name)
    } else {
        Err(PersistError::BadName(name.to_owned()))
    }
}

impl DataDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        DataDir {
            root: root.into(),
            fence: std::sync::Arc::default(),
        }
    }

    pub fn fence(&self) -> &std::sync::Arc<WriteFence> {
        &self.fence
    }

    pub fn from_env() -> Option<Self> {
        std::env::var_os(DATA_DIR_ENV)
            .filter(|v| !v.is_empty())
            .map(DataDir::new)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, name: &str) -> Result<PathBuf, PersistError> {
        Ok(self.root.join(plain_name(name)?))
    }

    pub fn config_dir(&self) -> PathBuf {
        self.root.join("config")
    }

    #[cfg_attr(debug_assertions, track_caller)]
    pub fn read(&self, name: &str, max_bytes: usize) -> Result<Option<Vec<u8>>, PersistError> {
        ardia_profile::strict::blocking(ardia_profile::strict::Blocking::File);
        let Some(file) = open_regular(&self.path(name)?)? else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > max_bytes {
            return Err(PersistError::Json(JsonProblem::TooLarge));
        }
        Ok(Some(bytes))
    }

    #[cfg_attr(debug_assertions, track_caller)]
    pub fn read_json(&self, name: &str, limits: Limits) -> Result<Option<Value>, PersistError> {
        match self.read(name, limits.max_bytes)? {
            Some(bytes) => guard::parse(&bytes, limits)
                .map(Some)
                .map_err(PersistError::Json),
            None => Ok(None),
        }
    }

    pub fn exists(&self, name: &str) -> bool {
        self.path(name).is_ok_and(|p| p.exists())
    }

    #[cfg_attr(debug_assertions, track_caller)]
    pub fn write_atomic(&self, name: &str, bytes: &[u8]) -> Result<(), PersistError> {
        ardia_profile::strict::blocking(ardia_profile::strict::Blocking::File);
        let target = self.path(name)?;
        create_private_root(&self.root)?;
        let temp = self.root.join(format!(
            ".{name}.{}.{}.tmp",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let staged = (|| {
            let mut file = private_new_file().open(&temp)?;
            file.write_all(bytes)?;
            file.sync_all()
        })()
        .map_err(PersistError::from);
        #[cfg(any(test, feature = "test-hooks"))]
        pause_here(&PAUSE_BEFORE_RENAME, &self.root);
        let written = staged.and_then(|()| {
            self.fence.commit(|| {
                #[cfg(any(test, feature = "test-hooks"))]
                pause_here(&PAUSE_AFTER_ADMISSION, &self.root);
                fs::rename(&temp, &target)?;
                if let Ok(dir) = File::open(&self.root) {
                    let _ = dir.sync_all();
                }
                Ok(())
            })
        });
        if written.is_err() {
            let _ = fs::remove_file(&temp);
        }
        written
    }

    #[cfg_attr(debug_assertions, track_caller)]
    pub fn create_new(&self, name: &str, bytes: &[u8]) -> Result<bool, PersistError> {
        ardia_profile::strict::blocking(ardia_profile::strict::Blocking::File);
        let target = self.path(name)?;
        create_private_root(&self.root)?;
        self.fence
            .commit(|| match private_new_file().open(&target) {
                Ok(mut file) => {
                    file.write_all(bytes)?;
                    file.sync_all()?;
                    Ok(true)
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
                Err(e) => Err(e),
            })
    }

    pub fn keep_aside(&self, name: &str, now: i64) -> Result<Option<String>, PersistError> {
        let Some(mut source) = open_regular(&self.path(name)?)? else {
            return Ok(None);
        };
        for _ in 0..ASIDE_ATTEMPTS {
            let aside = aside_name(name, now, ASIDE_COUNTER.fetch_add(1, Ordering::Relaxed) + 1);
            let mut copy = match private_new_file().open(self.path(&aside)?) {
                Ok(copy) => copy,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            };
            let copied = io::copy(&mut source, &mut copy).and_then(|_| copy.sync_all());
            if let Err(e) = copied {
                let _ = fs::remove_file(self.path(&aside)?);
                return Err(e.into());
            }
            return Ok(Some(aside));
        }
        Err(PersistError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no free name for a kept-aside copy",
        )))
    }

    pub fn remove(&self, name: &str) -> Result<bool, PersistError> {
        match fs::remove_file(self.path(name)?) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub fn list(&self, prefix: &str) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with(prefix))
            .collect();
        names.sort();
        names
    }
}

pub const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

pub fn version_field(value: Option<&Value>) -> Option<u64> {
    match value {
        None => Some(0),
        Some(v) => v
            .as_u64()
            .or_else(|| {
                v.as_f64()
                    .filter(|f| {
                        f.is_finite()
                            && *f >= 0.0
                            && f.fract() == 0.0
                            && *f <= MAX_SAFE_INTEGER as f64
                    })
                    .map(|f| f as u64)
            })
            .filter(|n| *n <= MAX_SAFE_INTEGER),
    }
}

pub fn versioned(mut value: Value, field: &str, version: u64) -> Value {
    if let Some(fields) = value.as_object_mut() {
        fields.shift_remove(field);
        fields.insert(field.to_owned(), version.into());
    }
    value
}

#[cfg(test)]
mod tests {

    #[cfg(unix)]
    #[test]
    fn state_files_and_their_folder_are_private_whatever_the_umask_allows() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = |path: &Path| fs::symlink_metadata(path).unwrap().mode() & 0o7777;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ardia-gpui");
        let data = DataDir::new(&root);
        data.write_atomic("session.json", b"{}").unwrap();
        assert_eq!(mode(&root), PRIVATE_FOLDER_MODE);
        assert_eq!(mode(&root.join("session.json")), PRIVATE_FILE_MODE);
        fs::set_permissions(root.join("session.json"), fs::Permissions::from_mode(0o664)).unwrap();
        data.write_atomic("session.json", b"{\"v\":1}").unwrap();
        assert_eq!(mode(&root.join("session.json")), PRIVATE_FILE_MODE);
        assert!(data.create_new("onboarding.json", b"{}").unwrap());
        assert_eq!(mode(&root.join("onboarding.json")), PRIVATE_FILE_MODE);
        let aside = data.keep_aside("session.json", 1).unwrap().unwrap();
        assert_eq!(mode(&root.join(aside)), PRIVATE_FILE_MODE);
    }

    #[test]
    fn a_write_still_running_when_the_fence_closes_is_dropped_not_renamed_in() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::new(dir.path());
        data.write_atomic("session.json", b"before").unwrap();
        let (reached_rx, resume_tx) = pause_next_rename_in(dir.path());
        let slow = data.clone();
        let writer =
            std::thread::spawn(move || slow.write_atomic("session.json", b"after the release"));
        reached_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the slow write reached its rename");
        assert!(
            data.fence().close(std::time::Duration::from_secs(1)),
            "closing waits only for a rename in progress"
        );
        resume_tx.send(()).unwrap();
        let outcome = writer.join().unwrap();
        assert!(matches!(outcome, Err(PersistError::Fenced)), "{outcome:?}");
        assert_eq!(
            std::fs::read(dir.path().join("session.json")).unwrap(),
            b"before"
        );
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(
            left.len(),
            1,
            "the slow write's temp file is gone too: {left:?}"
        );
        assert!(matches!(
            data.create_new("late.json", b"x"),
            Err(PersistError::Fenced)
        ));
    }

    use super::*;

    #[test]
    fn writes_are_atomic_and_names_stay_inside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::new(dir.path());
        data.write_atomic("a.json", b"{}").unwrap();
        data.write_atomic("a.json", b"{\"x\":1}").unwrap();
        assert_eq!(data.read("a.json", 100).unwrap().unwrap(), b"{\"x\":1}");
        assert!(data.list(".").is_empty());
        for bad in [
            "../escape.json",
            "a/b.json",
            ".hidden",
            "",
            "..",
            "nul\0.json",
        ] {
            assert!(
                matches!(data.write_atomic(bad, b"x"), Err(PersistError::BadName(_))),
                "{bad}"
            );
        }
        assert!(matches!(
            data.read("a.json", 3),
            Err(PersistError::Json(JsonProblem::TooLarge))
        ));
        assert_eq!(data.read("missing.json", 10).unwrap(), None);
        assert!(data.create_new("b.json", b"1").unwrap());
        assert!(!data.create_new("b.json", b"2").unwrap());
        let aside = data.keep_aside("b.json", 7).unwrap().unwrap();
        assert!(aside.starts_with("b-unreadable-7-"));
        assert_eq!(data.read(&aside, 10).unwrap().unwrap(), b"1");
        let second = data.keep_aside("b.json", 7).unwrap().unwrap();
        assert_ne!(aside, second, "a second copy never lands on the first");
        assert_eq!(data.keep_aside("missing.json", 7).unwrap(), None);
        assert_eq!(data.list("b").len(), 3);
        assert!(data.remove(&aside).unwrap());
        assert!(!data.remove(&aside).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn special_files_are_refused_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::new(dir.path());
        let fifo = dir.path().join("session.json");
        let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(matches!(
            data.read("session.json", 100),
            Err(PersistError::Io(_))
        ));
        assert!(data.keep_aside("session.json", 1).is_err());
        std::fs::create_dir(dir.path().join("folder.json")).unwrap();
        assert!(data.read("folder.json", 100).is_err());
    }

    #[test]
    fn version_fields_must_be_safe_integers() {
        assert_eq!(version_field(None), Some(0));
        assert_eq!(version_field(Some(&serde_json::json!(11))), Some(11));
        assert_eq!(version_field(Some(&serde_json::json!(-1))), None);
        assert_eq!(version_field(Some(&serde_json::json!(1.5))), None);
        assert_eq!(version_field(Some(&serde_json::json!(12.0))), Some(12));
        assert_eq!(version_field(Some(&serde_json::json!(1e300))), None);
        assert_eq!(version_field(Some(&serde_json::json!(-0.0))), Some(0));
        assert_eq!(version_field(Some(&serde_json::json!("11"))), None);
        assert_eq!(
            versioned(serde_json::json!({"version": 1, "a": 2}), "version", 3),
            serde_json::json!({"a": 2, "version": 3})
        );
    }
}
