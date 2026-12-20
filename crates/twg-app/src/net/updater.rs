use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use crossbeam_channel::{Receiver, Sender};
use reqwest::Client;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use twg_shared::{
    api::ApiResponse,
    updates::{LatestUpdateInfo, current_platform_key, is_newer_version},
};

#[derive(Debug, Clone)]
pub enum UpdateCommand {
    CheckAndInstall {
        server_url: String,
        current_version: String,
        brand_slug: String,
        staging_dir: PathBuf,
        hide_url: bool,
    },
}

#[derive(Debug, Clone)]
pub enum UpdateEvent {
    Checking,
    UpToDate,
    UpdateAvailable(LatestUpdateInfo),
    DownloadProgress {
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    Verifying,
    Installing,
    ReadyToRestart {
        launch_path: PathBuf,
        is_macos_bundle: bool,
    },
    Failed {
        message: String,
    },
}

#[derive(Resource)]
pub struct AppUpdaterBridge {
    cmd_tx: Sender<UpdateCommand>,
    evt_rx: Receiver<UpdateEvent>,
}

impl AppUpdaterBridge {
    pub fn start() -> Self {
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded::<UpdateCommand>();
        let (evt_tx, evt_rx) = crossbeam_channel::unbounded::<UpdateEvent>();

        std::thread::Builder::new()
            .name("twg-app-updater".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("failed to build updater tokio runtime");

                let client = crate::platform::http_client_builder()
                    .connect_timeout(Duration::from_secs(5))
                    .user_agent(format!(
                        "twg-app/{} ({})",
                        crate::branding::app_version(),
                        current_platform_key()
                    ))
                    .build()
                    .expect("failed to build updater HTTP client");

                while let Ok(cmd) = cmd_rx.recv() {
                    match cmd {
                        UpdateCommand::CheckAndInstall {
                            server_url,
                            current_version,
                            brand_slug,
                            staging_dir,
                            hide_url,
                        } => {
                            rt.block_on(run_check_and_install(
                                &client,
                                &evt_tx,
                                &server_url,
                                &current_version,
                                &brand_slug,
                                &staging_dir,
                                hide_url,
                            ));
                        }
                    }
                }
            })
            .expect("failed to spawn updater thread");

        Self { cmd_tx, evt_rx }
    }

    pub fn send(&self, cmd: UpdateCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn drain_events(&self) -> Vec<UpdateEvent> {
        self.evt_rx.try_iter().collect()
    }
}

/// Returns `true` when startup auto-update should run.
/// Skipped automatically in development builds (`debug_assertions` or no compiled-in Public Server URL),
/// unless explicitly forced with `TWG_FORCE_UPDATE_CHECK=1` for testing.
pub fn should_check_updates_on_startup() -> bool {
    if crate::platform::IS_MOBILE {
        return false;
    }
    if std::env::var("TWG_FORCE_UPDATE_CHECK")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
    {
        return true;
    }
    if cfg!(debug_assertions) {
        return false;
    }
    crate::branding::has_public_server()
}

/// Resolves the update server URL to query (compiled-in Public Server URL in release, or fallback URL in forced test).
pub fn update_check_server_url(fallback_server_url: &str) -> Option<(String, bool)> {
    if let Some(pub_url) = crate::branding::public_server_url() {
        return Some((pub_url.to_string(), true));
    }
    let trimmed = fallback_server_url.trim().trim_end_matches('/');
    if !trimmed.is_empty() {
        Some((trimmed.to_string(), false))
    } else {
        None
    }
}

/// Cleans up any `.old` executable/bundle backup left behind after a previous successful self-update.
pub fn cleanup_stale_update_backups() {
    if crate::platform::IS_MOBILE {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let old_exe = backup_path_for(&exe);
    if old_exe.is_file() {
        let _ = std::fs::remove_file(&old_exe);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(app_bundle) = detect_macos_app_bundle(&exe) {
            let old_bundle = backup_path_for(&app_bundle);
            if old_bundle.is_dir() {
                let _ = std::fs::remove_dir_all(&old_bundle);
            }
        }
    }
}

/// Launches the newly installed binary (or macOS `.app` bundle) so the updated version opens automatically.
pub fn spawn_restarted_app(launch_path: &Path, is_macos_bundle: bool) -> Result<(), String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (launch_path, is_macos_bundle);
        return Err("Pembaruan aplikasi di tablet dilakukan melalui paket APK/TestFlight.".into());
    }
    #[cfg(target_os = "macos")]
    if is_macos_bundle {
        std::process::Command::new("open")
            .arg("-n")
            .arg(launch_path)
            .spawn()
            .map_err(|e| format!("Gagal menjalankan ulang aplikasi macOS: {e}"))?;
        return Ok(());
    }

    let _ = is_macos_bundle;
    std::process::Command::new(launch_path)
        .spawn()
        .map_err(|e| format!("Gagal memulai ulang aplikasi setelah update: {e}"))?;
    Ok(())
}

fn backup_path_for(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

#[cfg(target_os = "macos")]
fn detect_macos_app_bundle(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let bundle_dir = contents_dir.parent()?;
    if bundle_dir.extension()?.to_str()? == "app" {
        Some(bundle_dir.to_path_buf())
    } else {
        None
    }
}

async fn run_check_and_install(
    client: &Client,
    evt_tx: &Sender<UpdateEvent>,
    server_url: &str,
    current_version: &str,
    brand_slug: &str,
    staging_dir: &Path,
    hide_url: bool,
) {
    let _ = evt_tx.send(UpdateEvent::Checking);

    let base = server_url.trim_end_matches('/');
    let platform = current_platform_key();
    let check_url = if brand_slug.trim().is_empty() {
        format!("{base}/api/v1/updates/latest?platform={platform}")
    } else {
        format!(
            "{base}/api/v1/updates/latest?platform={platform}&brand={}",
            brand_slug.trim()
        )
    };

    let resp = match client
        .get(&check_url)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(r) => r,
        Err(err) => {
            let msg = if hide_url {
                if err.is_timeout() {
                    "Pemeriksaan pembaruan ke Server Publik timeout (5 detik). Anda dapat melanjutkan dengan versi saat ini."
                        .to_string()
                } else {
                    "Tidak dapat menghubungi Server Publik untuk memeriksa pembaruan. Anda dapat melanjutkan dengan versi saat ini."
                        .to_string()
                }
            } else if err.is_timeout() {
                "Pemeriksaan pembaruan timeout (5 detik). Anda dapat melanjutkan dengan versi saat ini."
                    .to_string()
            } else {
                format!("Gagal memeriksa pembaruan: {err}")
            };
            let _ = evt_tx.send(UpdateEvent::Failed { message: msg });
            return;
        }
    };

    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        // No release manifest uploaded yet on server -> treat cleanly as up-to-date
        let _ = evt_tx.send(UpdateEvent::UpToDate);
        return;
    }
    if !status.is_success() {
        let _ = evt_tx.send(UpdateEvent::Failed {
            message: format!(
                "Server pembaruan merespons HTTP {}. Anda dapat mencoba lagi atau lanjut menggunakan versi saat ini.",
                status.as_u16()
            ),
        });
        return;
    }

    let parsed = match resp.json::<ApiResponse<LatestUpdateInfo>>().await {
        Ok(api_resp) => api_resp.data,
        Err(_) => {
            let _ = evt_tx.send(UpdateEvent::Failed {
                message: "Gagal membaca informasi pembaruan dari server.".to_string(),
            });
            return;
        }
    };

    if !is_newer_version(current_version, &parsed.version) {
        let _ = evt_tx.send(UpdateEvent::UpToDate);
        return;
    }

    // Newer version detected -> mandatory download & install flow
    let _ = evt_tx.send(UpdateEvent::UpdateAvailable(parsed.clone()));

    if let Err(err) = tokio::fs::create_dir_all(staging_dir).await {
        let _ = evt_tx.send(UpdateEvent::Failed {
            message: format!("Gagal menyiapkan folder unduhan pembaruan: {err}"),
        });
        return;
    }

    let safe_ver: String = parsed
        .version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let part_path = staging_dir.join(format!("twg-app-v{safe_ver}.part"));
    let _ = tokio::fs::remove_file(&part_path).await;

    let download_url = if parsed.download_path.starts_with("http://")
        || parsed.download_path.starts_with("https://")
    {
        parsed.download_path.clone()
    } else {
        format!(
            "{base}/{}",
            parsed.download_path.trim_start_matches('/')
        )
    };

    let mut dl_resp = match client
        .get(&download_url)
        .timeout(Duration::from_secs(600))
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => {
            let _ = evt_tx.send(UpdateEvent::Failed {
                message: "Gagal memulai pengunduhan paket pembaruan dari server.".to_string(),
            });
            return;
        }
    };

    if !dl_resp.status().is_success() {
        let _ = evt_tx.send(UpdateEvent::Failed {
            message: format!(
                "Gagal mengunduh paket pembaruan (HTTP {}).",
                dl_resp.status().as_u16()
            ),
        });
        return;
    }

    let total_bytes = dl_resp
        .content_length()
        .filter(|&n| n > 0)
        .unwrap_or(parsed.size_bytes);

    let mut out_file = match tokio::fs::File::create(&part_path).await {
        Ok(f) => f,
        Err(err) => {
            let _ = evt_tx.send(UpdateEvent::Failed {
                message: format!("Gagal membuat file sementara pembaruan: {err}"),
            });
            return;
        }
    };

    let mut hasher = Sha256::new();
    let mut downloaded_bytes: u64 = 0;
    let mut last_emit = Instant::now();
    let _ = evt_tx.send(UpdateEvent::DownloadProgress {
        downloaded_bytes: 0,
        total_bytes,
    });

    loop {
        match dl_resp.chunk().await {
            Ok(Some(chunk)) => {
                if let Err(err) = out_file.write_all(&chunk).await {
                    let _ = tokio::fs::remove_file(&part_path).await;
                    let _ = evt_tx.send(UpdateEvent::Failed {
                        message: format!("Gagal menulis file pembaruan ke disk: {err}"),
                    });
                    return;
                }
                hasher.update(&chunk);
                downloaded_bytes += chunk.len() as u64;
                if last_emit.elapsed() >= Duration::from_millis(80) {
                    let _ = evt_tx.send(UpdateEvent::DownloadProgress {
                        downloaded_bytes,
                        total_bytes: total_bytes.max(downloaded_bytes),
                    });
                    last_emit = Instant::now();
                }
            }
            Ok(None) => break,
            Err(_) => {
                let _ = tokio::fs::remove_file(&part_path).await;
                let _ = evt_tx.send(UpdateEvent::Failed {
                    message: "Koneksi terputus saat mengunduh pembaruan. Silakan coba lagi atau lanjut dengan versi saat ini."
                        .to_string(),
                });
                return;
            }
        }
    }

    if let Err(err) = out_file.flush().await {
        let _ = tokio::fs::remove_file(&part_path).await;
        let _ = evt_tx.send(UpdateEvent::Failed {
            message: format!("Gagal menyelesaikan penulisan file pembaruan: {err}"),
        });
        return;
    }
    drop(out_file);

    let _ = evt_tx.send(UpdateEvent::DownloadProgress {
        downloaded_bytes,
        total_bytes: total_bytes.max(downloaded_bytes),
    });

    // Verify SHA-256 integrity
    let _ = evt_tx.send(UpdateEvent::Verifying);
    let expected_sha = parsed.sha256.trim().to_ascii_lowercase();
    if !expected_sha.is_empty() {
        let actual_sha = hex::encode(hasher.finalize());
        if actual_sha != expected_sha {
            let _ = tokio::fs::remove_file(&part_path).await;
            let _ = evt_tx.send(UpdateEvent::Failed {
                message: "Verifikasi integritas SHA-256 pembaruan gagal (file korup atau tidak cocok). Silakan coba lagi."
                    .to_string(),
            });
            return;
        }
    }

    // Install / self-replace binary safely
    let _ = evt_tx.send(UpdateEvent::Installing);
    match install_downloaded_update(&part_path, &parsed.format, staging_dir) {
        Ok((launch_path, is_macos_bundle)) => {
            let _ = std::fs::remove_file(&part_path);
            let _ = evt_tx.send(UpdateEvent::ReadyToRestart {
                launch_path,
                is_macos_bundle,
            });
        }
        Err(err) => {
            let _ = std::fs::remove_file(&part_path);
            let _ = evt_tx.send(UpdateEvent::Failed { message: err });
        }
    }
}

fn install_downloaded_update(
    part_path: &Path,
    format: &str,
    staging_dir: &Path,
) -> Result<(PathBuf, bool), String> {
    let exe_path = std::env::current_exe()
        .map_err(|e| format!("Gagal menentukan lokasi binary aplikasi saat ini: {e}"))?;

    #[cfg(target_os = "macos")]
    if format.eq_ignore_ascii_case("macos_app_tar_gz") {
        if let Some(app_bundle) = detect_macos_app_bundle(&exe_path) {
            return install_macos_app_tar_gz(part_path, &app_bundle, staging_dir);
        }
    }

    #[cfg(target_os = "windows")]
    {
        let _ = (format, staging_dir);
        let backup_path = backup_path_for(&exe_path);
        if backup_path.exists() {
            let _ = std::fs::remove_file(&backup_path);
        }
        // Windows allows renaming a running .exe in the same directory
        std::fs::rename(&exe_path, &backup_path).map_err(|e| {
            format!(
                "Gagal mengganti binary aplikasi (pastikan folder instalasi dapat ditulis): {e}"
            )
        })?;
        if let Err(copy_err) = std::fs::copy(part_path, &exe_path) {
            // Roll back immediately so the existing installation stays intact
            let _ = std::fs::rename(&backup_path, &exe_path);
            return Err(format!(
                "Gagal menyalin binary versi terbaru ke folder aplikasi: {copy_err}"
            ));
        }
        Ok((exe_path, false))
    }

    #[cfg(not(target_os = "windows"))]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = (format, staging_dir);
        let exe_dir = exe_path
            .parent()
            .ok_or_else(|| "Folder binary aplikasi tidak valid.".to_string())?;
        let staged = exe_dir.join(".twg-app.update.tmp");
        let _ = std::fs::remove_file(&staged);
        std::fs::copy(part_path, &staged).map_err(|e| {
            format!(
                "Gagal menulis binary versi terbaru ke folder aplikasi (izin direktori): {e}"
            )
        })?;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Gagal mengatur izin eksekusi binary baru: {e}"))?;
        if let Err(rename_err) = std::fs::rename(&staged, &exe_path) {
            let _ = std::fs::remove_file(&staged);
            return Err(format!("Gagal menerapkan binary versi terbaru: {rename_err}"));
        }

        #[cfg(target_os = "macos")]
        if let Some(bundle) = detect_macos_app_bundle(&exe_path) {
            return Ok((bundle, true));
        }
        Ok((exe_path, false))
    }
}

#[cfg(target_os = "macos")]
fn install_macos_app_tar_gz(
    archive_path: &Path,
    target_bundle: &Path,
    staging_dir: &Path,
) -> Result<(PathBuf, bool), String> {
    let extract_dir = staging_dir.join("macos_extract");
    let _ = std::fs::remove_dir_all(&extract_dir);
    std::fs::create_dir_all(&extract_dir)
        .map_err(|e| format!("Gagal membuat folder ekstraksi update macOS: {e}"))?;

    let status = std::process::Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(archive_path)
        .arg("-C")
        .arg(&extract_dir)
        .status()
        .map_err(|e| format!("Gagal menjalankan tar untuk ekstrak paket macOS: {e}"))?;
    if !status.success() {
        let _ = std::fs::remove_dir_all(&extract_dir);
        return Err("Ekstraksi paket pembaruan macOS (.tar.gz) gagal.".to_string());
    }

    let extracted_bundle = std::fs::read_dir(&extract_dir)
        .ok()
        .and_then(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .find(|p| p.is_dir() && p.extension().and_then(|s| s.to_str()) == Some("app"))
        })
        .ok_or_else(|| {
            let _ = std::fs::remove_dir_all(&extract_dir);
            "Paket pembaruan macOS tidak berisi folder .app yang valid.".to_string()
        })?;

    let backup_bundle = backup_path_for(target_bundle);
    if backup_bundle.exists() {
        let _ = std::fs::remove_dir_all(&backup_bundle);
    }

    std::fs::rename(target_bundle, &backup_bundle).map_err(|e| {
        let _ = std::fs::remove_dir_all(&extract_dir);
        format!("Gagal mencadangkan aplikasi macOS lama sebelum update: {e}")
    })?;

    if let Err(mv_err) = std::fs::rename(&extracted_bundle, target_bundle) {
        // Fallback: cross-volume copy via `ditto` if staging_dir & /Applications are on different volumes
        let ditto_ok = std::process::Command::new("/usr/bin/ditto")
            .arg(&extracted_bundle)
            .arg(target_bundle)
            .status()
            .is_ok_and(|s| s.success());
        if !ditto_ok {
            let _ = std::fs::rename(&backup_bundle, target_bundle);
            let _ = std::fs::remove_dir_all(&extract_dir);
            return Err(format!(
                "Gagal memasang aplikasi macOS versi terbaru: {mv_err}"
            ));
        }
    }

    let _ = std::fs::remove_dir_all(&extract_dir);
    Ok((target_bundle.to_path_buf(), true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use twg_shared::updates::platform_lookup_candidates;

    #[test]
    fn semver_and_platform_matching_work_for_updater() {
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.1.9", "0.1.10"));
        assert!(is_newer_version("1.0.0-rc.1", "1.0.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.2.1", "0.2.0"));
        assert_eq!(
            platform_lookup_candidates("macos-arm64"),
            vec!["macos-arm64", "macos-universal"]
        );
        assert_eq!(
            backup_path_for(Path::new("twg-app.exe")),
            PathBuf::from("twg-app.exe.old")
        );
    }
}
