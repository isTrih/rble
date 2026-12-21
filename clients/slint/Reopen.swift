import AppKit
import Security

/// Runs in the signed user process, never as an installer script. A cancelled
/// package, a different publisher, or an unrelated launch cannot resume audio.
@MainActor
enum Reopen {
    // Bundle caches the original Info.plist when the installation replaces
    // the application in place. Always read the file on disk instead.
    static func identity(_ app: URL) -> (version: String, build: UInt32)? {
        guard let data = try? Data(contentsOf: app.appending(path: "Contents/Info.plist")),
              let info = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
              info["CFBundleIdentifier"] as? String == "top.trih.rble",
              let version = info["CFBundleShortVersionString"] as? String,
              let number = info["CFBundleVersion"] as? String,
              let build = UInt32(number) else { return nil }
        return (version, build)
    }

    static func installed(_ app: URL, requirement: SecRequirement) -> Bool {
        var code: SecStaticCode?
        let flags = SecCSFlags(rawValue: kSecCSStrictValidate | kSecCSCheckNestedCode)
        guard SecStaticCodeCreateWithPath(app as CFURL, [], &code) == errSecSuccess, let code,
              SecStaticCodeCheckValidity(code, flags, requirement) == errSecSuccess else { return false }
        return true
    }

    static func receiptMatches(_ version: String) -> Bool {
        let query = Process(), pipe = Pipe()
        query.executableURL = URL(filePath: "/usr/sbin/pkgutil")
        query.arguments = ["--pkg-info-plist", "top.trih.rble.pkg"]
        query.standardOutput = pipe
        query.standardError = FileHandle.nullDevice
        do {
            try query.run()
            let data = pipe.fileHandleForReading.readDataToEndOfFile()
            query.waitUntilExit()
            let receipt = try PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any]
            return query.terminationStatus == 0 && receipt?["pkg-version"] as? String == version
        } catch { return false }
    }

    static func watch(build: String, resumeCall: Bool) async {
        let old = URL(filePath: CommandLine.arguments[0]).resolvingSymlinksInPath()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let app = URL(filePath: "/Applications/Rble.app", directoryHint: .isDirectory)
        var previous: SecStaticCode?
        var requirement: SecRequirement?
        guard let target = UInt32(build), String(target) == build,
              old.pathExtension == "app", let current = identity(old), current.build < target,
              SecStaticCodeCreateWithPath(old as CFURL, [], &previous) == errSecSuccess, let previous,
              SecCodeCopyDesignatedRequirement(previous, [], &requirement) == errSecSuccess,
              let requirement else { return }

        // Acknowledge that the handoff is ready before the client exits.
        do { try FileHandle.standardOutput.write(contentsOf: Data([1])) } catch { return }

        // Installer writes the app first and the receipt last. Wait for both.
        let clock = ContinuousClock()
        let start = clock.now
        while clock.now - start < .seconds(900) {
            guard (try? await Task.sleep(for: .seconds(1))) != nil else { return }
            if let next = identity(app), next.build == target,
               receiptMatches(next.version + "." + build), installed(app, requirement: requirement) {
                guard NSRunningApplication.runningApplications(withBundleIdentifier: "top.trih.rble")
                    .allSatisfy({ $0.processIdentifier == ProcessInfo.processInfo.processIdentifier }) else { return }
                let config = NSWorkspace.OpenConfiguration()
                config.arguments = resumeCall ? ["--after-update-call"] : []
                _ = try? await NSWorkspace.shared.openApplication(at: app, configuration: config)
                return
            }
            if clock.now - start > .seconds(15)
                && NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.installer").isEmpty {
                return
            }
        }
    }
}
