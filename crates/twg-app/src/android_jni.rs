#![cfg(target_os = "android")]

use std::{
    ffi::{CStr, CString, c_char, c_void},
    sync::{Mutex, OnceLock},
};

use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JByteArray, JDoubleArray, JObject, JString, JValue},
    sys::jint,
};

use crate::platform::{
    MobileBytesSinkCallback, NativeVideoProbe, push_mobile_enter, push_mobile_text_diff,
    twg_mobile_deliver_clipboard_text, twg_mobile_deliver_picked_file,
    twg_mobile_register_app_exit_handler, twg_mobile_register_clipboard_handlers,
    twg_mobile_register_file_picker, twg_mobile_register_keyboard_handler,
    twg_mobile_register_video_decoder, twg_mobile_set_data_dir, twg_mobile_set_keyboard_inset,
};

static ANDROID_VM: OnceLock<JavaVM> = OnceLock::new();
static MAIN_ACTIVITY_REF: Mutex<Option<GlobalRef>> = Mutex::new(None);

fn clear_jni_exception(env: &mut JNIEnv) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
}

fn store_main_activity(env: &JNIEnv, this: &JObject) {
    if ANDROID_VM.get().is_none()
        && let Ok(vm) = env.get_java_vm()
    {
        let _ = ANDROID_VM.set(vm);
    }
    if !this.is_null()
        && let Ok(global_ref) = env.new_global_ref(this)
        && let Ok(mut guard) = MAIN_ACTIVITY_REF.lock()
    {
        *guard = Some(global_ref);
    }
}

/// Runs a JNI closure against the live `id.twg.app.MainActivity` instance (NOT `Application`,
/// which is what `ndk_context::android_context().context()` returns under `GameActivity`).
/// Always clears any pending Java exception so a JNI lookup/call error can never abort the app.
fn with_main_activity<R>(f: impl FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> R) -> Option<R> {
    let activity_ref = MAIN_ACTIVITY_REF.lock().ok()?.as_ref()?.clone();
    let mut env = if let Some(vm) = ANDROID_VM.get() {
        vm.attach_current_thread().ok()?
    } else {
        let ctx = ndk_context::android_context();
        let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
        let _ = ANDROID_VM.set(vm);
        ANDROID_VM.get()?.attach_current_thread().ok()?
    };
    let out = f(&mut env, activity_ref.as_obj());
    clear_jni_exception(&mut env);
    Some(out)
}

/// Called from `MainActivity.onCreate` / `onResume` (Kotlin) to register the active
/// `MainActivity` instance for Rust -> Kotlin JNI callbacks.
#[unsafe(no_mangle)]
pub extern "system" fn Java_id_twg_app_MainActivity_nativeAttachActivity<'local>(
    env: JNIEnv<'local>,
    this: JObject<'local>,
) {
    store_main_activity(&env, &this);
}

/// Called from `MainActivity.onDestroy` (Kotlin) to release the global ref if it still points
/// to the destroyed activity instance.
#[unsafe(no_mangle)]
pub extern "system" fn Java_id_twg_app_MainActivity_nativeDetachActivity<'local>(
    env: JNIEnv<'local>,
    this: JObject<'local>,
) {
    if let Ok(mut guard) = MAIN_ACTIVITY_REF.lock() {
        let should_clear = guard
            .as_ref()
            .and_then(|existing| env.is_same_object(&this, existing.as_obj()).ok())
            .unwrap_or(false);
        if should_clear {
            *guard = None;
        }
    }
}

/// Called from `MainActivity.onCreate` (Kotlin) before Bevy initializes.
#[unsafe(no_mangle)]
pub extern "system" fn Java_id_twg_app_MainActivity_nativeSetDataDir<'local>(
    mut env: JNIEnv<'local>,
    this: JObject<'local>,
    path: JString<'local>,
) {
    store_main_activity(&env, &this);
    if let Ok(path_str) = env.get_string(&path) {
        let rust_str: String = path_str.into();
        if let Ok(c_str) = CString::new(rust_str) {
            unsafe {
                twg_mobile_set_data_dir(c_str.as_ptr());
            }
        }
    }
}

/// Called from `MainActivity` (Kotlin) whenever Android IME (virtual keyboard) insets change.
#[unsafe(no_mangle)]
pub extern "system" fn Java_id_twg_app_MainActivity_nativeSetKeyboardInset<'local>(
    _env: JNIEnv<'local>,
    _this: JObject<'local>,
    logical_height: f32,
) {
    twg_mobile_set_keyboard_inset(logical_height);
}

/// Called from `MainActivity.stateChanged` (Kotlin) when Android `GameTextInput` updates text
/// (works around `winit` 0.30 dropping `android_activity::InputEvent::TextEvent`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_id_twg_app_MainActivity_nativeOnTextDiff<'local>(
    mut env: JNIEnv<'local>,
    _this: JObject<'local>,
    backspaces: jint,
    text: JString<'local>,
) {
    let text_str: String = if text.is_null() {
        String::new()
    } else {
        env.get_string(&text).map(Into::into).unwrap_or_default()
    };
    push_mobile_text_diff(backspaces.max(0) as usize, &text_str);
}

/// Called from `MainActivity.onEditorAction` (Kotlin) when the user taps Done/Enter on the soft keyboard.
#[unsafe(no_mangle)]
pub extern "system" fn Java_id_twg_app_MainActivity_nativeOnEditorAction<'local>(
    _env: JNIEnv<'local>,
    _this: JObject<'local>,
    _action: jint,
) {
    push_mobile_enter();
}

/// Called from `MainActivity` (Kotlin) when the Android `ClipboardManager` returns plain text
/// in response to a Paste action.
#[unsafe(no_mangle)]
pub extern "system" fn Java_id_twg_app_MainActivity_nativeDeliverClipboardText<'local>(
    mut env: JNIEnv<'local>,
    _this: JObject<'local>,
    text: JString<'local>,
) {
    if text.is_null() {
        return;
    }
    let Ok(text_j) = env.get_string(&text) else {
        return;
    };
    let text_s: String = text_j.into();
    if let Ok(c_text) = CString::new(text_s) {
        unsafe {
            twg_mobile_deliver_clipboard_text(c_text.as_ptr());
        }
    }
}

/// Called from `MainActivity` (Kotlin) when the Android Storage Access Framework (SAF)
/// document picker finishes copying the selected file into `filesDir/picked_uploads/`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_id_twg_app_MainActivity_nativeDeliverPickedFile<'local>(
    mut env: JNIEnv<'local>,
    _this: JObject<'local>,
    slot_id: JString<'local>,
    local_path: JString<'local>,
) {
    let Ok(slot_j) = env.get_string(&slot_id) else {
        return;
    };
    let Ok(path_j) = env.get_string(&local_path) else {
        return;
    };
    let slot_s: String = slot_j.into();
    let path_s: String = path_j.into();
    if let (Ok(c_slot), Ok(c_path)) = (CString::new(slot_s), CString::new(path_s)) {
        unsafe {
            twg_mobile_deliver_picked_file(c_slot.as_ptr(), c_path.as_ptr());
        }
    }
}

extern "C" fn android_open_file_picker(
    slot_id: *const c_char,
    title: *const c_char,
    extensions_csv: *const c_char,
) {
    if slot_id.is_null() || title.is_null() || extensions_csv.is_null() {
        return;
    }
    let slot = unsafe { CStr::from_ptr(slot_id) }.to_string_lossy();
    let title = unsafe { CStr::from_ptr(title) }.to_string_lossy();
    let exts = unsafe { CStr::from_ptr(extensions_csv) }.to_string_lossy();

    let _ = with_main_activity(|env, activity| {
        let Ok(j_slot) = env.new_string(slot.as_ref()) else {
            return;
        };
        let Ok(j_title) = env.new_string(title.as_ref()) else {
            return;
        };
        let Ok(j_exts) = env.new_string(exts.as_ref()) else {
            return;
        };
        let _ = env.call_method(
            activity,
            "openNativeFilePicker",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(&j_slot),
                JValue::Object(&j_title),
                JValue::Object(&j_exts),
            ],
        );
    });
}

extern "C" fn android_set_soft_keyboard(visible: bool) {
    let _ = with_main_activity(|env, activity| {
        let _ = env.call_method(
            activity,
            "setSoftKeyboardVisible",
            "(Z)V",
            &[JValue::Bool(if visible { 1 } else { 0 })],
        );
    });
}

extern "C" fn android_exit_app() {
    let _ = with_main_activity(|env, activity| {
        let _ = env.call_method(activity, "exitApp", "()V", &[]);
    });
}

extern "C" fn android_set_clipboard_text(text: *const c_char) {
    if text.is_null() {
        return;
    }
    let text_str = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    let _ = with_main_activity(|env, activity| {
        let Ok(j_text) = env.new_string(text_str.as_ref()) else {
            return;
        };
        let _ = env.call_method(
            activity,
            "setClipboardText",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&j_text)],
        );
    });
}

extern "C" fn android_request_clipboard_paste() {
    let _ = with_main_activity(|env, activity| {
        let _ = env.call_method(activity, "requestClipboardText", "()V", &[]);
    });
}

extern "C" fn android_video_probe(path: *const c_char, out_probe: *mut NativeVideoProbe) -> bool {
    if path.is_null() || out_probe.is_null() {
        return false;
    }
    let path_str = unsafe { CStr::from_ptr(path) }.to_string_lossy();

    let result = with_main_activity(|env, activity| -> Option<NativeVideoProbe> {
        let j_path = env.new_string(path_str.as_ref()).ok()?;
        let obj = env
            .call_method(
                activity,
                "nativeProbeVideo",
                "(Ljava/lang/String;)[D",
                &[JValue::Object(&j_path)],
            )
            .ok()?
            .l()
            .ok()?;
        if obj.is_null() {
            return None;
        }
        let arr = JDoubleArray::from(obj);
        let mut vals = [0.0_f64; 5];
        env.get_double_array_region(&arr, 0, &mut vals).ok()?;
        Some(NativeVideoProbe {
            width: vals[0].max(0.0) as u32,
            height: vals[1].max(0.0) as u32,
            fps: if vals[2] > 0.5 && vals[2].is_finite() {
                vals[2] as f32
            } else {
                30.0
            },
            duration_sec: if vals[3] > 0.0 && vals[3].is_finite() {
                vals[3]
            } else {
                0.0
            },
            has_audio: vals[4] > 0.5,
            ok: true,
        })
    })
    .flatten();

    if let Some(p) = result {
        unsafe {
            *out_probe = p;
        }
        true
    } else {
        false
    }
}

extern "C" fn android_video_open(
    path: *const c_char,
    out_w: u32,
    out_h: u32,
    start_sec: f64,
) -> u64 {
    if path.is_null() {
        return 0;
    }
    let path_str = unsafe { CStr::from_ptr(path) }.to_string_lossy();

    with_main_activity(|env, activity| -> Option<u64> {
        let j_path = env.new_string(path_str.as_ref()).ok()?;
        let val = env
            .call_method(
                activity,
                "nativeOpenVideo",
                "(Ljava/lang/String;IID)J",
                &[
                    JValue::Object(&j_path),
                    JValue::Int(out_w as i32),
                    JValue::Int(out_h as i32),
                    JValue::Double(start_sec),
                ],
            )
            .ok()?
            .j()
            .ok()?;
        Some(val as u64)
    })
    .flatten()
    .unwrap_or(0)
}

extern "C" fn android_video_read_frame(
    handle: u64,
    dst_rgba: *mut u8,
    dst_len: usize,
    out_pts_sec: *mut f64,
) -> i32 {
    if handle == 0 || dst_rgba.is_null() || dst_len == 0 {
        return -1;
    }

    with_main_activity(|env, activity| -> Option<i32> {
        let j_buf = env.new_byte_array(dst_len as i32).ok()?;
        let j_pts = env.new_double_array(1).ok()?;
        let code = env
            .call_method(
                activity,
                "nativeReadVideoFrame",
                "(J[B[D)I",
                &[
                    JValue::Long(handle as i64),
                    JValue::Object(&j_buf),
                    JValue::Object(&j_pts),
                ],
            )
            .ok()?
            .i()
            .ok()?;

        if code == 1 {
            let dst_i8 = unsafe { std::slice::from_raw_parts_mut(dst_rgba.cast::<i8>(), dst_len) };
            env.get_byte_array_region(&j_buf, 0, dst_i8).ok()?;
            if !out_pts_sec.is_null() {
                let mut pts = [0.0_f64; 1];
                if env.get_double_array_region(&j_pts, 0, &mut pts).is_ok() {
                    unsafe {
                        *out_pts_sec = pts[0];
                    }
                }
            }
        }
        Some(code)
    })
    .flatten()
    .unwrap_or(-1)
}

extern "C" fn android_video_close(handle: u64) {
    if handle == 0 {
        return;
    }
    let _ = with_main_activity(|env, activity| {
        let _ = env.call_method(
            activity,
            "nativeCloseVideo",
            "(J)V",
            &[JValue::Long(handle as i64)],
        );
    });
}

extern "C" fn android_audio_extract_pcm(
    path: *const c_char,
    start_sec: f64,
    sink_cb: MobileBytesSinkCallback,
    user_data: *mut c_void,
) -> bool {
    if path.is_null() {
        return false;
    }
    let path_str = unsafe { CStr::from_ptr(path) }.to_string_lossy();

    let pcm_opt = with_main_activity(|env, activity| -> Option<Vec<u8>> {
        let j_path = env.new_string(path_str.as_ref()).ok()?;
        let obj = env
            .call_method(
                activity,
                "nativeExtractAudioPcm",
                "(Ljava/lang/String;D)[B",
                &[JValue::Object(&j_path), JValue::Double(start_sec)],
            )
            .ok()?
            .l()
            .ok()?;
        if obj.is_null() {
            return None;
        }
        let j_bytes = JByteArray::from(obj);
        env.convert_byte_array(j_bytes).ok()
    })
    .flatten();

    if let Some(bytes) = pcm_opt
        && !bytes.is_empty()
    {
        sink_cb(user_data, bytes.as_ptr(), bytes.len());
        true
    } else {
        false
    }
}

/// Registers Android JNI bridges for SAF file picking, IME soft keyboard, OS clipboard,
/// app exit, and native MediaCodec video/audio decoding.
pub fn init_android_bridges() {
    twg_mobile_register_file_picker(android_open_file_picker);
    twg_mobile_register_keyboard_handler(android_set_soft_keyboard);
    twg_mobile_register_clipboard_handlers(
        android_set_clipboard_text,
        android_request_clipboard_paste,
    );
    twg_mobile_register_app_exit_handler(android_exit_app);
    twg_mobile_register_video_decoder(
        android_video_probe,
        android_video_open,
        android_video_read_frame,
        android_video_close,
        android_audio_extract_pcm,
    );
}

/// Filesystem-backed Bevy `AssetReader` for Android.
///
/// Bevy's default `AssetPlugin` hardcodes `AndroidAssetReader` (which only reads APK-bundled
/// `AssetManager` entries and ignores `AssetPlugin::file_path`). Because `twg-app` downloads
/// 3D `.glb` models, textures, and media into the app's writable `offline_assets/` directory at
/// runtime, registering this reader as `AssetSourceId::Default` lets Bevy's `AssetServer` load
/// synced files directly from disk on Android tablets.
pub struct AndroidDiskAssetReader {
    root: std::path::PathBuf,
}

impl AndroidDiskAssetReader {
    pub fn new(root: std::path::PathBuf) -> Self {
        Self { root }
    }
}

impl bevy::asset::io::AssetReader for AndroidDiskAssetReader {
    async fn read<'a>(
        &'a self,
        path: &'a std::path::Path,
    ) -> Result<impl bevy::asset::io::Reader + 'a, bevy::asset::io::AssetReaderError> {
        let full_path = self.root.join(path);
        match std::fs::read(&full_path) {
            Ok(bytes) => Ok(bevy::asset::io::VecReader::new(bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(bevy::asset::io::AssetReaderError::NotFound(full_path))
            }
            Err(err) => Err(bevy::asset::io::AssetReaderError::Io(
                std::sync::Arc::new(err),
            )),
        }
    }

    async fn read_meta<'a>(
        &'a self,
        path: &'a std::path::Path,
    ) -> Result<impl bevy::asset::io::Reader + 'a, bevy::asset::io::AssetReaderError> {
        let mut meta_os = path.as_os_str().to_os_string();
        meta_os.push(".meta");
        let full_path = self.root.join(std::path::PathBuf::from(meta_os));
        match std::fs::read(&full_path) {
            Ok(bytes) => Ok(bevy::asset::io::VecReader::new(bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(bevy::asset::io::AssetReaderError::NotFound(full_path))
            }
            Err(err) => Err(bevy::asset::io::AssetReaderError::Io(
                std::sync::Arc::new(err),
            )),
        }
    }

    async fn read_directory<'a>(
        &'a self,
        path: &'a std::path::Path,
    ) -> Result<Box<bevy::asset::io::PathStream>, bevy::asset::io::AssetReaderError> {
        let full_path = self.root.join(path);
        let rd = std::fs::read_dir(&full_path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                bevy::asset::io::AssetReaderError::NotFound(full_path.clone())
            } else {
                bevy::asset::io::AssetReaderError::Io(std::sync::Arc::new(err))
            }
        })?;
        let mut entries = Vec::new();
        for entry in rd.flatten() {
            let entry_path = path.join(entry.file_name());
            if entry_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("meta"))
            {
                continue;
            }
            entries.push(entry_path);
        }
        Ok(Box::new(futures_util::stream::iter(entries)))
    }

    async fn is_directory<'a>(
        &'a self,
        path: &'a std::path::Path,
    ) -> Result<bool, bevy::asset::io::AssetReaderError> {
        let full_path = self.root.join(path);
        match std::fs::metadata(&full_path) {
            Ok(meta) => Ok(meta.is_dir()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(bevy::asset::io::AssetReaderError::NotFound(full_path))
            }
            Err(err) => Err(bevy::asset::io::AssetReaderError::Io(
                std::sync::Arc::new(err),
            )),
        }
    }
}
