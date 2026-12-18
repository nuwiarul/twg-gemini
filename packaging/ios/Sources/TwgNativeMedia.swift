import AVFoundation
import CoreGraphics
import CoreMedia
import CoreVideo
import Foundation

/// Hardware-accelerated iPadOS/iOS video & audio decoder powered by `AVFoundation`.
/// Replaces external `ffmpeg`/`ffprobe` CLI calls (which are disallowed in the iOS sandbox)
/// for 3D Billboard video playback, Media Assets video preview, and AAC/M4A audio decoding.
final class TwgNativeMedia {
    static let shared = TwgNativeMedia()

    private final class VideoSession {
        let lock = NSLock()
        let reader: AVAssetReader
        let output: AVAssetReaderTrackOutput
        let outW: Int
        let outH: Int
        let rotationDeg: Int
        var closed: Bool = false

        init(
            reader: AVAssetReader,
            output: AVAssetReaderTrackOutput,
            outW: Int,
            outH: Int,
            rotationDeg: Int
        ) {
            self.reader = reader
            self.output = output
            self.outW = outW
            self.outH = outH
            self.rotationDeg = rotationDeg
        }
    }

    private let sessionsLock = NSLock()
    private var nextHandle: UInt64 = 1
    private var sessions: [UInt64: VideoSession] = [:]
    private let srgbColorSpace = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()

    static func registerCallbacks() {
        twg_mobile_register_video_decoder(
            iosVideoProbeCallback,
            iosVideoOpenCallback,
            iosVideoReadFrameCallback,
            iosVideoCloseCallback,
            iosAudioExtractPcmCallback
        )
    }

    func probeVideo(path: String) -> TwgNativeVideoProbe {
        var out = TwgNativeVideoProbe(
            width: 0,
            height: 0,
            fps: 24.0,
            duration_sec: 0.0,
            has_audio: false,
            ok: false
        )
        guard FileManager.default.fileExists(atPath: path) else {
            return out
        }

        let url = URL(fileURLWithPath: path)
        let asset = AVURLAsset(url: url)
        let videoTracks = asset.tracks(withMediaType: .video)
        let audioTracks = asset.tracks(withMediaType: .audio)
        out.has_audio = !audioTracks.isEmpty

        let durSec = CMTimeGetSeconds(asset.duration)
        if durSec.isFinite && durSec > 0.0 {
            out.duration_sec = durSec
        }

        if let vTrack = videoTracks.first {
            let natural = vTrack.naturalSize
            let transformed = CGRect(origin: .zero, size: natural).applying(vTrack.preferredTransform)
            let w = Int(abs(transformed.width).rounded())
            let h = Int(abs(transformed.height).rounded())
            if w > 0 && h > 0 {
                out.width = UInt32(w)
                out.height = UInt32(h)
            }
            let rate = vTrack.nominalFrameRate
            if rate.isFinite && rate > 0.5 {
                out.fps = rate
            } else {
                out.fps = 30.0
            }
            out.ok = true
        } else if out.has_audio {
            out.ok = true
        }

        return out
    }

    func openVideo(path: String, outW: UInt32, outH: UInt32, startSec: Double) -> UInt64 {
        guard outW >= 2, outH >= 2, FileManager.default.fileExists(atPath: path) else {
            return 0
        }

        let url = URL(fileURLWithPath: path)
        let asset = AVURLAsset(url: url)
        guard let videoTrack = asset.tracks(withMediaType: .video).first else {
            return 0
        }

        guard let reader = try? AVAssetReader(asset: asset) else {
            return 0
        }

        let outputSettings: [String: Any] = [
            kCVPixelBufferPixelFormatTypeKey as String: Int(kCVPixelFormatType_32BGRA)
        ]
        let output = AVAssetReaderTrackOutput(track: videoTrack, outputSettings: outputSettings)
        output.alwaysCopiesSampleData = false
        guard reader.canAdd(output) else {
            return 0
        }
        reader.add(output)

        if startSec > 0.001 {
            let start = CMTime(seconds: startSec, preferredTimescale: 600)
            reader.timeRange = CMTimeRange(start: start, duration: .positiveInfinity)
        }

        guard reader.startReading() else {
            return 0
        }

        let rotDeg = Self.rotationDegrees(from: videoTrack.preferredTransform)
        let session = VideoSession(
            reader: reader,
            output: output,
            outW: Int(outW),
            outH: Int(outH),
            rotationDeg: rotDeg
        )

        sessionsLock.lock()
        let handle = nextHandle
        nextHandle &+= 1
        if nextHandle == 0 {
            nextHandle = 1
        }
        sessions[handle] = session
        sessionsLock.unlock()
        return handle
    }

    func readVideoFrame(
        handle: UInt64,
        dstRgba: UnsafeMutablePointer<UInt8>,
        dstLen: Int,
        outPtsSec: UnsafeMutablePointer<Double>?
    ) -> Int32 {
        sessionsLock.lock()
        let session = sessions[handle]
        sessionsLock.unlock()
        guard let session else {
            return -1
        }

        session.lock.lock()
        defer { session.lock.unlock() }

        if session.closed {
            return 0
        }

        let expectedLen = session.outW * session.outH * 4
        guard dstLen >= expectedLen else {
            return -1
        }

        return autoreleasepool {
            guard let sampleBuffer = session.output.copyNextSampleBuffer() else {
                return session.reader.status == .failed ? -1 : 0
            }

            let pts = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(sampleBuffer))
            if pts.isFinite && pts >= 0.0 {
                outPtsSec?.pointee = pts
            }

            guard let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else {
                return -1
            }

            CVPixelBufferLockBaseAddress(pixelBuffer, .readOnly)
            defer { CVPixelBufferUnlockBaseAddress(pixelBuffer, .readOnly) }

            guard let srcBase = CVPixelBufferGetBaseAddress(pixelBuffer) else {
                return -1
            }

            let srcW = CVPixelBufferGetWidth(pixelBuffer)
            let srcH = CVPixelBufferGetHeight(pixelBuffer)
            let srcBytesPerRow = CVPixelBufferGetBytesPerRow(pixelBuffer)
            guard srcW > 0, srcH > 0, srcBytesPerRow >= srcW * 4 else {
                return -1
            }

            // Fast-path: identical dimensions and upright orientation -> direct BGRA -> RGBA swizzle
            if srcW == session.outW && srcH == session.outH && session.rotationDeg == 0 {
                let srcPtr = srcBase.assumingMemoryBound(to: UInt8.self)
                let dstRowBytes = session.outW * 4
                for y in 0..<srcH {
                    let sRow = srcPtr.advanced(by: y * srcBytesPerRow)
                    let dRow = dstRgba.advanced(by: y * dstRowBytes)
                    var x = 0
                    while x < dstRowBytes {
                        dRow[x] = sRow[x + 2]     // R
                        dRow[x + 1] = sRow[x + 1] // G
                        dRow[x + 2] = sRow[x]     // B
                        dRow[x + 3] = 255         // A
                        x += 4
                    }
                }
                return 1
            }

            // General path: hardware/vImage-backed CoreGraphics scale + rotation + BGRA -> RGBA8
            let srcBitmapInfo = CGBitmapInfo.byteOrder32Little.rawValue
                | CGImageAlphaInfo.noneSkipFirst.rawValue
            guard let srcCtx = CGContext(
                data: srcBase,
                width: srcW,
                height: srcH,
                bitsPerComponent: 8,
                bytesPerRow: srcBytesPerRow,
                space: srgbColorSpace,
                bitmapInfo: srcBitmapInfo
            ), let cgImg = srcCtx.makeImage() else {
                return -1
            }

            let dstBitmapInfo = CGBitmapInfo.byteOrder32Big.rawValue
                | CGImageAlphaInfo.premultipliedLast.rawValue
            guard let dstCtx = CGContext(
                data: dstRgba,
                width: session.outW,
                height: session.outH,
                bitsPerComponent: 8,
                bytesPerRow: session.outW * 4,
                space: srgbColorSpace,
                bitmapInfo: dstBitmapInfo
            ) else {
                return -1
            }

            dstCtx.interpolationQuality = .medium
            let ow = CGFloat(session.outW)
            let oh = CGFloat(session.outH)
            switch session.rotationDeg {
            case 90:
                dstCtx.translateBy(x: ow * 0.5, y: oh * 0.5)
                dstCtx.rotate(by: -.pi * 0.5)
                dstCtx.draw(cgImg, in: CGRect(x: -oh * 0.5, y: -ow * 0.5, width: oh, height: ow))
            case 180:
                dstCtx.translateBy(x: ow * 0.5, y: oh * 0.5)
                dstCtx.rotate(by: .pi)
                dstCtx.draw(cgImg, in: CGRect(x: -ow * 0.5, y: -oh * 0.5, width: ow, height: oh))
            case 270:
                dstCtx.translateBy(x: ow * 0.5, y: oh * 0.5)
                dstCtx.rotate(by: .pi * 0.5)
                dstCtx.draw(cgImg, in: CGRect(x: -oh * 0.5, y: -ow * 0.5, width: oh, height: ow))
            default:
                dstCtx.draw(cgImg, in: CGRect(x: 0, y: 0, width: ow, height: oh))
            }

            return 1
        }
    }

    func closeVideo(handle: UInt64) {
        sessionsLock.lock()
        let session = sessions.removeValue(forKey: handle)
        sessionsLock.unlock()

        guard let session else { return }
        session.lock.lock()
        session.closed = true
        session.reader.cancelReading()
        session.lock.unlock()
    }

    func extractAudioPcm(
        path: String,
        startSec: Double,
        sinkCb: twg_bytes_sink_cb_t,
        userData: UnsafeMutableRawPointer?
    ) -> Bool {
        guard FileManager.default.fileExists(atPath: path) else {
            return false
        }

        let url = URL(fileURLWithPath: path)
        let asset = AVURLAsset(url: url)
        guard let audioTrack = asset.tracks(withMediaType: .audio).first else {
            return false
        }

        guard let reader = try? AVAssetReader(asset: asset) else {
            return false
        }

        let audioSettings: [String: Any] = [
            AVFormatIDKey: kAudioFormatLinearPCM,
            AVSampleRateKey: 44100.0,
            AVNumberOfChannelsKey: 2,
            AVLinearPCMBitDepthKey: 16,
            AVLinearPCMIsFloatKey: false,
            AVLinearPCMIsBigEndianKey: false,
            AVLinearPCMIsNonInterleaved: false
        ]
        let output = AVAssetReaderTrackOutput(track: audioTrack, outputSettings: audioSettings)
        output.alwaysCopiesSampleData = false
        guard reader.canAdd(output) else {
            return false
        }
        reader.add(output)

        if startSec > 0.001 {
            let start = CMTime(seconds: startSec, preferredTimescale: 600)
            reader.timeRange = CMTimeRange(start: start, duration: .positiveInfinity)
        }

        guard reader.startReading() else {
            return false
        }

        var scratch = [UInt8]()
        var totalBytes = 0
        let maxBytes = 64 * 1024 * 1024

        while totalBytes < maxBytes {
            var keepGoing = false
            autoreleasepool {
                guard let sampleBuffer = output.copyNextSampleBuffer() else {
                    return
                }
                keepGoing = true
                guard let blockBuffer = CMSampleBufferGetDataBuffer(sampleBuffer) else {
                    return
                }
                let length = CMBlockBufferGetDataLength(blockBuffer)
                if length <= 0 {
                    return
                }
                let allowed = min(length, maxBytes - totalBytes)
                if scratch.count < allowed {
                    scratch = [UInt8](repeating: 0, count: allowed)
                }
                let status = scratch.withUnsafeMutableBytes { rawBuf -> OSStatus in
                    guard let base = rawBuf.baseAddress else { return -1 }
                    return CMBlockBufferCopyDataBytes(
                        blockBuffer,
                        atOffset: 0,
                        dataLength: allowed,
                        destination: base
                    )
                }
                if status == kCMBlockBufferNoErr {
                    scratch.withUnsafeBufferPointer { buf in
                        if let base = buf.baseAddress {
                            sinkCb(userData, base, allowed)
                        }
                    }
                    totalBytes += allowed
                }
            }
            if !keepGoing {
                break
            }
        }

        if reader.status == .reading {
            reader.cancelReading()
        }
        return totalBytes > 0
    }

    private static func rotationDegrees(from transform: CGAffineTransform) -> Int {
        let radians = atan2(transform.b, transform.a)
        var deg = Int((radians * 180.0 / .pi).rounded())
        deg = ((deg % 360) + 360) % 360
        switch deg {
        case 45..<135: return 90
        case 135..<225: return 180
        case 225..<315: return 270
        default: return 0
        }
    }
}

private func iosVideoProbeCallback(
    path: UnsafePointer<CChar>?,
    outProbe: UnsafeMutablePointer<TwgNativeVideoProbe>?
) -> Bool {
    guard let path, let outProbe else { return false }
    let res = TwgNativeMedia.shared.probeVideo(path: String(cString: path))
    outProbe.pointee = res
    return res.ok
}

private func iosVideoOpenCallback(
    path: UnsafePointer<CChar>?,
    outW: UInt32,
    outH: UInt32,
    startSec: Double
) -> UInt64 {
    guard let path else { return 0 }
    return TwgNativeMedia.shared.openVideo(
        path: String(cString: path),
        outW: outW,
        outH: outH,
        startSec: startSec
    )
}

private func iosVideoReadFrameCallback(
    handle: UInt64,
    dstRgba: UnsafeMutablePointer<UInt8>?,
    dstLen: Int,
    outPtsSec: UnsafeMutablePointer<Double>?
) -> Int32 {
    guard let dstRgba else { return -1 }
    return TwgNativeMedia.shared.readVideoFrame(
        handle: handle,
        dstRgba: dstRgba,
        dstLen: dstLen,
        outPtsSec: outPtsSec
    )
}

private func iosVideoCloseCallback(handle: UInt64) {
    TwgNativeMedia.shared.closeVideo(handle: handle)
}

private func iosAudioExtractPcmCallback(
    path: UnsafePointer<CChar>?,
    startSec: Double,
    sinkCb: twg_bytes_sink_cb_t?,
    userData: UnsafeMutableRawPointer?
) -> Bool {
    guard let path, let sinkCb else { return false }
    return TwgNativeMedia.shared.extractAudioPcm(
        path: String(cString: path),
        startSec: startSec,
        sinkCb: sinkCb,
        userData: userData
    )
}
