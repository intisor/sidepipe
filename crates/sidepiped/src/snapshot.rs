use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const FORBIDDEN_FILE_NAMES: &[&str] = &[
    "cookies",
    "login data",
    "login data for account",
    "web data",
    "local state",
];

/// Ephemeral read-only snapshot of a live SQLite DB (+ `-wal` / `-shm`).
/// Guarantees deletion of the temp snapshot directory on drop.
pub struct SqliteSnapshot {
    temp_dir: PathBuf,
    db_copy: PathBuf,
}

impl SqliteSnapshot {
    pub fn create(source_db: &Path) -> Result<Self> {
        let file_name = source_db
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if FORBIDDEN_FILE_NAMES.contains(&file_name.as_str()) {
            bail!(
                "refusing to snapshot forbidden credential file: {}",
                source_db.display()
            );
        }
        if !source_db.exists() {
            bail!("snapshot source does not exist: {}", source_db.display());
        }

        let temp_dir = std::env::temp_dir().join(format!("sidepipe-snap-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).with_context(|| {
            format!("failed to create temp snapshot dir {}", temp_dir.display())
        })?;

        let db_name = source_db
            .file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("snapshot.db"));
        let db_copy = temp_dir.join(db_name);

        if let Err(e) = copy_with_retry(source_db, &db_copy) {
            let _ = std::fs::remove_dir_all(&temp_dir);
            return Err(e);
        }

        for suffix in ["-wal", "-shm"] {
            let mut sidecar = source_db.as_os_str().to_os_string();
            sidecar.push(suffix);
            let sidecar_path = PathBuf::from(sidecar);
            if sidecar_path.exists() {
                let mut dst = db_copy.as_os_str().to_os_string();
                dst.push(suffix);
                let _ = std::fs::copy(&sidecar_path, PathBuf::from(dst));
            }
        }

        Ok(Self { temp_dir, db_copy })
    }

    pub fn open_readonly(&self) -> Result<Connection> {
        let conn = Connection::open_with_flags(
            &self.db_copy,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| {
            format!(
                "failed to open snapshot read-only: {}",
                self.db_copy.display()
            )
        })?;
        Ok(conn)
    }
}

impl Drop for SqliteSnapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.temp_dir);
    }
}

fn copy_with_retry(src: &Path, dst: &Path) -> Result<()> {
    match std::fs::copy(src, dst) {
        Ok(_) => Ok(()),
        Err(_) => {
            std::thread::sleep(std::time::Duration::from_millis(100));
            std::fs::copy(src, dst).with_context(|| {
                format!(
                    "failed to copy {} to {} (after retry)",
                    src.display(),
                    dst.display()
                )
            })?;
            Ok(())
        }
    }
}
