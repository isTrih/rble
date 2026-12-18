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

默认监听 `127.0.0.1:64738` 的 TCP 和 UDP。编辑 `/etc/rble/rble.ini` 后重启。对外开放前设置访客密码、证书和防火墙，先备份 `/var/lib/rble/`。安装脚本保留已有配置，升级后手动重启服务。

The sample binds TCP and UDP on `127.0.0.1:64738`. Edit `/etc/rble/rble.ini`, then restart. Configure a guest password, trusted TLS and network access before exposing the service. Back up `/var/lib/rble/`. The installer preserves existing settings. Restart after upgrades.

### SuperUser

新数据库默认禁用管理员密码登录。先停服，使用标准输入设置管理员密码。访客密码由 `serverpassword` 单独控制。

New databases disable password login for SuperUser until you set it. Stop the service and supply the admin password on stdin. The guest password is a separate `serverpassword` setting.

```sh
sudo systemctl stop rble
systemd-ask-password 'Rble SuperUser' | sudo -u rble /usr/local/bin/rble-server -ini /etc/rble/rble.ini -readsupw
sudo systemctl start rble
```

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
