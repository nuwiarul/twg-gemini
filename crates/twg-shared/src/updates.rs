use std::cmp::Ordering;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

fn default_artifact_format() -> String {
    "raw_binary".to_string()
}

/// Platform artifact entry inside `releases/manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleasePlatformArtifact {
    /// Filename (or relative path without `..`) inside the server's `releases/` directory.
    pub file: String,
    /// Expected lowercase hex SHA-256 digest of the artifact file.
    pub sha256: String,
    /// File size in bytes (used for progress display & sanity verification).
    #[serde(default)]
    pub size_bytes: u64,
    /// Package format understood by `twg-app` updater:
    /// - `"raw_binary"`: direct executable replacement (Windows `.exe`, Linux ELF, or raw macOS binary)
    /// - `"macos_app_tar_gz"`: `.tar.gz` archive containing `TWG-3D.app` bundle for macOS
    #[serde(default = "default_artifact_format")]
    pub format: String,
}

/// Server-hosted release manifest (`releases/manifest.json` or `releases/<brand>/manifest.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub platforms: HashMap<String, ReleasePlatformArtifact>,
}

/// Response payload returned by `GET /api/v1/updates/latest`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LatestUpdateInfo {
    pub version: String,
    pub platform: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub published_at: Option<String>,
    pub file: String,
    pub sha256: String,
    pub size_bytes: u64,
    #[serde(default = "default_artifact_format")]
    pub format: String,
    /// Relative API path on the server to stream-download the artifact.
    pub download_path: String,
}

/// Returns the canonical platform identifier for the current OS & CPU architecture.
pub fn current_platform_key() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "windows-x64"
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "windows-arm64"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "linux-x86_64"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "linux-aarch64"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "macos-arm64"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "macos-x64"
    }
    #[cfg(all(target_os = "android", target_arch = "aarch64"))]
    {
        "android-arm64"
    }
    #[cfg(all(target_os = "ios", target_arch = "aarch64"))]
    {
        "ios-arm64"
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "android", target_arch = "aarch64"),
        all(target_os = "ios", target_arch = "aarch64"),
    )))]
    {
        "unknown"
    }
}

/// Ordered lookup keys for matching a requested `platform` against `manifest.platforms`.
/// On macOS, falls back cleanly between arch-specific (`macos-arm64`/`macos-x64`) and `macos-universal`.
pub fn platform_lookup_candidates(requested: &str) -> Vec<&str> {
    let trimmed = requested.trim();
    match trimmed {
        "macos-arm64" => vec!["macos-arm64", "macos-universal"],
        "macos-x64" => vec!["macos-x64", "macos-universal"],
        "macos-universal" => vec!["macos-universal", "macos-arm64", "macos-x64"],
        "linux-x64" => vec!["linux-x64", "linux-x86_64"],
        "linux-x86_64" => vec!["linux-x86_64", "linux-x64"],
        other => vec![other],
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedVersion {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<String>,
}

fn parse_version(raw: &str) -> Option<ParsedVersion> {
    let s = raw.trim().trim_start_matches(['v', 'V']);
    if s.is_empty() {
        return None;
    }
    // Strip optional build metadata (+...)
    let no_build = s.split_once('+').map(|(a, _)| a).unwrap_or(s);
    let (core, prerelease) = match no_build.split_once('-') {
        Some((c, pre)) if !pre.trim().is_empty() => (c, Some(pre.trim().to_string())),
        Some((c, _)) => (c, None),
        None => (no_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts
        .next()
        .map(|p| p.parse::<u64>().ok())
        .unwrap_or(Some(0))?;
    let patch = parts
        .next()
        .map(|p| p.parse::<u64>().ok())
        .unwrap_or(Some(0))?;
    Some(ParsedVersion {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// Compares two semantic version strings (`"0.1.0"`, `"v0.2.1"`, `"1.0.0-rc.1"`).
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    match (parse_version(a), parse_version(b)) {
        (Some(va), Some(vb)) => {
            let core_ord = (va.major, va.minor, va.patch).cmp(&(vb.major, vb.minor, vb.patch));
            if core_ord != Ordering::Equal {
                return core_ord;
            }
            match (&va.prerelease, &vb.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater, // 1.0.0 > 1.0.0-rc.1
                (Some(_), None) => Ordering::Less,    // 1.0.0-rc.1 < 1.0.0
                (Some(pa), Some(pb)) => pa.cmp(pb),
            }
        }
        _ => a.trim().cmp(b.trim()),
    }
}

/// Returns `true` strictly when `latest` is a newer version than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let latest_clean = latest.trim();
    if latest_clean.is_empty() {
        return false;
    }
    compare_versions(latest_clean, current.trim()) == Ordering::Greater
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_major_minor_patch_and_prerelease() {
        assert!(is_newer_version("0.1.0", "0.1.1"));
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.9.9", "1.0.0"));
        assert!(is_newer_version("v0.1.0", "v0.1.10"));
        assert!(is_newer_version("1.0.0-rc.1", "1.0.0"));
        assert!(is_newer_version("1.0.0-rc.1", "1.0.0-rc.2"));

        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
        assert!(!is_newer_version("1.0.0", "1.0.0-rc.1"));
        assert!(!is_newer_version("0.1.0", ""));
    }

    #[test]
    fn macos_lookup_falls_back_to_universal() {
        assert_eq!(
            platform_lookup_candidates("macos-arm64"),
            vec!["macos-arm64", "macos-universal"]
        );
        assert_eq!(
            platform_lookup_candidates("windows-x64"),
            vec!["windows-x64"]
        );
    }
}
