import AnamnesisCore
import Foundation
import PDFKit
import Vision

/// The text of a scan, read by the system on this phone. Nothing is sent anywhere.
struct DocumentText: Sendable, Equatable {
    var text: String
    /// Pages that were not read, because there are too many.
    var left = 0

    static let mostPages = 20
    private static let side: CGFloat = 2400

    /// What can be seen on the pages. A PDF can also hold text that nobody sees, so its pages are read like pictures.
    static func read(_ data: Data) throws -> DocumentText {
        let failed = Problem(title: String(localized: "This file cannot be read"), message: String(localized: "It stays saved. You can still write entries by hand."))
        guard data.starts(with: Data("%PDF-".utf8)) else {
            guard let source = CGImageSourceCreateWithData(data as CFData, nil), let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceThumbnailMaxPixelSize: 4000,
            ] as CFDictionary) else { throw failed }
            return DocumentText(text: try page(image))
        }
        guard let pdf = PDFDocument(data: data), !pdf.isLocked, pdf.pageCount > 0 else { throw failed }
        let count = min(pdf.pageCount, mostPages)
        let pages = try (0..<count).map { i in
            try autoreleasepool {
                guard let page = pdf.page(at: i), let image = picture(page) else { throw failed }
                return try self.page(image)
            }
        }
        return DocumentText(text: pages.filter { !$0.isEmpty }.joined(separator: "\n\n"), left: pdf.pageCount - count)
    }

    private static func picture(_ page: PDFPage) -> CGImage? {
        let box = page.bounds(for: .cropBox), turned = page.rotation % 180 != 0
        let size = turned ? CGSize(width: box.height, height: box.width) : box.size
        guard size.width > 0, size.height > 0 else { return nil }
        let scale = side / max(size.width, size.height)
        let (width, height) = (max(1, Int(size.width * scale)), max(1, Int(size.height * scale)))
        guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return nil }
        context.setFillColor(gray: 1, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.scaleBy(x: scale, y: scale)
        // Applies the rotation and the crop of the page.
        page.draw(with: .cropBox, to: context)
        return context.makeImage()
    }

    private static func page(_ image: CGImage) throws -> String {
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.automaticallyDetectsLanguage = true
        // It would turn names of medicines and units into words of a dictionary.
        request.usesLanguageCorrection = false
        try VNImageRequestHandler(cgImage: image).perform([request])
        return pageText(pieces: (request.results ?? []).compactMap { found in
            guard let text = found.topCandidates(1).first?.string else { return nil }
            // Vision counts from the bottom, in parts of the picture. Here the unit is a pixel.
            let (width, height) = (Double(image.width), Double(image.height))
            func middle(_ a: CGPoint, _ b: CGPoint) -> (x: Double, y: Double) { ((a.x + b.x) / 2 * width, (1 - (a.y + b.y) / 2) * height) }
            let left = middle(found.topLeft, found.bottomLeft), right = middle(found.topRight, found.bottomRight)
            return TextPiece(text: text, leftX: left.x, leftY: left.y, rightX: right.x, rightY: right.y, height: abs(found.topLeft.y - found.bottomLeft.y) * height)
        })
    }
}
