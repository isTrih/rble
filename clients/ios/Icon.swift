import AppKit

// Run with xcrun swift Icon.swift from clients/ios. iOS applies its own mask.
let assets = URL(filePath: "Assets.xcassets", directoryHint: .isDirectory)
let source = URL(filePath: "../assets/rble.svg")
try Data(contentsOf: source).write(to: assets.appending(path: "Bird.imageset/rble.svg"))
guard let bird = NSImage(contentsOf: source),
      let context = CGContext(data: nil, width: 1024, height: 1024, bitsPerComponent: 8,
                              bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                              bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { exit(1) }
let canvas = NSGraphicsContext(cgContext: context, flipped: false)
NSGraphicsContext.current = canvas
canvas.imageInterpolation = .high
NSGradient(starting: NSColor(srgbRed: 0.8, green: 0.84, blue: 1, alpha: 1),
           ending: NSColor(srgbRed: 0.43, green: 0.52, blue: 0.98, alpha: 1))?
    .draw(in: NSRect(x: 0, y: 0, width: 1024, height: 1024), angle: -90)
bird.draw(in: NSRect(x: 36, y: 19, width: 952, height: 952))
guard let frame = context.makeImage(),
      let png = NSBitmapImageRep(cgImage: frame).representation(using: .png, properties: [:]) else { exit(2) }
try png.write(to: assets.appending(path: "AppIcon.appiconset/Rble.png"))
