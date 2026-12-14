//! Persistent install receipts shared by the updater and the independent boot guard.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub fn sibling(target: &Path, suffix: &str) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Identity {
    dev: u64,
    ino: u64,
    hash: String,
}

impl Identity {
    // Replacement may safely discard a damaged trial, never an unrelated file.
    fn same_file(&self, path: &Path) -> io::Result<bool> {
        let meta = path.symlink_metadata()?;
        Ok(meta.is_file()
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.dev() == self.dev
            && meta.ino() == self.ino)
    }
}

fn identity(path: &Path) -> io::Result<Identity> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file()
        || meta.mode() & 0o6022 != 0
        || meta.mode() & 0o500 != 0o500
        || meta.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(io::Error::other("Untrusted update executable"));
    }
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(Identity {
        dev: meta.dev(),
        ino: meta.ino(),
        hash: format!("{:x}", hash.finalize()),
    })
}

#[derive(Serialize, Deserialize)]
pub struct Trial {
    old: Identity,
    new: Identity,
}

fn sync(target: &Path) -> io::Result<()> {
    File::open(target.parent().ok_or(io::ErrorKind::InvalidInput)?)?.sync_all()
}

impl Trial {
    pub fn stage(target: &Path, next: &Path, pin: &str) -> io::Result<Self> {
        let trial = Self {
            old: identity(target)?,
            new: identity(next)?,
        };
        if trial.new.hash != pin
            || trial.old == trial.new
            || sibling(target, ".previous").try_exists()?
        {
            return Err(io::Error::other("Update receipt conflict"));
        }
        let mut f =
            tempfile::NamedTempFile::new_in(target.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        f.write_all(&serde_json::to_vec(&trial)?)?;
        f.as_file().sync_all()?;
        f.persist_noclobber(sibling(target, ".pending"))?;
        sync(target)?;
        Ok(trial)
    }

    /// Locate a trial and verify the previous file and the trial inode.
    /// Call [`Self::intact`] under the guard lock before launching the candidate.
    ///
    /// # Errors
    /// Rejects untrusted receipts, changed identities and invalid backup files.
    pub fn pending(target: &Path) -> io::Result<Option<Self>> {
        let path = sibling(target, ".pending");
        let meta = match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        if !meta.is_file()
            || meta.mode() & 0o077 != 0
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.len() > 2048
        {
            return Err(io::Error::other("Untrusted update receipt"));
        }
        let trial: Self = serde_json::from_reader(File::open(path)?)?;
        let prev = sibling(target, ".previous");
        if trial.old.same_file(target)? && identity(target)? == trial.old {
            // Power loss before replacement, or during rollback cleanup.
            if prev.try_exists()? {
                if identity(&prev)? != trial.old {
                    return Err(io::Error::other("Unrelated backup"));
                }
                fs::remove_file(prev)?;
            }
            trial.clear(target)?;
            return Ok(None);
        }
        if !trial.new.same_file(target)? || identity(&prev)? != trial.old {
            return Err(io::Error::other("Update files changed during trial"));
        }
        Ok(Some(trial))
    }

    /// Validate the digest again under the guard lock before executing a trial.
    ///
    /// # Errors
    /// Returns an error for a replaced trial. In-place damage returns false.
    pub fn intact(&self, target: &Path) -> io::Result<bool> {
        if !self.new.same_file(target)? {
            return Err(io::Error::other("Trial executable was replaced"));
        }
        Ok(identity(target).is_ok_and(|current| current == self.new))
    }

    fn clear(&self, target: &Path) -> io::Result<()> {
        fs::remove_file(sibling(target, ".pending"))?;
        sync(target)
    }

    /// Confirm an intact trial or restore a verified backup over its original trial inode.
    ///
    /// # Errors
    /// Rejects changed file identities or a damaged backup and propagates filesystem errors.
    pub fn finish(&self, target: &Path, healthy: bool) -> io::Result<()> {
        let prev = sibling(target, ".previous");
        if !self.new.same_file(target)?
            || (healthy && identity(target)? != self.new)
            || identity(&prev)? != self.old
        {
            return Err(io::Error::other("Update identity mismatch"));
        }
        if healthy {
            // A crash after clearing leaves a harmless backup, never a
            // pending update that points to a missing backup.
            self.clear(target)?;
            fs::remove_file(prev)?;
        } else {
            fs::rename(prev, target)?;
            sync(target)?;
            self.clear(target)?;
        }
        sync(target)
    }
}
