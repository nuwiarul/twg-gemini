use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_void},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

/// `true` when compiled for Android Tablet or iPadOS/iOS.
pub const IS_MOBILE: bool = cfg!(any(target_os = "android", target_os = "ios"));

/// `true` on platforms where an explicit "Keluar Aplikasi" button is appropriate
/// (Desktop and Android Tablet). Intentionally hidden on iPadOS/iOS per Apple HIG.
pub const SUPPORTS_APP_EXIT_BUTTON: bool = !cfg!(target_os = "ios");

static MOBILE_DATA_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static PENDING_PICKED_FILES: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
static PENDING_MOBILE_TEXT_EVENTS: OnceLock<Mutex<Vec<MobileTextEvent>>> = OnceLock::new();
static LAST_KEYBOARD_VISIBLE: AtomicBool = AtomicBool::new(false);
static KEYBOARD_INSET_LOGICAL_BITS: AtomicU32 = AtomicU32::new(0);

/// Text/key/clipboard events bridged from Android `GameActivity` (`GameTextInput`),
/// native mobile clipboard callbacks, and the mobile keyboard accessory toolbar into `egui`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MobileTextEvent {
    Backspace(usize),
    Text(String),
    Enter,
    CursorLeft,
    CursorRight,
    SelectAll,
    Copy,
    Cut,
    Paste(String),
}

/// C-ABI callback signature invoked when Rust requests the native mobile host
/// (Android Kotlin / iPadOS Swift) to open the OS file picker.
///
/// Arguments:
/// - `slot_id`: UTF-8 NUL-terminated identifier of the UI slot requesting a file
/// - `title`: UTF-8 NUL-terminated picker title
/// - `extensions_csv`: UTF-8 NUL-terminated comma-separated lowercase extensions (e.g. `"glb,gltf"`)
pub type MobilePickFileCallback = extern "C" fn(
    slot_id: *const c_char,
    title: *const c_char,
    extensions_csv: *const c_char,
);

/// C-ABI callback signature invoked when Rust wants the native mobile host
/// to show or hide the on-screen virtual keyboard for `egui` text fields.
pub type MobileKeyboardCallback = extern "C" fn(visible: bool);

/// C-ABI callback signature invoked when Rust wants the native mobile host (iOS 16+)
/// to enforce Landscape orientation lock via `UIWindowScene.requestGeometryUpdate`.
pub type MobileOrientationLockCallback = extern "C" fn();

/// C-ABI callback signature invoked when Rust requests the native mobile host (Android)
/// to cleanly finish and remove the app activity task.
pub type MobileAppExitCallback = extern "C" fn();

/// C-ABI callback signature invoked when Rust writes text to the native OS clipboard
/// (`ClipboardManager` on Android, `UIPasteboard` on iPadOS).
pub type MobileSetClipboardCallback = extern "C" fn(text: *const c_char);

/// C-ABI callback signature invoked when Rust asks the native mobile host to read plain text
/// from the OS clipboard and deliver it asynchronously via [`twg_mobile_deliver_clipboard_text`].
pub type MobileRequestClipboardCallback = extern "C" fn();

static PICK_FILE_CALLBACK: OnceLock<Mutex<Option<MobilePickFileCallback>>> = OnceLock::new();
static KEYBOARD_CALLBACK: OnceLock<Mutex<Option<MobileKeyboardCallback>>> = OnceLock::new();
static ORIENTATION_LOCK_CALLBACK: OnceLock<Mutex<Option<MobileOrientationLockCallback>>> =
    OnceLock::new();
static APP_EXIT_CALLBACK: OnceLock<Mutex<Option<MobileAppExitCallback>>> = OnceLock::new();
static SET_CLIPBOARD_CALLBACK: OnceLock<Mutex<Option<MobileSetClipboardCallback>>> =
    OnceLock::new();
static REQUEST_CLIPBOARD_CALLBACK: OnceLock<Mutex<Option<MobileRequestClipboardCallback>>> =
    OnceLock::new();

fn data_dir_slot() -> &'static Mutex<Option<PathBuf>> {
    MOBILE_DATA_DIR.get_or_init(|| Mutex::new(None))
}

fn picked_files_map() -> &'static Mutex<HashMap<String, PathBuf>> {
    PENDING_PICKED_FILES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn mobile_text_events_queue() -> &'static Mutex<Vec<MobileTextEvent>> {
    PENDING_MOBILE_TEXT_EVENTS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Queues a text diff (`backspaces` deletions followed by `text` insertion) delivered by
/// Android `GameActivity.stateChanged`.
pub fn push_mobile_text_diff(backspaces: usize, text: &str) {
    if backspaces == 0 && text.is_empty() {
        return;
    }
    if let Ok(mut queue) = mobile_text_events_queue().lock() {
        if backspaces > 0 {
            queue.push(MobileTextEvent::Backspace(backspaces));
        }
        if !text.is_empty() {
            queue.push(MobileTextEvent::Text(text.to_string()));
        }
    }
}

/// Queues an Enter/Done editor action delivered by Android `GameActivity.onEditorAction`.
pub fn push_mobile_enter() {
    if let Ok(mut queue) = mobile_text_events_queue().lock() {
        queue.push(MobileTextEvent::Enter);
    }
}

/// Queues a left-arrow cursor step from the mobile keyboard accessory toolbar.
pub fn push_mobile_cursor_left() {
    if let Ok(mut queue) = mobile_text_events_queue().lock() {
        queue.push(MobileTextEvent::CursorLeft);
    }
}

/// Queues a right-arrow cursor step from the mobile keyboard accessory toolbar.
pub fn push_mobile_cursor_right() {
    if let Ok(mut queue) = mobile_text_events_queue().lock() {
        queue.push(MobileTextEvent::CursorRight);
    }
}

/// Queues a Select All (`Command+A`) action from the mobile keyboard accessory toolbar.
pub fn push_mobile_select_all() {
    if let Ok(mut queue) = mobile_text_events_queue().lock() {
        queue.push(MobileTextEvent::SelectAll);
    }
}

/// Queues a Copy (`egui::Event::Copy`) action from the mobile keyboard accessory toolbar.
pub fn push_mobile_copy() {
    if let Ok(mut queue) = mobile_text_events_queue().lock() {
        queue.push(MobileTextEvent::Copy);
    }
}

/// Queues a Cut (`egui::Event::Cut`) action from the mobile keyboard accessory toolbar.
pub fn push_mobile_cut() {
    if let Ok(mut queue) = mobile_text_events_queue().lock() {
        queue.push(MobileTextEvent::Cut);
    }
}

/// Queues plain text read from the native mobile OS clipboard for injection as `egui::Event::Paste`.
pub fn push_mobile_paste(text: &str) {
    if text.is_empty() {
        return;
    }
    if let Ok(mut queue) = mobile_text_events_queue().lock() {
        queue.push(MobileTextEvent::Paste(text.to_string()));
    }
}

/// Drains all pending mobile IME text events for injection into `bevy_egui`.
pub fn take_mobile_text_events() -> Vec<MobileTextEvent> {
    mobile_text_events_queue()
        .lock()
        .ok()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}

fn pick_callback_slot() -> &'static Mutex<Option<MobilePickFileCallback>> {
    PICK_FILE_CALLBACK.get_or_init(|| Mutex::new(None))
}

fn keyboard_callback_slot() -> &'static Mutex<Option<MobileKeyboardCallback>> {
    KEYBOARD_CALLBACK.get_or_init(|| Mutex::new(None))
}

fn orientation_lock_callback_slot() -> &'static Mutex<Option<MobileOrientationLockCallback>> {
    ORIENTATION_LOCK_CALLBACK.get_or_init(|| Mutex::new(None))
}

fn app_exit_callback_slot() -> &'static Mutex<Option<MobileAppExitCallback>> {
    APP_EXIT_CALLBACK.get_or_init(|| Mutex::new(None))
}

fn set_clipboard_callback_slot() -> &'static Mutex<Option<MobileSetClipboardCallback>> {
    SET_CLIPBOARD_CALLBACK.get_or_init(|| Mutex::new(None))
}

fn request_clipboard_callback_slot() -> &'static Mutex<Option<MobileRequestClipboardCallback>> {
    REQUEST_CLIPBOARD_CALLBACK.get_or_init(|| Mutex::new(None))
}

/// Called by the Android (Kotlin/JNI) or iPadOS (Swift) host before starting Bevy
/// to provide the OS-verified writable sandbox directory (e.g. `context.filesDir`
/// or `Library/Application Support/TWG-3D`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn twg_mobile_set_data_dir(path: *const c_char) {
    if path.is_null() {
        return;
    }
    let Ok(s) = unsafe { CStr::from_ptr(path) }.to_str() else {
        return;
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Ok(mut guard) = data_dir_slot().lock() {
        *guard = Some(PathBuf::from(trimmed));
    }
}

/// Registers the native OS file picker callback from Swift (iPadOS) or JNI bridge (Android).
#[unsafe(no_mangle)]
pub extern "C" fn twg_mobile_register_file_picker(cb: MobilePickFileCallback) {
    if let Ok(mut guard) = pick_callback_slot().lock() {
        *guard = Some(cb);
    }
}

/// Registers the native virtual keyboard show/hide callback from Swift (iPadOS) or JNI (Android).
#[unsafe(no_mangle)]
pub extern "C" fn twg_mobile_register_keyboard_handler(cb: MobileKeyboardCallback) {
    if let Ok(mut guard) = keyboard_callback_slot().lock() {
        *guard = Some(cb);
    }
}

/// Registers the native iOS 16+ Landscape orientation enforcement callback from Swift.
#[unsafe(no_mangle)]
pub extern "C" fn twg_mobile_register_orientation_handler(cb: MobileOrientationLockCallback) {
    if let Ok(mut guard) = orientation_lock_callback_slot().lock() {
        *guard = Some(cb);
    }
}

/// Registers the native Android activity exit callback from JNI (`MainActivity.exitApp`).
#[unsafe(no_mangle)]
pub extern "C" fn twg_mobile_register_app_exit_handler(cb: MobileAppExitCallback) {
    if let Ok(mut guard) = app_exit_callback_slot().lock() {
        *guard = Some(cb);
    }
}

/// Registers the native mobile OS clipboard read/write callbacks from Swift (iPadOS `UIPasteboard`)
/// or Kotlin/JNI (Android `ClipboardManager`).
#[unsafe(no_mangle)]
pub extern "C" fn twg_mobile_register_clipboard_handlers(
    set_cb: MobileSetClipboardCallback,
    request_paste_cb: MobileRequestClipboardCallback,
) {
    if let Ok(mut guard) = set_clipboard_callback_slot().lock() {
        *guard = Some(set_cb);
    }
    if let Ok(mut guard) = request_clipboard_callback_slot().lock() {
        *guard = Some(request_paste_cb);
    }
}

/// Called by the Android (Kotlin/JNI) or iPadOS (Swift) host with plain text read from the
/// OS clipboard in response to [`request_mobile_clipboard_paste`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn twg_mobile_deliver_clipboard_text(text: *const c_char) {
    if text.is_null() {
        return;
    }
    if let Ok(s) = unsafe { CStr::from_ptr(text) }.to_str() {
        push_mobile_paste(s);
    }
}

/// Called by the Android/iPadOS host once the user selects a file in the native OS file picker
/// and the host has copied it into a readable local sandbox path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn twg_mobile_deliver_picked_file(
    slot_id: *const c_char,
    local_path: *const c_char,
) {
    if slot_id.is_null() || local_path.is_null() {
        return;
    }
    let Ok(slot) = unsafe { CStr::from_ptr(slot_id) }.to_str() else {
        return;
    };
    let Ok(path) = unsafe { CStr::from_ptr(local_path) }.to_str() else {
        return;
    };
    if slot.is_empty() || path.is_empty() {
        return;
    }
    if let Ok(mut map) = picked_files_map().lock() {
        map.insert(slot.to_string(), PathBuf::from(path));
    }
}

/// Per-user writable data directory across Windows, macOS, Linux, Android, and iPadOS/iOS.
pub fn resolve_user_data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("TWG_DATA_DIR")
        && !custom.trim().is_empty()
    {
        return PathBuf::from(custom.trim());
    }

    if let Ok(guard) = data_dir_slot().lock()
        && let Some(dir) = guard.as_ref()
    {
        return dir.clone();
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local_app_data).join("TWG-3D");
        }
        if let Some(app_data) = std::env::var_os("APPDATA") {
            return PathBuf::from(app_data).join("TWG-3D");
        }
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("TWG-3D");
        }
    }

    #[cfg(target_os = "android")]
    {
        // Fallback if host did not call `twg_mobile_set_data_dir` yet.
        if let Some(home) = std::env::var_os("HOME")
            && !home.is_empty()
        {
            return PathBuf::from(home).join("twg-app");
        }
        return PathBuf::from("/data/local/tmp/twg-app");
    }

    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    )))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
            && !xdg.is_empty()
        {
            return PathBuf::from(xdg).join("twg-app");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("twg-app");
        }
    }

    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Polls whether the native mobile file picker has delivered a picked file for `slot_id`.
/// Always returns `None` on desktop (where `trigger_file_pick` resolves synchronously).
pub fn take_picked_file(slot_id: &str) -> Option<PathBuf> {
    if !IS_MOBILE {
        return None;
    }
    picked_files_map()
        .lock()
        .ok()
        .and_then(|mut map| map.remove(slot_id))
}

/// Opens a file picker:
/// - On Desktop (Windows, macOS, Linux): opens `rfd::FileDialog` synchronously and returns `Some(path)`.
/// - On Android / iPadOS: triggers the registered native OS document picker asynchronously
///   (non-blocking so the UI thread never deadlocks) and returns `None`; the result will be
///   delivered on a subsequent frame via [`take_picked_file`].
pub fn trigger_file_pick(
    slot_id: &str,
    title: &str,
    filter_name: &str,
    extensions: &[&str],
) -> Option<PathBuf> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = slot_id;
        rfd::FileDialog::new()
            .set_title(title)
            .add_filter(filter_name, extensions)
            .pick_file()
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = filter_name;
        let cb = pick_callback_slot().lock().ok().and_then(|g| *g);
        if let Some(cb) = cb
            && let (Ok(c_slot), Ok(c_title), Ok(c_exts)) = (
                CString::new(slot_id),
                CString::new(title),
                CString::new(extensions.join(",")),
            )
        {
            cb(c_slot.as_ptr(), c_title.as_ptr(), c_exts.as_ptr());
        } else {
            tracing::warn!(
                slot_id,
                title,
                "Native mobile file picker callback is not registered"
            );
        }
        None
    }
}

/// Notifies the native mobile host when `egui` gains or loses text-input focus so the
/// on-screen virtual keyboard can be shown or dismissed automatically.
pub fn sync_soft_keyboard(wants_keyboard: bool) {
    if !IS_MOBILE {
        return;
    }
    let prev = LAST_KEYBOARD_VISIBLE.swap(wants_keyboard, Ordering::Relaxed);
    if prev == wants_keyboard {
        return;
    }
    if let Ok(guard) = keyboard_callback_slot().lock()
        && let Some(cb) = *guard
    {
        cb(wants_keyboard);
    }
}

/// Called by the iPadOS (Swift `keyboardWillChangeFrameNotification`) or Android
/// (Kotlin `WindowInsetsCompat.Type.ime()`) host whenever the on-screen virtual keyboard
/// appears, resizes, or hides. `logical_height` is in logical points / dp matching egui.
#[unsafe(no_mangle)]
pub extern "C" fn twg_mobile_set_keyboard_inset(logical_height: f32) {
    let clamped = if logical_height.is_finite() && logical_height > 0.0 {
        logical_height.clamp(0.0, 2000.0)
    } else {
        0.0
    };
    KEYBOARD_INSET_LOGICAL_BITS.store(clamped.to_bits(), Ordering::Relaxed);
}

/// Current bottom height (in logical points / dp) occupied by the docked mobile virtual keyboard.
/// Always `0.0` on desktop or when using a physical/floating keyboard that does not cover the bottom edge.
pub fn mobile_keyboard_inset_logical() -> f32 {
    f32::from_bits(KEYBOARD_INSET_LOGICAL_BITS.load(Ordering::Relaxed))
}

/// Forces the native mobile virtual keyboard to dismiss immediately.
pub fn dismiss_soft_keyboard() {
    if !IS_MOBILE {
        return;
    }
    LAST_KEYBOARD_VISIBLE.store(false, Ordering::Relaxed);
    twg_mobile_set_keyboard_inset(0.0);
    if let Ok(guard) = keyboard_callback_slot().lock()
        && let Some(cb) = *guard
    {
        cb(false);
    }
}

/// Requests the native mobile host (iOS 16+) to refresh supported orientations and lock Landscape.
pub fn enforce_landscape_orientation() {
    if !IS_MOBILE {
        return;
    }
    if let Ok(guard) = orientation_lock_callback_slot().lock()
        && let Some(cb) = *guard
    {
        cb();
    }
}

/// Requests the native mobile host (Android) to close and remove the app task cleanly.
pub fn request_native_exit() {
    if !IS_MOBILE {
        return;
    }
    if let Ok(guard) = app_exit_callback_slot().lock()
        && let Some(cb) = *guard
    {
        cb();
    }
}

/// Writes plain text to the native mobile OS clipboard (`ClipboardManager` / `UIPasteboard`).
pub fn set_mobile_clipboard_text(text: &str) {
    if text.is_empty() {
        return;
    }
    let cb = set_clipboard_callback_slot().lock().ok().and_then(|g| *g);
    if let Some(cb) = cb
        && let Ok(c_text) = CString::new(text)
    {
        cb(c_text.as_ptr());
    }
}

/// Asks the native mobile OS host to read plain text from the clipboard asynchronously
/// and deliver it back via [`twg_mobile_deliver_clipboard_text`].
pub fn request_mobile_clipboard_paste() {
    let cb = request_clipboard_callback_slot()
        .lock()
        .ok()
        .and_then(|g| *g);
    if let Some(cb) = cb {
        cb();
    }
}

/// Returns a `reqwest::ClientBuilder` configured for the current platform.
///
/// On Android, `reqwest` 0.13's default `rustls-platform-verifier` panics unless its external
/// Kotlin verifier plugin is initialized via JNI. Using `rustls` with embedded Mozilla roots
/// (`webpki-roots`) keeps all HTTPS calls (OSM/Esri map tiles, HTTPS API servers, indoor floor
/// plans) working reliably across every Android API level without extra Kotlin dependencies.
pub fn http_client_builder() -> reqwest::ClientBuilder {
    #[cfg(target_os = "android")]
    {
        let mut root_store = rustls::RootCertStore::empty();
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let mut tls_config = rustls::ClientConfig::builder_with_provider(
            std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
        )
        .with_safe_default_protocol_versions()
        .expect("rustls default protocol versions")
        .with_root_certificates(root_store)
        .with_no_client_auth();
        tls_config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        reqwest::Client::builder().use_preconfigured_tls(tls_config)
    }
    #[cfg(not(target_os = "android"))]
    {
        reqwest::Client::builder()
    }
}

// ---------------------------------------------------------------------------
// Native Mobile Media Decoder Bridge (AVFoundation on iPadOS, MediaCodec on Android)
// ---------------------------------------------------------------------------

/// Video stream metadata probed directly by the native mobile OS decoder
/// (`AVURLAsset` on iPadOS, `MediaMetadataRetriever` + `MediaExtractor` on Android).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVideoProbe {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub duration_sec: f64,
    pub has_audio: bool,
    pub ok: bool,
}

/// Sink callback passed to `MobileAudioExtractPcmCallback` so native OS audio decoders
/// can stream decoded `s16le` 44.1kHz stereo PCM chunks directly into a Rust `Vec<u8>`.
pub type MobileBytesSinkCallback =
    extern "C" fn(user_data: *mut c_void, data: *const u8, len: usize);

pub type MobileVideoProbeCallback =
    extern "C" fn(path: *const c_char, out_probe: *mut NativeVideoProbe) -> bool;

pub type MobileVideoOpenCallback =
    extern "C" fn(path: *const c_char, out_w: u32, out_h: u32, start_sec: f64) -> u64;

/// Returns `1` when a frame was written into `dst_rgba`, `0` on clean EOF, `-1` on error.
pub type MobileVideoReadFrameCallback =
    extern "C" fn(handle: u64, dst_rgba: *mut u8, dst_len: usize, out_pts_sec: *mut f64) -> i32;

pub type MobileVideoCloseCallback = extern "C" fn(handle: u64);

pub type MobileAudioExtractPcmCallback = extern "C" fn(
    path: *const c_char,
    start_sec: f64,
    sink_cb: MobileBytesSinkCallback,
    user_data: *mut c_void,
) -> bool;

#[derive(Clone, Copy)]
struct NativeVideoDecoderVtable {
    probe: MobileVideoProbeCallback,
    open: MobileVideoOpenCallback,
    read_frame: MobileVideoReadFrameCallback,
    close: MobileVideoCloseCallback,
    extract_audio_pcm: MobileAudioExtractPcmCallback,
}

static VIDEO_DECODER_VTABLE: OnceLock<Mutex<Option<NativeVideoDecoderVtable>>> = OnceLock::new();

fn video_decoder_slot() -> &'static Mutex<Option<NativeVideoDecoderVtable>> {
    VIDEO_DECODER_VTABLE.get_or_init(|| Mutex::new(None))
}

/// Registers the native mobile OS video & audio decoder callbacks from Swift (iPadOS `AVFoundation`)
/// or Kotlin/JNI (Android `MediaExtractor` + `MediaCodec`).
#[unsafe(no_mangle)]
pub extern "C" fn twg_mobile_register_video_decoder(
    probe_cb: MobileVideoProbeCallback,
    open_cb: MobileVideoOpenCallback,
    read_cb: MobileVideoReadFrameCallback,
    close_cb: MobileVideoCloseCallback,
    audio_pcm_cb: MobileAudioExtractPcmCallback,
) {
    if let Ok(mut guard) = video_decoder_slot().lock() {
        *guard = Some(NativeVideoDecoderVtable {
            probe: probe_cb,
            open: open_cb,
            read_frame: read_cb,
            close: close_cb,
            extract_audio_pcm: audio_pcm_cb,
        });
    }
}

/// Returns `true` if a native OS hardware video/audio decoder bridge has been registered
/// (iPadOS AVFoundation or Android MediaCodec).
pub fn native_media_decoder_available() -> bool {
    video_decoder_slot()
        .lock()
        .ok()
        .is_some_and(|g| g.is_some())
}

/// Probes video dimensions, FPS, duration, and audio presence via the registered native OS decoder.
pub fn native_probe_video(path: &Path) -> Option<NativeVideoProbe> {
    let vtable = video_decoder_slot().lock().ok().and_then(|g| *g)?;
    let path_str = path.to_str()?;
    let c_path = CString::new(path_str).ok()?;
    let mut probe = NativeVideoProbe::default();
    let ok = (vtable.probe)(c_path.as_ptr(), &mut probe);
    if ok && probe.ok {
        Some(probe)
    } else {
        None
    }
}

const MAX_EXTRACTED_PCM_BYTES: usize = 64 * 1024 * 1024; // ~6 minutes @ 44.1kHz stereo s16le

extern "C" fn append_pcm_bytes(user_data: *mut c_void, data: *const u8, len: usize) {
    if user_data.is_null() || data.is_null() || len == 0 {
        return;
    }
    let out = unsafe { &mut *(user_data as *mut Vec<u8>) };
    let remaining = MAX_EXTRACTED_PCM_BYTES.saturating_sub(out.len());
    let to_copy = len.min(remaining);
    if to_copy > 0 {
        let slice = unsafe { std::slice::from_raw_parts(data, to_copy) };
        out.extend_from_slice(slice);
    }
}

/// Extracts decoded signed 16-bit little-endian PCM audio (`44100 Hz`, `2 channels`) from a video
/// or audio file using the registered native OS decoder (`AVAssetReader` / `MediaCodec`).
pub fn native_extract_audio_pcm_s16le_44100_stereo(path: &Path, start_sec: f32) -> Option<Vec<u8>> {
    let vtable = video_decoder_slot().lock().ok().and_then(|g| *g)?;
    let path_str = path.to_str()?;
    let c_path = CString::new(path_str).ok()?;
    let mut pcm = Vec::<u8>::new();
    let ok = (vtable.extract_audio_pcm)(
        c_path.as_ptr(),
        (start_sec.max(0.0)) as f64,
        append_pcm_bytes,
        (&mut pcm as *mut Vec<u8>).cast::<c_void>(),
    );
    if ok && !pcm.is_empty() {
        // Ensure frame alignment (4 bytes per 16-bit stereo sample frame)
        let aligned = pcm.len() - (pcm.len() % 4);
        pcm.truncate(aligned);
        if pcm.is_empty() { None } else { Some(pcm) }
    } else {
        None
    }
}

/// RAII handle to an active native OS pull-based video frame decoder stream.
/// Guarantees native decoder resources (`AVAssetReader` / `MediaCodec`) are released on drop.
pub struct NativeVideoStream {
    handle: u64,
    vtable: NativeVideoDecoderVtable,
}

impl NativeVideoStream {
    pub fn open(path: &Path, out_w: u32, out_h: u32, start_sec: f32) -> Option<Self> {
        let vtable = video_decoder_slot().lock().ok().and_then(|g| *g)?;
        let path_str = path.to_str()?;
        let c_path = CString::new(path_str).ok()?;
        let handle = (vtable.open)(c_path.as_ptr(), out_w, out_h, (start_sec.max(0.0)) as f64);
        if handle == 0 {
            return None;
        }
        Some(Self { handle, vtable })
    }

    /// Reads the next RGBA8 frame into `dst_rgba` (must have length `out_w * out_h * 4`).
    /// Returns `Some(pts_sec)` when a frame was decoded, or `None` on EOF/error.
    pub fn read_frame(&mut self, dst_rgba: &mut [u8]) -> Option<f64> {
        let mut pts_sec = -1.0_f64;
        let rc = (self.vtable.read_frame)(
            self.handle,
            dst_rgba.as_mut_ptr(),
            dst_rgba.len(),
            &mut pts_sec,
        );
        if rc == 1 { Some(pts_sec) } else { None }
    }
}

impl Drop for NativeVideoStream {
    fn drop(&mut self) {
        if self.handle != 0 {
            (self.vtable.close)(self.handle);
            self.handle = 0;
        }
    }
}

#[cfg(test)]
pub(crate) static MOBILE_TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    static MOCK_CLOSES: AtomicUsize = AtomicUsize::new(0);
    static MOCK_FRAMES_LEFT: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn mock_probe(_path: *const c_char, out_probe: *mut NativeVideoProbe) -> bool {
        unsafe {
            *out_probe = NativeVideoProbe {
                width: 1280,
                height: 720,
                fps: 30.0,
                duration_sec: 12.5,
                has_audio: true,
                ok: true,
            };
        }
        true
    }

    extern "C" fn mock_open(_path: *const c_char, _w: u32, _h: u32, _start: f64) -> u64 {
        MOCK_FRAMES_LEFT.store(2, Ordering::SeqCst);
        99
    }

    extern "C" fn mock_read(
        handle: u64,
        dst: *mut u8,
        dst_len: usize,
        out_pts: *mut f64,
    ) -> i32 {
        assert_eq!(handle, 99);
        let left = MOCK_FRAMES_LEFT.load(Ordering::SeqCst);
        if left == 0 {
            return 0;
        }
        MOCK_FRAMES_LEFT.store(left - 1, Ordering::SeqCst);
        let slice = unsafe { std::slice::from_raw_parts_mut(dst, dst_len) };
        slice.fill(0xAB);
        unsafe {
            *out_pts = if left == 2 { 0.0 } else { 0.033 };
        }
        1
    }

    extern "C" fn mock_close(handle: u64) {
        if handle == 99 {
            MOCK_CLOSES.fetch_add(1, Ordering::SeqCst);
        }
    }

    extern "C" fn mock_audio(
        _path: *const c_char,
        _start: f64,
        sink: MobileBytesSinkCallback,
        user_data: *mut c_void,
    ) -> bool {
        let sample_chunk: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
        sink(user_data, sample_chunk.as_ptr(), sample_chunk.len());
        true
    }

    #[test]
    fn native_media_decoder_bridge_roundtrips_probe_stream_audio_and_drop() {
        let prev = video_decoder_slot().lock().unwrap().take();
        MOCK_CLOSES.store(0, Ordering::SeqCst);

        twg_mobile_register_video_decoder(
            mock_probe,
            mock_open,
            mock_read,
            mock_close,
            mock_audio,
        );
        assert!(native_media_decoder_available());

        let probe = native_probe_video(Path::new("demo.mp4")).expect("probe should succeed");
        assert_eq!(probe.width, 1280);
        assert_eq!(probe.height, 720);
        assert!(probe.has_audio);

        {
            let mut stream =
                NativeVideoStream::open(Path::new("demo.mp4"), 4, 4, 0.0).expect("open stream");
            let mut buf = vec![0u8; 4 * 4 * 4];
            assert_eq!(stream.read_frame(&mut buf), Some(0.0));
            assert!(buf.iter().all(|&b| b == 0xAB));
            assert_eq!(stream.read_frame(&mut buf), Some(0.033));
            assert_eq!(stream.read_frame(&mut buf), None);
        }
        assert_eq!(MOCK_CLOSES.load(Ordering::SeqCst), 1);

        let pcm = native_extract_audio_pcm_s16le_44100_stereo(Path::new("demo.mp4"), 0.0)
            .expect("audio pcm");
        assert_eq!(pcm, vec![1, 2, 3, 4, 5, 6, 7, 8]);

        // Restore previous state so other tests are unaffected
        *video_decoder_slot().lock().unwrap() = prev;
    }

    #[test]
    fn mobile_keyboard_inset_clamps_invalid_and_roundtrips() {
        let _guard = MOBILE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = mobile_keyboard_inset_logical();
        twg_mobile_set_keyboard_inset(-12.0);
        assert_eq!(mobile_keyboard_inset_logical(), 0.0);
        twg_mobile_set_keyboard_inset(f32::NAN);
        assert_eq!(mobile_keyboard_inset_logical(), 0.0);
        twg_mobile_set_keyboard_inset(342.5);
        assert!((mobile_keyboard_inset_logical() - 342.5).abs() < 1e-4);
        twg_mobile_set_keyboard_inset(prev);
    }

    #[test]
    fn mobile_text_events_queue_roundtrips_diff_and_enter() {
        let _guard = MOBILE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = take_mobile_text_events();
        push_mobile_text_diff(0, "");
        assert!(take_mobile_text_events().is_empty());

        push_mobile_text_diff(0, "ad");
        push_mobile_text_diff(1, "min");
        push_mobile_enter();
        push_mobile_cursor_left();
        push_mobile_cursor_right();
        push_mobile_select_all();
        push_mobile_copy();
        push_mobile_cut();
        push_mobile_paste("");
        push_mobile_paste("https://twg.local");

        assert_eq!(
            take_mobile_text_events(),
            vec![
                MobileTextEvent::Text("ad".to_string()),
                MobileTextEvent::Backspace(1),
                MobileTextEvent::Text("min".to_string()),
                MobileTextEvent::Enter,
                MobileTextEvent::CursorLeft,
                MobileTextEvent::CursorRight,
                MobileTextEvent::SelectAll,
                MobileTextEvent::Copy,
                MobileTextEvent::Cut,
                MobileTextEvent::Paste("https://twg.local".to_string()),
            ]
        );
        assert!(take_mobile_text_events().is_empty());
    }

    #[test]
    fn mobile_clipboard_callbacks_roundtrip_set_and_async_paste() {
        let _guard = MOBILE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        static MOCK_CLIPBOARD: OnceLock<Mutex<String>> = OnceLock::new();

        extern "C" fn mock_set_clip(text: *const c_char) {
            if let Ok(s) = unsafe { CStr::from_ptr(text) }.to_str() {
                *MOCK_CLIPBOARD
                    .get_or_init(|| Mutex::new(String::new()))
                    .lock()
                    .unwrap() = s.to_string();
            }
        }

        extern "C" fn mock_req_clip() {
            let cur = MOCK_CLIPBOARD
                .get_or_init(|| Mutex::new(String::new()))
                .lock()
                .unwrap()
                .clone();
            if let Ok(c) = CString::new(cur) {
                unsafe {
                    twg_mobile_deliver_clipboard_text(c.as_ptr());
                }
            }
        }

        let prev_set = set_clipboard_callback_slot().lock().unwrap().take();
        let prev_req = request_clipboard_callback_slot().lock().unwrap().take();
        let _ = take_mobile_text_events();

        twg_mobile_register_clipboard_handlers(mock_set_clip, mock_req_clip);
        set_mobile_clipboard_text("TWG-123");
        request_mobile_clipboard_paste();

        assert_eq!(
            take_mobile_text_events(),
            vec![MobileTextEvent::Paste("TWG-123".to_string())]
        );

        *set_clipboard_callback_slot().lock().unwrap() = prev_set;
        *request_clipboard_callback_slot().lock().unwrap() = prev_req;
    }
}
