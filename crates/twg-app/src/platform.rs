use std::{
    collections::HashMap,
    ffi::{CStr, c_char},
    path::PathBuf,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
#[cfg(any(target_os = "android", target_os = "ios"))]
use std::ffi::CString;

/// `true` when compiled for Android Tablet or iPadOS/iOS.
pub const IS_MOBILE: bool = cfg!(any(target_os = "android", target_os = "ios"));

static MOBILE_DATA_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static PENDING_PICKED_FILES: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
static LAST_KEYBOARD_VISIBLE: AtomicBool = AtomicBool::new(false);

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

static PICK_FILE_CALLBACK: OnceLock<Mutex<Option<MobilePickFileCallback>>> = OnceLock::new();
static KEYBOARD_CALLBACK: OnceLock<Mutex<Option<MobileKeyboardCallback>>> = OnceLock::new();
static ORIENTATION_LOCK_CALLBACK: OnceLock<Mutex<Option<MobileOrientationLockCallback>>> =
    OnceLock::new();

fn data_dir_slot() -> &'static Mutex<Option<PathBuf>> {
    MOBILE_DATA_DIR.get_or_init(|| Mutex::new(None))
}

fn picked_files_map() -> &'static Mutex<HashMap<String, PathBuf>> {
    PENDING_PICKED_FILES.get_or_init(|| Mutex::new(HashMap::new()))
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
