// Rble managed-auth transport. See LICENSE.
#pragma once
#include <QtCore/QString>
#include <functional>

class Server;
class ServerUser;

class AccountRegistry {
public:
    static bool enabled();
    static void start(Server *server);
    static void verify(Server *server, ServerUser *user, const QString &password, std::function<void(int)> complete);
    static void entered(Server *server, ServerUser *user);
    static void leave(Server *server, const ServerUser *user);
};
