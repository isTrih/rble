# Rble accounts

独立 Rust 身份服务。账号库只由此进程写入。语音通过同机受限 Unix 套接字认证，媒体不经过 HTTP、WebSocket 或数据库。Linux 和 macOS 可直接运行。生产目标为 Linux。

[API contract](openapi.json) · [Managed containers](https://github.com/isTrih/rble-docker/tree/feat/identity-compose) · [中文指南](https://github.com/isTrih/rble-docs/blob/feat/bilingual-rble/guides/zh/managed.md) · [English](https://github.com/isTrih/rble-docs/blob/feat/bilingual-rble/guides/en/managed.md)

## 本地独立启动

在 `rble` 根目录用稳定 Rust 和 C/C++ 工具链构建。下面创建一次性的回环开发实例，临时目录必须位于仓库外。`RBLE_LOCAL_HTTP=1` 只可用于明确绑定回环地址的本地 API 测试。原生客户端和管理台需要 HTTPS。

```sh
cargo build --locked --release -p rble-accounts
umask 077
lab=$(mktemp -d)
export RBLE_ACCOUNT_DIR="$lab/accounts"
export RBLE_PRIVATE_DIR="$lab/private"
export RBLE_AUTH_SOCKET="$lab/run/auth.sock"
export RBLE_ACCOUNT_HOST=127.0.0.1
export RBLE_ACCOUNT_PORT=64739
export RBLE_LOCAL_HTTP=1
target/release/rble-accounts init
target/release/rble-accounts serve
```

Use a free port on a development host. In a second shell, check `/healthz`, `/readyz` and `/openapi.json` on that port. The `check` subcommand connects to the private authentication socket. Use the same path environment when invoking it. Stop the service before removing disposable data.

## 安装与升级

- 新安装只执行一次 `init`。数据库为 `RBLE_ACCOUNT_DIR/registry.sqlite`，首次 Owner 的单次邀请写入 `RBLE_PRIVATE_DIR/first-admin.invite`。通过保密渠道交付，注册后确认文件已移除。只用普通邀请码注册不能获得 Owner。
- 生产环境取消本地明文开关，在私有目录放置可信的 `cert.pem` 与 `key.pem`。目录权限 0700，私密文件 0600。默认 HTTPS 和 WSS 使用 64739，语音使用 64738 TCP 和 UDP。配置同源 `RBLE_ADMIN_ORIGIN` 才会开放 `/admin/`，浏览器许可信任来源另设 `RBLE_CORS_ORIGINS`。
- 普通邀请优先用管理员 API。可用 `RBLE_INVITE_CODE_FILE` 从受保护的文件引导，或在受控进程环境使用 `RBLE_INVITE_CODE`，二者互斥。`RBLE_INVITE_USES` 和 `RBLE_INVITE_HOURS` 限制次数和期限。同一值不会自动刷新。
- `serve` 只打开已有库，按顺序校验和应用 [SQL 迁移](migrations)。升级前停止写入并保留完整恢复点。不要修改已发布迁移文件。升级后在隔离环境验证会话、权限、资产和两个服务的互认。
- `import-legacy` 只用于匹配原 Node 原型结构的 SQLite 副本。先停写，使用 SQLite backup 把副本存成新目录中的 `registry.sqlite`，权限 0600，指定新的私有目录，在离线实例执行导入。旧会话、重置凭据均需重建。核对管理员、禁用状态和剩余邀请次数，保留原库。导入与初始化不能重复执行。

## Access and privacy

Authentication uses salted Argon2id. Clients send access credentials as Bearer headers, store rotating grants only in the platform vault and issue short-lived tickets to voice. The private socket and its directory must be accessible only to trusted service processes. A missing socket must keep the voice service closed to guests. Avoid logging raw requests or environment dumps.

A member can read their own connection history. Another member's history requires Owner and is audited. Public cards expose only a filtered region. Optional offline location data requires a separate durable mount. See [regional configuration](https://github.com/isTrih/rble-docs/blob/feat/bilingual-rble/guides/en/region.md).

## Public appearance

`POST /api/v1/members/cards` and channel messages return `profile_revision` and an ordered `equipment` map. Each entry contains `id`, `asset_id`, `revision` and optionally a plain-text `label` for a title or badge. Inventory responses are private. Never copy ownership, grants or expiry data into a public card or message.

On a visible change, the active voice channel receives an `appearance.changed` invalidation with the member id, profile revision and empty payload. Apply a newer card to that author's roster row, history and pins without advancing the channel revision. The notification is available in voice-only channels as well. Reading or replaying chat still requires a mixed channel and the appropriate permissions.

## Direct media and channel access

Storage is optional. With no S3 configuration the server reports media disabled and text and voice keep working. With storage enabled, reserve a group via `POST /api/v1/media/uploads`. PUT to each returned storage URL using exactly the signed headers, then call the confirmation endpoint. The gateway only handles bounded JSON. A pending object cannot be referenced by a post or selected as an avatar. Bucket lifecycle must expire the private `incoming/` prefix. Only publish the confirmed `media/` prefix through a separate origin. See [OpenAPI](openapi.json) for exact request and response shapes.

For a channel image or video include the current channel instance when reserving the upload. The draft accepts up to four unique attachments, for example `{"kind":"image","upload_id":42}` or `{"kind":"external_video","url":"https://example.org/clip.mp4"}`. Sending requires the same active visit, permission to send and the upload bit (11). An edit with no attachments field preserves existing references, while an empty array removes them. The service never fetches an external URL. The server also never trusts a caller-supplied object key as an attachment.

Migration 009 indexes references by post. A reader needs an active authorized voice session in a mixed channel containing a live reference. The owner and media moderators have independent access. Withdrawing a post or removing its last reference immediately revokes lookup for that channel. Previously obtained public CDN URLs and copies are outside the account service's control. On takedown, the API hides the object, invalidates affected posts and quotes, and schedules storage cleanup. Purge any CDN copies separately for urgent removals.

## Verification

```sh
cargo test --locked -p rble-accounts
bun ops/openapi.ts --check
```

Run `bun ops/test-legacy.ts` only with the prototype commit available locally and a Node version supporting SQLite and Argon2. It builds synthetic fixtures in a private temporary directory. Production runs without Node. Keep snapshots, recordings, credentials and generated databases out of Git.
