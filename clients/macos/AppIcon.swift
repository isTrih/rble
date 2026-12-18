import AppKit

// Render the same original vector used in both desktop clients.
guard CommandLine.arguments.count == 3,
      let bird = NSImage(contentsOfFile: CommandLine.arguments[1]) else { exit(1) }
let folder = URL(filePath: CommandLine.arguments[2], directoryHint: .isDirectory)
for size in [16, 32, 128, 256, 512] {
    for scale in 1...2 {
        let pixels = size * scale
        let width = CGFloat(pixels)
        guard let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels,
                                           bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                           colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0),
              let ctx = NSGraphicsContext(bitmapImageRep: bitmap) else { exit(2) }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = ctx
        ctx.imageInterpolation = .high
        let rect = CGRect(x: width*0.09, y: width*0.09, width: width*0.82, height: width*0.82)
        let shape = NSBezierPath(roundedRect: rect, xRadius: width*0.19, yRadius: width*0.19)
        NSGradient(starting: NSColor(srgbRed: 0.74, green: 0.80, blue: 1, alpha: 1),
                   ending: NSColor(srgbRed: 0.43, green: 0.52, blue: 0.98, alpha: 1))?.draw(in: shape, angle: -90)
        bird.draw(in: CGRect(x: width*0.055, y: width*0.035, width: width*0.89, height: width*0.89))
        NSGraphicsContext.restoreGraphicsState()
        let suffix = scale == 2 ? "@2x" : ""
        guard let png = bitmap.representation(using: .png, properties: [:]) else { exit(3) }
        try png.write(to: folder.appending(path: "icon_\(size)x\(size)\(suffix).png"))
    }
}
