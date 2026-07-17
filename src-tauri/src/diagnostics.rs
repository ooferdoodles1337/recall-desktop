use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use tracing_subscriber::{fmt::MakeWriter, EnvFilter};

use crate::{error::RecallError, Result};

const MAX_LOG_BYTES: u64 = 10 * 1024 * 1024;
const LOG_DIRECTORY: &str = "logs";
const LOG_FILE: &str = "recall.log";
const PREVIOUS_LOG_FILE: &str = "recall.previous.log";

#[derive(Clone)]
struct TeeMakeWriter {
    file: Arc<Mutex<File>>,
}

struct TeeWriter {
    file: Arc<Mutex<File>>,
    stderr: io::Stderr,
}

impl<'a> MakeWriter<'a> for TeeMakeWriter {
    type Writer = TeeWriter;

    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter {
            file: self.file.clone(),
            stderr: io::stderr(),
        }
    }
}

impl Write for TeeWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.file
            .lock()
            .expect("diagnostic log lock poisoned")
            .write_all(buffer)?;
        self.stderr.write_all(buffer)?;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file
            .lock()
            .expect("diagnostic log lock poisoned")
            .flush()?;
        self.stderr.flush()
    }
}

pub fn init(app_data_directory: &Path) -> Result<PathBuf> {
    let log_directory = app_data_directory.join(LOG_DIRECTORY);
    fs::create_dir_all(&log_directory)?;
    let log_path = log_directory.join(LOG_FILE);
    rotate_if_needed(&log_path, &log_directory.join(PREVIOUS_LOG_FILE))?;
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    let writer = TeeMakeWriter {
        file: Arc::new(Mutex::new(file)),
    };
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("recall_desktop=debug"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(false)
        .with_target(true)
        .with_thread_ids(true)
        .compact()
        .try_init()
        .map_err(|error| {
            RecallError::Internal(format!("could not initialize diagnostic logging: {error}"))
        })?;
    Ok(log_path)
}

fn rotate_if_needed(log_path: &Path, previous_path: &Path) -> Result<()> {
    let should_rotate = fs::metadata(log_path)
        .map(|metadata| metadata.len() >= MAX_LOG_BYTES)
        .unwrap_or(false);
    if !should_rotate {
        return Ok(());
    }
    if previous_path.exists() {
        fs::remove_file(previous_path)?;
    }
    fs::rename(log_path, previous_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_log_rotates_and_replaces_previous_log() {
        let directory = tempfile::tempdir().unwrap();
        let log_path = directory.path().join(LOG_FILE);
        let previous_path = directory.path().join(PREVIOUS_LOG_FILE);
        let log = File::create(&log_path).unwrap();
        log.set_len(MAX_LOG_BYTES).unwrap();
        fs::write(&previous_path, b"old").unwrap();

        rotate_if_needed(&log_path, &previous_path).unwrap();

        assert!(!log_path.exists());
        assert_eq!(fs::metadata(previous_path).unwrap().len(), MAX_LOG_BYTES);
    }
}
