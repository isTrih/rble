// Rble managed-auth transport. Account policy and secrets stay in the Rust service.
#include "AccountRegistry.h"
#include "ACL.h"
#include "Channel.h"
#include "Server.h"
#include "ServerUser.h"

#include <cmath>
#include <QtCore/QFileInfo>
#include <QtCore/QJsonArray>
#include <QtCore/QJsonDocument>
#include <QtCore/QJsonObject>
#include <QtCore/QPointer>
#include <QtCore/QTimer>
#include <QtCore/QUuid>
#include <QtNetwork/QLocalSocket>

namespace {
QString endpoint() {
    return qEnvironmentVariable("RBLE_AUTH_SOCKET");
}

// One bounded request per socket. Always deliver on the Qt event loop. A late
// response can never be associated with another connection reusing a session ID.
void request(Server *server, QJsonObject data, int timeout, std::function<void(QJsonObject)> callback) {
    data.insert(QStringLiteral("server"), server->iServerNum);
    auto *socket = new QLocalSocket(server);
    socket->setReadBufferSize(32769);
    auto finish = [socket, callback](QJsonObject reply) {
        if (socket->property("finished").toBool())
            return;
        socket->setProperty("finished", true);
        socket->deleteLater();
        callback(reply);
    };
    QObject::connect(socket, &QLocalSocket::readyRead, socket, [socket, finish]() {
        if (socket->bytesAvailable() > 32768)
            return finish({});
        if (socket->canReadLine())
            finish(QJsonDocument::fromJson(socket->readLine()).object());
    });
    QObject::connect(socket, &QLocalSocket::errorOccurred, socket,
                     [finish](QLocalSocket::LocalSocketError) { finish({}); });
    QObject::connect(socket, &QLocalSocket::disconnected, socket, [finish]() { finish({}); });
    QTimer::singleShot(timeout, socket, [finish]() { finish({}); });
    QObject::connect(socket, &QLocalSocket::connected, socket, [socket, data]() {
        socket->write(QJsonDocument(data).toJson(QJsonDocument::Compact) + '\n');
    });
    socket->connectToServer(endpoint());
}

// An offline reader has no native user object against which to evaluate
// groups or access tokens. A possible denial requires live native admission.
bool guarded(const Channel *channel) {
    for (const Channel *p = channel; p; p = p->cParent) {
        for (const auto *acl : p->qlACL) {
            if ((acl->bApplyHere || (p != channel && acl->bApplySubs)) && (acl->pDeny & ChanACL::Traverse))
                return true;
            if ((p == channel ? acl->bApplyHere : acl->bApplySubs)
                && (acl->pDeny & (ChanACL::Enter | ChanACL::TextMessage)))
                return true;
        }
    }
    return false;
}

QJsonObject describe(const Channel *channel) {
    return {{QStringLiteral("id"), static_cast<qint64>(channel->iId)},
            {QStringLiteral("instance"), channel->property("rbleInstance").toString()},
            {QStringLiteral("native_guard"), guarded(channel)},
            {QStringLiteral("name"), channel->qsName.left(128)}};
}

void catalog(Server *server, QJsonArray channels, bool removed = false) {
    request(server, {{QStringLiteral("op"), QStringLiteral("catalog")},
                     {QStringLiteral("channels"), channels},
                     {QStringLiteral("removed"), removed}}, 1200, [](const QJsonObject &) {});
}

// On the control loop only. The identity service checked actor, membership
// and destination. Native admission and the live user's preferences stay here.
void moveMember(Server *server, ServerUser *user, const QJsonObject &move) {
    const QString source = move.value(QStringLiteral("source")).toString();
    const QString target = move.value(QStringLiteral("instance")).toString();
    if (source.size() != 32 || target.size() != 32 || source == target || !user->cChannel
        || user->cChannel->property("rbleInstance").toString() != source)
        return;
    for (auto *channel : server->qhChannels) {
        if (channel->property("rbleInstance").toString() != target)
            continue;
        if (!server->hasPermission(user, channel, ChanACL::Enter) || server->isChannelFull(channel, user))
            return;
        MumbleProto::UserState state;
        state.set_session(user->uiSession);
        state.set_channel_id(channel->iId);
        // userEnterChannel sends a fresh roster immediately. Do not set any
        // self-mute, self-deafen or microphone fields in this state update.
        server->userEnterChannel(user, channel, state);
        server->sendAll(state);
        emit server->userStateChanged(user);
        return;
    }
}

void refresh(Server *server, const QHash<QString, unsigned int> &batch) {
    QJsonArray keys;
    QHash<QString, quint64> revisions;
    for (auto it = batch.cbegin(); it != batch.cend(); ++it) {
        auto *user = server->qhUsers.value(it.value());
        if (!user || !user->cChannel || user->accountConnection != it.key())
            continue;
        auto *channel = user->cChannel;
        // Only the voice server can attest to a completed move and the
        // native ACL. A delayed earlier heartbeat must never undo a move.
        QJsonObject entry;
        entry.insert(QStringLiteral("connection"), it.key());
        entry.insert(QStringLiteral("sequence"), static_cast<qint64>(++user->accountRosterVersion));
        revisions.insert(it.key(), user->accountRosterVersion);
        entry.insert(QStringLiteral("channel"), static_cast<qint64>(channel->iId));
        entry.insert(QStringLiteral("instance"), channel->property("rbleInstance").toString());
        entry.insert(QStringLiteral("text"), server->hasPermission(user, channel, ChanACL::TextMessage));
        // The client reports RTT in standard Mumble Ping messages. Never
        // include an address, device identifier or cumulative packet count.
        if (user->accountPing.isValid() && user->accountPing.elapsed() < 12000) {
            const bool udp = user->uiUDPPackets > 0;
            const float rtt = udp ? user->dUDPPingAvg : user->dTCPPingAvg;
            if ((udp || user->uiTCPPackets > 0) && std::isfinite(rtt) && rtt >= 0 && rtt <= 10000) {
                QJsonObject quality;
                quality.insert(QStringLiteral("transport"), udp ? QStringLiteral("udp") : QStringLiteral("tls"));
                quality.insert(QStringLiteral("rtt_ms"), qRound(rtt));
                if (udp && user->accountLossPermille >= 0) {
                    quality.insert(QStringLiteral("loss_per_mille"), user->accountLossPermille);
                    quality.insert(QStringLiteral("late_per_mille"), user->accountLatePermille);
                }
                entry.insert(QStringLiteral("quality"), quality);
            }
        }
        keys.append(entry);
    }
    QJsonObject query;
    query.insert(QStringLiteral("op"), QStringLiteral("refresh"));
    query.insert(QStringLiteral("connections"), keys);
    request(server, query, 1200, [server, batch, revisions](const QJsonObject &reply) {
        const bool valid = reply.value(QStringLiteral("ok")).toBool() && reply.value(QStringLiteral("live")).isArray();
        const auto job = reply.value(QStringLiteral("job")).toObject();
        if (valid && !job.isEmpty()) {
            const QString instance = job.value(QStringLiteral("instance")).toString();
            const int channel = server->applyChannelJob(job.value(QStringLiteral("action")).toString(),
                                                        instance, job.value(QStringLiteral("name")).toString());
            QJsonObject ack{{QStringLiteral("op"), QStringLiteral("channel_result")},
                            {QStringLiteral("id"), job.value(QStringLiteral("id"))},
                            {QStringLiteral("instance"), instance},
                            {QStringLiteral("success"), channel >= 0}};
            if (channel > 0)
                ack.insert(QStringLiteral("channel"), channel);
            request(server, ack, 1200, [](const QJsonObject &) {});
        }
        QSet<QString> live;
        const auto values = reply.value(QStringLiteral("live")).toArray();
        for (const auto &v : values)
            live.insert(v.toString());
        QSet<QString> muted;
        const auto moves = reply.value(QStringLiteral("moves")).toObject();
        const auto restrictions = reply.value(QStringLiteral("muted"));
        for (const auto &v : restrictions.toArray())
            muted.insert(v.toString());
        for (auto it = batch.cbegin(); it != batch.cend(); ++it) {
            ServerUser *user = server->qhUsers.value(it.value());
            if (!user || user->sState != ServerUser::Authenticated || user->accountConnection != it.key())
                continue;
            if (valid && live.contains(it.key())) {
                user->accountLease.restart();
                const bool blocked = muted.contains(it.key());
                if (restrictions.isArray() && user->accountRosterVersion == revisions.value(it.key())
                    && user->accountVoiceMuted != blocked) {
                    MumbleProto::UserState state;
                    state.set_session(user->uiSession);
                    {
                        QWriteLocker lock(&server->qrwlVoiceThread);
                        user->accountVoiceMuted = blocked;
                        state.set_mute(blocked || user->bMute || user->bDeaf);
                    }
                    server->sendAll(state);
                }
                if (moves.contains(it.key()) && user->accountRosterVersion == revisions.value(it.key()))
                    moveMember(server, user, moves.value(it.key()).toObject());
                continue;
            }
            // An explicit revocation applies on the first reply. A transient
            // outage gets a short bounded grace period, never guest access.
            if (!valid && user->accountLease.elapsed() < 7500)
                continue;
            MumbleProto::UserRemove notice;
            notice.set_session(user->uiSession);
            notice.set_reason("Session revoked");
            server->sendMessage(user, notice);
            user->forceFlush();
            user->rejectConnection();
        }
    });
}
} // namespace

bool AccountRegistry::enabled() {
    // Stale deployments must fail closed when upgrading the old SQLite bridge.
    return qEnvironmentVariableIsSet("RBLE_AUTH_SOCKET") || qEnvironmentVariableIsSet("RBLE_ACCOUNTS_DB");
}

void AccountRegistry::start(Server *server) {
    if (!enabled())
        return;
    if (qEnvironmentVariableIsSet("RBLE_ACCOUNTS_DB") || !QFileInfo(endpoint()).isAbsolute())
        qFatal("Configure RBLE_AUTH_SOCKET instead of RBLE_ACCOUNTS_DB. Refusing guest fallback.");
    QLocalSocket probe;
    probe.connectToServer(endpoint());
    if (!probe.waitForConnected(1200))
        qFatal("Rble identity service unavailable. Refusing guest fallback.");
    probe.disconnectFromServer();
    // Recompute descendants too when ACL inheritance or parentage changes.
    // Periodic repair handles lost catalog requests without touching audio.
    const auto report = [server]() {
        QJsonArray batch;
        for (const auto *channel : server->qhChannels) {
            batch.append(describe(channel));
            if (batch.size() == 32) {
                catalog(server, batch);
                batch = {};
            }
        }
        if (!batch.isEmpty())
            catalog(server, batch);
    };
    QTimer::singleShot(0, server, report);
    auto *repair = new QTimer(server);
    QObject::connect(repair, &QTimer::timeout, server, report);
    repair->start(30000);
    const auto update = [server](const Channel *channel) { catalog(server, {describe(channel)}); };
    QObject::connect(server, &Server::channelCreated, server, update);
    QObject::connect(server, &Server::channelStateChanged, server, report);
    QObject::connect(server, &Server::channelRemoved, server, [server](const Channel *channel) {
        catalog(server, {describe(channel)}, true);
    });
    auto *timer = new QTimer(server);
    QObject::connect(timer, &QTimer::timeout, server, [server, idleTicks = 0]() mutable {
        QHash<QString, unsigned int> batch;
        for (auto *user : server->qhUsers) {
            if (user->sState != ServerUser::Authenticated || user->accountConnection.isEmpty())
                continue;
            batch.insert(user->accountConnection, user->uiSession);
            // Worst-case JSON with quality stays below the 32 KiB bridge limit.
            if (batch.size() == 96) {
                refresh(server, batch);
                batch.clear();
            }
        }
        if (!batch.isEmpty() || ++idleTicks >= 4) {
            refresh(server, batch);
            idleTicks = 0;
        }
    });
    timer->start(1500);
    qWarning("Rble managed account authentication enabled");
}

void AccountRegistry::verify(Server *server, ServerUser *user, const QString &password, std::function<void(int)> complete) {
    static LeakyBucket work(5, 12);
    if (user->qsName.size() > 32 || password.isEmpty() || password.size() > 256)
        return complete(-1);
    if (work.ratelimit(1))
        return complete(-3);
    const auto connection = QUuid::createUuid().toString(QUuid::Id128);
    user->accountConnection = connection;
    QJsonObject query;
    query.insert(QStringLiteral("op"), QStringLiteral("authenticate"));
    query.insert(QStringLiteral("connection"), connection);
    query.insert(QStringLiteral("username"), user->qsName);
    query.insert(QStringLiteral("ip"), user->peerAddress().toString());
    query.insert(QStringLiteral("password"), password);
    QPointer<ServerUser> guard(user);
    request(server, query, 4000, [server, guard, connection, complete](const QJsonObject &reply) {
        if (!guard || guard->sState != ServerUser::Authenticating || guard->accountConnection != connection
            || server->qhUsers.value(guard->uiSession) != guard.data())
            return;
        if (!reply.value(QStringLiteral("ok")).toBool())
            return complete(reply.isEmpty() || reply.value(QStringLiteral("retry")).toBool() ? -3 : -1);
        const int id = reply.value(QStringLiteral("id")).toInt(-1);
        const QString name = reply.value(QStringLiteral("username")).toString();
        if (id < 1000000000 || id >= 2000000000 || name.isEmpty() || name.compare(guard->qsName, Qt::CaseInsensitive) != 0)
            return complete(-1);
        guard->qsName = name;
        guard->accountCanViewIp = reply.value(QStringLiteral("view_ip")).toBool();
        guard->accountDefaultChannel = reply.value(QStringLiteral("default_channel")).toString();
        guard->accountStrictChannel = reply.value(QStringLiteral("strict_channel")).toBool();
        guard->accountVoiceMuted = reply.value(QStringLiteral("voice_muted")).toBool();
        guard->accountLease.start();
        complete(id);
    });
}

void AccountRegistry::entered(Server *server, ServerUser *user) {
    if (user->sState == ServerUser::Authenticated && !user->accountConnection.isEmpty())
        refresh(server, {{ user->accountConnection, user->uiSession }});
}

void AccountRegistry::leave(Server *server, const ServerUser *user) {
    if (user->accountConnection.isEmpty())
        return;
    QJsonObject query;
    query.insert(QStringLiteral("op"), QStringLiteral("leave"));
    query.insert(QStringLiteral("connection"), user->accountConnection);
    request(server, query, 1200, [](const QJsonObject &) {});
}
