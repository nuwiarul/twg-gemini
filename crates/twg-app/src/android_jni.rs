#![cfg(target_os = "android")]

use std::ffi::{CStr, CString, c_char};

use jni::{
    JNIEnv, JavaVM,
    objects::{JClass, JObject, JString, JValue},
};

use crate::platform::{
    twg_mobile_deliver_picked_file, twg_mobile_register_file_picker,
    twg_mobile_register_keyboard_handler, twg_mobile_set_data_dir,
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

/// Registers Android JNI bridges for SAF file picking and IME soft keyboard control.
pub fn init_android_bridges() {
    twg_mobile_register_file_picker(android_open_file_picker);
    twg_mobile_register_keyboard_handler(android_set_soft_keyboard);
}
