use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub size: u64,
    pub modified: SystemTime,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub files: BTreeMap<PathBuf, FileInfo>,
    pub bytes: u64,
    pub errors: u64,
}

impl Snapshot {
    pub(crate) fn update(&mut self, path: PathBuf, info: Option<FileInfo>) {
        let old = match info {
            Some(info) => {
                self.bytes += info.size;
                self.files.insert(path, info)
            }
            None => self.files.remove(&path),
        };
        if let Some(old) = old {
            self.bytes -= old.size;
        }
    }
}

pub(crate) fn markdown(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().ends_with(b".md"))
}

pub(crate) fn metadata(path: &Path) -> io::Result<Option<FileInfo>> {
    let attrs = match fs::symlink_metadata(path) {
        Ok(attrs) => attrs,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    if !attrs.is_file() || !markdown(path) {
        return Ok(None);
    }
    Ok(Some(FileInfo {
        size: attrs.len(),
        modified: attrs.modified()?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_updates_and_deletes_preserve_totals() {
        let mut index = Snapshot::default();
        let path = PathBuf::from("a.md");
        for size in [10, 10, 4] {
            index.update(
                path.clone(),
                Some(FileInfo {
                    size,
                    modified: SystemTime::UNIX_EPOCH,
                }),
            );
            assert_eq!((index.files.len(), index.bytes), (1, size));
        }
        let copy = index.clone();
        index.update(path.clone(), None);
        index.update(path, None);
        assert_eq!((index.files.len(), index.bytes), (0, 0));
        assert_eq!(copy.bytes, 4);
    }
    #[test]
    fn only_regular_lowercase_markdown() {
        let root = tempfile::tempdir().unwrap();
        for name in ["a.md", ".md", "a.MD", "b.txt"] {
            let path = root.path().join(name);
            fs::write(&path, "я").unwrap();
            assert_eq!(
                metadata(&path).unwrap().map(|f| f.size),
                name.ends_with(".md").then_some(2)
            );
        }
        let dir = root.path().join("folder.md");
        fs::create_dir(&dir).unwrap();
        assert_eq!(metadata(&dir).unwrap(), None);
    }
}
