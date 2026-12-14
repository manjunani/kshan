import AVFoundation
import AppKit

/// A Mac camera (built-in, USB webcam, or any camera in UVC webcam mode) as a source for the Live
/// director: live frames for face tracking, microphone buffers for pace, and a recorded .mov take.
final class MacCameraSource: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate,
    AVCaptureAudioDataOutputSampleBufferDelegate, AVCaptureFileOutputRecordingDelegate, @unchecked Sendable {

    static func devices() -> [AVCaptureDevice] {
        AVCaptureDevice.DiscoverySession(deviceTypes: [.builtInWideAngleCamera, .external, .continuityCamera],
                                         mediaType: .video, position: .unspecified).devices
    }

    private let session = AVCaptureSession()
    private let videoOut = AVCaptureVideoDataOutput()
    private let audioOut = AVCaptureAudioDataOutput()
    private let movieOut = AVCaptureMovieFileOutput()
    private let queue = DispatchQueue(label: "kshan.maccamera")
    private let lock = NSLock()
    /// Newest camera frame, kept as a pixel buffer; turned into an image only when asked.
    private var latestBuffer: CVPixelBuffer?
    private let ciContext = CIContext(options: [.cacheIntermediates: false])
    private var finished: ((URL?) -> Void)?
    var onAudio: ((CMSampleBuffer) -> Void)?

    func start(device: AVCaptureDevice) throws {
        session.beginConfiguration()
        session.sessionPreset = session.canSetSessionPreset(.hd1280x720) ? .hd1280x720 : .high
        session.addInput(try AVCaptureDeviceInput(device: device))
        if let mic = AVCaptureDevice.default(for: .audio) { session.addInput(try AVCaptureDeviceInput(device: mic)) }
        videoOut.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
        videoOut.alwaysDiscardsLateVideoFrames = true
        videoOut.setSampleBufferDelegate(self, queue: queue)
        audioOut.setSampleBufferDelegate(self, queue: queue)
        for o in [videoOut, audioOut, movieOut] as [AVCaptureOutput] where session.canAddOutput(o) { session.addOutput(o) }
        session.commitConfiguration()
        let session = self.session
        queue.async { session.startRunning() }
    }

    func startRecording(to url: URL) { movieOut.startRecording(to: url, recordingDelegate: self) }

    func stop(completion: @escaping (URL?) -> Void) {
        if movieOut.isRecording { finished = completion; movieOut.stopRecording() } else { completion(nil) }
        let session = self.session
        queue.async { session.stopRunning() }
    }

    /// Converts the newest frame to an image. Call it off the main thread.
    func latestFrame() -> CGImage? {
        lock.lock(); let px = latestBuffer; lock.unlock()
        guard let px else { return nil }
        let ci = CIImage(cvPixelBuffer: px)
        return ciContext.createCGImage(ci, from: ci.extent)
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sb: CMSampleBuffer, from c: AVCaptureConnection) {
        if output === audioOut { onAudio?(sb); return }
        guard let px = CMSampleBufferGetImageBuffer(sb) else { return }
        lock.lock(); latestBuffer = px; lock.unlock()
    }

    func fileOutput(_ output: AVCaptureFileOutput, didFinishRecordingTo url: URL, from: [AVCaptureConnection], error: Error?) {
        let done = finished; finished = nil
        DispatchQueue.main.async { done?(error == nil ? url : nil) }
    }
}
