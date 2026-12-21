import Foundation

/// A short-lived native helper. Media paths always arrive through stdin.
@main struct MediaTool {
    static func main() async {
        let args = CommandLine.arguments
        if args.count == 3 && ["--reopen", "--reopen-call"].contains(args[1]) {
            await Reopen.watch(build: args[2], resumeCall: args[1] == "--reopen-call")
            return
        }
        guard args.count == 1 else { exit(2) }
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
