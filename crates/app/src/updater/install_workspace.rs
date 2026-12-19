use anyhow::{Context, Result};
use std::{fs, path::Path};

/// Exclusive hold on the update installation workspace, released when dropped.
#[derive(Debug)]
pub(super) struct InstallLock(fs::File);

impl Drop for InstallLock {
    // A child spawned while the lock is held can inherit a copy of the descriptor until
    // it execs, and the OS lock only goes away with the last copy, so unlock explicitly.
    fn drop(&mut self) {
        if let Err(error) = self.0.unlock() {
            tracing::warn!("Cannot release update installation lock: {error}");
        }
    }
}

/// Keep the lock file at a stable pathname. Dropping the guard releases the OS lock; if
/// an installer process exits unexpectedly, the OS releases it once every descriptor closes.
pub(super) fn acquire(updates: &Path) -> Result<InstallLock> {
    fs::create_dir_all(updates).context("Cannot create update workspace")?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(updates.join("install.lock"))
        .context("Cannot open update installation lock")?;
    match lock.try_lock() {
        Ok(()) => Ok(InstallLock(lock)),
        Err(error @ fs::TryLockError::WouldBlock) => {
            Err(error).context("Another FastDB process is already installing an update")
        }
        Err(error) => Err(error).context("Cannot lock update installation"),
    }
}

pub(super) fn new_stage(updates: &Path) -> Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix("install-")
        .tempdir_in(updates)
        .context("Cannot create private update staging directory")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_the_lock_releases_it_while_a_child_still_holds_the_descriptor() {
        let root = tempfile::tempdir().unwrap();
        let lock = acquire(root.path()).unwrap();
        // Stands in for a child process that inherited the descriptor and has not exec'd yet.
        let inherited = lock.0.try_clone().unwrap();
        drop(lock);
        let next = acquire(root.path());
        assert!(next.is_ok(), "{:#}", next.err().unwrap());
        drop(inherited);
    }
}
