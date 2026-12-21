# Rble

[中文文档](https://istrih.github.io/rble-docs/) · [English documentation](https://istrih.github.io/rble-docs/en/) · [Docker Compose](https://github.com/isTrih/rble-docker)

自建低延迟团队语音和频道消息。语音中继源于 [Mumble v1.5.939](https://github.com/mumble-voip/mumble/tree/v1.5.939)。开发分支新增独立 Rust 身份服务、共享音频内核、Slint 桌面端、SwiftUI iOS 和 Compose Android 端。生产切换、桌面签名与 TestFlight 分发分别验证。

Self-hosted low-latency voice and channel messaging. This development branch adds Rust identity and audio services to the Linux relay, with native desktop, iOS and Android clients. Building a package does not deploy it.

| 范围 · Component | 源码与说明 · Sources |
|---|---|
| 托管部署 · Managed deployment | [Compose](https://github.com/isTrih/rble-docker/tree/feat/media-storage) · [Identity setup](accounts/README.md) · [OpenAPI 3.1](accounts/openapi.json) |
| 语音转发 · Linux relay | [Server](src/murmur) · [1.5 control](src/Mumble.proto) · [Encrypted media](src/MumbleUDP.proto) |
| 共享 Rust · Rust libraries | [Protocol](crates/rble-protocol) · [Audio and transport](crates/rble-core) · [Session and vault](clients/desktop) |
| 原生端 · Native clients | [Build and test](clients/README.md) · [Windows x64 and macOS](clients/slint) · [iOS](clients/ios) · [Android](clients/android) |

## 开发验证 · Development checks

Use stable Rust, CMake, a C/C++ compiler, pkg-config and Bun. Linux builds of the audio core need ALSA development headers. The release checks use Rust 1.99.1. Run from the repository root with the Git submodules initialized.

```sh
cargo test --workspace --locked
cargo clippy --workspace --locked --all-targets -- -D warnings
bun ops/openapi.ts --check
cargo test --release --locked -p rble-core --test quality -- --ignored --test-threads=1
cargo test --release --locked -p rble-core --test latency duplex:: -- --ignored --test-threads=1
```

Linux 提供语音与社区服务。原生客户端支持 Windows 10 22H2+ x64、macOS 26+ Apple 芯片、Android 10+ arm64-v8a、iOS 18+（0.2.0 构建 28 起）和 watchOS 26+。桌面和 Android 提供[公开预览](https://istrih.github.io/rble-docs/downloads/)，iOS 与 Apple Watch 通过 TestFlight 公开测试，测试不在法国提供。加入测试后仍需社区账号或注册邀请码。Web 管理台可选，暂无 Web 成员端。音频回调、UDP 中继和账号服务互相独立。详见[语音测试](clients/README.md#voice-tests)。

### 上游参考源码 · Upstream source for reference

These paths preserve the upstream implementation for study. Rble excludes them from its build and deployment. The desktop build dependencies are intentionally omitted.

| 参考范围 · Topic | 源码入口 · Source |
| --- | --- |
| 桌面客户端 · Desktop | [src/mumble](src/mumble) · [Connection](src/mumble/ServerHandler.cpp) · [Audio input](src/mumble/AudioInput.cpp) · [Audio output](src/mumble/AudioOutput.cpp) |
| 游戏插件 · Game plugins | [plugins](plugins) · [Plugin manager](src/mumble/PluginManager.cpp) · [Plugin API](docs/dev/plugins/README.md) |
| 叠加层 · Overlay | [UI](src/mumble/Overlay.cpp) · [Windows](overlay) · [Windows x64](overlay_winx64) · [OpenGL](overlay_gl) · [macOS](macx/osax) |

以上目录保留原版实现，便于本地查阅。服务端构建不会编译它们，也不会拉取客户端专用的第三方依赖。

## 独立语音服务 · Standalone relay on Ubuntu 24.04 LTS

```sh
git clone --branch feat/rust-identity-core --recurse-submodules https://github.com/isTrih/rble.git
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
| `bandwidth` | 每用户上限 · Per-user bit/s (16000–558000 for changes). Defaults to 558000. |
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

托管模式通过 `RBLE_AUTH_SOCKET` 指定绝对路径的本机 Unix 套接字。使用部署时的独立共享目录，只允许服务身份访问。语音进程不读写账号 SQLite。旧的 `RBLE_ACCOUNTS_DB` 设置会阻止启动，升级前按[账号说明](accounts/README.md)迁移数据库副本与配置。

Set `RBLE_AUTH_SOCKET` for managed mode. New clients obtain one-time voice tickets over HTTPS. Existing protocol clients can submit account credentials over verified TLS. Guest passwords, SuperUser and certificate fallback are disabled in this mode. Loss of the private authentication service prevents admission and eventually expires active voice leases. Standalone deployments omit both registry variables.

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
