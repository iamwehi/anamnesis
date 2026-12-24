import AnamnesisCore
import Foundation
import Observation

/// One paper on its way from the camera to the records.
@MainActor @Observable final class ScanSession {
    enum Step: Equatable {
        case camera
        /// The first time only: may the private AI read it?
        case permission
        case reading
        case found(ScanOutcome)
        /// Kept as a picture. No AI has read it.
        case kept
        case failed(Problem)
    }

    private(set) var step = Step.camera
    private(set) var files: [ScanFile] = []
    var isSensitive = false
    private var isClosed = false
    private let model: AppModel

    init(model: AppModel) { self.model = model }

    func take(_ files: [ScanFile]) async {
        guard !files.isEmpty, step == .camera else { return }
        self.files = files
        if let problem = ScanLimits.problem(files) {
            step = .failed(Problem(title: String(localized: "This is too much at once"), message: problem))
            return
        }
        if model.settings.aiChoice == true { await read() } else { step = .permission }
    }

    func allow() async {
        model.settings.aiChoice = true
        await read()
    }

    func read() async {
        step = .reading
        do {
            step = .found(try await model.core.scan(files: files, collection: isSensitive ? .sensitive : .general))
            files = []
        } catch { fail(error) }
    }

    /// Without the AI: the picture goes under Documents.
    func keep() async {
        step = .reading
        do {
            _ = try await model.core.attachDocument(
                title: String(localized: "Scan of \(Date.now.formatted(date: .abbreviated, time: .omitted))"), kind: String(localized: "Document"),
                collection: isSensitive ? .sensitive : .general, files: files)
            files = []
            step = .kept
        } catch { fail(error) }
    }

    func startAgain() {
        files = []
        step = .camera
    }

    /// Reading goes on. What it finds waits under "To check".
    func close() { isClosed = true }

    private func fail(_ error: any Error) {
        let problem = Problem(error) ?? Problem(title: String(localized: "This did not work"), message: String(localized: "Please try again."))
        step = .failed(problem)
        if isClosed { model.problem = problem }
    }
}
