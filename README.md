# Rble

[中文文档](https://istrih.github.io/rble-docs/) · [English documentation](https://istrih.github.io/rble-docs/en/) · [Docker Compose](https://github.com/isTrih/rble-docker)

**Linux 语音服务端**。源自 [Mumble v1.5.939](https://github.com/mumble-voip/mumble/tree/v1.5.939)，独立维护。只构建和部署服务端。PC 和手机应用独立开发，原桌面客户端、游戏插件和叠加层仅供参考。

**Linux voice server** independently maintained from [Mumble v1.5.939](https://github.com/mumble-voip/mumble/tree/v1.5.939). This branch targets the server only. Desktop and mobile applications are separate projects. No client or client SDK ships here.

### 上游参考源码 · Upstream source for reference

These paths preserve the upstream implementation for study. Rble excludes them from its build and deployment. The desktop build dependencies are intentionally omitted.

| 参考范围 · Topic | 源码入口 · Source |
| --- | --- |
| 桌面客户端 · Desktop | [src/mumble](src/mumble) · [Connection](src/mumble/ServerHandler.cpp) · [Audio input](src/mumble/AudioInput.cpp) · [Audio output](src/mumble/AudioOutput.cpp) |
| 游戏插件 · Game plugins | [plugins](plugins) · [Plugin manager](src/mumble/PluginManager.cpp) · [Plugin API](docs/dev/plugins/README.md) |
| 叠加层 · Overlay | [UI](src/mumble/Overlay.cpp) · [Windows](overlay) · [Windows x64](overlay_winx64) · [OpenGL](overlay_gl) · [macOS](macx/osax) |

以上目录保留原版实现，便于本地查阅。服务端构建不会编译它们，也不会拉取客户端专用的第三方依赖。

## Ubuntu 24.04 LTS

```sh
git clone --recurse-submodules https://github.com/isTrih/rble.git
cd rble
sudo apt-get update
sudo apt-get install -y --no-install-recommends $(cat ops/build-packages.txt)
bash ops/build.sh
sudo bash ops/install.sh
sudo systemctl enable --now rble
sudo systemctl status rble --no-pager
```

默认监听 `127.0.0.1:64738` 的 TCP 和 UDP。对外开放前设置访客密码、证书和防火墙，先备份 `/var/lib/rble/`。安装脚本保留已有配置，升级后手动重启服务。

The sample binds TCP and UDP on `127.0.0.1:64738`. Configure a guest password, trusted TLS and network access before exposing the service. Back up `/var/lib/rble/`. The installer preserves existing settings. Restart after upgrades.

### 热更新 · Live reload

编辑 `/etc/rble/rble.ini` 后运行 `sudo systemctl reload rble`。检查日志是否出现 `Rble live settings applied`。已连接的语音会话保持在线。仅以下非空设置可热更新，省略的键保留原值，校验失败会拒绝整批更新。文件中的错误需要手动修正。

Edit `/etc/rble/rble.ini` and run `sudo systemctl reload rble` (SIGHUP). Check the journal for `Rble live settings applied`. Existing sessions stay connected. Omitted keys retain their values. An invalid batch is rejected in memory. Correct the file before restarting.

| INI | 语义 · Scope |
| --- | --- |
| `registerName` | 根频道名称 · Root channel name (1–512) |
| `welcometext` | 新登录欢迎语 · New logins (1–8192) |
| `serverpassword` | 新访客密码 · New guests (1–512) |
| `timeout` | 空闲超时秒数 · Inactivity timeout (5–3600 seconds) |
| `textmessagelength` | 文本消息长度 · Text length (1–65535) |

已配置的外部证书换新后使用 `SIGUSR1`。端口、数据库及二进制文件更新需要重启。Use `SIGUSR1` to refresh an already configured external certificate. Port, database and binary changes need a restart. Virtual server overrides take precedence.

### SuperUser

新数据库默认禁用管理员密码登录。先停服，使用标准输入设置管理员密码。访客密码由 `serverpassword` 单独控制。

New databases disable password login for SuperUser until you set it. Stop the service and supply the admin password on stdin. The guest password is a separate `serverpassword` setting.

```sh
sudo systemctl stop rble
systemd-ask-password 'Rble SuperUser' | sudo -u rble /usr/local/bin/rble-server -ini /etc/rble/rble.ini -readsupw
sudo systemctl start rble
```

## 账号模式 · Managed accounts

将 `RBLE_ACCOUNTS_DB` 设为账号服务创建的 SQLite 文件的绝对路径，进程会以只读方式打开账号库。无效路径会阻止启动。该模式下普通用户必须使用已注册的账号密码，访客密码和客户端证书不能代替账号认证。省略该变量时保留原生登录模式。可选的 `RBLE_PRESENCE_FILE` 只发布在线账号 ID 和会话号。

Set `RBLE_ACCOUNTS_DB` to the absolute SQLite file produced by the account service. The voice process opens it read-only and refuses to start if it is unavailable. Regular logins require registered credentials, with no guest or certificate fallback. Omit the variable for standalone mode. The optional `RBLE_PRESENCE_FILE` publishes only online account IDs and session numbers.

## Protocol · 协议

The wire contract stays compatible with 1.5. See [control](src/Mumble.proto), [media](src/MumbleUDP.proto) and [message IDs](src/MumbleProtocol.h). Ice RPC and mDNS are off in the standard build. The upstream CMake target name remains `mumble-server`. The executable is `build/rble-server`.

服务保留 1.5 线协议及其原始字段名称。默认关闭 Ice RPC 和 mDNS。构建产物为 `build/rble-server`。

### Integration check · 本机联调测试

After building, run this as your regular user. The test uses a temporary database and a random loopback port. It checks login, a two-session Opus relay over TLS, UDP status and recovery across restarts. 构建后用普通账号运行。测试使用独立临时数据库和本机随机端口，不访问生产数据。

```sh
sudo apt-get install -y python3-protobuf
/usr/bin/python3 ops/smoke.py
```

## Attribution · 来源

Fork point [dfbac8d](https://github.com/mumble-voip/mumble/commit/dfbac8d3d9c967003e74b4ffc5610f7d45e8f666). The upstream copyright, [BSD terms](LICENSE) and third-party notices apply. Rble is an independent fork, unaffiliated with the Mumble project.
