// Rble account and session bridge. See LICENSE.
#include "AccountRegistry.h"
#include "Server.h"
#include "ServerUser.h"

#include <QtCore/QJsonArray>
#include <QtCore/QJsonDocument>
#include <QtCore/QJsonObject>
#include <QtCore/QSaveFile>
#include <QtCore/QTimer>
#include <QtSql/QSqlDatabase>
#include <QtSql/QSqlQuery>
#include <argon2.h>
#include <openssl/crypto.h>

namespace {
const auto registryName = QStringLiteral("rble-accounts-ro");

QSqlDatabase registry() {
    if (QSqlDatabase::contains(registryName))
        return QSqlDatabase::database(registryName);
    auto db = QSqlDatabase::addDatabase(QStringLiteral("QSQLITE"), registryName);
    db.setConnectOptions(QStringLiteral("QSQLITE_OPEN_READONLY;QSQLITE_BUSY_TIMEOUT=150"));
    db.setDatabaseName(qEnvironmentVariable("RBLE_ACCOUNTS_DB"));
    db.open();
    return db;
}

void refresh(Server *server) {
    auto db = registry();
    QJsonArray sessions;
    QList<ServerUser *> expired;
    for (auto *user : server->qhUsers) {
        if (user->sState != ServerUser::Authenticated || !user->accountRevision)
            continue;
        QSqlQuery row(db);
        row.prepare(QStringLiteral("SELECT revision FROM accounts WHERE id=? AND disabled=0"));
        row.addBindValue(user->iId);
        if (!db.isOpen() || !row.exec() || !row.next() || row.value(0).toLongLong() != user->accountRevision) {
            expired.append(user);
            continue;
        }
        QJsonObject entry;
        entry.insert(QStringLiteral("id"), user->iId);
        entry.insert(QStringLiteral("session"), static_cast<int>(user->uiSession));
        sessions.append(entry);
    }
    for (auto *user : expired) {
        MumbleProto::UserRemove notice;
        notice.set_session(user->uiSession);
        notice.set_reason("Session revoked");
        server->sendAll(notice);
        user->rejectConnection();
    }
    // Only virtual server 1 publishes a roster. No addresses or account secrets.
    if (server->iServerNum == 1 && qEnvironmentVariableIsSet("RBLE_PRESENCE_FILE")) {
        QSaveFile out(qEnvironmentVariable("RBLE_PRESENCE_FILE"));
        if (out.open(QIODevice::WriteOnly)) {
            out.write(QJsonDocument(sessions).toJson(QJsonDocument::Compact));
            out.commit();
        }
    }
}
} // namespace

bool AccountRegistry::enabled() {
    return qEnvironmentVariableIsSet("RBLE_ACCOUNTS_DB");
}

void AccountRegistry::start(Server *server) {
    if (!enabled())
        return;
    auto db = registry();
    QSqlQuery probe(db);
    if (!db.isOpen() || !probe.exec(QStringLiteral(
            "SELECT id,username,login,salt,digest,revision,disabled FROM accounts LIMIT 0")))
        qFatal("Rble account registry unavailable. Refusing to start in guest mode.");
    auto *timer = new QTimer(server);
    QObject::connect(timer, &QTimer::timeout, server, [server]() { refresh(server); });
    timer->start(2500);
    qWarning("Rble invite-only account authentication enabled");
}

int AccountRegistry::verify(QString &name, const QString &password, qint64 &revision) {
    // Match the account service's one supported Argon2id profile. Untrusted
    // records cannot supply cost parameters or circumvent the work limit.
    if (name.size() < 3 || name.size() > 32 || password.isEmpty() || password.size() > 256)
        return -1;
    static LeakyBucket work(5, 12);
    if (work.ratelimit(1))
        return -3;
    auto db = registry();
    if (!db.isOpen())
        return -3;
    QSqlQuery row(db);
    row.prepare(QStringLiteral("SELECT id,username,salt,digest,revision,disabled FROM accounts WHERE login=?"));
    row.addBindValue(name.toLower());
    if (!row.exec())
        return -3;
    const bool found = row.next();
    const int id = found ? row.value(0).toInt() : -1;
    const QString canonical = found ? row.value(1).toString() : QString();
    const QByteArray salt = found ? row.value(2).toByteArray() : QByteArray(16, 0);
    const QByteArray expected = found ? row.value(3).toByteArray() : QByteArray(32, 0);
    const qint64 current = found ? row.value(4).toLongLong() : 0;
    const bool disabled = !found || row.value(5).toBool();
    row.finish(); // Do not hold a SQLite read lock while hashing.
    if (salt.size() != 16 || expected.size() != 32)
        return -3;
    QByteArray computed(32, 0);
    QByteArray bytes = password.toUtf8();
    const int result = argon2id_hash_raw(2, 19456, 1, bytes.constData(), static_cast<size_t>(bytes.size()),
                                         salt.constData(), 16, computed.data(), 32);
    OPENSSL_cleanse(bytes.data(), static_cast<size_t>(bytes.size()));
    const bool matched = CRYPTO_memcmp(computed.constData(), expected.constData(), 32) == 0;
    OPENSSL_cleanse(computed.data(), 32);
    if (result != ARGON2_OK)
        return -3;
    if (!matched || disabled || current < 1 || id < 1000000000 || id >= 2000000000)
        return -1;
    name = canonical;
    revision = current;
    return id;
}
