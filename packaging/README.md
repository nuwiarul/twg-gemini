# Panduan Packaging `twg-app` Semua Platform

Panduan lengkap langkah demi langkah untuk mem-build dan memaketkan aplikasi klien **Tactical Wall Game 3D (`twg-app`)** untuk **Windows**, **Linux**, **macOS**, **Android Tablet**, dan **iPadOS (iPad)**, serta deploy **`twg-server`** di VPS.

> Untuk panduan lengkap instalasi server VPS (PostgreSQL 18, systemd, Nginx/Caddy, backup), lihat [docs/DEPLOYMENT.md](../docs/DEPLOYMENT.md).
> Untuk kustomisasi nama instansi, logo, dan URL server per-distribusi, lihat [packaging/brands/README.md](brands/README.md).

---

## Ringkasan Semua Platform

| Platform | Mesin Host Build | Script Packaging | Output di `dist/` | Video/Audio Decoder |
| --- | --- | --- | --- | --- |
| **Windows (x64)** | Windows 10/11 | `packaging/windows/package-windows.ps1` | `.zip` Portable + `.exe` Setup (Inno Setup) | Bundled `ffmpeg`/`ffprobe` (`bin/`) |
| **Linux (x64)** | Ubuntu / Debian | `packaging/linux/package-linux.sh` | `.tar.gz`, `.deb`, `.AppImage` | Sistem/bundled `ffmpeg`/`ffprobe` |
| **macOS (arm64/x64/Universal)** | macOS + Xcode CLT | `packaging/macos/package-macos.sh` | `.app` + `.dmg` | Bundled `ffmpeg`/`ffprobe` |
| **Android Tablet (`arm64-v8a`)** | Windows / macOS / Linux | `packaging/android/package-android.bat` (Win) / `package-android.sh` (macOS/Linux) | `TWG-3D-<brand>-android-tablet-arm64-v<ver>.apk` | **Native OS** (`MediaExtractor` + `MediaCodec`) |
| **iPadOS (`arm64`)** | macOS + Xcode 16 | `packaging/ios/package-ios.sh` | `.ipa` (signed) atau `.xcarchive.zip` (unsigned) | **Native OS** (`AVFoundation`) |
| **VPS Server (`twg-server`)** | Ubuntu 22.04/24.04 | `packaging/server/deploy-vps.sh` | Systemd service `twg-server` | — |

---

## Persiapan Umum (Semua Platform)

1. **Rust Toolchain terbaru** (`rustup`, `cargo`):
   ```bash
   rustc --version
   cargo --version
   ```
2. **Branding & Server Publik** *(opsional, default `polda-bali`)*:
   - Setiap script menerima `--brand <slug>` (atau `-Brand` di PowerShell) yang membaca `packaging/brands/<slug>/brand.env` & folder `logos/`.
   - Gunakan `--public-server-url https://twg.domain-anda.com` untuk menyematkan alamat server produksi langsung di binary rilis.
3. **Model 3D tidak perlu dibundel**:
   - Aplikasi otomatis menyinkronkan model 3D dari `twg-server` ke folder data lokal pengguna saat pertama kali dijalankan.
   - Format video yang direkomendasikan untuk 3D Billboard & Media Assets lintas platform (Desktop + iPad + Android) adalah **`.mp4` (H.264 / H.265 + AAC)**.

---

## 1. Windows (`.zip` Portable & `.exe` Installer)

### Prasyarat
- Windows 10 / 11 (64-bit)
- Rust target `x86_64-pc-windows-msvc` + Visual Studio Build Tools (*Desktop development with C++*)
- *(Opsional untuk `.exe` installer)* [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`ISCC.exe`)
- *(Opsional)* `ffmpeg.exe` & `ffprobe.exe` (script dapat mengunduh otomatis dengan `-DownloadFfmpeg` atau mengambil dari `-FfmpegBinDir`)

### Cara Build
Jalankan dari root repository di PowerShell:
```powershell
powershell -ExecutionPolicy Bypass -File packaging\windows\package-windows.ps1 `
  -Brand polda-bali `
  -PublicServerUrl https://twg.domain-anda.com `
  -Version 0.1.0 `
  -DownloadFfmpeg
```

**Opsi tambahan berguna:**
- `-FfmpegBinDir "C:\ffmpeg\bin"` — salin `ffmpeg.exe`/`ffprobe.exe` lokal tanpa download ulang.
- `-IncludeOfflineSeed` — ikut menyertakan cache `client_assets/` untuk lingkungan air-gapped.
- `-SkipBuild` — lewati `cargo build` jika binary `target\release\twg-app.exe` sudah terbaru.

---

## 2. Linux (`.tar.gz`, `.deb`, `.AppImage`)

### Prasyarat (Ubuntu / Debian)
```bash
sudo apt update
sudo apt install -y \
  build-essential pkg-config \
  libx11-dev libasound2-dev libudev-dev \
  libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libvulkan-dev libgtk-3-dev \
  ffmpeg

# Opsional untuk membangun .deb:
cargo install cargo-deb
```

### Cara Build
Jalankan dari root repository:
```bash
bash packaging/linux/package-linux.sh \
  --brand polda-bali \
  --public-server-url https://twg.domain-anda.com \
  --version 0.1.0
```

**Output di `dist/`:**
- Arsip portable `.tar.gz`
- Paket `.deb` (jika `cargo-deb` terpasang)
- `.AppImage` (jika `appimagetool` tersedia)

---

## 3. macOS (`.app` Bundle & `.dmg`)

### Prasyarat (Jalankan di macOS)
```bash
xcode-select --install
rustup target add aarch64-apple-darwin
rustup target add x86_64-apple-darwin   # opsional, untuk Universal Binary
```

### Cara Build
```bash
# Universal (Apple Silicon + Intel) — atau ganti --arch arm64 / x64
bash packaging/macos/package-macos.sh \
  --brand polda-bali \
  --arch universal \
  --public-server-url https://twg.domain-anda.com \
  --version 0.1.0
```

**Signing & Notarization:**
- Default memakai ad-hoc signing (`--sign-identity "-"`).
- Untuk distribusi publik Apple Developer ID, berikan `--sign-identity "Developer ID Application: NAMA (TEAMID)"` lalu notarize file `.dmg` via `xcrun notarytool`.

---

## 4. Android Tablet (`arm64-v8a` Release `.apk`)

Aplikasi Android Tablet dikunci ke mode **Landscape**, menggunakan kontrol sentuh penuh + **Native `MediaExtractor`/`MediaCodec`** untuk video/audio (tidak perlu `ffmpeg`/`ffprobe`).

### Prasyarat (1× Setup)
1. **Android SDK (API 35) & Android NDK (disarankan r27 / `27.0.12077973`)** — bisa dipasang lewat Android Studio *SDK Manager*.
2. **JDK 17 atau JDK 21** — pastikan `JAVA_HOME` mengarah ke JDK 17/21 (Gradle 8.x belum mendukung JDK 25+).
3. **Gradle 8.x** (atau wrapper `./gradlew` / cache `~/.gradle/wrapper/dists/gradle-8.*`).
4. **Rust Android target & `cargo-ndk`**:
   ```bash
   rustup target add aarch64-linux-android
   rustup target add x86_64-linux-android   # opsional, untuk testing native di Emulator Windows/Intel
   cargo install cargo-ndk
   ```

### Konfigurasi File Lokal (Tidak Masuk Git)
Salin 2 file template berikut di dalam folder `packaging/android/`:

1. **`packaging/android/local.properties`** (dari `local.properties.example`):
   ```properties
   # Windows (escape : dan \ sesuai format Java .properties):
   sdk.dir=C\:\\Users\\NAMA_USER\\AppData\\Local\\Android\\Sdk
   ndk.version=27.0.12077973

   # macOS / Linux:
   # sdk.dir=/Users/NAMA_USER/Library/Android/sdk
   # ndk.version=27.0.12077973
   ```
2. **`packaging/android/keystore.properties`** (dari `keystore.properties.example`) untuk signing APK release:
   ```properties
   storeFile=E:/path/ke/release.jks
   storePassword=PASSWORD_KEYSTORE
   keyAlias=ALIAS_KEY
   keyPassword=PASSWORD_KEY
   ```
   > **Keamanan:** `local.properties`, `keystore.properties`, `*.jks`, dan `*.keystore` sudah masuk `.gitignore` sehingga kredensial tidak akan pernah ter-commit ke Git.
   > Anda juga dapat menimpa pengaturan keystore lewat environment variable `TWG_ANDROID_KEYSTORE_PATH`, `TWG_ANDROID_KEYSTORE_PASSWORD`, `TWG_ANDROID_KEY_ALIAS`, dan `TWG_ANDROID_KEY_PASSWORD` (berguna untuk CI/CD).

   Jika belum punya keystore release, buat sekali dengan `keytool`:
   ```bash
   keytool -genkeypair -v -keystore release.jks -keyalg RSA -keysize 2048 -validity 10000 -alias twg-release
   ```

### Cara Build Release APK

**Di Windows (`CMD` / `PowerShell`):**
```bat
packaging\android\package-android.bat ^
  --brand polda-bali ^
  --public-server-url https://twg.domain-anda.com ^
  --version 0.1.0 ^
  --version-code 1
```

**Di macOS / Linux / Git Bash:**
```bash
bash packaging/android/package-android.sh \
  --brand polda-bali \
  --public-server-url https://twg.domain-anda.com \
  --version 0.1.0 \
  --version-code 1
```

**Yang dilakukan script secara otomatis:**
1. Membaca `local.properties` & `keystore.properties` (mengekspor `ANDROID_HOME`, `ANDROID_NDK_HOME`, dan variabel signing).
2. Mengompilasi Rust `libtwg_app.so` untuk ABI target (default `arm64-v8a`, atau `--abi x86_64` / `--abi universal`) ke `packaging/android/app/src/main/jniLibs/<abi>/`.
3. Membundel `libc++_shared.so` dari NDK sesuai ABI (wajib untuk `GameActivity`).
4. Menyalin seluruh ikon launcher (`mipmap-mdpi` s/d `mipmap-xxxhdpi`).
5. Menjalankan Gradle `assembleRelease` dan menyalin APK final ke:
   - Default (`--abi arm64-v8a`): `dist/TWG-3D-<brand>-android-tablet-arm64-v<version>.apk`
   - Emulator (`--abi x86_64`): `dist/TWG-3D-<brand>-android-tablet-x86_64-v<version>.apk`
   - Gabungan (`--abi universal`): `dist/TWG-3D-<brand>-android-tablet-universal-v<version>.apk`

**Build & Testing di Android Tablet Emulator (`x86_64`, API 34+):**
```bat
packaging\android\package-android.bat --brand polda-bali --version 0.1.0 --abi x86_64
emulator -avd Pixel_Tablet_API_34
adb install -r dist\TWG-3D-polda-bali-android-tablet-x86_64-v0.1.0.apk
```

**Install ke Tablet Android Fisik via USB (`adb`):**
```bash
adb install -r dist/TWG-3D-polda-bali-android-tablet-arm64-v0.1.0.apk
```

---

## 5. iPadOS / iOS (iPad `arm64` — `.ipa` & `.xcarchive`)

Aplikasi iPad dikunci ke **Landscape**, menggunakan `BorderlessFullscreen` + Metal, serta **Native `AVFoundation`** untuk pemutaran video/audio 3D Billboard & Media Assets (tidak perlu `ffmpeg`/`ffprobe`).

### Prasyarat (Wajib di macOS)
1. **macOS** dengan **Xcode 16+** terinstal (buka Xcode minimal 1× untuk menyetujui lisensi & pasang iOS Platform SDK).
2. **XcodeGen** (untuk generate `TWG-3D-iPad.xcodeproj` dari `packaging/ios/project.yml`):
   ```bash
   brew install xcodegen
   ```
3. **Rust target iOS `arm64`**:
   ```bash
   rustup target add aarch64-apple-ios
   ```
4. **Akun Apple Developer** (untuk signing `.ipa` ke perangkat fisik, Ad-Hoc, TestFlight, atau App Store). Login akun Apple Anda di **Xcode → Settings → Accounts**.

### Cara Build di macOS

#### Opsi A: Build `.ipa` Signed Langsung (Ad-Hoc / Development / App Store Connect)
```bash
bash packaging/ios/package-ios.sh \
  --brand polda-bali \
  --public-server-url https://twg.domain-anda.com \
  --version 0.1.0 \
  --build-number 1 \
  --bundle-id id.twg.app \
  --team-id YOUR_APPLE_TEAM_ID \
  --export-method development
```
Nilai `--export-method` yang didukung:
- `development` — instalasi langsung ke iPad yang terdaftar di Apple Developer.
- `ad-hoc` — distribusi `.ipa` ke daftar UDID iPad tertentu tanpa App Store.
- `app-store-connect` — unggah ke TestFlight / App Store.

**Output:** `dist/TWG-3D-<brand>-ipad-arm64-v<version>.ipa`.

#### Opsi B: Build Unsigned `.xcarchive` (Signing Manual lewat Xcode Organizer)
Jika `--team-id` tidak diisi, script akan membuat arsip unsigned:
```bash
bash packaging/ios/package-ios.sh \
  --brand polda-bali \
  --public-server-url https://twg.domain-anda.com \
  --version 0.1.0
```
**Output:** `dist/TWG-3D-<brand>-ipad-arm64-unsigned-v<version>.xcarchive.zip`.
Anda juga bisa membuka `packaging/ios/TWG-3D-iPad.xcodeproj` langsung di Xcode, pilih target iPad fisik yang tersambung via USB, pilih **Team** di tab *Signing & Capabilities*, lalu klik **Run (▶)** atau **Product → Archive**.

**Opsi berguna:**
- `--skip-rust` — lewati `cargo build --target aarch64-apple-ios` jika `target/aarch64-apple-ios/release/libtwg_app.a` sudah terbaru (mempercepat iterasi Swift / Xcode signing).

---

## Troubleshooting Packaging Cepat

| Platform | Masalah | Solusi |
| --- | --- | --- |
| **Android (Windows)** | `cargo-ndk is not installed` | Jalankan `rustup target add aarch64-linux-android` lalu `cargo install cargo-ndk`. |
| **Android (Windows)** | Error versi Java (`Unsupported class file major version` / JDK 25) | Set `JAVA_HOME` ke JDK 17 atau JDK 21 (mis. `C:\Program Files\Java\jdk-21`). `package-android.bat` otomatis memprioritaskan `%JAVA_HOME%\bin`. |
| **Android** | APK keluar sebagai `app-release-unsigned.apk` / memakai debug key | Pastikan `packaging/android/keystore.properties` ada dan path `storeFile` menunjuk ke file `.jks` yang valid (cek via `gradle :app:signingReport`). |
| **Android** | `INSTALL_FAILED_NO_MATCHING_ABIS` saat install ke Emulator | Gunakan emulator 64-bit (`x86_64`, mis. `Pixel_Tablet_API_34`) dan build dengan `--abi x86_64` (perlu `rustup target add x86_64-linux-android`). |
| **Android** | Crash saat buka app (`libc++_shared.so not found`) | Pastikan `ndk.version` di `local.properties` valid (sesuai folder di `Android/Sdk/ndk/`) sehingga `package-android.bat/.sh` menyalin `libc++_shared.so` ke `jniLibs/<abi>/`. |
| **iPadOS** | `xcodegen: command not found` | Jalankan `brew install xcodegen`. |
| **iPadOS** | Provisioning profile / signing error saat `xcodebuild` | Buka `packaging/ios/TWG-3D-iPad.xcodeproj` di Xcode, aktifkan *Automatically manage signing*, pilih Team, pastikan UDID iPad terdaftar, lalu ulangi build. |
| **iPadOS / Android** | Video Billboard / Preview gagal diputar | Pastikan format file video adalah **`.mp4` (H.264 / H.265 + AAC)** agar kompatibel 100% dengan `AVFoundation` (iPadOS) dan `MediaCodec` (Android). |
