import AppKit
// Renders an icon SVG to PNG: swift render.swift icon.svg out.png 1024 opaque
let a = CommandLine.arguments, n = Int(a[3])!
let img = NSImage(contentsOfFile: a[1])!
let info = a[4] == "opaque" ? CGImageAlphaInfo.noneSkipLast : .premultipliedLast
let c = CGContext(data: nil, width: n, height: n, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: info.rawValue)!
c.interpolationQuality = .high
NSGraphicsContext.current = NSGraphicsContext(cgContext: c, flipped: false)
img.draw(in: NSRect(x: 0, y: 0, width: n, height: n))
let d = CGImageDestinationCreateWithURL(URL(fileURLWithPath: a[2]) as CFURL, "public.png" as CFString, 1, nil)!
CGImageDestinationAddImage(d, c.makeImage()!, nil); precondition(CGImageDestinationFinalize(d))
