import AnamnesisCore
import CoreGraphics
import CoreImage.CIFilterBuiltins
import Foundation
import ImageIO
import UniformTypeIdentifiers

enum FileImport {
    static let limit = 64 * 1024 * 1024
    static let types: [UTType] = [.pdf, .image]

    /// Photos (HEIC on an iPhone) are written again as upright JPEG, which also drops the place and camera data stored inside them.
    static func prepare(name: String, data: Data, type: UTType?) throws -> ScanFile {
        let file: ScanFile
        if type?.conforms(to: .pdf) == true || data.starts(with: Data("%PDF-".utf8)) {
            file = ScanFile(name: name, mediaType: "application/pdf", data: data)
        } else if let jpeg = jpeg(data) {
            file = ScanFile(name: (name as NSString).deletingPathExtension + ".jpg", mediaType: "image/jpeg", data: jpeg)
        } else {
            throw Problem(title: String(localized: "This file cannot be used"), message: String(localized: "Choose a PDF or a picture."))
        }
        guard file.data.count <= limit else {
            throw Problem(title: String(localized: "This file is too large"), message: String(localized: "The limit is 64 MB for each file."))
        }
        return file
    }

    static func read(_ url: URL) throws -> ScanFile {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let values = try url.resourceValues(forKeys: [.contentTypeKey, .fileSizeKey])
        // Check before reading, so a huge file cannot exhaust memory.
        guard (values.fileSize ?? 0) <= limit else {
            throw Problem(title: String(localized: "This file is too large"), message: String(localized: "The limit is 64 MB for each file."))
        }
        return try prepare(name: url.lastPathComponent, data: Data(contentsOf: url), type: values.contentType)
    }

    static func jpeg(_ data: Data) -> Data? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                  kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
                  kCGImageSourceThumbnailMaxPixelSize: 4096,
              ] as CFDictionary) else { return nil }
        return jpeg(image)
    }

    static func jpeg(_ image: CGImage) -> Data? {
        let output = NSMutableData()
        guard let target = CGImageDestinationCreateWithData(output, UTType.jpeg.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(target, image, [kCGImageDestinationLossyCompressionQuality: 0.85] as CFDictionary)
        return CGImageDestinationFinalize(target) ? output as Data : nil
    }
}

/// What the AI can read at once. The same numbers as `crates/ai/src/config.rs`; the core refuses more, but only after an upload.
enum ScanLimits {
    static let files = 10, pages = 40, bytes = 20 * 1024 * 1024

    static func problem(_ chosen: [ScanFile]) -> String? {
        if chosen.count > files { return String(localized: "The AI reads at most \(files) files at a time. Remove some, or only keep the document.") }
        if chosen.contains(where: { $0.data.count > bytes }) { return String(localized: "The AI reads files up to 20 MB. You can still keep the document.") }
        let count = chosen.reduce(0) { $0 + pageCount($1) }
        return count > pages ? String(localized: "The AI reads at most \(pages) pages at a time. You can still keep the document.") : nil
    }

    private static func pageCount(_ file: ScanFile) -> Int {
        guard file.mediaType == "application/pdf" else { return 1 }
        return CGDataProvider(data: file.data as CFData).flatMap { CGPDFDocument($0) }?.numberOfPages ?? 1
    }
}

enum QRCode {
    static func image(_ text: String) -> CGImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 10, y: 10))
        return CIContext().createCGImage(scaled, from: scaled.extent)
    }
}
