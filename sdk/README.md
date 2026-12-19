# Rble 扩展开发

需要运行数据库版本 15 或更高的账号服务。插件和机器人都使用专属作者身份，不能登录客户端、加入语音或读取私信。先用隔离社区和最小权限试用。授权者的权限会在执行时复核。

## 构建 WebAssembly 示例

在核心仓库根目录使用当前 Rust 稳定版。

```sh
rustup target add wasm32-unknown-unknown
cargo build --manifest-path sdk/wasm/Cargo.toml --locked --target wasm32-unknown-unknown --release --examples
cargo test --locked -p rble-accounts --test identity sdk_examples_run -- --ignored
```

两个模块在 `sdk/wasm/target/wasm32-unknown-unknown/release/examples/`。测试使用临时数据库，加载生成的模块并验证奖励和拒发。正式安装前用 `shasum -a 256` 对照可信构建产物的摘要。管理界面的摘要只能确认将要上传的内容，无法证明作者身份。

| 模块 | 订阅或钩子 | 授权 | 配置 |
|---|---|---|---|
| [welcome](wasm/examples/welcome.rs) | `account.registered` | `profile` 和 `key_value` | `{"xp":10}`，首次注册增加 1 到 100 点经验 |
| [moderation](wasm/examples/moderation.rs) | `before_message_send` | 一个允许文字的测试频道和 `read_text` | `{"blocked":"stop!"}`，拦截包含给定字串的消息 |

在「插件」中选择文件，设置版本 1.0.0，按表勾选。安装后查看调用次数、最近一次执行用时和 Fuel，试发普通消息与测试字串。替换失败时在用版本不变。重载会解除熔断，仍有问题就停用，再安装已验证的版本。卸载会删除模块与专属 KV，历史消息和已发奖励会保留。

## ABI 1

[示例绑定](wasm/src/lib.rs)使用 `export!(handle)` 生成导出。宿主按调用创建独立 Store。模块导出线性内存 `memory`、`rble_alloc(i32) -> i32` 和 `rble_handle(i32, i32) -> i64`。分配器返回可写偏移，入口接收偏移和长度，返回值高 32 位是响应偏移，低 32 位是长度。0 表示空响应。所有字符串和 JSON 都使用 UTF-8。唯一可选导入是 `rble_v1.emit(i32, i32)`，宿主同步复制一条命令。

请求有 `abi`、`hook`、`config`、`data` 和 `context`。预热 `init` 时最后两项可缺省。同步审核返回 `{"allow":true}` 或 `{"allow":false}`，云控返回 `{"settings":{"welcome":"周末联赛"}}` 或空响应。仅 `event` 可提交命令，返回空响应。权限钩子只接收成员、频道、实例和操作。消息审核另可读取正文、标题或通知卡片。云控仅含目标成员 ID 和现有设置。

事件带版本号、类型、事件 ID、递增游标、时间、聚合标识与精简载荷。频道授权使用具体 `instance`，重新创建的同号频道须重新授权。宿主只在有能力时提供 `context.kv`、`context.profile` 和 `context.metadata`。成员写入目标固定为事件里的成员，且要低于授权人。可用命令见 [host.rs](../accounts/src/extensions/host.rs)。

| 命令 | 效果 |
|---|---|
| `{"op":"kv","key":"visits","value":1}` | 插件 KV，null 删除。单值 4 KiB，合计 16 KiB |
| `{"op":"reward","xp":5,"level":2}` | 增加经验，可选设置等级 |
| `{"op":"metadata","value":{"streak":2}}` | 写入成员数据的插件命名空间，null 移除 |
| `{"op":"role","id":3,"grant":true}` | 授予已审核的普通角色，false 仅回收自己的发放 |
| `{"op":"cosmetic","id":5,"grant":true,"seconds":86400}` | 授予指定装扮，省略时长为长期有效 |
| `{"op":"send","post":{…}}` | 使用与机器人发送接口相同的请求体 |

模块最多 1 MiB，其中代码段不超过 256 KiB，最多 2048 个函数。每次调用最多 8 MiB 线性内存和 200 万 Fuel，预热、同步、事件执行分别为 75、20、50 ms。输入最多 96 KiB，响应与最多 12 条命令合计 32 KiB。无 WASI、网络、线程、文件、时钟、启动段或跨调用内存。一个版本的 3 次错误落在 60 秒内即熔断，审核故障拒绝对应操作，云控故障保留有效设置。事件效果与游标一同提交，失败时整体回滚。扩展产生的事件不会再次投递给扩展。

## 外部机器人

[ping.ts](bot/ping.ts) 只需 Bun 1.2.20 或更新版本。新建机器人，选择一个公开混合频道、`message.sent`、`read_text` 和 `send_messages`。可选 `send_cards`。把一次性令牌存入本机凭据管理器，用受信任的启动器向进程注入 `RBLE_BOT_TOKEN` 和 `RBLE_ORIGIN`，后者为账号服务的 HTTPS 来源。用 `RBLE_BOT_STATE` 指定持久目录中的 SQLite 文件，默认在当前目录创建 `ping.sqlite`。不要将令牌写入参数、源码、模块配置、URL 或日志。

```sh
bun --no-env-file sdk/bot/ping.ts
```

等到 Ready 后发送 `!ping`。普通授权回复 Pong，有卡片能力时回复通知卡片。示例通过 REST 回补，再按游标打开 WSS，断线时退避。只持久化匿名化的授权标识和游标，不保存消息内容。每次处理完成才保存进度，发送时根据事件 ID 构造稳定 nonce，进程退出后可以安全重试。同一个机器人只运行一个示例进程。令牌轮换后旧连接关闭，使用新凭据重新启动。

## English

Build the two Wasm modules with the commands above. The server integration test loads the compiled examples and checks registration rewards and message moderation. The guest bindings are in [wasm/src/lib.rs](wasm/src/lib.rs), the host operations in [host.rs](../accounts/src/extensions/host.rs). See the [ABI guide](https://istrih.github.io/rble-docs/en/documentation/roadmap/wasm/) and [bot guide](https://istrih.github.io/rble-docs/en/documentation/roadmap/bots/) for grants, limits and recovery.

Run the Bun example with a private `RBLE_BOT_TOKEN`, an HTTPS account origin in `RBLE_ORIGIN` and a writable `RBLE_BOT_STATE` SQLite path. Grant one mixed channel, `message.sent`, `read_text` and `send_messages`. Type `!ping` in that channel. Adding `send_cards` switches the reply to a notification card. Credentials never belong in the command line, URLs or logs.
