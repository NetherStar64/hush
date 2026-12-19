//! Minimal file logger for the desktop app.
//!
//! Tauri apps on Windows have no console, so `eprintln!` diagnostics were lost
//! in release builds. This installs the `log` facade once, writing to
//! `<app log dir>/hush.log` with a timestamped, level-tagged line per record,
//! rotating the file when it grows past a few megabytes. `HUSH_LOG` can set the
//! level (`off`, `error`, `warn`, `info`, `debug`, `trace`).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const LOG_FILE: &str = "hush.log";
const ROTATED_FILE: &str = "hush.log.1";
const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;

struct FileLogger {
    file: Mutex<Option<File>>,
}

impl log::Log for FileLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let target = record.module_path().unwrap_or(record.target());
        let line = format!(
            "{}Z {:<5} {}: {}\n",
            timestamp(),
            record.level(),
            target,
            record.args()
        );
        if let Ok(mut slot) = self.file.lock() {
            if let Some(file) = slot.as_mut() {
                let _ = file.write_all(line.as_bytes());
            }
        }
        // Keep terminal output in debug builds where there is usually a console.
        #[cfg(debug_assertions)]
        {
            eprint!("{line}");
        }
    }

    fn flush(&self) {
        if let Ok(mut slot) = self.file.lock() {
            if let Some(file) = slot.as_mut() {
                let _ = file.flush();
            }
        }
    }
}

/// Install the process-wide logger. Safe to call before the app setup; a
/// failure to open the log file leaves logging disabled rather than aborting.
pub fn init(log_dir: &Path) {
    let path = log_dir.join(LOG_FILE);
    let _ = std::fs::create_dir_all(log_dir);
    rotate_if_needed(&path);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();
    if log::set_boxed_logger(Box::new(FileLogger {
        file: Mutex::new(file),
    }))
    .is_ok()
    {
        log::set_max_level(level_from_env());
    }
}

/// Default log directory, falling back to the app data dir when the platform
/// log dir is unavailable.
pub fn default_dir(app: &tauri::AppHandle) -> PathBuf {
    use tauri::Manager;
    app.path().app_log_dir().unwrap_or_else(|_| {
        app.path()
            .app_data_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
    })
}

fn level_from_env() -> log::LevelFilter {
    match std::env::var("HUSH_LOG")
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Ok("off") => log::LevelFilter::Off,
        Ok("error") => log::LevelFilter::Error,
        Ok("warn") | Ok("warning") => log::LevelFilter::Warn,
        Ok("debug") => log::LevelFilter::Debug,
        Ok("trace") => log::LevelFilter::Trace,
        _ => log::LevelFilter::Info,
    }
}

fn rotate_if_needed(path: &Path) {
    let too_large = std::fs::metadata(path)
        .map(|metadata| metadata.len() > MAX_LOG_BYTES)
        .unwrap_or(false);
    if !too_large {
        return;
    }
    let rotated = path.with_file_name(ROTATED_FILE);
    let _ = std::fs::remove_file(&rotated);
    let _ = std::fs::rename(path, rotated);
}

/// UTC timestamp as `YYYY-MM-DDTHH:MM:SS`.
fn timestamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let seconds_of_day = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

/// Howard Hinnant's `civil_from_days` (days since 1970-01-01 -> Y/M/D).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_epoch_days_to_civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(19_724), (2024, 1, 2));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
    }

    #[test]
    fn timestamps_have_iso_shape() {
        let value = timestamp();
        assert_eq!(value.len(), 19, "{value}");
        assert_eq!(&value[4..5], "-");
        assert_eq!(&value[10..11], "T");
    }
}
