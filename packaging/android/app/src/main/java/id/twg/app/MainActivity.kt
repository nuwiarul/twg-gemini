package id.twg.app

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.view.View
import android.view.WindowManager
import android.view.inputmethod.InputMethodManager
import androidx.core.graphics.Insets
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.google.androidgamesdk.GameActivity
import com.google.androidgamesdk.gametextinput.State
import java.io.File
import java.io.FileOutputStream

class MainActivity : GameActivity() {

    companion object {
        private const val REQ_PICK_DOCUMENT = 42071
        // Leading zero-width sentinel so Backspace works even when deleting pre-existing text
        // inside a newly focused egui TextEdit (where GameTextInput starts with an empty buffer).
        private const val IME_SENTINEL = "\u200B"

        init {
            System.loadLibrary("twg_app")
        }
    }

    private external fun nativeAttachActivity()
    private external fun nativeDetachActivity()
    private external fun nativeSetDataDir(path: String)
    private external fun nativeSetKeyboardInset(logicalHeight: Float)
    private external fun nativeOnTextDiff(backspaces: Int, text: String)
    private external fun nativeOnEditorAction(action: Int)
    private external fun nativeDeliverClipboardText(text: String)
    private external fun nativeDeliverPickedFile(slotId: String, localPath: String)

    @Volatile
    private var pendingPickerSlotId: String? = null

    private val imeLock = Any()
    private var lastImeText: String = IME_SENTINEL

    override fun onCreate(savedInstanceState: Bundle?) {
        // Register live MainActivity reference & OS-verified sandbox directory before Bevy starts.
        nativeAttachActivity()
        nativeSetDataDir(filesDir.absolutePath)

        super.onCreate(savedInstanceState)

        requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        hideSystemBars()
    }

    override fun onResume() {
        super.onResume()
        nativeAttachActivity()
        requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        hideSystemBars()
    }

    override fun onDestroy() {
        nativeDetachActivity()
        super.onDestroy()
        // winit 0.30 only allows a single EventLoop per Linux process. Once GameActivity
        // tears down the native thread on destroy, terminate the cached process so the next
        // launch starts cleanly instead of panicking with `RecreationAttempt`.
        android.os.Process.killProcess(android.os.Process.myPid())
    }

    override fun onApplyWindowInsets(v: View, insets: WindowInsetsCompat): WindowInsetsCompat {
        reportImeInsetPx(insets.getInsets(WindowInsetsCompat.Type.ime()).bottom)
        return super.onApplyWindowInsets(v, insets)
    }

    override fun onImeInsetsChanged(insets: Insets) {
        super.onImeInsetsChanged(insets)
        reportImeInsetPx(insets.bottom)
    }

    private fun reportImeInsetPx(imeBottomPx: Int) {
        val density = resources.displayMetrics.density.coerceAtLeast(1f)
        nativeSetKeyboardInset(if (imeBottomPx > 0) imeBottomPx / density else 0f)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            hideSystemBars()
        }
    }

    private fun hideSystemBars() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        val controller = WindowInsetsControllerCompat(window, window.decorView)
        controller.hide(WindowInsetsCompat.Type.systemBars())
        controller.systemBarsBehavior =
            WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    }

    /**
     * Called via JNI from Rust (`android_jni.rs`) when the user taps a file upload button
     * in the full editor (3D `.glb`/`.gltf`, texture, sound, video, or floor plan).
     */
    @Suppress("unused")
    fun openNativeFilePicker(slotId: String, title: String, extensionsCsv: String) {
        runOnUiThread {
            pendingPickerSlotId = slotId
            val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = resolveMimeType(extensionsCsv)
                putExtra(Intent.EXTRA_TITLE, title)
            }
            @Suppress("DEPRECATION")
            startActivityForResult(Intent.createChooser(intent, title), REQ_PICK_DOCUMENT)
        }
    }

    /**
     * Called via JNI from Rust (`android_jni.rs`) when an egui text field gains or loses focus.
     * Targets `GameActivity.mSurfaceView` (which hosts `GameTextInput`'s `InputConnection`) so
     * focus is never stolen away from GameActivity's native text input pipeline.
     */
    @Suppress("unused")
    fun setSoftKeyboardVisible(visible: Boolean) {
        runOnUiThread {
            val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager ?: return@runOnUiThread
            val view: View = mSurfaceView ?: window.decorView
            if (visible) {
                resetImeBuffer()
                if (!view.hasFocus()) {
                    view.requestFocus()
                }
                imm.showSoftInput(view, InputMethodManager.SHOW_IMPLICIT)
            } else {
                imm.hideSoftInputFromWindow(view.windowToken, 0)
            }
        }
    }

    private fun resetImeBuffer() {
        synchronized(imeLock) {
            lastImeText = IME_SENTINEL
        }
        runCatching {
            setTextInputState(State(IME_SENTINEL, IME_SENTINEL.length, IME_SENTINEL.length, -1, -1))
        }
    }

    override fun stateChanged(newState: State, dismissed: Boolean) {
        super.stateChanged(newState, dismissed)
        val current = newState.text ?: ""
        var backspaces = 0
        var inserted = ""
        var needsReseed = false

        synchronized(imeLock) {
            if (current == lastImeText) {
                return
            }
            val prev = lastImeText
            val minLen = minOf(prev.length, current.length)
            var prefixIdx = 0
            while (prefixIdx < minLen) {
                val cpA = prev.codePointAt(prefixIdx)
                val cpB = current.codePointAt(prefixIdx)
                if (cpA != cpB) break
                prefixIdx += Character.charCount(cpA)
            }
            backspaces = prev.codePointCount(prefixIdx, prev.length)
            inserted = current.substring(prefixIdx).replace(IME_SENTINEL, "")

            if (!current.startsWith(IME_SENTINEL)) {
                lastImeText = IME_SENTINEL
                needsReseed = true
            } else {
                lastImeText = current
            }
        }

        if (backspaces > 0 || inserted.isNotEmpty()) {
            nativeOnTextDiff(backspaces, inserted)
        }
        if (needsReseed) {
            runOnUiThread {
                runCatching {
                    setTextInputState(State(IME_SENTINEL, IME_SENTINEL.length, IME_SENTINEL.length, -1, -1))
                }
            }
        }
    }

    override fun onEditorAction(action: Int) {
        super.onEditorAction(action)
        nativeOnEditorAction(action)
    }

    /**
     * Called via JNI from Rust (`android_jni.rs`) when the user copies/cuts text in an egui field.
     */
    @Suppress("unused")
    fun setClipboardText(text: String) {
        runOnUiThread {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return@runOnUiThread
            runCatching {
                cm.setPrimaryClip(ClipData.newPlainText("TWG-3D", text))
            }
        }
    }

    /**
     * Called via JNI from Rust (`android_jni.rs`) when the user taps "Tempel" or presses Ctrl+V.
     */
    @Suppress("unused")
    fun requestClipboardText() {
        runOnUiThread {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return@runOnUiThread
            val text = runCatching {
                val clip = cm.primaryClip ?: return@runCatching null
                if (clip.itemCount <= 0) return@runCatching null
                clip.getItemAt(0)?.coerceToText(this)?.toString()
            }.getOrNull()
            if (!text.isNullOrEmpty()) {
                nativeDeliverClipboardText(text)
            }
        }
    }

    /**
     * Called via JNI from Rust (`android_jni.rs`) when the user confirms "Keluar Aplikasi".
     */
    @Suppress("unused")
    fun exitApp() {
        runOnUiThread {
            finishAndRemoveTask()
        }
    }

    /**
     * Native MediaCodec video & audio decoder entrypoints called via JNI from Rust (`android_jni.rs`).
     */
    @Suppress("unused")
    fun nativeProbeVideo(path: String): DoubleArray? = NativeMediaDecoder.probeVideo(path)

    @Suppress("unused")
    fun nativeOpenVideo(path: String, outW: Int, outH: Int, startSec: Double): Long =
        NativeMediaDecoder.openVideo(path, outW, outH, startSec)

    @Suppress("unused")
    fun nativeReadVideoFrame(handle: Long, dstRgba: ByteArray, outPts: DoubleArray): Int =
        NativeMediaDecoder.readVideoFrame(handle, dstRgba, outPts)

    @Suppress("unused")
    fun nativeCloseVideo(handle: Long) {
        NativeMediaDecoder.closeVideo(handle)
    }

    @Suppress("unused")
    fun nativeExtractAudioPcm(path: String, startSec: Double): ByteArray? =
        NativeMediaDecoder.extractAudioPcm(path, startSec)

    @Deprecated("Handled for GameActivity compatibility")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)

        if (requestCode == REQ_PICK_DOCUMENT && resultCode == Activity.RESULT_OK) {
            val uri = data?.data ?: return
            val slot = pendingPickerSlotId ?: return
            pendingPickerSlotId = null
            Thread {
                val copied = copyUriToSandbox(uri)
                if (copied != null) {
                    nativeDeliverPickedFile(slot, copied.absolutePath)
                }
            }.start()
        }
    }

    private fun copyUriToSandbox(uri: Uri): File? {
        return try {
            val fileName = queryDisplayName(uri) ?: "picked_${System.currentTimeMillis()}"
            val safeName = fileName.replace(Regex("[^A-Za-z0-9._-]"), "_")
            val outDir = File(filesDir, "picked_uploads").apply { mkdirs() }
            val outFile = File(outDir, "${System.currentTimeMillis()}_$safeName")
            contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(outFile).use { output ->
                    input.copyTo(output)
                }
            }
            outFile
        } catch (_: Exception) {
            null
        }
    }

    private fun queryDisplayName(uri: Uri): String? {
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0) return cursor.getString(idx)
            }
        }
        return null
    }

    private fun resolveMimeType(extensionsCsv: String): String {
        val exts = extensionsCsv.split(",").map { it.trim().lowercase() }.filter { it.isNotEmpty() }
        return when {
            exts.all { it in setOf("png", "jpg", "jpeg", "webp") } -> "image/*"
            exts.all { it in setOf("mp3", "wav", "ogg", "flac", "aac", "m4a") } -> "audio/*"
            exts.all { it in setOf("mp4", "webm", "mov", "mkv", "avi") } -> "video/*"
            else -> "*/*"
        }
    }
}
