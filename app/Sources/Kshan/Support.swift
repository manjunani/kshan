import Foundation
import CamHubCore

/// Bridges Rust progress callbacks to SwiftUI. Rust calls it from worker threads.
final class ProgressReporter: ProgressSink, @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private let onProgress: @Sendable (String, UInt64, UInt64) -> Void

    init(onProgress: @escaping @Sendable (String, UInt64, UInt64) -> Void) {
        self.onProgress = onProgress
    }

    func progress(label: String, done: UInt64, total: UInt64) {
        onProgress(label, done, total)
    }

    func isCancelled() -> Bool {
        lock.lock(); defer { lock.unlock() }
        return cancelled
    }

    func cancel() {
        lock.lock(); cancelled = true; lock.unlock()
    }
}

/// Runs blocking Rust calls off the main thread.
func runCore<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
    try await Task.detached(priority: .userInitiated) { try work() }.value
}

extension UInt64 {
    var gigabytes: String { String(format: "%.1f GB", Double(self) / 1_000_000_000) }
    var megabytes: String { String(format: "%.0f MB", Double(self) / 1_000_000) }
}

enum Paths {
    static var downloads: URL {
        let base = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/Kshan/downloads", isDirectory: true)
        try? FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
        return base
    }
}
