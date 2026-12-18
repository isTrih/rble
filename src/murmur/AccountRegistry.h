// Rble account and session bridge. See LICENSE.
#pragma once
#include <QtCore/QString>

class Server;
class AccountRegistry {
public:
    static bool enabled();
    static void start(Server *server);
    static int verify(QString &name, const QString &password, qint64 &revision);
};
