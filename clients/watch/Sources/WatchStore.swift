import AVFAudio
import Foundation
import CoreGraphics
import Observation

@Observable @MainActor
final class WatchStore {
    let call = WatchCall()
    private(set) var profile: WatchProfile?
    private(set) var directory: Community?
    private(set) var loading = false
    var host = WatchAPI.defaultHost
    var notice: String?
    var handoff: Room?
    @ObservationIgnored private var restoring = true
    @ObservationIgnored private var session: AccountSession?
    @ObservationIgnored private var api: WatchAPI?
    @ObservationIgnored private(set) var lobby = WatchLobby()
    @ObservationIgnored private var images = WatchImages()
    @ObservationIgnored private var renewal: Task<Void, Never>?
    @ObservationIgnored private var generation = UUID()
    @ObservationIgnored private var refreshing = false

    func restore() async {
        guard restoring, !loading else { return }
        loading = true
        defer { loading = false }
        do {
            guard let saved = try Credential.load() else { restoring = false; return }
            host = saved.host
            guard saved.deadline > Int64(Date().timeIntervalSince1970) else { throw WatchFailure.expired }
            let client = try WatchAPI(host)
            let session = try await client.authenticate(device: saved.device, renewal: saved.renewal)
            try accept(client, session)
        } catch { report(error) }
    }

    func login(_ username: String, _ password: String, _ invite: String) async {
        guard !loading, profile == nil else { return }
        loading = true
        defer { loading = false }
        do {
            let client = try WatchAPI(host)
            let session = try await client.authenticate(device: UUID().uuidString, login: (
                username.trimmingCharacters(in: .whitespacesAndNewlines), password,
                invite.trimmingCharacters(in: .whitespacesAndNewlines)))
            try accept(client, session)
        } catch { report(error) }
    }

    private func accept(_ client: WatchAPI, _ session: AccountSession) throws {
        let grant = Credential(host: client.host, device: session.deviceId, renewal: session.resumeToken, deadline: session.resumeUntil)
        do { try grant.save() }
        catch {
            Task { try? await client.logout(session.token) }
            throw WatchFailure.storage
        }
        restoring = false
        if profile?.id != session.user.id || api?.host != client.host {
            images = WatchImages()
            lobby = WatchLobby()
        }
        self.profile = session.user
        self.session = session
        api = client
        host = client.host
        self.notice = nil
        scheduleRenewal()
    }

    private func scheduleRenewal(retry: Bool = false) {
        guard let session, let api else { return }
        let current = generation
        let remaining = session.expiresAt - Int64(Date().timeIntervalSince1970)
        let delay = retry ? 20 : max(15, remaining - 120)
        renewal?.cancel()
        renewal = Task { [weak self] in
            do {
                try await Task.sleep(for: .seconds(delay))
                let active = Int64(Date().timeIntervalSince1970) < session.expiresAt ? session.token : nil
                let renewed = try await api.authenticate(device: session.deviceId, renewal: session.resumeToken, active: active)
                guard let self, self.generation == current else {
                    try? await api.logout(renewed.token)
                    return
                }
                try self.accept(api, renewed)
            } catch is CancellationError { }
            catch {
                guard let self, self.generation == current else { return }
                if (error as? WatchFailure) == .expired || (error as? WatchFailure) == .storage {
                    self.report(error)
                } else { self.scheduleRenewal(retry: true) }
            }
        }
    }

    func logout() {
        let previous = session
        let server = api
        forget()
        if let previous, let server {
            Task {
                do { try await server.logout(previous.token) }
                catch {
                    if profile == nil { notice = "手表已退出。服务器暂时不可达，可在其他设备的登录管理里撤销本次会话。" }
                }
            }
        }
    }

    private func forget() {
        generation = UUID()
        call.leave()
        renewal?.cancel()
        renewal = nil
        handoff = nil
        profile = nil
        lobby = WatchLobby()
        images = WatchImages()
        session = nil
        api = nil
        directory = nil
        restoring = false
        do { try Credential.clear() } catch { notice = WatchFailure.storage.localizedDescription }
    }

    func report(_ error: Error) {
        guard !(error is CancellationError), (error as? URLError)?.code != .cancelled else { return }
        let reason = error as? WatchFailure ?? .network
        if reason == .expired || reason == .storage { forget() }
        notice = reason.localizedDescription
    }

    func refresh(quiet: Bool) async {
        guard let api, let session, !refreshing else { return }
        let current = generation
        refreshing = true
        defer { refreshing = false }
        do {
            let result = try await api.directory(session.token)
            guard current == generation, !Task.isCancelled else { return }
            directory = result
        } catch {
            if current == generation && (!quiet || (error as? WatchFailure) == .expired) { report(error) }
        }
    }

    func preview(_ key: WatchPreview) async -> CGImage? {
        guard let api, let session else { return nil }
        let current = generation
        let image = await images.image(key, api: api, token: session.token, cachedOnly: loading || call.room != nil)
        return current == generation && !Task.isCancelled ? image : nil
    }

    private(set) var changingStatus = false

    func toggleAway() async {
        guard !changingStatus, let api, let session, let me = profile else { return }
        changingStatus = true
        let current = generation
        defer { changingStatus = false }
        do {
            let next = try await api.changeStatus(session.token, away: me.away != true)
            if current == generation, next.id == me.id { profile = next }
        } catch { if current == generation { report(error) } }
    }

    func card(_ member: Int64) async -> WatchCard? {
        guard let api, let session, member > 0 else { return nil }
        let current = generation
        do {
            let result = try await api.card(session.token, member: member)
            return current == generation && !Task.isCancelled ? result : nil
        } catch {
            if current == generation { report(error) }
            return nil
        }
    }

    func direct(_ member: Int64) async -> Room? {
        guard let api, let session, member > 0, member != profile?.id else { return nil }
        if let pair = directory?.direct?.first(where: { $0.preview.peerId == member && $0.preview.canBrowse }) {
            return pair.room
        }
        let current = generation
        do {
            let pair = try await api.direct(session.token, member: member)
            guard generation == current, !Task.isCancelled, let latest = directory else { return nil }
            let previous = (latest.direct ?? []).filter { $0.room.instance != pair.room.instance }
            directory = Community(channels: latest.channels, previews: latest.previews, direct: previous + [pair], layout: latest.layout)
            return pair.room
        } catch {
            if generation == current { report(error) }
            return nil
        }
    }

    private func permits(_ member: RoomPreview.Member, in room: Room) -> Bool {
        member.id > 0 && member.id != profile?.id && member.managedMute != nil &&
        directory?.preview(room)?.members.contains { $0.id == member.id && $0.managedMute == member.managedMute } == true
    }

    func destinations(_ member: RoomPreview.Member, room: Room) async -> WatchDestinations? {
        guard let session, let api, permits(member, in: room) else { return nil }
        let current = generation
        do {
            let result = try await api.destinations(session.token, member: member.id)
            guard current == generation, !Task.isCancelled, permits(member, in: room),
                  result.source == room.instance, !result.visit.isEmpty else { return nil }
            return result
        } catch {
            if current == generation { report(error) }
            return nil
        }
    }

    func moderate(_ member: RoomPreview.Member, room: Room, list: WatchDestinations?, target: String?) async {
        guard let session, let api, let muted = member.managedMute, permits(member, in: room) else { return }
        if let target {
            guard let list, !target.isEmpty, target != room.instance, list.source == room.instance,
                  list.destinations.contains(where: { $0.instance == target }) else { return }
        }
        let current = generation
        do {
            try await api.moderate(session.token, member: member.id, muted: target == nil ? !muted : nil,
                                   visit: list?.visit ?? "", target: target ?? "")
        } catch { if generation == current { report(error) } }
        if generation == current { await refresh(quiet: true) }
    }

    func history(_ room: Room, topic: Int64?) async throws -> History {
        guard let api, let session else { throw CancellationError() }
        let current = generation
        let result = try await api.history(session.token, room: room, topic: topic)
        guard generation == current, !Task.isCancelled else { throw CancellationError() }
        return result
    }

    func read(_ room: Room, topic: Int64?, through id: Int64) async -> Bool {
        guard let api, let session else { return false }
        do {
            try await api.read(session.token, room: room, topic: topic, through: id)
            return true
        } catch { return false }
    }

    func send(_ room: Room, topic: Int64?, text: String, nonce: String, reply: Int64? = nil) async throws {
        guard let api, let session else { throw CancellationError() }
        let current = generation
        _ = try await api.send(session.token, room: room, topic: topic, text: text, nonce: nonce, reply: reply)
        guard current == generation else { throw CancellationError() }
    }

    func join(_ room: Room, takeover: Bool = false) async {
        guard !loading, let api, let session, call.room == nil, room.isVoice else { return }
        let current = generation
        loading = true
        images.pause()
        defer { loading = false }
        do {
            let microphone = await AVAudioApplication.requestRecordPermission()
            guard current == generation, !Task.isCancelled else { return }
            let ticket = try await api.voiceTicket(session.token, room: room, takeover: takeover)
            guard current == generation, !Task.isCancelled else { return }
            try await call.start(room: room, host: api.host, user: session.user.username, ticket: ticket,
                                 microphone: microphone) { [weak self] in
                guard let self, self.generation == current, let session = self.session else { throw CancellationError() }
                return try await api.voiceTicket(session.token, room: room, takeover: false)
            }
        } catch WatchFailure.handoff {
            if current == generation { handoff = room }
        } catch {
            if current == generation { report(error) }
        }
    }
}
