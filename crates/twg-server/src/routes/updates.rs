use std::path::{Component, Path, PathBuf};

use axum::{
    Json,
    body::Body,
    extract::{Path as AxumPath, Query, State},
    http::{StatusCode, header},
    response::Response,
};
use futures_util::stream;
use serde::Deserialize;
use tokio::io::AsyncReadExt;
use twg_shared::{
    api::ApiResponse,
    updates::{LatestUpdateInfo, ReleaseManifest, platform_lookup_candidates},
};

use crate::{error::AppError, state::AppState};

#[derive(Debug, Deserialize)]
pub struct LatestUpdateQuery {
    pub platform: String,
    #[serde(default)]
    pub brand: Option<String>,
}

/// Validates a relative path under `releases_dir` so path traversal (`..`, absolute, drive prefix) is impossible.
fn sanitize_relative_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.is_empty() || trimmed.contains('\\') || trimmed.contains('\0') {
        return None;
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            _ => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn sanitize_brand_slug(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Public endpoint: `GET /api/v1/updates/latest?platform=windows-x64&brand=polda-bali`
/// Reads `releases/<brand>/manifest.json` if present, otherwise `releases/manifest.json`.
pub async fn get_latest_update(
    State(state): State<AppState>,
    Query(query): Query<LatestUpdateQuery>,
) -> Result<Json<ApiResponse<LatestUpdateInfo>>, AppError> {
    let releases_root = &state.config.releases_dir;
    let brand_slug = query.brand.as_deref().and_then(sanitize_brand_slug);

    // Check brand-specific manifest first, then root manifest.json
    let (manifest_base_rel, manifest_path) = if let Some(slug) = brand_slug {
        let brand_manifest = releases_root.join(&slug).join("manifest.json");
        if tokio::fs::try_exists(&brand_manifest)
            .await
            .unwrap_or(false)
        {
            (Some(slug), brand_manifest)
        } else {
            (None, releases_root.join("manifest.json"))
        }
    } else {
        (None, releases_root.join("manifest.json"))
    };

    let raw_manifest = tokio::fs::read_to_string(&manifest_path)
        .await
        .map_err(|_| AppError::NotFound("Belum ada rilis aplikasi yang dipublikasikan.".into()))?;

    let manifest: ReleaseManifest = serde_json::from_str(&raw_manifest).map_err(|e| {
        AppError::Internal(anyhow::anyhow!("Format manifest.json rilis tidak valid: {e}"))
    })?;

    let candidates = platform_lookup_candidates(&query.platform);
    let (matched_platform, artifact) = candidates
        .into_iter()
        .find_map(|key| manifest.platforms.get(key).map(|a| (key.to_string(), a)))
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "Belum ada rilis tersedia untuk platform '{}'.",
                query.platform.trim()
            ))
        })?;

    let artifact_rel = sanitize_relative_path(&artifact.file).ok_or_else(|| {
        AppError::Internal(anyhow::anyhow!(
            "Path file rilis di manifest.json tidak valid."
        ))
    })?;

    let full_rel_path = if let Some(prefix) = manifest_base_rel {
        PathBuf::from(prefix).join(&artifact_rel)
    } else {
        artifact_rel
    };

    let full_disk_path = releases_root.join(&full_rel_path);
    let meta = tokio::fs::metadata(&full_disk_path).await.map_err(|_| {
        AppError::NotFound("File paket rilis yang tercantum di manifest.json tidak ditemukan.".into())
    })?;
    if !meta.is_file() {
        return Err(AppError::NotFound("Target rilis bukan file yang valid.".into()));
    }

    let size_bytes = if artifact.size_bytes > 0 {
        artifact.size_bytes
    } else {
        meta.len()
    };

    let url_rel = full_rel_path
        .components()
        .filter_map(|c| match c {
            Component::Normal(os) => os.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");

    Ok(Json(ApiResponse {
        data: LatestUpdateInfo {
            version: manifest.version,
            platform: matched_platform,
            notes: manifest.notes,
            published_at: manifest.published_at,
            file: artifact.file.clone(),
            sha256: artifact.sha256.trim().to_ascii_lowercase(),
            size_bytes,
            format: artifact.format.clone(),
            download_path: format!("/api/v1/updates/download/{url_rel}"),
        },
    }))
}

/// Public endpoint: `GET /api/v1/updates/download/{*file_path}`
/// Streams a release binary/archive from `releases/` with `Content-Length` for live progress bars.
pub async fn download_update_file(
    State(state): State<AppState>,
    AxumPath(file_path): AxumPath<String>,
) -> Result<Response, AppError> {
    let rel = sanitize_relative_path(&file_path)
        .ok_or_else(|| AppError::BadRequest("Path unduhan rilis tidak valid.".into()))?;

    // Prevent serving manifest.json via download route if needed? Actually harmless, but keep only release files
    let disk_path = state.config.releases_dir.join(&rel);
    let file = tokio::fs::File::open(&disk_path)
        .await
        .map_err(|_| AppError::NotFound("File rilis tidak ditemukan.".into()))?;
    let meta = file.metadata().await.map_err(|e| {
        AppError::Internal(anyhow::anyhow!("Gagal membaca metadata file rilis: {e}"))
    })?;
    if !meta.is_file() {
        return Err(AppError::NotFound("Target rilis tidak valid.".into()));
    }

    let file_len = meta.len();
    let filename = rel
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("twg-app-update")
        .to_string();

    let byte_stream = stream::try_unfold(file, |mut f| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match f.read(&mut buf).await {
            Ok(0) => Ok(None),
            Ok(n) => {
                buf.truncate(n);
                Ok(Some((buf, f)))
            }
            Err(e) => Err(std::io::Error::other(e)),
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, file_len.to_string())
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(byte_stream))
        .map_err(|e| {
            AppError::Internal(anyhow::anyhow!(
                "Gagal membangun respons unduhan rilis: {e}"
            ))
        })
}
