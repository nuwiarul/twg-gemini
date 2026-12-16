use std::{
    backtrace::Backtrace,
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
#[cfg(not(debug_assertions))]
use std::sync::atomic::{AtomicBool, Ordering};

use bevy::log::{
    BoxedLayer,
    tracing_subscriber::{EnvFilter, Layer, fmt::MakeWriter},
};
use bevy::prelude::*;
use chrono::Local;

use crate::state::{AppState, PlaybackState};

const MAX_RETAINED_SESSION_LOGS: usize = 15;
const MAX_RETAINED_CRASH_LOGS: usize = 15;

struct LogSink {
    logs_dir: PathBuf,
    #[allow(dead_code)]
    session_file_path: PathBuf,
    #[allow(dead_code)]
    latest_file_path: PathBuf,
    files: Mutex<(Option<File>, Option<File>)>,
}

impl LogSink {
    fn write_bytes(&self, buf: &[u8]) {
        if let Ok(mut guard) = self.files.lock() {
            if let Some(f) = guard.0.as_mut() {
                let _ = f.write_all(buf);
                let _ = f.flush();
            }
            if let Some(f) = guard.1.as_mut() {
                let _ = f.write_all(buf);
                let _ = f.flush();
            }
        }
    }

    fn write_line(&self, line: &str) {
        let mut s = String::with_capacity(line.len() + 1);
        s.push_str(line);
        s.push('\n');
        self.write_bytes(s.as_bytes());
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CrashContext {
    screen: String,
    mode: String,
    skenario: String,
}

static LOG_SINK: OnceLock<LogSink> = OnceLock::new();
static CRASH_CONTEXT: OnceLock<Mutex<CrashContext>> = OnceLock::new();
#[cfg(not(debug_assertions))]
static CRASH_DIALOG_SHOWN: AtomicBool = AtomicBool::new(false);

fn crash_context_lock() -> &'static Mutex<CrashContext> {
    CRASH_CONTEXT.get_or_init(|| {
        Mutex::new(CrashContext {
            screen: "Startup".into(),
            mode: "Initializing".into(),
            skenario: "-".into(),
        })
    })
}

/// Initializes timestamped session logging (`logs/twg-app-*.log` + `logs/latest.log`),
/// log rotation (retaining latest 15 session & 15 crash logs), and the global panic hook
/// that writes full backtrace crash reports (`logs/crash-*.log`) + displays a native alert
/// dialog in release builds when a panic occurs.
pub fn init_logging_and_crash_handler(logs_dir: PathBuf) {
    let _ = std::fs::create_dir_all(&logs_dir);
    prune_old_logs(&logs_dir, "twg-app-", MAX_RETAINED_SESSION_LOGS);
    prune_old_logs(&logs_dir, "crash-", MAX_RETAINED_CRASH_LOGS);

    let stamp = Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    let session_file_path = logs_dir.join(format!("twg-app-{stamp}.log"));
    let latest_file_path = logs_dir.join("latest.log");

    let session_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&session_file_path)
        .ok();
    let latest_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&latest_file_path)
        .ok();

    let sink = LogSink {
        logs_dir: logs_dir.clone(),
        session_file_path,
        latest_file_path,
        files: Mutex::new((session_file, latest_file)),
    };

    let build_kind = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let exe_str = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "-".into());
    let banner = format!(
        "================================================================================\n\
         === TWG-APP SESSION START ===\n\
         Timestamp : {}\n\
         App       : {} (v{}) [brand: {}]\n\
         Platform  : {} / {}\n\
         Build     : {}\n\
         Executable: {}\n\
         Logs Dir  : {}\n\
         ================================================================================",
        Local::now().format("%Y-%m-%d %H:%M:%S %:z"),
        crate::branding::app_title(),
        crate::branding::app_version(),
        crate::branding::brand_slug(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        build_kind,
        exe_str,
        logs_dir.display(),
    );
    sink.write_line(&banner);

    let _ = LOG_SINK.set(sink);
    install_panic_hook();
}

fn install_panic_hook() {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let now = Local::now();
        let stamp = now.format("%Y-%m-%d_%H-%M-%S").to_string();
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("<unnamed>");

        let payload_msg = if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = panic_info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "<non-string panic payload>".to_string()
        };

        let location_str = panic_info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
            .unwrap_or_else(|| "<unknown location>".to_string());

        let ctx_snapshot = crash_context_lock()
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default();

        let backtrace = Backtrace::force_capture();
        let report = format!(
            "================================================================================\n\
             === TWG-APP CRASH REPORT (PANIC) ===\n\
             Timestamp : {}\n\
             App       : {} (v{}) [brand: {}]\n\
             Platform  : {} / {}\n\
             Thread    : {}\n\
             Location  : {}\n\
             Context   : Screen={} | Mode={} | Skenario={}\n\
             Message   : {}\n\
             --------------------------------------------------------------------------------\n\
             Backtrace:\n\
             {}\n\
             ================================================================================\n",
            now.format("%Y-%m-%d %H:%M:%S %:z"),
            crate::branding::app_title(),
            crate::branding::app_version(),
            crate::branding::brand_slug(),
            std::env::consts::OS,
            std::env::consts::ARCH,
            thread_name,
            location_str,
            ctx_snapshot.screen,
            ctx_snapshot.mode,
            ctx_snapshot.skenario,
            payload_msg,
            backtrace,
        );

        let mut crash_path_opt: Option<PathBuf> = None;
        if let Some(sink) = LOG_SINK.get() {
            sink.write_line(&report);
            let crash_path = sink.logs_dir.join(format!("crash-{stamp}.log"));
            if std::fs::write(&crash_path, &report).is_ok() {
                crash_path_opt = Some(crash_path);
            }
        }

        prev_hook(panic_info);

        // In packaged release builds (where Windows hides the terminal), show a native alert
        // once so the user knows why the app closed and exactly which crash log to share.
        #[cfg(not(debug_assertions))]
        {
            if !CRASH_DIALOG_SHOWN.swap(true, Ordering::SeqCst) {
                let file_note = crash_path_opt
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .or_else(|| {
                        LOG_SINK
                            .get()
                            .map(|s| s.latest_file_path.display().to_string())
                    })
                    .unwrap_or_else(|| "(folder logs)".to_string());
                let short_msg: String = payload_msg.chars().take(280).collect();
                let body = format!(
                    "Aplikasi mengalami error tak terduga dan harus ditutup.\n\n\
                     Pesan: {short_msg}\n\
                     Lokasi: {location_str}\n\n\
                     Laporan crash lengkap telah disimpan ke:\n\
                     {file_note}"
                );
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("TWG-App Crash Report")
                    .set_description(&body)
                    .set_buttons(rfd::MessageButtons::Ok)
                    .show();
                #[cfg(any(target_os = "android", target_os = "ios"))]
                let _ = body;
            }
        }
        #[cfg(debug_assertions)]
        let _ = crash_path_opt;
    }));
}

/// Marks a clean normal exit at the end of `main()` so abrupt GPU/driver native crashes
/// without a Rust panic are immediately identifiable in `latest.log`.
pub fn mark_clean_shutdown() {
    if let Some(sink) = LOG_SINK.get() {
        sink.write_line(&format!(
            "=== TWG-APP SESSION EXIT CLEANLY ({}) ===",
            Local::now().format("%Y-%m-%d %H:%M:%S %:z")
        ));
    }
}

/// Returns the active logs directory path (`<user_data_dir>/logs`).
pub fn logs_dir() -> PathBuf {
    if let Some(sink) = LOG_SINK.get() {
        return sink.logs_dir.clone();
    }
    crate::resolve_user_data_dir().join("logs")
}

/// Returns the current session log file path (if initialized).
#[allow(dead_code)]
pub fn session_log_path() -> Option<PathBuf> {
    LOG_SINK.get().map(|s| s.session_file_path.clone())
}

/// Returns the newest `crash-*.log` file in the logs directory, if any exists.
pub fn latest_crash_file() -> Option<PathBuf> {
    let dir = logs_dir();
    let entries = std::fs::read_dir(dir).ok()?;
    let mut crashes: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("crash-") && name.ends_with(".log") {
                Some((name, e.path()))
            } else {
                None
            }
        })
        .collect();
    crashes.sort_by(|a, b| b.0.cmp(&a.0));
    crashes.into_iter().next().map(|(_, p)| p)
}

/// Opens the logs folder in the OS file manager (Explorer / Finder / xdg-open).
pub fn open_logs_folder() -> Result<(), String> {
    let dir = logs_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Gagal membuat folder log: {e}"))?;

    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        Err(format!(
            "Folder log tersimpan di perangkat: {}",
            dir.display()
        ))
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        #[cfg(target_os = "windows")]
        let res = std::process::Command::new("explorer").arg(&dir).spawn();

        #[cfg(target_os = "macos")]
        let res = std::process::Command::new("open").arg(&dir).spawn();

        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let res = std::process::Command::new("xdg-open").arg(&dir).spawn();

        res.map(|_| ())
            .map_err(|e| format!("Gagal membuka folder log ({}): {e}", dir.display()))
    }
}

/// Custom Bevy `LogPlugin::custom_layer` that mirrors all filtered `tracing` / Bevy / wgpu
/// logs to both the timestamped session file and `latest.log`.
pub fn bevy_file_log_layer(_app: &mut App) -> Option<BoxedLayer> {
    LOG_SINK.get()?;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new(
            "info,wgpu_core=warn,wgpu_hal=warn,naga=warn,symphonia=warn,symphonia_core=warn,cosmic_text=warn,hyper=warn,reqwest=warn,gilrs=warn",
        )
    });
    let layer = bevy::log::tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_target(true)
        .with_thread_names(true)
        .with_writer(FileLogMakeWriter)
        .with_filter(filter)
        .boxed();
    Some(layer)
}

/// Keeps the global `CrashContext` updated with the current screen, session mode, and active
/// scenario name without allocating when nothing changed.
pub fn sync_crash_context_system(state: Res<AppState>, playback: Res<PlaybackState>) {
    let screen = format!("{:?}", state.screen);
    let mode = if state.is_big_screen() {
        "Layar Besar"
    } else if state.is_tactical_live() {
        "Play Tactical (Live)"
    } else if playback.play_test_mode {
        "Play Skenario (Preview)"
    } else {
        "Editor / Menu"
    };
    let skenario = state
        .active_skenario
        .as_ref()
        .map(|s| format!("{} ({})", s.name, s.id))
        .unwrap_or_else(|| "-".to_string());

    if let Ok(mut guard) = crash_context_lock().lock()
        && (guard.screen != screen || guard.mode != mode || guard.skenario != skenario)
    {
        guard.screen = screen;
        guard.mode = mode.to_string();
        guard.skenario = skenario;
    }
}

#[derive(Clone, Copy)]
struct FileLogMakeWriter;

struct FileLogWriter {
    buf: Vec<u8>,
}

impl<'a> MakeWriter<'a> for FileLogMakeWriter {
    type Writer = FileLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        FileLogWriter {
            buf: Vec::with_capacity(256),
        }
    }
}

impl Write for FileLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.buf.is_empty() {
            if let Some(sink) = LOG_SINK.get() {
                sink.write_bytes(&self.buf);
            }
            self.buf.clear();
        }
        Ok(())
    }
}

impl Drop for FileLogWriter {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

/// Deletes older `<prefix>*.log` files beyond `max_keep` (keeping the newest lexicographically).
pub(crate) fn prune_old_logs(dir: &Path, prefix: &str, max_keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut matching: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(prefix) && name.ends_with(".log") {
                Some((name, e.path()))
            } else {
                None
            }
        })
        .collect();
    if matching.len() <= max_keep {
        return;
    }
    matching.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in matching.into_iter().skip(max_keep) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_old_logs_keeps_newest_matching_prefix_and_ignores_others() {
        let tmp = std::env::temp_dir().join(format!(
            "twg_log_prune_test_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        for i in 1..=5 {
            std::fs::write(tmp.join(format!("twg-app-2026-12-0{i}_10-00-00.log")), "x").unwrap();
        }
        std::fs::write(tmp.join("crash-2026-12-01_10-00-00.log"), "c").unwrap();
        std::fs::write(tmp.join("latest.log"), "l").unwrap();

        prune_old_logs(&tmp, "twg-app-", 3);

        assert!(!tmp.join("twg-app-2026-12-01_10-00-00.log").exists());
        assert!(!tmp.join("twg-app-2026-12-02_10-00-00.log").exists());
        assert!(tmp.join("twg-app-2026-12-03_10-00-00.log").exists());
        assert!(tmp.join("twg-app-2026-12-04_10-00-00.log").exists());
        assert!(tmp.join("twg-app-2026-12-05_10-00-00.log").exists());
        assert!(tmp.join("crash-2026-12-01_10-00-00.log").exists());
        assert!(tmp.join("latest.log").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
