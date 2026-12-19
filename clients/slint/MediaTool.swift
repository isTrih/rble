import Foundation

/// Invoked only for a locally picked movie. The parent supplies a private
/// working directory and sends the path through a pipe, never argv.
@main struct MediaTool {
    static func main() async {
        do {
            let data = FileHandle.standardInput.readData(ofLength: 8192)
            guard data.count < 8192, let path = String(data: data, encoding: .utf8),
                  path.hasPrefix("/") else { exit(2) }
            let folder = URL(fileURLWithPath: FileManager.default.currentDirectoryPath, isDirectory: true)
            let input = URL(fileURLWithPath: path)
            let info = try await ClipEncoder.prepare(input, in: folder)
            print("\(info.width) \(info.height) \(info.duration)")
        } catch {
            exit(1)
        }
    }
}
