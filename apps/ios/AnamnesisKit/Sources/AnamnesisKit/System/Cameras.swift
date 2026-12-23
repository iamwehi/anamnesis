import SwiftUI
#if os(iOS)
import AVFoundation
import UIKit

/// Reads one QR code with the camera.
struct QRScanner: UIViewControllerRepresentable {
    let onCode: @MainActor (String) -> Void

    func makeUIViewController(context: Context) -> Controller { Controller(onCode: onCode) }
    func updateUIViewController(_ controller: Controller, context: Context) {}

    final class Controller: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
        private let onCode: @MainActor (String) -> Void
        private let camera = Camera()
        private var preview: AVCaptureVideoPreviewLayer?
        private var isDone = false

        init(onCode: @escaping @MainActor (String) -> Void) {
            self.onCode = onCode
            super.init(nibName: nil, bundle: nil)
        }
        required init?(coder: NSCoder) { nil }

        override func viewDidLoad() {
            super.viewDidLoad()
            view.backgroundColor = .black
            guard let device = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: device), camera.session.canAddInput(input) else { return }
            camera.session.addInput(input)
            let output = AVCaptureMetadataOutput()
            guard camera.session.canAddOutput(output) else { return }
            camera.session.addOutput(output)
            output.setMetadataObjectsDelegate(self, queue: .main)
            output.metadataObjectTypes = output.availableMetadataObjectTypes.filter { $0 == .qr }
            let layer = AVCaptureVideoPreviewLayer(session: camera.session)
            layer.videoGravity = .resizeAspectFill
            view.layer.addSublayer(layer)
            preview = layer
        }

        override func viewDidLayoutSubviews() {
            super.viewDidLayoutSubviews()
            preview?.frame = view.bounds
            if let connection = preview?.connection, let scene = view.window?.windowScene {
                let angle: CGFloat = switch scene.interfaceOrientation {
                case .landscapeLeft: 180
                case .landscapeRight: 0
                case .portraitUpsideDown: 270
                default: 90
                }
                if connection.isVideoRotationAngleSupported(angle) { connection.videoRotationAngle = angle }
            }
        }

        override func viewWillAppear(_ animated: Bool) { super.viewWillAppear(animated); camera.start() }
        override func viewDidDisappear(_ animated: Bool) { super.viewDidDisappear(animated); camera.stop() }

        nonisolated func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
            guard let text = objects.lazy.compactMap({ ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }).first else { return }
            // The delegate queue above is the main queue.
            MainActor.assumeIsolated {
                guard !isDone else { return }
                isDone = true
                UINotificationFeedbackGenerator().notificationOccurred(.success)
                onCode(text)
            }
        }
    }

    /// Starting and stopping a session blocks, so both run in order on one background queue.
    private final class Camera: @unchecked Sendable {
        let session = AVCaptureSession()
        private let queue = DispatchQueue(label: "anamnesis.camera")
        func start() { queue.async { if !self.session.isRunning { self.session.startRunning() } } }
        func stop() { queue.async { if self.session.isRunning { self.session.stopRunning() } } }
    }
}

enum CameraAccess {
    static func request() async -> Bool { await AVCaptureDevice.requestAccess(for: .video) }
}
#endif

#if os(iOS) && !targetEnvironment(macCatalyst)
import VisionKit

/// The system document camera. Hands back one JPEG for each page.
struct DocumentCamera: UIViewControllerRepresentable {
    let onFinish: @MainActor ([Data]?) -> Void

    static var isAvailable: Bool { VNDocumentCameraViewController.isSupported }

    func makeCoordinator() -> Coordinator { Coordinator(onFinish: onFinish) }
    func makeUIViewController(context: Context) -> VNDocumentCameraViewController {
        let controller = VNDocumentCameraViewController()
        controller.delegate = context.coordinator
        return controller
    }
    func updateUIViewController(_ controller: VNDocumentCameraViewController, context: Context) {}

    @MainActor final class Coordinator: NSObject, @preconcurrency VNDocumentCameraViewControllerDelegate {
        private let onFinish: @MainActor ([Data]?) -> Void
        init(onFinish: @escaping @MainActor ([Data]?) -> Void) { self.onFinish = onFinish }

        func documentCameraViewController(_ controller: VNDocumentCameraViewController, didFinishWith scan: VNDocumentCameraScan) {
            let pages = (0..<scan.pageCount).compactMap { scan.imageOfPage(at: $0).jpegData(compressionQuality: 0.85) }
            onFinish(pages.count == scan.pageCount ? pages : nil)
        }
        func documentCameraViewControllerDidCancel(_ controller: VNDocumentCameraViewController) { onFinish([]) }
        func documentCameraViewController(_ controller: VNDocumentCameraViewController, didFailWithError error: any Error) { onFinish(nil) }
    }
}
#else
/// Not available on the Mac.
struct DocumentCamera: View {
    let onFinish: @MainActor ([Data]?) -> Void
    static let isAvailable = false
    var body: some View { EmptyView() }
}
#endif
