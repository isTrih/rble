import ActivityKit
import Foundation

// This is the entire lock-screen payload. No user identifiers, profile
// fields, voice tickets, account location or messages cross this boundary.
nonisolated struct VoiceAttributes: ActivityAttributes {
    struct ContentState: Codable, Hashable, Sendable {
        enum Phase: String, Codable, Sendable { case connected, interrupted, reconnecting }
        let name: String
        let members: Int
        let entered: Date
        let phase: Phase
    }
}
