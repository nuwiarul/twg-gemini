#![cfg(target_os = "android")]

use std::ffi::{CStr, CString, c_char, c_void};

use jni::{
    JNIEnv, JavaVM,
    objects::{JByteArray, JClass, JDoubleArray, JObject, JString, JValue},
};

use crate::platform::{
    MobileBytesSinkCallback, NativeVideoProbe, twg_mobile_deliver_picked_file,
    twg_mobile_register_file_picker, twg_mobile_register_keyboard_handler,
    twg_mobile_register_video_decoder, twg_mobile_set_data_dir, twg_mobile_set_keyboard_inset,
};

/// Called from `MainActivity.onCreate` (Kotlin) before Bevy initializes.
#[unsafe(no_mangle)]
pub extern "system" fn Java_id_twg_app_MainActivity_nativeSetDataDir<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
) {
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
    _class: JClass<'local>,
    logical_height: f32,
) {
    twg_mobile_set_keyboard_inset(logical_height);
}

/// Called from `MainActivity` (Kotlin) when the Android Storage Access Framework (SAF)
/// document picker finishes copying the selected file into `filesDir/picked_uploads/`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_id_twg_app_MainActivity_nativeDeliverPickedFile<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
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
    let ctx = ndk_context::android_context();
    let Ok(vm) = (unsafe { JavaVM::from_raw(ctx.vm().cast()) }) else {
        return;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };

    let slot = unsafe { CStr::from_ptr(slot_id) }.to_string_lossy();
    let title = unsafe { CStr::from_ptr(title) }.to_string_lossy();
    let exts = unsafe { CStr::from_ptr(extensions_csv) }.to_string_lossy();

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
        &activity,
        "openNativeFilePicker",
        "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
        &[
            JValue::Object(&j_slot),
            JValue::Object(&j_title),
            JValue::Object(&j_exts),
        ],
    );
    // Do not delete global reference owned by `ndk_context`.
    std::mem::forget(activity);
}

extern "C" fn android_set_soft_keyboard(visible: bool) {
    let ctx = ndk_context::android_context();
    let Ok(vm) = (unsafe { JavaVM::from_raw(ctx.vm().cast()) }) else {
        return;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };

    let _ = env.call_method(
        &activity,
        "setSoftKeyboardVisible",
        "(Z)V",
        &[JValue::Bool(if visible { 1 } else { 0 })],
    );
    std::mem::forget(activity);
}

fn clear_jni_exception(env: &mut JNIEnv) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

extern "C" fn android_video_probe(path: *const c_char, out_probe: *mut NativeVideoProbe) -> bool {
    if path.is_null() || out_probe.is_null() {
        return false;
    }
    let ctx = ndk_context::android_context();
    let Ok(vm) = (unsafe { JavaVM::from_raw(ctx.vm().cast()) }) else {
        return false;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return false;
    };
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let path_str = unsafe { CStr::from_ptr(path) }.to_string_lossy();

    let result = (|| -> Option<NativeVideoProbe> {
        let j_path = env.new_string(path_str.as_ref()).ok()?;
        let obj = env
            .call_method(
                &activity,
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
    })();

    clear_jni_exception(&mut env);
    std::mem::forget(activity);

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
    let ctx = ndk_context::android_context();
    let Ok(vm) = (unsafe { JavaVM::from_raw(ctx.vm().cast()) }) else {
        return 0;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return 0;
    };
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let path_str = unsafe { CStr::from_ptr(path) }.to_string_lossy();

    let handle = (|| -> Option<u64> {
        let j_path = env.new_string(path_str.as_ref()).ok()?;
        let val = env
            .call_method(
                &activity,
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
    })()
    .unwrap_or(0);

    clear_jni_exception(&mut env);
    std::mem::forget(activity);
    handle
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
    let ctx = ndk_context::android_context();
    let Ok(vm) = (unsafe { JavaVM::from_raw(ctx.vm().cast()) }) else {
        return -1;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return -1;
    };
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };

    let rc = (|| -> Option<i32> {
        let j_buf = env.new_byte_array(dst_len as i32).ok()?;
        let j_pts = env.new_double_array(1).ok()?;
        let code = env
            .call_method(
                &activity,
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
    })()
    .unwrap_or(-1);

    clear_jni_exception(&mut env);
    std::mem::forget(activity);
    rc
}

extern "C" fn android_video_close(handle: u64) {
    if handle == 0 {
        return;
    }
    let ctx = ndk_context::android_context();
    let Ok(vm) = (unsafe { JavaVM::from_raw(ctx.vm().cast()) }) else {
        return;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };

    let _ = env.call_method(
        &activity,
        "nativeCloseVideo",
        "(J)V",
        &[JValue::Long(handle as i64)],
    );
    clear_jni_exception(&mut env);
    std::mem::forget(activity);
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
    let ctx = ndk_context::android_context();
    let Ok(vm) = (unsafe { JavaVM::from_raw(ctx.vm().cast()) }) else {
        return false;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return false;
    };
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let path_str = unsafe { CStr::from_ptr(path) }.to_string_lossy();

    let pcm_opt = (|| -> Option<Vec<u8>> {
        let j_path = env.new_string(path_str.as_ref()).ok()?;
        let obj = env
            .call_method(
                &activity,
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
    })();

    clear_jni_exception(&mut env);
    std::mem::forget(activity);

    if let Some(bytes) = pcm_opt
        && !bytes.is_empty()
    {
        sink_cb(user_data, bytes.as_ptr(), bytes.len());
        true
    } else {
        false
    }
}

/// Registers Android JNI bridges for SAF file picking, IME soft keyboard, and native MediaCodec
/// video/audio decoding.
pub fn init_android_bridges() {
    twg_mobile_register_file_picker(android_open_file_picker);
    twg_mobile_register_keyboard_handler(android_set_soft_keyboard);
    twg_mobile_register_video_decoder(
        android_video_probe,
        android_video_open,
        android_video_read_frame,
        android_video_close,
        android_audio_extract_pcm,
    );
}
