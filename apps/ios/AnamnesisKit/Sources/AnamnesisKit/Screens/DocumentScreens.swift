import AnamnesisCore
import PDFKit
import SwiftUI

struct DocumentScreen: View {
    let id: String
    private struct Content: Sendable { var record: Record; var linked: [String: Record] }

    var body: some View {
        let id = id
        Loaded(id) { core in
            let record = try await core.required(id)
            return Content(record: record, linked: try await core.linked([record.body]))
        } content: { data in
            List {
                Section { OriginalView(source: .document(id)).frame(height: 420).listRowInsets(EdgeInsets()) }
                Section { RecordFields(data.record.body, linked: data.linked) }
                if case .document(let document) = data.record.body, let text = document.text {
                    Section("Text that was read") { DisclosureGroup("Show the text") { Text(text).textSelection(.enabled) } }
                }
            }
            .insetGroups()
            .navigationTitle(data.record.title)
            .toolbar { RecordMenu(record: data.record) }
        }
        .inlineTitle()
    }
}

/// The stored file itself. It is decrypted into memory only and never written to disk by the app.
struct OriginalView: View {
    let source: PageSource
    @State private var page = 0

    var body: some View {
        let source = source, page = page
        VStack(spacing: 0) {
            Loaded("\(source)/\(page)") { try await DocumentPage.load($0, source, page) } content: { content in
                VStack(spacing: 0) {
                    if content.isPDF { PDFPages(data: content.data).id(page) }
                    else if let image = PlatformImage(data: content.data) { ZoomableImage(image: image) }
                    else { ContentUnavailableView("This file cannot be shown", systemImage: "doc.questionmark") }
                    if content.count > 1 {
                        HStack {
                            Button("Previous page", systemImage: "chevron.left") { self.page -= 1 }.disabled(page == 0)
                            Spacer()
                            Text("Page \(page + 1) of \(content.count)").monospacedDigit()
                            Spacer()
                            Button("Next page", systemImage: "chevron.right") { self.page += 1 }.disabled(page >= content.count - 1)
                        }
                        .labelStyle(.iconOnly).buttonStyle(.borderless).padding(12)
                    }
                }
            }
        }
        .background(.quaternary.opacity(0.4))
    }

}

/// Where the pages come from. An entry that does not count never shows the pages of the document that does.
enum PageSource: Hashable, Sendable { case document(String), late(versionId: String) }

struct DocumentPage: Sendable {
    var count: Int
    var isPDF: Bool
    var data: Data

    static func load(_ core: any HealthCore, _ source: PageSource, _ page: Int) async throws -> DocumentPage {
        let record: Record? = switch source {
        case .document(let id): try await core.required(id)
        case .late(let version): try await core.lateEntries().first { $0.entry.envelope.versionId == version }?.entry
        }
        guard case .document(let document)? = record?.body, document.files.indices.contains(page) else {
            throw Problem(title: String(localized: "No file"), message: String(localized: "This document has no stored pages."))
        }
        let data = switch source {
        case .document(let id): try await core.documentFile(document: id, index: UInt32(page))
        case .late(let version): try await core.lateEntryFile(versionId: version, index: UInt32(page))
        }
        return DocumentPage(count: document.files.count, isPDF: document.files[page].mediaType == "application/pdf", data: data)
    }
}

private struct ZoomableImage: View {
    let image: PlatformImage
    @State private var zoom = 1.0
    @GestureState private var pinch = 1.0

    var body: some View {
        GeometryReader { space in
            ScrollView([.horizontal, .vertical]) {
                Image(platform: image).resizable().scaledToFit()
                    .frame(width: space.size.width * min(max(zoom * pinch, 1), 5))
                    .frame(minHeight: space.size.height)
            }
            .gesture(MagnifyGesture().updating($pinch) { value, state, _ in state = value.magnification }.onEnded { zoom = min(max(zoom * $0.magnification, 1), 5) })
            .onTapGesture(count: 2) { withAnimation { zoom = zoom > 1 ? 1 : 2.5 } }
        }
        .accessibilityElement()
        .accessibilityLabel("The original document")
        .accessibilityAddTraits(.isImage)
        .accessibilityZoomAction { action in zoom = min(max(zoom * (action.direction == .zoomIn ? 1.5 : 1 / 1.5), 1), 5) }
    }
}

#if os(iOS)
private struct PDFPages: UIViewRepresentable {
    let data: Data
    func makeUIView(context: Context) -> PDFView { let view = PDFView(); view.autoScales = true; view.document = PDFDocument(data: data); return view }
    func updateUIView(_ view: PDFView, context: Context) {}
}
#else
private struct PDFPages: NSViewRepresentable {
    let data: Data
    func makeNSView(context: Context) -> PDFView { let view = PDFView(); view.autoScales = true; view.document = PDFDocument(data: data); return view }
    func updateNSView(_ view: PDFView, context: Context) {}
}
#endif
