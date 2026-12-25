package id.twg.app

import android.media.Image
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaExtractor
import android.media.MediaFormat
import android.media.MediaMetadataRetriever
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.ByteOrder
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * Hardware-accelerated Android video & audio decoder powered by `MediaExtractor`, `MediaCodec`,
 * and `MediaMetadataRetriever`. Replaces external `ffmpeg`/`ffprobe` binaries for 3D Billboard
 * video playback, Media Assets video preview, and AAC/M4A audio playback on Android tablets.
 */
object NativeMediaDecoder {

    private const val MAX_EXTRACTED_PCM_BYTES = 64 * 1024 * 1024
    private const val TARGET_SAMPLE_RATE = 44100
    private const val TARGET_CHANNELS = 2

    private class VideoSession(
        val extractor: MediaExtractor,
        val codec: MediaCodec,
        val outW: Int,
        val outH: Int,
        val rotationDeg: Int,
        val targetStartUs: Long,
        var inputDone: Boolean = false,
        var outputDone: Boolean = false,
        var closed: Boolean = false,
    )

    private val nextHandle = AtomicLong(1L)
    private val sessions = ConcurrentHashMap<Long, VideoSession>()

    /**
     * Probes video dimensions (rotation-corrected), FPS, duration (sec), and audio presence.
     * Returns `[width, height, fps, durationSec, hasAudio (1.0/0.0)]` or `null` on failure.
     */
    fun probeVideo(path: String): DoubleArray? {
        val file = File(path)
        if (!file.isFile) return null

        var width = 0
        var height = 0
        var rotation = 0
        var durationSec = 0.0
        var hasAudio = false
        var fps = 30.0
        var hasVideo = false

        val retriever = MediaMetadataRetriever()
        try {
            retriever.setDataSource(path)
            width = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)
                ?.toIntOrNull() ?: 0
            height = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)
                ?.toIntOrNull() ?: 0
            rotation = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)
                ?.toIntOrNull() ?: 0
            val durMs = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)
                ?.toLongOrNull() ?: 0L
            if (durMs > 0L) {
                durationSec = durMs / 1000.0
            }
            hasAudio = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_HAS_AUDIO) != null
            hasVideo = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_HAS_VIDEO) != null ||
                (width > 0 && height > 0)
        } catch (_: Exception) {
            // Fall through to MediaExtractor probe
        } finally {
            runCatching { retriever.release() }
        }

        val extractor = MediaExtractor()
        try {
            extractor.setDataSource(path)
            for (i in 0 until extractor.trackCount) {
                val fmt = extractor.getTrackFormat(i)
                val mime = fmt.getString(MediaFormat.KEY_MIME) ?: continue
                if (mime.startsWith("video/") && !hasVideo || (mime.startsWith("video/") && fps == 30.0)) {
                    hasVideo = true
                    if (width <= 0 && fmt.containsKey(MediaFormat.KEY_WIDTH)) {
                        width = fmt.getInteger(MediaFormat.KEY_WIDTH)
                    }
                    if (height <= 0 && fmt.containsKey(MediaFormat.KEY_HEIGHT)) {
                        height = fmt.getInteger(MediaFormat.KEY_HEIGHT)
                    }
                    if (rotation == 0 && fmt.containsKey(MediaFormat.KEY_ROTATION)) {
                        rotation = fmt.getInteger(MediaFormat.KEY_ROTATION)
                    }
                    if (durationSec <= 0.0 && fmt.containsKey(MediaFormat.KEY_DURATION)) {
                        durationSec = fmt.getLong(MediaFormat.KEY_DURATION) / 1_000_000.0
                    }
                    if (fmt.containsKey(MediaFormat.KEY_FRAME_RATE)) {
                        val parsedFps = runCatching { fmt.getInteger(MediaFormat.KEY_FRAME_RATE).toDouble() }
                            .getOrElse {
                                runCatching { fmt.getFloat(MediaFormat.KEY_FRAME_RATE).toDouble() }
                                    .getOrDefault(30.0)
                            }
                        if (parsedFps > 0.5 && parsedFps.isFinite()) {
                            fps = parsedFps
                        }
                    }
                } else if (mime.startsWith("audio/")) {
                    hasAudio = true
                    if (durationSec <= 0.0 && fmt.containsKey(MediaFormat.KEY_DURATION)) {
                        durationSec = fmt.getLong(MediaFormat.KEY_DURATION) / 1_000_000.0
                    }
                }
            }
        } catch (_: Exception) {
            if (!hasVideo && !hasAudio) return null
        } finally {
            runCatching { extractor.release() }
        }

        if (!hasVideo && !hasAudio) return null

        val normRot = ((rotation % 360) + 360) % 360
        val dispW = if (normRot == 90 || normRot == 270) height else width
        val dispH = if (normRot == 90 || normRot == 270) width else height

        return doubleArrayOf(
            dispW.toDouble(),
            dispH.toDouble(),
            fps,
            durationSec,
            if (hasAudio) 1.0 else 0.0,
        )
    }

    /**
     * Opens a pull-based hardware `MediaCodec` decoder stream for the first video track.
     * Returns a non-zero opaque handle, or `0L` on error.
     */
    fun openVideo(path: String, outW: Int, outH: Int, startSec: Double): Long {
        if (outW < 2 || outH < 2 || !File(path).isFile) return 0L

        val extractor = MediaExtractor()
        var codec: MediaCodec? = null
        return try {
            extractor.setDataSource(path)
            var videoTrackIndex = -1
            var videoFormat: MediaFormat? = null
            var videoMime: String? = null
            for (i in 0 until extractor.trackCount) {
                val fmt = extractor.getTrackFormat(i)
                val mime = fmt.getString(MediaFormat.KEY_MIME) ?: continue
                if (mime.startsWith("video/")) {
                    videoTrackIndex = i
                    videoFormat = fmt
                    videoMime = mime
                    break
                }
            }
            if (videoTrackIndex < 0 || videoFormat == null || videoMime == null) {
                extractor.release()
                return 0L
            }

            var rotation = if (videoFormat.containsKey(MediaFormat.KEY_ROTATION)) {
                videoFormat.getInteger(MediaFormat.KEY_ROTATION)
            } else {
                0
            }
            if (rotation == 0) {
                val retriever = MediaMetadataRetriever()
                try {
                    retriever.setDataSource(path)
                    rotation = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)
                        ?.toIntOrNull() ?: 0
                } catch (_: Exception) {
                    // ignore
                } finally {
                    runCatching { retriever.release() }
                }
            }
            val normRot = ((rotation % 360) + 360) % 360

            extractor.selectTrack(videoTrackIndex)
            val targetStartUs = if (startSec > 0.001) (startSec * 1_000_000.0).toLong() else 0L
            if (targetStartUs > 0L) {
                extractor.seekTo(targetStartUs, MediaExtractor.SEEK_TO_PREVIOUS_SYNC)
            }

            videoFormat.setInteger(
                MediaFormat.KEY_COLOR_FORMAT,
                MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible,
            )

            codec = MediaCodec.createDecoderByType(videoMime)
            codec.configure(videoFormat, null, null, 0)
            codec.start()

            var handle = nextHandle.getAndIncrement()
            if (handle == 0L) handle = nextHandle.getAndIncrement()
            sessions[handle] = VideoSession(
                extractor = extractor,
                codec = codec,
                outW = outW,
                outH = outH,
                rotationDeg = normRot,
                targetStartUs = targetStartUs,
            )
            handle
        } catch (_: Exception) {
            runCatching { codec?.stop() }
            runCatching { codec?.release() }
            runCatching { extractor.release() }
            0L
        }
    }

    /**
     * Decodes the next video frame directly into `dstRgba` (`outW * outH * 4` bytes) and writes
     * presentation timestamp in seconds into `outPts[0]`.
     * Returns `1` on frame ready, `0` on clean EOF, `-1` on error.
     */
    fun readVideoFrame(handle: Long, dstRgba: ByteArray, outPts: DoubleArray): Int {
        val session = sessions[handle] ?: return -1
        synchronized(session) {
            if (session.closed || session.outputDone) return 0
            val expectedLen = session.outW * session.outH * 4
            if (dstRgba.size < expectedLen) return -1

            val info = MediaCodec.BufferInfo()
            var emptyPolls = 0

            try {
                while (!session.outputDone && !session.closed) {
                    if (!session.inputDone) {
                        val inIdx = session.codec.dequeueInputBuffer(5_000L)
                        if (inIdx >= 0) {
                            val inBuf = session.codec.getInputBuffer(inIdx)
                            if (inBuf != null) {
                                val sampleSize = session.extractor.readSampleData(inBuf, 0)
                                if (sampleSize < 0) {
                                    session.codec.queueInputBuffer(
                                        inIdx,
                                        0,
                                        0,
                                        0L,
                                        MediaCodec.BUFFER_FLAG_END_OF_STREAM,
                                    )
                                    session.inputDone = true
                                } else {
                                    val ptsUs = session.extractor.sampleTime
                                    session.codec.queueInputBuffer(inIdx, 0, sampleSize, ptsUs, 0)
                                    session.extractor.advance()
                                }
                            }
                        }
                    }

                    val outIdx = session.codec.dequeueOutputBuffer(info, 10_000L)
                    when {
                        outIdx >= 0 -> {
                            emptyPolls = 0
                            val isEos = (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0
                            val hasData = info.size > 0
                            val skipForSeek = hasData && !isEos &&
                                session.targetStartUs > 0L &&
                                info.presentationTimeUs < session.targetStartUs - 20_000L

                            var wroteFrame = false
                            try {
                                if (hasData && !skipForSeek) {
                                    val image = session.codec.getOutputImage(outIdx)
                                    if (image != null) {
                                        try {
                                            convertYuv420ImageToScaledRgba(
                                                image = image,
                                                dstRgba = dstRgba,
                                                outW = session.outW,
                                                outH = session.outH,
                                                rotationDeg = session.rotationDeg,
                                            )
                                            if (outPts.isNotEmpty()) {
                                                outPts[0] = info.presentationTimeUs / 1_000_000.0
                                            }
                                            wroteFrame = true
                                        } finally {
                                            image.close()
                                        }
                                    }
                                }
                            } finally {
                                session.codec.releaseOutputBuffer(outIdx, false)
                            }

                            if (isEos) {
                                session.outputDone = true
                            }
                            if (wroteFrame) {
                                return 1
                            }
                            if (isEos) {
                                return 0
                            }
                        }
                        outIdx == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> {
                            // Output format negotiated; continue draining
                        }
                        outIdx == MediaCodec.INFO_TRY_AGAIN_LATER -> {
                            emptyPolls++
                            if (session.inputDone && emptyPolls > 120) {
                                session.outputDone = true
                                return 0
                            }
                            if (emptyPolls > 400) {
                                return -1
                            }
                        }
                    }
                }
                return 0
            } catch (_: Exception) {
                session.outputDone = true
                return -1
            }
        }
    }

    fun closeVideo(handle: Long) {
        val session = sessions.remove(handle) ?: return
        synchronized(session) {
            if (session.closed) return
            session.closed = true
            runCatching { session.codec.stop() }
            runCatching { session.codec.release() }
            runCatching { session.extractor.release() }
        }
    }

    /**
     * Decodes the first audio track of a video or audio file into `44100 Hz`, stereo, signed 16-bit
     * little-endian PCM bytes (`s16le`), optionally starting from `startSec`.
     */
    fun extractAudioPcm(path: String, startSec: Double): ByteArray? {
        if (!File(path).isFile) return null

        val extractor = MediaExtractor()
        var codec: MediaCodec? = null
        return try {
            extractor.setDataSource(path)
            var audioTrackIndex = -1
            var audioFormat: MediaFormat? = null
            var audioMime: String? = null
            for (i in 0 until extractor.trackCount) {
                val fmt = extractor.getTrackFormat(i)
                val mime = fmt.getString(MediaFormat.KEY_MIME) ?: continue
                if (mime.startsWith("audio/")) {
                    audioTrackIndex = i
                    audioFormat = fmt
                    audioMime = mime
                    break
                }
            }
            if (audioTrackIndex < 0 || audioFormat == null || audioMime == null) {
                return null
            }

            extractor.selectTrack(audioTrackIndex)
            val targetStartUs = if (startSec > 0.001) (startSec * 1_000_000.0).toLong() else 0L
            if (targetStartUs > 0L) {
                extractor.seekTo(targetStartUs, MediaExtractor.SEEK_TO_CLOSEST_SYNC)
            }

            var srcSampleRate = if (audioFormat.containsKey(MediaFormat.KEY_SAMPLE_RATE)) {
                audioFormat.getInteger(MediaFormat.KEY_SAMPLE_RATE)
            } else {
                TARGET_SAMPLE_RATE
            }
            var srcChannels = if (audioFormat.containsKey(MediaFormat.KEY_CHANNEL_COUNT)) {
                audioFormat.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
            } else {
                TARGET_CHANNELS
            }

            codec = MediaCodec.createDecoderByType(audioMime)
            codec.configure(audioFormat, null, null, 0)
            codec.start()

            val outStream = ByteArrayOutputStream(64 * 1024)
            val info = MediaCodec.BufferInfo()
            var inputDone = false
            var outputDone = false
            var emptyPolls = 0

            while (!outputDone && outStream.size() < MAX_EXTRACTED_PCM_BYTES) {
                if (!inputDone) {
                    val inIdx = codec.dequeueInputBuffer(5_000L)
                    if (inIdx >= 0) {
                        val inBuf = codec.getInputBuffer(inIdx)
                        if (inBuf != null) {
                            val size = extractor.readSampleData(inBuf, 0)
                            if (size < 0) {
                                codec.queueInputBuffer(
                                    inIdx,
                                    0,
                                    0,
                                    0L,
                                    MediaCodec.BUFFER_FLAG_END_OF_STREAM,
                                )
                                inputDone = true
                            } else {
                                val ptsUs = extractor.sampleTime
                                codec.queueInputBuffer(inIdx, 0, size, ptsUs, 0)
                                extractor.advance()
                            }
                        }
                    }
                }

                val outIdx = codec.dequeueOutputBuffer(info, 10_000L)
                when {
                    outIdx >= 0 -> {
                        emptyPolls = 0
                        val isEos = (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0
                        if (info.size > 0) {
                            val outBuf = codec.getOutputBuffer(outIdx)
                            if (outBuf != null) {
                                outBuf.position(info.offset)
                                outBuf.limit(info.offset + info.size)
                                val chunk = ByteArray(info.size)
                                outBuf.get(chunk)
                                appendResampledPcm(
                                    outStream = outStream,
                                    srcBytes = chunk,
                                    srcRate = srcSampleRate.coerceAtLeast(8000),
                                    srcCh = srcChannels.coerceAtLeast(1),
                                )
                            }
                        }
                        codec.releaseOutputBuffer(outIdx, false)
                        if (isEos) {
                            outputDone = true
                        }
                    }
                    outIdx == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> {
                        val newFmt = codec.outputFormat
                        if (newFmt.containsKey(MediaFormat.KEY_SAMPLE_RATE)) {
                            srcSampleRate = newFmt.getInteger(MediaFormat.KEY_SAMPLE_RATE)
                        }
                        if (newFmt.containsKey(MediaFormat.KEY_CHANNEL_COUNT)) {
                            srcChannels = newFmt.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
                        }
                    }
                    outIdx == MediaCodec.INFO_TRY_AGAIN_LATER -> {
                        emptyPolls++
                        if (inputDone && emptyPolls > 120) {
                            outputDone = true
                        }
                        if (emptyPolls > 400) {
                            break
                        }
                    }
                }
            }

            val bytes = outStream.toByteArray()
            if (bytes.isEmpty()) null else bytes
        } catch (_: Exception) {
            null
        } finally {
            runCatching { codec?.stop() }
            runCatching { codec?.release() }
            runCatching { extractor.release() }
        }
    }

    private fun appendResampledPcm(
        outStream: ByteArrayOutputStream,
        srcBytes: ByteArray,
        srcRate: Int,
        srcCh: Int,
    ) {
        val remaining = MAX_EXTRACTED_PCM_BYTES - outStream.size()
        if (remaining < 4) return

        // Fast path: already 44.1kHz stereo s16le
        if (srcRate == TARGET_SAMPLE_RATE && srcCh == TARGET_CHANNELS) {
            val len = minOf(srcBytes.size, remaining) and 3.inv()
            if (len > 0) outStream.write(srcBytes, 0, len)
            return
        }

        val frameStride = srcCh * 2
        val srcFrames = srcBytes.size / frameStride
        if (srcFrames <= 0) return

        val bb = java.nio.ByteBuffer.wrap(srcBytes).order(ByteOrder.LITTLE_ENDIAN)
        val srcLeft = ShortArray(srcFrames)
        val srcRight = ShortArray(srcFrames)
        for (i in 0 until srcFrames) {
            val base = i * frameStride
            val l = bb.getShort(base)
            val r = if (srcCh >= 2) bb.getShort(base + 2) else l
            srcLeft[i] = l
            srcRight[i] = r
        }

        val ratio = srcRate.toDouble() / TARGET_SAMPLE_RATE.toDouble()
        val dstFrames = ((srcFrames.toDouble() / ratio).toInt())
            .coerceAtMost(remaining / 4)
            .coerceAtLeast(1)

        val outBytes = ByteArray(dstFrames * 4)
        val outBb = java.nio.ByteBuffer.wrap(outBytes).order(ByteOrder.LITTLE_ENDIAN)
        val lastIdx = srcFrames - 1
        for (i in 0 until dstFrames) {
            val srcPos = i * ratio
            val idx0 = srcPos.toInt().coerceIn(0, lastIdx)
            val idx1 = (idx0 + 1).coerceAtMost(lastIdx)
            val frac = srcPos - idx0
            val l = (srcLeft[idx0] + (srcLeft[idx1] - srcLeft[idx0]) * frac).toInt()
                .coerceIn(Short.MIN_VALUE.toInt(), Short.MAX_VALUE.toInt()).toShort()
            val r = (srcRight[idx0] + (srcRight[idx1] - srcRight[idx0]) * frac).toInt()
                .coerceIn(Short.MIN_VALUE.toInt(), Short.MAX_VALUE.toInt()).toShort()
            outBb.putShort(l)
            outBb.putShort(r)
        }
        outStream.write(outBytes)
    }

    /**
     * Converts an Android `YUV_420_888` decoded `Image` into scaled & rotation-corrected `RGBA8`
     * bytes in a single integer pass (zero intermediate `Bitmap` allocation).
     */
    private fun convertYuv420ImageToScaledRgba(
        image: Image,
        dstRgba: ByteArray,
        outW: Int,
        outH: Int,
        rotationDeg: Int,
    ) {
        val crop = image.cropRect
        val cropLeft = crop.left
        val cropTop = crop.top
        val cropW = crop.width().coerceAtLeast(1)
        val cropH = crop.height().coerceAtLeast(1)

        val planes = image.planes
        val yBuf = planes[0].buffer
        val uBuf = planes[1].buffer
        val vBuf = planes[2].buffer
        val yRowStride = planes[0].rowStride
        val yPixStride = planes[0].pixelStride
        val uRowStride = planes[1].rowStride
        val uPixStride = planes[1].pixelStride
        val vRowStride = planes[2].rowStride
        val vPixStride = planes[2].pixelStride

        val yLimit = yBuf.limit()
        val uLimit = uBuf.limit()
        val vLimit = vBuf.limit()

        // Bulk-copy direct buffers into heap ByteArrays once per frame so the inner pixel loop
        // avoids ~250k+ per-pixel JNI DirectByteBuffer.get() calls on Android ART.
        val yBytes = ByteArray(yLimit)
        val uBytes = ByteArray(uLimit)
        val vBytes = ByteArray(vLimit)
        yBuf.duplicate().apply { position(0); get(yBytes) }
        uBuf.duplicate().apply { position(0); get(uBytes) }
        vBuf.duplicate().apply { position(0); get(vBytes) }

        val rotated = (rotationDeg == 90 || rotationDeg == 270)
        val dispW = if (rotated) cropH else cropW
        val dispH = if (rotated) cropW else cropH

        var dstIdx = 0
        for (dy in 0 until outH) {
            val vy = ((dy.toLong() * dispH) / outH).toInt().coerceIn(0, dispH - 1)
            for (dx in 0 until outW) {
                val vx = ((dx.toLong() * dispW) / outW).toInt().coerceIn(0, dispW - 1)

                // Map display (vx, vy) back into unrotated sensor/codec crop coordinates
                val sx: Int
                val sy: Int
                when (rotationDeg) {
                    90 -> {
                        sx = vy
                        sy = (cropH - 1) - vx
                    }
                    180 -> {
                        sx = (cropW - 1) - vx
                        sy = (cropH - 1) - vy
                    }
                    270 -> {
                        sx = (cropW - 1) - vy
                        sy = vx
                    }
                    else -> {
                        sx = vx
                        sy = vy
                    }
                }

                val px = cropLeft + sx
                val py = cropTop + sy
                val yOff = py * yRowStride + px * yPixStride
                val uvX = px ushr 1
                val uvY = py ushr 1
                val uOff = uvY * uRowStride + uvX * uPixStride
                val vOff = uvY * vRowStride + uvX * vPixStride

                val yVal = if (yOff in 0 until yLimit) (yBytes[yOff].toInt() and 0xFF) else 16
                val uVal = if (uOff in 0 until uLimit) (uBytes[uOff].toInt() and 0xFF) else 128
                val vVal = if (vOff in 0 until vLimit) (vBytes[vOff].toInt() and 0xFF) else 128

                // BT.601 studio-swing YUV -> RGB integer conversion
                val c = (yVal - 16).coerceAtLeast(0)
                val d = uVal - 128
                val e = vVal - 128
                val r = ((298 * c + 409 * e + 128) shr 8).coerceIn(0, 255)
                val g = ((298 * c - 100 * d - 208 * e + 128) shr 8).coerceIn(0, 255)
                val b = ((298 * c + 516 * d + 128) shr 8).coerceIn(0, 255)

                dstRgba[dstIdx] = r.toByte()
                dstRgba[dstIdx + 1] = g.toByte()
                dstRgba[dstIdx + 2] = b.toByte()
                dstRgba[dstIdx + 3] = 0xFF.toByte()
                dstIdx += 4
            }
        }
    }
}
