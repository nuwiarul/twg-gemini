package id.twg.app

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.view.View
import android.view.WindowManager
import android.view.inputmethod.InputMethodManager
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.google.androidgamesdk.GameActivity
import java.io.File
import java.io.FileOutputStream

class MainActivity : GameActivity() {

    companion object {
        private const val REQ_PICK_DOCUMENT = 42071

        init {
            System.loadLibrary("twg_app")
        }
    }

    private external fun nativeSetDataDir(path: String)
    private external fun nativeSetKeyboardInset(logicalHeight: Float)
    private external fun nativeDeliverPickedFile(slotId: String, localPath: String)

    @Volatile
    private var pendingPickerSlotId: String? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        // Provide OS-verified sandbox directory to Rust before Bevy initializes.
        nativeSetDataDir(filesDir.absolutePath)

        super.onCreate(savedInstanceState)

        requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        hideSystemBars()

        // Report real IME (virtual keyboard) height in logical dp to Rust so egui can keep
        // focused TextEdit fields visible above the keyboard in edge-to-edge full-screen mode.
        ViewCompat.setOnApplyWindowInsetsListener(window.decorView) { view, insets ->
            val imeBottomPx = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
            val density = resources.displayMetrics.density.coerceAtLeast(1f)
            nativeSetKeyboardInset(if (imeBottomPx > 0) imeBottomPx / density else 0f)
            ViewCompat.onApplyWindowInsets(view, insets)
        }
    }

    override fun onResume() {
        super.onResume()
        requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        hideSystemBars()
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
     */
    @Suppress("unused")
    fun setSoftKeyboardVisible(visible: Boolean) {
        runOnUiThread {
            val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager ?: return@runOnUiThread
            val view: View = window.decorView
            if (visible) {
                view.requestFocus()
                imm.showSoftInput(view, InputMethodManager.SHOW_IMPLICIT)
            } else {
                imm.hideSoftInputFromWindow(view.windowToken, 0)
            }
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
