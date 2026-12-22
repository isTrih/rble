//! A live viewer keeps a private directory even if the member clears cached
//! media. If the process is killed, the OS releases the lock so a subsequent
//! cleanup can reclaim the abandoned export without touching another viewer.
use super::{Result, ensure_directory};
use std::{
    fs::{self, File},
    path::Path,
};
use tempfile::{NamedTempFile, TempDir};

const MARKER: &str = ".rble-view";

pub(super) struct View {
    // Drop the file before removing its directory (especially on Windows).
    _lease: Option<File>,
    directory: TempDir,
}

impl View {
    pub fn new(parent: &Path) -> Result<Self> {
        ensure_directory(parent, true)?;
        let directory = tempfile::Builder::new()
            .prefix("view-")
            .tempdir_in(parent)?;
        // Publish the marker only *after* locking. If locking is unavailable
        // normal TempDir cleanup still works and other viewers skip this path.
        let lease = NamedTempFile::new_in(directory.path())
            .ok()
            .and_then(|temp| {
                temp.as_file().try_lock().ok()?;
                temp.persist(directory.path().join(MARKER)).ok()
            });
        Ok(Self {
            _lease: lease,
            directory,
        })
    }

    pub fn path(&self) -> &Path {
        self.directory.path()
    }
}

pub(super) fn reclaim(parent: &Path) {
    if !fs::symlink_metadata(parent).is_ok_and(|m| m.is_dir()) {
        return;
    }
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir())
            || !entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("view-"))
        {
            continue;
        }
        let dir = entry.path();
        let marker = dir.join(MARKER);
        if !fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file() && m.len() == 0) {
            continue;
        }
        let Ok(lease) = File::options().read(true).write(true).open(&marker) else {
            continue;
        };
        if lease.try_lock().is_err() {
            continue;
        }
        let mut removed = true;
        for part in [
            "primary.image",
            "primary.mp4",
            "primary.webm",
            "faststart.mp4",
            "view.png",
        ] {
            let file = dir.join(part);
            if fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
                removed &= fs::remove_file(file).is_ok();
            }
        }
        // A render lease can contain only named derivatives, never user exports.
        if let Ok(files) = fs::read_dir(&dir) {
            for file in files.flatten() {
                if file.file_type().is_ok_and(|t| t.is_file())
                    && file.file_name().to_str().is_some_and(super::legacy_name)
                {
                    removed &= fs::remove_file(file.path()).is_ok();
                }
            }
        }
        drop(lease);
        if removed {
            let _ = fs::remove_file(marker);
            let _ = fs::remove_dir(dir); // Never recursively delete an unknown file.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reclaim_only_abandoned_viewer_files() {
        let root = tempfile::tempdir().unwrap();
        let live = View::new(root.path()).unwrap();
        let playing = live.path().join("primary.mp4");
        fs::write(&playing, b"playing").unwrap();
        let abandoned = View::new(root.path()).unwrap();
        let path = abandoned.directory.keep();
        fs::write(path.join("view.png"), b"copy").unwrap();
        let unknown = root.path().join("view-unrelated");
        fs::create_dir(&unknown).unwrap();
        fs::write(unknown.join("primary.image"), b"unrelated").unwrap();
        let mixed = View::new(root.path()).unwrap();
        let remaining = mixed.directory.keep();
        fs::write(remaining.join("view.png"), b"temporary").unwrap();
        fs::write(remaining.join("keep.me"), b"preserve").unwrap();
        drop(mixed._lease);
        assert!(abandoned._lease.is_some());
        reclaim(root.path());
        assert!(path.exists());
        drop(abandoned._lease);
        reclaim(root.path());
        assert!(!path.exists());
        assert!(unknown.join("primary.image").exists());
        assert!(!remaining.join("view.png").exists());
        assert_eq!(fs::read(remaining.join("keep.me")).unwrap(), b"preserve");
        assert!(playing.exists());
        drop(live);
        assert!(!playing.exists());
    }
}
