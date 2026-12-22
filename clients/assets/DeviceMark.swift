import SwiftUI

/// This is the client family of the message or live call. Older records have no mark.
struct DeviceMark: View {
    let platform: String?

    init(_ platform: String?) { self.platform = platform }

    init(version: String) {
        switch version.split(separator: "-", maxSplits: 1).first {
        case "win": platform = "windows"
        case "mac": platform = "macos"
        case "watch": platform = "watchos"
        case "ios": platform = "ios"
        case "android": platform = "android"
        default: platform = nil
        }
    }

    private var name: String? {
        switch platform {
        case "windows": "Windows"
        case "macos": "Mac"
        case "android": "Android"
        case "ios": "iOS"
        case "watchos": "Apple Watch"
        default: nil
        }
    }

    var body: some View {
        if let platform, let name {
            Image("device-\(platform)").renderingMode(.template).resizable().scaledToFit()
                .frame(width: 15, height: 15)
                .foregroundStyle(.secondary)
                .accessibilityLabel(Text(verbatim: name))
        }
    }
}
