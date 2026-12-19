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
// All platforms use the same artwork and stable preset IDs.
func icon(_ name: String, top: NSColor, bottom: NSColor) throws {
    NSGradient(starting: top, ending: bottom)?
        .draw(in: NSRect(x: 0, y: 0, width: 1024, height: 1024), angle: -90)
    bird.draw(in: NSRect(x: 36, y: 19, width: 952, height: 952))
    guard let frame = context.makeImage(),
          let png = NSBitmapImageRep(cgImage: frame).representation(using: .png, properties: [:]) else { exit(2) }
    let folder = assets.appending(path: name + ".appiconset")
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    if name != "AppIcon" {
        let contents = try Data(contentsOf: assets.appending(path: "AppIcon.appiconset/Contents.json"))
        try contents.write(to: folder.appending(path: "Contents.json"))
    }
    try png.write(to: folder.appending(path: "Rble.png"))
    if name == "AppIcon" { return }
    guard let small = CGContext(data: nil, width: 128, height: 128, bitsPerComponent: 8,
                               bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                               bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { exit(3) }
    let rect = CGRect(x: 0, y: 0, width: 128, height: 128)
    small.addPath(CGPath(roundedRect: rect, cornerWidth: 29, cornerHeight: 29, transform: nil))
    small.clip()
    small.interpolationQuality = .high
    small.draw(frame, in: rect)
    guard let bitmap = small.makeImage(),
          let icon = NSBitmapImageRep(cgImage: bitmap).representation(using: .png, properties: [:]) else { exit(4) }
    try icon.write(to: URL(filePath: "../assets/" + name.lowercased() + ".png"))
}

try icon("AppIcon", top: NSColor(srgbRed: 0.8, green: 0.84, blue: 1, alpha: 1),
         bottom: NSColor(srgbRed: 0.43, green: 0.52, blue: 0.98, alpha: 1))
try icon("Mint", top: NSColor(srgbRed: 0.69, green: 0.98, blue: 0.85, alpha: 1),
         bottom: NSColor(srgbRed: 0.07, green: 0.67, blue: 0.66, alpha: 1))
try icon("Sunset", top: NSColor(srgbRed: 1, green: 0.83, blue: 0.57, alpha: 1),
         bottom: NSColor(srgbRed: 0.93, green: 0.37, blue: 0.49, alpha: 1))
