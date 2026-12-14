import Foundation
import AppKit
import ImageIO
import CamHubCore

/// Bridges Rust progress callbacks to SwiftUI. Rust calls it from worker threads.
/// Updates are throttled to at most 10 per second; the final update (done == total) always passes.
final class ProgressReporter: ProgressSink, @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var lastEmit: UInt64 = 0
    private var lastLabel = ""
    private let onProgress: @Sendable (String, UInt64, UInt64) -> Void

    init(onProgress: @escaping @Sendable (String, UInt64, UInt64) -> Void) {
        self.onProgress = onProgress
    }

    func progress(label: String, done: UInt64, total: UInt64) {
        let now = DispatchTime.now().uptimeNanoseconds
        lock.lock()
        let final = total > 0 && done >= total
        let labelChanged = label != lastLabel
        let due = now &- lastEmit >= 100_000_000
        let emit = final || labelChanged || due
        if emit { lastEmit = now; lastLabel = label }
        lock.unlock()
        if emit { onProgress(label, done, total) }
    }

    func isCancelled() -> Bool {
        lock.lock(); defer { lock.unlock() }
        return cancelled
    }

    func cancel() {
        lock.lock(); cancelled = true; lock.unlock()
    }
}

/// Runs blocking Rust calls off the main thread on a GCD queue, so long calls (backups, uploads,
/// ffmpeg) never tie up Swift's small cooperative thread pool.
/// Use `.utility` for long work (backup, publish, highlights, thumbnails) and `.background` for labelling.
func runCore<T>(qos: DispatchQoS.QoSClass = .userInitiated,
                _ work: @escaping @Sendable () throws -> T) async throws -> T {
    try await withCheckedThrowingContinuation { (cont: CheckedContinuation<T, Error>) in
        DispatchQueue.global(qos: qos).async {
            do { cont.resume(returning: try work()) } catch { cont.resume(throwing: error) }
        }
    }
}

/// Long-lived core work at a lower priority.
func runCoreBackground<T>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
    try await runCore(qos: .utility, work)
}

extension UInt64 {
    var gigabytes: String { String(format: "%.1f GB", Double(self) / 1_000_000_000) }
    var megabytes: String { String(format: "%.0f MB", Double(self) / 1_000_000) }
}

enum Paths {
    /// Created once; reading it does no disk work.
    static let downloads: URL = {
        let base = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/Kshan/downloads", isDirectory: true)
        try? FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
        return base
    }()

    /// Size cap for full-quality copies kept on this Mac.
    static let downloadsCapBytes: UInt64 = 20_000_000_000

    /// Keeps the downloads folder under its cap by deleting the least recently used files.
    /// Practice takes (rehearsal-*) are kept: the Practice screen plays them back.
    static func pruneDownloads() {
        Task.detached(priority: .background) {
            let fm = FileManager.default
            let keys: [URLResourceKey] = [.fileSizeKey, .contentAccessDateKey, .contentModificationDateKey]
            let items = (try? fm.contentsOfDirectory(at: downloads, includingPropertiesForKeys: keys)) ?? []
            var files: [(url: URL, size: UInt64, used: Date)] = items.compactMap { url in
                guard let v = try? url.resourceValues(forKeys: Set(keys)) else { return nil }
                let used = max(v.contentAccessDate ?? .distantPast, v.contentModificationDate ?? .distantPast)
                return (url, UInt64(v.fileSize ?? 0), used)
            }
            var total = files.reduce(0) { $0 + $1.size }
            guard total > downloadsCapBytes else { return }
            files.sort { $0.used < $1.used }
            for f in files where total > downloadsCapBytes {
                if f.url.lastPathComponent.hasPrefix("rehearsal-") { continue }
                if (try? fm.removeItem(at: f.url)) != nil {
                    total -= f.size
                    appLog(level: "info", context: "downloads", message: "Removed \(f.url.lastPathComponent) to stay under the 20 GB cap")
                }
            }
        }
    }
}

// MARK: - Thumbnails

/// Limits how many async jobs run at once (e.g. thumbnail requests to the camera).
actor AsyncLimiter {
    private var available: Int
    private var waiters: [CheckedContinuation<Void, Never>] = []
    init(_ limit: Int) { available = limit }

    func acquire() async {
        if available > 0 { available -= 1; return }
        await withCheckedContinuation { waiters.append($0) }
    }

    func release() {
        if waiters.isEmpty { available += 1 } else { waiters.removeFirst().resume() }
    }
}

/// Cached, lazily loaded thumbnails. Camera and folder sources each allow two requests at once.
enum Thumbnails {
    static let cache: NSCache<NSString, NSImage> = {
        let c = NSCache<NSString, NSImage>()
        c.countLimit = 400
        return c
    }()
    static let cameraLimiter = AsyncLimiter(2)
    static let folderLimiter = AsyncLimiter(2)

    static func cached(_ key: String) -> NSImage? { cache.object(forKey: key as NSString) }

    /// Returns the cached image or loads it through `limiter`. Skips the work if the caller was cancelled.
    @MainActor
    static func load(key: String, limiter: AsyncLimiter, data: @escaping @Sendable () throws -> Data) async -> NSImage? {
        if let hit = cached(key) { return hit }
        await limiter.acquire()
        if Task.isCancelled { await limiter.release(); return nil }
        let cg: CGImage? = try? await runCore(qos: .utility) { downsample(try data(), maxPixel: 480) }
        await limiter.release()
        guard let cg else { return nil }
        let img = NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
        cache.setObject(img, forKey: key as NSString)
        return img
    }
}

/// Decodes image data (JPEG etc.) into a CGImage no larger than `maxPixel`, off the main thread.
func downsample(_ data: Data, maxPixel: Int) -> CGImage? {
    guard let src = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
    return thumbnail(from: src, maxPixel: maxPixel)
}

/// Downsampled image from a file on disk.
func downsampleFile(_ path: String, maxPixel: Int) -> CGImage? {
    guard let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil) else { return nil }
    return thumbnail(from: src, maxPixel: maxPixel)
}

private func thumbnail(from src: CGImageSource, maxPixel: Int) -> CGImage? {
    let opts: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceShouldCacheImmediately: true,
        kCGImageSourceThumbnailMaxPixelSize: maxPixel,
    ]
    return CGImageSourceCreateThumbnailAtIndex(src, 0, opts as CFDictionary)
}

/// Full-size decode of a viewfinder JPEG frame (no downsampling), for use off the main thread.
func decodeFrame(_ data: Data) -> CGImage? {
    guard let src = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
    return CGImageSourceCreateImageAtIndex(src, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
}
