import Foundation
import AVFoundation
import Speech
import Vision
import CamHubCore

/// On-device analysis of a practice take: transcript with word timings (Apple Speech,
/// on-device only) and eye contact (Apple Vision face pose). Nothing leaves the Mac (R-045, R-047).
enum CoachEngine {
    struct Result {
        var transcript: String
        var words: [TimedWord]
        var durationS: Double
        var eyeContact: Double?
    }

    enum CoachError: LocalizedError {
        case speechNotAllowed
        case onDeviceUnavailable
        case noAudio
        var errorDescription: String? {
            switch self {
            case .speechNotAllowed: return "Speech recognition is not allowed. Turn it on in System Settings → Privacy & Security → Speech Recognition."
            case .onDeviceUnavailable: return "On-device speech recognition is not available for this language. Download it in System Settings → Keyboard → Dictation."
            case .noAudio: return "This clip has no audio track."
            }
        }
    }

    static func requestSpeechPermission() async -> Bool {
        await withCheckedContinuation { cont in
            SFSpeechRecognizer.requestAuthorization { cont.resume(returning: $0 == .authorized) }
        }
    }

    static func analyze(url: URL, progress: @escaping @Sendable (String) -> Void) async throws -> Result {
        guard await requestSpeechPermission() else { throw CoachError.speechNotAllowed }
        let asset = AVURLAsset(url: url)
        let duration = try await asset.load(.duration).seconds
        progress("Extracting audio…")
        let audio = try await extractAudio(asset: asset)
        defer { try? FileManager.default.removeItem(at: audio) }
        progress("Transcribing on this Mac…")
        let (text, words) = try await transcribe(audio: audio)
        progress("Checking eye contact…")
        let eye = try? await eyeContact(asset: asset, duration: duration)
        return Result(transcript: text, words: words, durationS: duration, eyeContact: eye)
    }

    private static func extractAudio(asset: AVURLAsset) async throws -> URL {
        let tracks = try await asset.loadTracks(withMediaType: .audio)
        guard !tracks.isEmpty else { throw CoachError.noAudio }
        let out = FileManager.default.temporaryDirectory.appendingPathComponent("camhub-take-\(UUID().uuidString).m4a")
        guard let export = AVAssetExportSession(asset: asset, presetName: AVAssetExportPresetAppleM4A) else { throw CoachError.noAudio }
        if #available(macOS 15, *) {
            try await export.export(to: out, as: .m4a)
        } else {
            export.outputURL = out
            export.outputFileType = .m4a
            await export.export()
            if export.status != .completed { throw export.error ?? CoachError.noAudio }
        }
        return out
    }

    private static func transcribe(audio: URL) async throws -> (String, [TimedWord]) {
        guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US")) ?? SFSpeechRecognizer(),
              recognizer.supportsOnDeviceRecognition else { throw CoachError.onDeviceUnavailable }
        let request = SFSpeechURLRecognitionRequest(url: audio)
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = false
        request.addsPunctuation = true
        return try await withCheckedThrowingContinuation { cont in
            var finished = false
            recognizer.recognitionTask(with: request) { result, error in
                if finished { return }
                if let error {
                    finished = true
                    // "No speech detected" (code 1110): a silent take is still a take.
                    let ns = error as NSError
                    if ns.code == 1110 || ns.localizedDescription.localizedCaseInsensitiveContains("no speech") {
                        cont.resume(returning: ("", []))
                    } else {
                        cont.resume(throwing: error)
                    }
                    return
                }
                guard let result, result.isFinal else { return }
                finished = true
                let t = result.bestTranscription
                let words = t.segments.map { TimedWord(text: $0.substring, startS: $0.timestamp, durationS: $0.duration) }
                cont.resume(returning: (t.formattedString, words))
            }
        }
    }

    /// Share of sampled frames (2 per second, max 240) where a face looks toward the lens.
    private static func eyeContact(asset: AVURLAsset, duration: Double) async throws -> Double? {
        let gen = AVAssetImageGenerator(asset: asset)
        gen.appliesPreferredTrackTransform = true
        gen.maximumSize = CGSize(width: 640, height: 640)
        gen.requestedTimeToleranceBefore = CMTime(seconds: 0.25, preferredTimescale: 600)
        gen.requestedTimeToleranceAfter = CMTime(seconds: 0.25, preferredTimescale: 600)
        let count = max(1, min(240, Int(duration * 2)))
        var looking = 0, sampled = 0
        for i in 0..<count {
            let t = CMTime(seconds: duration * Double(i) / Double(count), preferredTimescale: 600)
            guard let (image, _) = try? await gen.image(at: t) else { continue }
            sampled += 1
            let req = VNDetectFaceRectanglesRequest()
            try? VNImageRequestHandler(cgImage: image).perform([req])
            if let face = req.results?.max(by: { $0.boundingBox.width < $1.boundingBox.width }) {
                let yaw = abs(face.yaw?.doubleValue ?? 1)
                let pitch = abs(face.pitch?.doubleValue ?? 1)
                if yaw < 0.35 && pitch < 0.35 { looking += 1 }
            }
        }
        return sampled == 0 ? nil : Double(looking) / Double(sampled)
    }
}
