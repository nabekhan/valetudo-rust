//! One process-local threshold and a caller-owned output file. Reading by
//! descriptor avoids switching to a different file if its path is replaced.
use crate::{LEVELS, Services, now};
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Clone)]
pub struct Logger(Arc<Mutex<Log>>);

struct Log {
    level: usize,
    file: Option<File>,
    count: u8,
}
const LIMIT: u64 = 4 << 20;

impl Services {
    #[must_use]
    pub fn logger(&self) -> Logger {
        self.logger.clone()
    }
}

impl Logger {
    pub(super) fn new(level: &str) -> Self {
        Self(Arc::new(Mutex::new(Log {
            level: LEVELS.iter().position(|&s| s == level).unwrap_or(2),
            file: None,
            count: 1,
        })))
    }
    fn lock(&self) -> MutexGuard<'_, Log> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub(super) fn set(&self, level: &str) -> bool {
        let Some(index) = LEVELS.iter().position(|&s| s == level) else {
            return false;
        };
        self.lock().level = index;
        true
    }
    #[must_use]
    pub fn level(&self) -> &'static str {
        LEVELS[self.lock().level]
    }
    /// Supply a readable, append-mode file at startup.
    pub fn attach(&self, file: File) {
        self.lock().file = Some(file);
    }
    pub fn close(&self) {
        self.lock().file = None;
    }
    /// # Errors
    /// Returns file read errors to the caller.
    pub fn content(&self) -> io::Result<String> {
        self.snapshot().map(|(text, _)| text)
    }

    /// Read the file and its cache validator under the same rotation lock.
    ///
    /// # Errors
    /// Returns an error when reading the attached descriptor fails.
    pub fn snapshot(&self) -> io::Result<(String, Option<std::time::SystemTime>)> {
        let mut log = self.lock();
        let Some(file) = log.file.as_mut() else {
            return Ok(("\n".into(), None));
        };
        let modified = file.metadata().and_then(|m| m.modified()).ok();
        file.rewind()?;
        let mut out = String::new();
        file.take(LIMIT + 1024 * 1024).read_to_string(&mut out)?;
        Ok((out, modified))
    }
    /// Accepted records in emission order, including rotation warnings.
    #[must_use]
    pub fn record(&self, level: &str, text: &str) -> Vec<String> {
        let mut log = self.lock();
        let Some(index) = LEVELS.iter().position(|&s| s == level) else {
            return vec![];
        };
        if index < log.level {
            return vec![];
        }
        let mut records = Vec::with_capacity(1);
        log.count = (log.count + 1) % 100;
        if log.count == 0
            && let Some(file) = &log.file
            && let Ok(meta) = file.metadata()
            && meta.len() > LIMIT
            && file.set_len(0).is_ok()
            && log.level <= 3
        {
            records.push(format!(
                "[{}] [WARN] Logfile was cleared after reaching a size of {} bytes.",
                now(),
                meta.len()
            ));
            log.count = 1;
        }
        records.push(format!(
            "[{}] [{}] {text}",
            now(),
            level.to_ascii_uppercase()
        ));
        if let Some(file) = &mut log.file {
            for line in &records {
                if writeln!(file, "{line}").is_err() {
                    eprintln!("Failed to write Valetudo logfile");
                    log.file = None;
                    break;
                }
            }
        }
        records
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotation_filters_and_reads_the_open_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        let file = File::options()
            .create_new(true)
            .append(true)
            .read(true)
            .open(&path)
            .unwrap();
        file.set_len(LIMIT + 1).unwrap();
        let log = Logger::new("warn");
        log.attach(file);
        assert!(log.record("info", "hidden").is_empty());
        for _ in 0..98 {
            assert_eq!(log.record("warn", "old").len(), 1);
        }
        assert_eq!(log.record("error", "new").len(), 2);
        let contents = log.content().unwrap();
        assert!(contents.contains("[WARN] Logfile was cleared"));
        assert!(contents.ends_with("[ERROR] new\n"));
        assert!(!contents.contains("old"));
        assert!(!log.set("invalid"));
        assert_eq!(log.level(), "warn");
        log.close();
        assert_eq!(log.content().unwrap(), "\n");
    }
}
