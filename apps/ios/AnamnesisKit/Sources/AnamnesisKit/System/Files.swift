import CoreGraphics
import CoreImage.CIFilterBuiltins
import Foundation
import ImageIO
import UniformTypeIdentifiers

struct ScanFile: Sendable { var name: String; var mediaType: String; var data: Data }

enum FileImport {
    static let limit = 25 * 1000 * 1000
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
            throw Problem(title: String(localized: "This file is too large"), message: String(localized: "The limit is 25 MB for each file."))
        }
        return file
    }

    /// All pages as one file. Nil if the user took none.
    static func scan(_ pages: [Data]?) throws -> ScanFile? {
        let failed = Problem(title: String(localized: "The scan did not work"), message: String(localized: "Nothing was added. Please try again."))
        guard let pages else { throw failed }
        guard pages.count > 1 else { return try pages.first.map { try prepare(name: "scan.jpg", data: $0, type: .jpeg) } }
        let output = NSMutableData()
        guard let consumer = CGDataConsumer(data: output), let pdf = CGContext(consumer: consumer, mediaBox: nil, nil) else { throw failed }
        for page in pages {
            guard let source = CGImageSourceCreateWithData(page as CFData, nil), let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else { throw failed }
            // As wide as a sheet of A4, in points.
            var box = CGRect(x: 0, y: 0, width: 595, height: 595 * CGFloat(image.height) / CGFloat(image.width))
            pdf.beginPage(mediaBox: &box)
            pdf.draw(image, in: box)
            pdf.endPage()
        }
        pdf.closePDF()
        return try prepare(name: "scan.pdf", data: output as Data, type: .pdf)
    }

    /// Small files that the user chose, as they are.
    static func bytes(_ url: URL) throws -> Data {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard let data = try? Data(contentsOf: url) else { throw Problem(title: String(localized: "The file cannot be read"), message: String(localized: "Please choose another place.")) }
        return data
    }

    static func read(_ url: URL) throws -> ScanFile {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let values = try url.resourceValues(forKeys: [.contentTypeKey, .fileSizeKey])
        // Check before reading, so a huge file cannot exhaust memory.
        guard (values.fileSize ?? 0) <= limit else {
            throw Problem(title: String(localized: "This file is too large"), message: String(localized: "The limit is 25 MB for each file."))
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
