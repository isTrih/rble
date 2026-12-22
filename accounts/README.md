# Rble accounts

独立 Rust 身份服务。账号库只由此进程写入。语音通过同机受限 Unix 套接字认证，媒体不经过 HTTP、WebSocket 或数据库。Linux 和 macOS 可直接运行。生产目标为 Linux。

[API contract](openapi.json) · [Managed containers](https://github.com/isTrih/rble-docker/tree/feat/identity-compose) · [中文指南](https://github.com/isTrih/rble-docs/blob/feat/bilingual-rble/guides/zh/managed.md) · [English](https://github.com/isTrih/rble-docs/blob/feat/bilingual-rble/guides/en/managed.md)

## 成员资料卡

- 登录和续期沿用 `device.app_version`，例如 `0.2.0+19`。构建号是 SemVer 构建元数据，不改变云控版本匹配。`POST /api/v1/members/cards` 只投影平台及数字版本，例如 `win-0.2.0(19)`。优先采用当前通话设备，否则取最近使用且会话仍有效的原生端。旧版可能省略构建号，缺失或无效时不显示。不返回设备标识、原始上报文本、登录时间或 IP。
- `PATCH /api/v1/me` 支持独立提交 `{"away":true}`，传 false 恢复。状态由本人设置，跨端持久保存，与实时在线人数和通话状态相互独立。保留账号元数据键 `_rble_away`，管理员及扩展的元数据读写均与此偏好隔离。
- 个人封面与装扮独立保存。成员以 `purpose=profile_cover` 申请直传一张静态图片，确认后调用 `PUT /api/v1/me/cover` 提交 `upload_id`。只能选择自己的已确认封面。`DELETE /api/v1/me/cover` 恢复默认封面。资料和成员卡片只提供 `cover_asset_id`，经 `GET /api/v1/assets/{id}` 获取当前素材。
- `profile_background` 保留原有装扮编号与所有权，作为整张资料卡的外框，`style.text_color` 投影为昵称颜色。换封面不改变头像或装扮。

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
- 版本 18 为默认 Member 一次性加入 `MEDIA_UPLOAD`（位 11，共用图片、视频和头像），频道文件仍需单独的 `FILES_UPLOAD`（位 23）。只有实际持有 Owner 角色的账号能修改 Member 权限及其作用域覆写。Member 始终自动生效，名称、优先级 0 和扩展资料固定。Owner 角色本身只读。管理端根据 `can_edit_permissions` 显示编辑入口，服务端在写事务中重新校验。显式拒绝规则继续生效，重启不重置设置。
- 版本 17 保留已有频道任务的全部记录。仅对已生效的建频道记录，离线维护时允许同时清除操作者和会话引用，保留频道来源供管理员归档。待执行任务仍须绑定操作者并通过实时权限校验。升级本身不会清除任何账号或消息。
- `import-legacy` 只用于匹配原 Node 原型结构的 SQLite 副本。先停写，使用 SQLite backup 把副本存成新目录中的 `registry.sqlite`，权限 0600，指定新的私有目录，在离线实例执行导入。旧会话、重置凭据均需重建。核对管理员、禁用状态和剩余邀请次数，保留原库。导入与初始化不能重复执行。

## Access and privacy

Authentication uses salted Argon2id. Clients send access credentials as Bearer headers, store rotating grants only in the platform vault and issue short-lived tickets to voice. The private socket and its directory must be accessible only to trusted service processes. A missing socket must keep the voice service closed to guests. Avoid logging raw requests or environment dumps.

A member can read their own connection history. Another member's history requires Owner and is audited. Public cards expose only a filtered region. Optional offline location data requires a separate durable mount. See [regional configuration](https://github.com/isTrih/rble-docs/blob/feat/bilingual-rble/guides/en/region.md).

## Public appearance

`POST /api/v1/members/cards` and channel messages return `profile_revision` and an ordered `equipment` map. Each entry contains `id`, `asset_id`, `revision` and optionally a plain-text `label` for a title or badge. Inventory responses are private. Never copy ownership, grants or expiry data into a public card or message.

Authenticated members resolve an active catalog item or selected avatar with `GET /api/v1/assets/{id}`. The response retains `static_file` for older clients. `resources` maps bound, confirmed object keys to their digests and dimensions. `cosmetic` contains the active catalog revision and styling or is null for personal avatars. An arbitrary path in a descriptor grants no access to an upload. Compare the catalog revision with the public reference before painting. On a mismatch refresh the card. Withdrawing a linked upload invalidates all affected equipment.

On a visible change, the active voice channel receives an `appearance.changed` invalidation with the member id, profile revision and empty payload. Apply a newer card to that author's roster row, history and pins without advancing the channel revision. The notification is available in voice-only channels as well. Reading or replaying chat still requires a mixed channel and the appropriate permissions.

## Direct media and channel access

Storage is optional. With no S3 configuration the server reports media disabled and text and voice keep working. With storage enabled, reserve a group via `POST /api/v1/media/uploads`. PUT to each returned storage URL using exactly the signed headers, then call the confirmation endpoint. The gateway only handles bounded JSON. A pending object cannot be referenced by a post or selected as an avatar. Bucket lifecycle must expire the private `incoming/` prefix. Only publish the confirmed `media/` prefix through a separate origin. See [OpenAPI](openapi.json) for exact request and response shapes.

Message responses carry optional `content.image_sizes` for confirmed chat images. Match each entry to an attachment by `upload_id` and reserve its width-to-height ratio before fetching the thumbnail. Dimensions describe the compressed primary. A page uses one batched metadata lookup covering history, pins and the topic opener, including existing messages. Drafts accept references only. Older servers and external links can omit sizes, so clients should reserve a stable fallback box.

Use `POST /api/v1/media/prepare` to reuse a matching, readable upload from the same owner, including its thumbnail or poster. Reuse cannot cross a public/private storage boundary. A fresh reservation still requires direct PUT and confirmation. For a channel image or video include the current channel instance when reserving the upload. The draft accepts up to four unique attachments, for example `{"kind":"image","upload_id":42}` or `{"kind":"external_video","url":"https://example.org/clip.mp4"}`. Sending requires access to the destination, permission to send and the media upload bit (11). Forwarding a reference also checks the source. An edit with no attachments field preserves existing references, while an empty array removes them. The service never fetches an external URL. The server also never trusts a caller-supplied object key as an attachment.

A reader needs a live reference in a readable message. Native ACL restricted channels also require native admission. The owner can retrieve their own upload. Media moderation does not grant access to private conversations. Withdrawing a post or removing its last reference immediately revokes lookup for that channel. Previously obtained public CDN URLs and copies are outside the account service's control. On takedown, the API hides the object, invalidates affected posts and quotes, and schedules storage cleanup. Purge any CDN copies separately for urgent removals.

## Files and member presence

Migration 011 adds member pairs, mention receipts, per-topic read cursors and stable floor numbers. Use `GET /api/v1/community?inbox=true` for the authenticated member's inbox. Private conversations never appear in the voice catalog. The server resolves mention choices and filters the directory for the current account.

Migration 012 adds one folder per visible channel. `GET /api/v1/files` returns the root. Pass `instance` and optionally `before` for a page. Uploading any file requires bit 23 (8,388,608), independently of chat attachments. The allowed range is 1 byte through 256 MiB. There is no extension allowlist. The filename is a display label, never an object key. `POST /files/uploads` returns either a reuse result or an upload ticket. Cancel an unused ticket via `DELETE /files/uploads/{id}`. Confirm a completed PUT via `POST /media/uploads/{id}/confirm`. All routes use the same API prefix.

For downloads, obtain a fresh grant from `GET /files/{id}/download?offset=0` for each aligned 1 MiB range. No upload grant is required. Use the exact signed Range header before its 60-second expiry. Validate 206, Content-Range, length and the final SHA-256 before saving. Keep `private/` separate from all public origins. Do not log signed requests. The same authorization boundary applies to private message media at `GET /media/{id}/parts/{kind}?offset=0`.

On a trusted private server set `RBLE_UNMETERED_MEMBERS=1` on the account service. Once authenticated, a member has no request, message, conversation, upload, file-count or personal storage budget. This overrides the personal quota setting. With storage enabled, a zero personal quota in the API means unmetered. `MEDIA_TOTAL_QUOTA_BYTES` still protects shared space including active reservations. Authentication, password protection, revocation, role and channel permissions, integrity checks, message structure and individual object sizes remain enforced.

With the default metered policy, range grant GETs share a separate limit of 2,048 requests per source IP per minute. They do not consume the 240 general requests used by voice tickets and chat. A rate-limited client waits for the 60-second retry window and retries the current grant once, keeping completed ranges. Permission failures and revoked sessions stop immediately.

Migration 013 keeps optional connection measurements on the short-lived voice lease. Reported round-trip time uses existing Mumble pings. Uplink loss and late arrival come from server observations of at least 32 packets. Missing measurements remain unknown. The directory exposes no address or device details.

## 版本分发通知

迁移 016 保存签名清单和社区通知历史。需要权限位 15（`RELEASE_PUBLISH`）。用 `GET /api/v1/admin/releases` 查看目录，向 `POST /api/v1/admin/releases/preview` 提交 `channel`（`preview`、`beta` 或 `stable`）。核对完整包、差分包、最低构建、图标库版本、时间窗和灰度后，将相同通道与返回的 `expected_revision`、`digest` 提交到 `PUT /api/v1/admin/releases`。清单已变化时须重新预览。

预览与通知分别从官方 HTTPS 源获取并验证签名。管理员只能通知已签名的版本，不能在社区上传安装包、替换公钥或指定任意下载源。`release.changed` 只提示客户端重新检查所选通道。下载与安装由客户端自行校验和安排。iOS 继续使用 TestFlight 或 App Store。

## 插件与机器人

数据库迁移 015 增加独立的扩展身份、权限范围、消费进度与错误记录，默认没有启用的扩展。管理权限位为 16 和 17。见 [Rust SDK、Bun 示例与 ABI](../sdk/README.md)。模块由管理员通过管理 API 加载。不要将机器人凭据、密钥等写入插件配置。Wasmtime 许可见 [Apache 2.0 with LLVM exceptions](../3rdPartyLicenses/wasmtime_license.txt)。

## Verification

```sh
cargo test --locked -p rble-accounts
bun ops/openapi.ts --check
```

Run `bun ops/test-legacy.ts` only with the prototype commit available locally and a Node version supporting SQLite and Argon2. It builds synthetic fixtures in a private temporary directory. Production runs without Node. Keep snapshots, recordings, credentials and generated databases out of Git.
