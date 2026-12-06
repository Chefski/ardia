use std::collections::HashMap;
use std::path::PathBuf;

use parking_lot::RwLock;

pub const PROBE_EXTENSIONS: &[&str] = &["tsx", "ts", "jsx", "js", "mjs"];

pub trait ModuleSource: Send + Sync {
    fn read(&self, path: &str) -> Option<String>;

    fn exists(&self, path: &str) -> bool {
        self.read(path).is_some()
    }
}

#[derive(Default)]
pub struct MemorySource {
    files: RwLock<HashMap<String, String>>,
}

impl MemorySource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(self, path: impl Into<String>, source: impl Into<String>) -> Self {
        self.insert(path, source);
        self
    }

    pub fn insert(&self, path: impl Into<String>, source: impl Into<String>) {
        self.files.write().insert(path.into(), source.into());
    }
}

impl ModuleSource for MemorySource {
    fn read(&self, path: &str) -> Option<String> {
        self.files.read().get(path).cloned()
    }

    fn exists(&self, path: &str) -> bool {
        self.files.read().contains_key(path)
    }
}

pub struct DirectorySource {
    root: PathBuf,
}

impl DirectorySource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn locate(&self, path: &str) -> Option<PathBuf> {
        let mut located = self.root.clone();
        for part in path.split('/') {
            if !is_safe_component(part) {
                return None;
            }
            located.push(part);
        }
        Some(located)
    }
}

impl ModuleSource for DirectorySource {
    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.locate(path)?).ok()
    }

    fn exists(&self, path: &str) -> bool {
        self.locate(path).is_some_and(|located| located.is_file())
    }
}

fn is_safe_component(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && !part.contains(['\\', ':', '\0'])
        && !part.starts_with('~')
}

pub fn normalize(base: &str, name: &str) -> Option<String> {
    if name.is_empty() || name.contains(['\\', '\0']) || name.len() > 1024 {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    let relative = name.starts_with("./") || name.starts_with("../");
    if relative && let Some((directory, _)) = base.rsplit_once('/') {
        parts.extend(directory.split('/').filter(|part| !part.is_empty()));
    }
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => {
                if other.contains(':') {
                    return None;
                }
                parts.push(other);
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub fn probe(source: &dyn ModuleSource, path: &str) -> Option<String> {
    if source.exists(path) {
        return Some(path.to_owned());
    }
    for extension in PROBE_EXTENSIONS {
        let candidate = format!("{path}.{extension}");
        if source.exists(&candidate) {
            return Some(candidate);
        }
    }
    for extension in PROBE_EXTENSIONS {
        let candidate = format!("{path}/index.{extension}");
        if source.exists(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_resolve_against_the_importer() {
        assert_eq!(normalize("ui/a.tsx", "./b").as_deref(), Some("ui/b"));
        assert_eq!(
            normalize("ui/deep/a.tsx", "../b.ts").as_deref(),
            Some("ui/b.ts")
        );
        assert_eq!(normalize("a.tsx", "./b").as_deref(), Some("b"));
        assert_eq!(
            normalize("<ardia>", "main.tsx").as_deref(),
            Some("main.tsx")
        );
        assert_eq!(normalize("a.tsx", "../escape"), None);
        assert_eq!(normalize("a.tsx", "c:/windows"), None);
        assert_eq!(normalize("a.tsx", "a\\b"), None);
    }

    #[test]
    fn probing_finds_extensions_and_index_files() {
        let source = MemorySource::new()
            .with("a.tsx", "")
            .with("lib/index.ts", "");
        assert_eq!(probe(&source, "a").as_deref(), Some("a.tsx"));
        assert_eq!(probe(&source, "lib").as_deref(), Some("lib/index.ts"));
        assert_eq!(probe(&source, "missing"), None);
    }

    #[test]
    fn directory_source_refuses_escapes() {
        let source = DirectorySource::new(std::env::temp_dir());
        assert!(source.locate("../etc/passwd").is_none());
        assert!(source.locate("a/./b").is_none());
        assert!(source.locate("ok/file.ts").is_some());
    }
}
