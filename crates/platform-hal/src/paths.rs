use anyhow::{Context, Result};
use directories::ProjectDirs;
use std::fs;
use std::path::PathBuf;
use tracing::{info, warn};

pub const APP_QUALIFIER: &str = "com";
pub const APP_ORGANIZATION: &str = "fastdb";
pub const APP_NAME: &str = "FastDB";

/// Returns project directories (config, cache, data)
pub fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from(APP_QUALIFIER, APP_ORGANIZATION, APP_NAME)
}

/// Returns the configuration directory for FastDB
pub fn config_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("FASTDB_CONFIG_DIR").filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    if let Some(proj) = project_dirs() {
        proj.config_dir().to_path_buf()
    } else {
        #[cfg(target_os = "macos")]
        {
            dirs_fallback_home().join("Library/Application Support/FastDB")
        }
        #[cfg(not(target_os = "macos"))]
        {
            dirs_fallback_home().join(".config/fastdb")
        }
    }
}

/// Returns the cache directory for FastDB
pub fn cache_dir() -> PathBuf {
    if let Some(proj) = project_dirs() {
        proj.cache_dir().to_path_buf()
    } else {
        #[cfg(target_os = "macos")]
        {
            dirs_fallback_home().join("Library/Caches/FastDB")
        }
        #[cfg(not(target_os = "macos"))]
        {
            dirs_fallback_home().join(".cache/fastdb")
        }
    }
}

/// Returns the directory used for downloaded update archives and installers
pub fn updates_dir() -> PathBuf {
    cache_dir().join("updates")
}

/// Returns the user's Downloads directory (fallback to $HOME/Downloads)
pub fn downloads_dir() -> PathBuf {
    if let Some(dirs) = directories::UserDirs::new()
        && let Some(download) = dirs.download_dir()
    {
        return download.to_path_buf();
    }
    dirs_fallback_home().join("Downloads")
}

/// Returns the spill-to-disk directory.
///
/// CRITICAL:
/// - On Linux: Never write spill files to `/tmp` because `/tmp` is typically mounted
///   as `tmpfs` in RAM! Use `/var/tmp/fastdb-<uid>` instead. The directory is private
///   to one user, so a second account never trips over another user's directory.
///   Without `/proc` the cache directory is used.
/// - On macOS: Use `$TMPDIR/fastdb` or `std::env::temp_dir().join("fastdb")`.
pub fn spill_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        match linux_uid() {
            Some(uid) => PathBuf::from(format!("/var/tmp/fastdb-{uid}")),
            None => cache_dir().join("spill"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::temp_dir().join("fastdb")
    }
}

/// Effective UID of this process from `/proc/self/status` (`Uid: real eff saved fs`),
/// which stays accurate even when `PR_SET_DUMPABLE` is disabled (where `/proc/self`
/// itself is owned by root).
#[cfg(target_os = "linux")]
fn linux_uid() -> Option<u32> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    parse_proc_status_euid(&status)
}

#[cfg(any(target_os = "linux", test))]
fn parse_proc_status_euid(status: &str) -> Option<u32> {
    let uid_line = status.lines().find(|line| line.starts_with("Uid:"))?;
    uid_line.split_whitespace().nth(2)?.parse().ok()
}

/// Ensure the spill directory exists
pub fn ensure_spill_dir() -> Result<PathBuf> {
    let dir = spill_dir();
    ensure_private_dir(&dir)?;
    Ok(dir)
}

/// Creates `dir` with mode 0700 and rejects a symlink or a directory owned by
/// another user, so spill files and logs never land somewhere others control.
#[cfg(unix)]
fn ensure_private_dir(dir: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("Failed to create spill directory: {}", dir.display()))?;
    let meta = fs::symlink_metadata(dir)
        .with_context(|| format!("Failed to inspect spill directory: {}", dir.display()))?;
    anyhow::ensure!(
        meta.is_dir(),
        "Spill path is not a directory: {}",
        dir.display()
    );
    // A directory made by someone else is not ours to use.
    #[cfg(target_os = "linux")]
    if let Some(own_uid) = linux_uid() {
        use std::os::unix::fs::MetadataExt;
        anyhow::ensure!(
            meta.uid() == own_uid,
            "Spill directory is owned by another user: {}",
            dir.display()
        );
    }
    if meta.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("Failed to restrict spill directory: {}", dir.display()))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn ensure_private_dir(dir: &std::path::Path) -> Result<()> {
    fs::create_dir_all(dir)
        .with_context(|| format!("Failed to create spill directory: {}", dir.display()))
}

fn cleanup_spill_dir(dir: &std::path::Path, require_owner: Option<u32>) -> usize {
    let Ok(dir_meta) = fs::symlink_metadata(dir) else {
        return 0;
    };
    if !dir_meta.is_dir() {
        return 0;
    }

    let mut removed = 0;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            if let Some(uid) = require_owner {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if meta.uid() != uid {
                        continue;
                    }
                }
                #[cfg(not(unix))]
                let _ = uid;
            }
            if path.extension().is_some_and(|ext| ext == "spill") {
                if let Err(e) = fs::remove_file(&path) {
                    warn!("Failed to remove old spill file {}: {}", path.display(), e);
                } else {
                    removed += 1;
                }
            }
        }
    }
    removed
}

/// Automatically clean up abandoned `.spill` files on app startup
pub fn cleanup_old_spill_files() -> Result<usize> {
    let dir = spill_dir();
    // Opportunistically sweep our own abandoned spill files from the legacy shared
    // `/var/tmp/fastdb` directory if it still exists.
    #[cfg(target_os = "linux")]
    let removed = cleanup_spill_dir(&dir, None)
        + linux_uid().map_or(0, |uid| {
            cleanup_spill_dir(std::path::Path::new("/var/tmp/fastdb"), Some(uid))
        });
    #[cfg(not(target_os = "linux"))]
    let removed = cleanup_spill_dir(&dir, None);

    if removed > 0 {
        info!(
            "Cleaned up {} old spill files from {}",
            removed,
            dir.display()
        );
    }

    Ok(removed)
}

fn dirs_fallback_home() -> PathBuf {
    std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_spill_dir_convention() {
        let dir = spill_dir();
        #[cfg(target_os = "linux")]
        {
            let uid = linux_uid().expect("/proc/self is readable");
            assert_eq!(dir, PathBuf::from(format!("/var/tmp/fastdb-{uid}")));
        }
        #[cfg(target_os = "macos")]
        {
            assert!(dir.ends_with("fastdb"));
        }
    }

    #[test]
    fn test_cleanup_old_spill_files() {
        let temp_dir = tempfile::tempdir().unwrap();
        let spill_file = temp_dir.path().join("test.spill");
        let keep_file = temp_dir.path().join("keep.txt");
        fs::write(&spill_file, b"test").unwrap();
        fs::write(&keep_file, b"keep").unwrap();
        assert_eq!(cleanup_spill_dir(temp_dir.path(), None), 1);
        assert!(!spill_file.exists());
        assert!(keep_file.exists());
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_spill_dir_respects_required_owner() {
        use std::os::unix::fs::MetadataExt;
        let temp_dir = tempfile::tempdir().unwrap();
        let spill_file = temp_dir.path().join("owned.spill");
        fs::write(&spill_file, b"test").unwrap();
        let owner = fs::metadata(&spill_file).unwrap().uid();

        assert_eq!(
            cleanup_spill_dir(temp_dir.path(), Some(owner.wrapping_add(1))),
            0
        );
        assert!(
            spill_file.exists(),
            "another user's spill file stays untouched"
        );

        assert_eq!(cleanup_spill_dir(temp_dir.path(), Some(owner)), 1);
        assert!(!spill_file.exists());
    }

    #[test]
    fn parses_effective_uid_from_proc_status() {
        let sample = "Name:\tfastdb\nUid:\t1000\t1001\t1001\t1001\nGid:\t1000\t1000\t1000\t1000\n";
        assert_eq!(parse_proc_status_euid(sample), Some(1001));
        assert_eq!(parse_proc_status_euid("Name:\tfastdb\n"), None);
        assert_eq!(parse_proc_status_euid("Uid:\t1000\n"), None);
        assert_eq!(parse_proc_status_euid("Uid:\t1000\tabc\t0\t0\n"), None);
    }

    #[test]
    fn test_updates_and_downloads_dir() {
        let u_dir = updates_dir();
        assert!(u_dir.ends_with("updates"));

        let d_dir = downloads_dir();
        assert!(!d_dir.as_os_str().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn private_dir_is_created_0700_and_tightened() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("a/spill");
        ensure_private_dir(&dir).unwrap();
        let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        ensure_private_dir(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn private_dir_rejects_symlink() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        fs::create_dir(&target).unwrap();
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(ensure_private_dir(&link).is_err());
    }
}
