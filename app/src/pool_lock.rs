#![cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use fs2::FileExt;

/// Exclusive cross-process lock over the pool directory. The relay host service
/// and the UI engine are separate processes and must never open the same pool.
pub struct PoolLock {
    file: File,
}

impl PoolLock {
    pub fn try_acquire(data_dir: &Path) -> Result<Option<Self>> {
        let path = lock_path(data_dir);
        let file = open_lock_file(&path)?;
        match file.try_lock_exclusive() {
            Ok(()) => Ok(Some(Self { file })),
            Err(_) => Ok(None),
        }
    }

    pub fn acquire(data_dir: &Path, wait: Duration) -> Result<Self> {
        let path = lock_path(data_dir);
        let file = open_lock_file(&path)?;
        let deadline = Instant::now() + wait;
        loop {
            match file.try_lock_exclusive() {
                Ok(()) => return Ok(Self { file }),
                Err(error) if Instant::now() < deadline => {
                    let _ = error;
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!("pool is held by another Toloo process ({})", path.display())
                    });
                }
            }
        }
    }
}

impl Drop for PoolLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

fn lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join("pool.lock")
}

fn open_lock_file(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_lock_waits_until_the_first_is_dropped() {
        let dir = std::env::temp_dir().join(format!(
            "toloo-pool-lock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let first = PoolLock::try_acquire(&dir).unwrap().expect("first lock");
        assert!(PoolLock::try_acquire(&dir).unwrap().is_none());
        assert!(PoolLock::acquire(&dir, Duration::from_millis(50)).is_err());
        drop(first);
        let second = PoolLock::try_acquire(&dir).unwrap().expect("lock freed");
        drop(second);
        let _ = std::fs::remove_dir_all(dir);
    }
}
