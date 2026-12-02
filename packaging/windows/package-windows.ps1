param(
    [string]$Brand = "",
    [Alias("ServerUrl")]
    [string]$PublicServerUrl = "",
    [string]$BrandDir = "",
    [string]$LogosDir = "",
    [string]$OrgName = "",
    [string]$OrgSubtitle = "",
    [string]$AppTitle = "",
    [string]$Version = "",
    [string]$ReleaseNotes = "",
    [switch]$SkipBuild,
    [switch]$IncludeOfflineSeed,
    [string]$FfmpegBinDir = "",
    [switch]$DownloadFfmpeg
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
Push-Location $RepoRoot

$SavedBrandEnv = @{
    TWG_BRAND             = $env:TWG_BRAND
    TWG_BRAND_DIR         = $env:TWG_BRAND_DIR
    TWG_BRAND_LOGOS_DIR   = $env:TWG_BRAND_LOGOS_DIR
    TWG_PUBLIC_SERVER_URL = $env:TWG_PUBLIC_SERVER_URL
    TWG_ORG_NAME          = $env:TWG_ORG_NAME
    TWG_ORG_SUBTITLE      = $env:TWG_ORG_SUBTITLE
    TWG_APP_TITLE         = $env:TWG_APP_TITLE
    TWG_APP_VERSION       = $env:TWG_APP_VERSION
}

try {
    if ($Brand)           { $env:TWG_BRAND = $Brand }
    if ($BrandDir)        { $env:TWG_BRAND_DIR = $BrandDir }
    if ($LogosDir)        { $env:TWG_BRAND_LOGOS_DIR = $LogosDir }
    if ($PublicServerUrl) { $env:TWG_PUBLIC_SERVER_URL = $PublicServerUrl }
    if ($OrgName)         { $env:TWG_ORG_NAME = $OrgName }
    if ($OrgSubtitle)     { $env:TWG_ORG_SUBTITLE = $OrgSubtitle }
    if ($AppTitle)        { $env:TWG_APP_TITLE = $AppTitle }

    $ResolvedBrandDir = if ($env:TWG_BRAND_DIR) {
        if ([System.IO.Path]::IsPathRooted($env:TWG_BRAND_DIR)) { $env:TWG_BRAND_DIR } else { Join-Path $RepoRoot $env:TWG_BRAND_DIR }
    } elseif ($env:TWG_BRAND) {
        Join-Path $RepoRoot "packaging\brands\$($env:TWG_BRAND)"
    } else {
        Join-Path $RepoRoot "packaging\brands\polda-bali"
    }
    if (-not (Test-Path $ResolvedBrandDir)) {
        throw "Brand profile folder not found: $ResolvedBrandDir (contoh: -Brand polda-bali atau -Brand polda-jateng)"
    }

    # Read APP_VERSION & RELEASE_NOTES from brand.env unless explicitly overridden via CLI param
    $BrandEnvMap = @{}
    $BrandEnvFile = Join-Path $ResolvedBrandDir "brand.env"
    if (Test-Path $BrandEnvFile) {
        foreach ($rawLine in (Get-Content -Path $BrandEnvFile)) {
            $line = $rawLine.Trim()
            if (-not $line -or $line.StartsWith("#")) { continue }
            $eqIdx = $line.IndexOf("=")
            if ($eqIdx -lt 1) { continue }
            $k = $line.Substring(0, $eqIdx).Trim()
            $v = $line.Substring($eqIdx + 1).Trim()
            if ($v.Length -ge 2 -and (($v.StartsWith('"') -and $v.EndsWith('"')) -or ($v.StartsWith("'") -and $v.EndsWith("'")))) {
                $v = $v.Substring(1, $v.Length - 2)
            }
            $BrandEnvMap[$k] = $v
        }
    }
    if (-not $Version) {
        if ($BrandEnvMap["APP_VERSION"]) {
            $Version = $BrandEnvMap["APP_VERSION"]
        } else {
            $Version = "0.1.0"
        }
    }
    if (-not $ReleaseNotes -and $BrandEnvMap["RELEASE_NOTES"]) {
        $ReleaseNotes = $BrandEnvMap["RELEASE_NOTES"]
    }
    $env:TWG_APP_VERSION = $Version

    $ResolvedLogosDir = if ($env:TWG_BRAND_LOGOS_DIR) {
        if ([System.IO.Path]::IsPathRooted($env:TWG_BRAND_LOGOS_DIR)) { $env:TWG_BRAND_LOGOS_DIR } else { Join-Path $RepoRoot $env:TWG_BRAND_LOGOS_DIR }
    } else {
        Join-Path $ResolvedBrandDir "logos"
    }
    $FoundLogos = @(1, 2, 3 | Where-Object { Test-Path (Join-Path $ResolvedLogosDir "$_.png") } | ForEach-Object { "$_.png" })

    Write-Host "==> Branding Profile: $ResolvedBrandDir (v$Version)" -ForegroundColor Cyan
    Write-Host "    Logos embedded  : $(if ($FoundLogos.Count -gt 0) { $FoundLogos -join ', ' } else { '(none)' })" -ForegroundColor Cyan
    Write-Host "    Public Server   : $(if ($env:TWG_PUBLIC_SERVER_URL) { 'override via param (compiled into binary, hidden)' } else { 'from brand.env (compiled into binary, hidden)' })" -ForegroundColor Cyan

    if (-not $SkipBuild) {
        Write-Host "==> Building twg-app (release) for Windows x64..." -ForegroundColor Cyan
        cargo build --release -p twg-app
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    }

    $ExePath = Join-Path $RepoRoot "target\release\twg-app.exe"
    if (-not (Test-Path $ExePath)) {
        throw "Release binary not found at $ExePath"
    }

    $DistRoot = Join-Path $RepoRoot "dist"
    $StageDir = Join-Path $DistRoot "twg-app-windows-x64"
    if (Test-Path $StageDir) {
        Remove-Item -Recurse -Force $StageDir
    }
    New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

    Copy-Item $ExePath (Join-Path $StageDir "twg-app.exe")

    $IconSrc = Join-Path $RepoRoot "packaging\icons\twg-app.ico"
    if (Test-Path $IconSrc) {
        Copy-Item $IconSrc (Join-Path $StageDir "twg-app.ico")
    }

    # Bundle sidecar ffmpeg.exe & ffprobe.exe into bin/ so Videotron / video playback works offline without manual install
    $StageBin = Join-Path $StageDir "bin"
    $FfmpegSrc = ""
    $FfprobeSrc = ""
    if ($FfmpegBinDir -and (Test-Path (Join-Path $FfmpegBinDir "ffmpeg.exe"))) {
        $FfmpegSrc = Join-Path $FfmpegBinDir "ffmpeg.exe"
        $FfprobeSrc = Join-Path $FfmpegBinDir "ffprobe.exe"
    } elseif (-not $DownloadFfmpeg) {
        $ffCmd = Get-Command ffmpeg.exe -ErrorAction SilentlyContinue
        $fpCmd = Get-Command ffprobe.exe -ErrorAction SilentlyContinue
        if ($ffCmd -and $fpCmd) {
            $FfmpegSrc = $ffCmd.Source
            $FfprobeSrc = $fpCmd.Source
        }
    }
    if ((-not $FfmpegSrc -or -not (Test-Path $FfmpegSrc)) -and ($DownloadFfmpeg -or $env:GITHUB_ACTIONS -eq "true")) {
        $CacheDir = Join-Path $DistRoot "_ffmpeg_win_cache"
        $CacheFfmpeg = Join-Path $CacheDir "ffmpeg.exe"
        $CacheFfprobe = Join-Path $CacheDir "ffprobe.exe"
        if (-not ((Test-Path $CacheFfmpeg) -and (Test-Path $CacheFfprobe))) {
            Write-Host "==> Downloading FFmpeg essentials sidecar for Windows x64..." -ForegroundColor Cyan
            New-Item -ItemType Directory -Force -Path $CacheDir | Out-Null
            $FfZip = Join-Path $CacheDir "ffmpeg-release-essentials.zip"
            $FfExtract = Join-Path $CacheDir "extracted"
            if (Test-Path $FfExtract) { Remove-Item -Recurse -Force $FfExtract }
            Invoke-WebRequest -Uri "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip" -OutFile $FfZip
            Expand-Archive -Path $FfZip -DestinationPath $FfExtract -Force
            $FoundFf = Get-ChildItem $FfExtract -Recurse -Filter "ffmpeg.exe" | Select-Object -First 1
            $FoundFp = Get-ChildItem $FfExtract -Recurse -Filter "ffprobe.exe" | Select-Object -First 1
            if ($FoundFf -and $FoundFp) {
                Copy-Item $FoundFf.FullName $CacheFfmpeg -Force
                Copy-Item $FoundFp.FullName $CacheFfprobe -Force
            }
            Remove-Item -Recurse -Force $FfExtract -ErrorAction SilentlyContinue
            Remove-Item -Force $FfZip -ErrorAction SilentlyContinue
        }
        if ((Test-Path $CacheFfmpeg) -and (Test-Path $CacheFfprobe)) {
            $FfmpegSrc = $CacheFfmpeg
            $FfprobeSrc = $CacheFfprobe
        }
    }
    if ($FfmpegSrc -and $FfprobeSrc -and (Test-Path $FfmpegSrc) -and (Test-Path $FfprobeSrc)) {
        Write-Host "==> Bundling FFmpeg sidecar into bin/..." -ForegroundColor Cyan
        New-Item -ItemType Directory -Force -Path $StageBin | Out-Null
        Copy-Item $FfmpegSrc (Join-Path $StageBin "ffmpeg.exe") -Force
        Copy-Item $FfprobeSrc (Join-Path $StageBin "ffprobe.exe") -Force
    } else {
        Write-Host "==> FFmpeg sidecar not bundled (pass -DownloadFfmpeg or -FfmpegBinDir to embed)." -ForegroundColor Yellow
    }

    if ($IncludeOfflineSeed) {
        $SeedSrc = Join-Path $RepoRoot "client_assets"
        if (-not (Test-Path $SeedSrc)) {
            $SeedSrc = Join-Path $RepoRoot "assets"
        }
        if (Test-Path (Join-Path $SeedSrc "models")) {
            Write-Host "==> Including offline 3D model seed from $SeedSrc..." -ForegroundColor Yellow
            $SeedDst = Join-Path $StageDir "offline_assets"
            New-Item -ItemType Directory -Force -Path $SeedDst | Out-Null
            Copy-Item -Recurse -Force (Join-Path $SeedSrc "models") (Join-Path $SeedDst "models")
            if (Test-Path (Join-Path $SeedSrc "catalog")) {
                Copy-Item -Recurse -Force (Join-Path $SeedSrc "catalog") (Join-Path $SeedDst "catalog")
            }
            if (Test-Path (Join-Path $SeedSrc "sync_manifest.json")) {
                Copy-Item -Force (Join-Path $SeedSrc "sync_manifest.json") (Join-Path $SeedDst "sync_manifest.json")
            }
        }
    }

    $ReadmeTxt = @"
Tactical Wall Game 3D (twg-app) v$Version — Windows x64
=======================================================

Cara Menjalankan:
1. Klik dua kali twg-app.exe langsung (tidak memerlukan file .bat).
2. Saat dibuka, aplikasi otomatis memeriksa pembaruan ke Server Publik bawaan
   dan menyinkronkan model 3D glTF (LOD0 + LOD2) ke folder data lokal:
   %LOCALAPPDATA%\TWG-3D\offline_assets
3. Untuk beralih antara mode Server Publik dan Server Lokal (LAN), buka
   menu "Pengaturan server" pada bagian bawah halaman Login.
4. (Opsional) Jika membutuhkan override environment khusus, letakkan file
   twg-app.env (atau .env) di folder yang sama dengan twg-app.exe atau di
   %LOCALAPPDATA%\TWG-3D\twg-app.env.

Persyaratan:
- Windows 10/11 64-bit dengan GPU support Vulkan atau DirectX 12.
"@
    Set-Content -Encoding UTF8 -Path (Join-Path $StageDir "README.txt") -Value $ReadmeTxt

    $BrandSlug = Split-Path -Leaf $ResolvedBrandDir
    $ZipPath = Join-Path $DistRoot "twg-app-$BrandSlug-windows-x64-v$Version.zip"
    Write-Host "==> Creating portable archive: $ZipPath" -ForegroundColor Cyan
    Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -Force

    # Build Inno Setup installer if ISCC.exe is installed (supports Inno Setup 7 / 6, Program Files, per-user LocalAppData, & PATH)
    $Iscc = $null
    if ($env:INNO_SETUP_ISCC -and (Test-Path $env:INNO_SETUP_ISCC)) {
        $Iscc = $env:INNO_SETUP_ISCC
    }
    if (-not $Iscc) {
        $IsccCmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
        if ($IsccCmd) { $Iscc = $IsccCmd.Source }
    }
    if (-not $Iscc) {
        $IsccCandidates = New-Object System.Collections.Generic.List[string]
        foreach ($baseDir in @(
            "C:\Program Files (x86)",
            "C:\Program Files",
            (Join-Path $env:LOCALAPPDATA "Programs")
        )) {
            if (-not $baseDir -or -not (Test-Path $baseDir)) { continue }
            $innoDirs = Get-ChildItem -Path $baseDir -Filter "Inno Setup*" -Directory -ErrorAction SilentlyContinue |
                Sort-Object Name -Descending
            foreach ($dir in $innoDirs) {
                $cand = Join-Path $dir.FullName "ISCC.exe"
                if (Test-Path $cand) { $IsccCandidates.Add($cand) }
            }
        }
        $Iscc = $IsccCandidates | Select-Object -First 1
    }
    if ($Iscc) {
        Write-Host "==> Inno Setup detected ($Iscc) — building Windows Setup .exe..." -ForegroundColor Cyan
        & $Iscc "/DMyAppVersion=$Version" "/DMyBrandSlug=$BrandSlug" (Join-Path $PSScriptRoot "twg-app.iss")
        if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }
    } else {
        Write-Host "==> Inno Setup not installed — skipped .exe installer (ZIP archive ready)." -ForegroundColor Yellow
    }

    # Generate auto-update server bundle under dist/releases/<brand>/ (ready to copy into twg-server releases/)
    $ReleaseDir = Join-Path $DistRoot "releases\$BrandSlug"
    New-Item -ItemType Directory -Force -Path $ReleaseDir | Out-Null
    $UpdateFileName = "twg-app-$BrandSlug-windows-x64-v$Version.exe"
    $UpdateFilePath = Join-Path $ReleaseDir $UpdateFileName
    Copy-Item -Force $ExePath $UpdateFilePath
    $UpdateSha256 = (Get-FileHash -Algorithm SHA256 -Path $UpdateFilePath).Hash.ToLowerInvariant()
    $UpdateSize = (Get-Item $UpdateFilePath).Length
    $ManifestPath = Join-Path $ReleaseDir "manifest.json"

    $PlatformsMap = @{}
    if (Test-Path $ManifestPath) {
        try {
            $Existing = Get-Content -Raw -Path $ManifestPath | ConvertFrom-Json
            if ($Existing.version -eq $Version -and $null -ne $Existing.platforms) {
                foreach ($prop in $Existing.platforms.PSObject.Properties) {
                    $PlatformsMap[$prop.Name] = $prop.Value
                }
            }
        } catch {
            # Start fresh manifest if unreadable
        }
    }
    $PlatformsMap["windows-x64"] = @{
        file       = $UpdateFileName
        sha256     = $UpdateSha256
        size_bytes = $UpdateSize
        format     = "raw_binary"
    }
    $ManifestObj = [ordered]@{
        version      = $Version
        notes        = $ReleaseNotes
        published_at = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
        platforms    = $PlatformsMap
    }
    $ManifestJson = $ManifestObj | ConvertTo-Json -Depth 6
    [System.IO.File]::WriteAllText($ManifestPath, $ManifestJson, (New-Object System.Text.UTF8Encoding($false)))

    Write-Host "==> Auto-Update bundle ready in $ReleaseDir" -ForegroundColor Green
    Write-Host "    Artifact : $UpdateFileName ($UpdateSize bytes)" -ForegroundColor Cyan
    Write-Host "    SHA-256  : $UpdateSha256" -ForegroundColor Cyan
    Write-Host "    Manifest : $ManifestPath" -ForegroundColor Cyan

    Write-Host "`nDone! Output artifacts in $DistRoot" -ForegroundColor Green
} finally {
    foreach ($k in $SavedBrandEnv.Keys) {
        if ($null -eq $SavedBrandEnv[$k]) {
            Remove-Item "Env:$k" -ErrorAction SilentlyContinue
        } else {
            Set-Item "Env:$k" $SavedBrandEnv[$k]
        }
    }
    Pop-Location
}
