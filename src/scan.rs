use crate::index::markdown;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct Scan {
    pub files: BTreeSet<PathBuf>,
    pub dirs: BTreeSet<PathBuf>,
    pub denied: BTreeSet<PathBuf>,
}

impl Scan {
    pub fn protects(&self, path: &Path) -> bool {
        path.ancestors()
            .any(|ancestor| self.denied.contains(ancestor))
    }
    fn handle(&mut self, path: &Path, error: io::Error) -> io::Result<()> {
        match error.kind() {
            io::ErrorKind::PermissionDenied => {
                self.denied.insert(path.to_owned());
            }
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {}
            _ => return Err(error),
        }
        Ok(())
    }
}

// Register before listing each directory so changes during discovery are queued.
pub(crate) fn scan(
    root: &Path,
    mut watch: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<Scan> {
    let mut result = Scan::default();
    let mut pending = vec![root.to_owned()];
    while let Some(path) = pending.pop() {
        let attrs = match fs::symlink_metadata(&path) {
            Ok(attrs) => attrs,
            Err(e) => {
                result.handle(&path, e)?;
                continue;
            }
        };
        if attrs.is_dir() {
            result.dirs.insert(path.clone());
            if let Err(e) = watch(&path) {
                result.handle(&path, e)?;
            }
            match fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(entry) => pending.push(entry.path()),
                            Err(e) => result.handle(&path, e)?,
                        }
                    }
                }
                Err(e) => result.handle(&path, e)?,
            }
        } else if attrs.is_file() && markdown(&path) {
            result.files.insert(path);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn denied_subtree_keeps_only_its_own_prefix() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("docs");
        fs::create_dir(&dir).unwrap();
        fs::write(root.path().join("outside.md"), "ok").unwrap();
        let scan = scan(root.path(), |path| {
            if path == dir {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                Ok(())
            }
        })
        .unwrap();
        assert!(scan.protects(&dir.join("old.md")));
        assert!(!scan.protects(&root.path().join("docs2/old.md")));
        assert!(scan.files.contains(&root.path().join("outside.md")));
    }
}
