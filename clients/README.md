# Native clients

[Desktop](slint) · [iOS](ios) · [Android](android) · [Shared session](desktop) · [Voice and DSP](../crates/rble-core) · [Protocol](../crates/rble-protocol)

首版使用同一套账号、频道、音频和消息逻辑。Windows 10 22H2+ 只支持 x64。macOS 和 watchOS 最低版本为 26。iPhone 从 0.2.0 构建 28 起支持 iOS 18。保留的 [macOS SwiftUI](macos) 仅供参考。Android 构建 13 起支持 Android 10+，仅构建 arm64-v8a，详见[构建与实机验证](android/README.md)。

The Slint, SwiftUI and Compose front ends consume state changes from one Rust session. They do not link the upstream desktop SDK. A local installation ID is scoped by server. The OS vault holds a rotating login grant. The local SQLite cache holds preferences, including per-member playback levels. Enter a hostname or IP with a valid certificate for that name. Native clients use 64739 HTTPS/WSS and 64738 TLS/UDP.

## Message links

Desktop, iOS, Android and watchOS recognize literal HTTP, HTTPS and app links such as `tg://resolve?domain=rble` on the receiving device. The shared parser skips inline code and mentions, keeps the original text and sends no preview requests. Confirm the actual destination before handing it to the operating system. Some handlers are unavailable on watchOS.

## Before sign-in

桌面、iOS 和 Android 可选择登录窗的耳机图标打开“连接与声音”。“检测连接”只检查 HTTPS 就绪、语音 TLS 协议握手和一次公开 UDP 状态回显，不登录账号或占用语音连接。前两项是包含建立连接的用时。UDP 结果只说明本次探测是否有响应及其往返时间。

忘记密码时，请私下向服务器管理员领取一次性重置码。管理中心的「成员管理 → 重置密码」会立即撤销该成员旧密码及会话。重置码有效 15 分钟，重发后仅最新的码有效。登录页选择「忘记密码」（Android 为「重置密码」），核对服务器，填写重置码与 8 至 128 字符的新密码。所有客户端收到 `password_reset` 事件后回到登录页。失败时保留重置页，重新填写敏感字段。切勿在故障报告或截图中提供凭据。

“录 3 秒并回放”需要主动点击和系统麦克风授权。试音使用系统默认设备和独立的降噪开关，在内存中保留 300 个 10 ms Opus 包，关掉采集后才开始播放。停止或关闭页面立即切断采集和播放。声音不会写入文件、发往服务器或作为事件传给界面。试音不修改通话设置。

Run the same anonymous check from the repository root with `cargo run --locked -p rble-core --example connection_check -- example.org`. Supply the Rble host without a scheme or port. The voice greeting must pass normal certificate and version checks before the client pings that socket peer. The public status reply does not establish encrypted voice quality. Use the authenticated diagnostics during a call for that.

## Desktop

Run from the `rble` root. Use stable Rust, Bun, CMake and platform build tools. The Slint application has its own Cargo workspace and lockfile. Debug preview features are excluded from normal packages.

```sh
cargo install cargo-about --version 0.9.3 --features cli --locked
bun test clients/slint/archive.test.ts
cargo test --locked --manifest-path clients/slint/Cargo.toml --features preview
```

Use the macOS 27 SDK to build for the local architecture. Both the app and the video helper must report SDK 27.x and a macOS 26.0 deployment target. The package script creates an ad-hoc signed app in `build/slint`. Sign with an appropriate distribution identity and notarize before public distribution.

```sh
bun clients/slint/package.ts macos
```

On Windows use x64 MSVC and Unicode NSIS 3. Cross-compiling on Mac needs NSIS, MinGW-w64 and `rustup target add x86_64-pc-windows-gnu --toolchain stable`. The Chinese setup installs per user. Check a locked upgrade and uninstall on Windows with [setup-smoke.ps1](slint/setup-smoke.ps1).

```sh
bun clients/slint/package.ts windows
```

Packaging rejects unexpected files and links. On Windows compare `Get-FileHash -Algorithm SHA256 Rble-*-setup.exe` with the sidecar. The installer does not carry an Authenticode signature. Media Foundation is loaded on demand from System32. Windows N may need its Media Feature Pack to play video.

On Apple Silicon, run `bun clients/slint/macos-installer.ts --check build/slint/macos-arm64/Rble.app build/slint` for a disposable test. For distribution supply the notarized app and a new output folder without `--check`. The tool requires a matching Developer ID Installer identity and validates the expanded payload. Notarize and staple the PKG, verify it with `spctl --assess --type install`, then calculate the final SHA-256. The built-in updater checks an Ed25519-signed, expiring manifest and verifies the downloaded installer again before opening it. Downloads continue during calls. Automatic installation waits until voice and reconnects have ended. Both manual and automatic installation recheck pending drafts and transfers after verification.

登录后，左栏按社区分组列出频道。左侧图标切换私聊和提及，点搜索框展开筛选。左右两边的成员名单都能记住开合状态。单击频道浏览文字，点标题查看公告、文件、置顶和语音成员。双击频道进入语音。切到其他会话时，左下角仍显示正在说话的成员。左下角齿轮和头像菜单里的「设置」打开同一个设置栏。Windows 按 `Ctrl+,`，Mac 按 `⌘,`，按 Esc 返回聊天。管理中心仍从盾牌独立打开，调色板直达「我的装扮」。展开语音悬浮窗可以滚动名单、查看最近的频道消息。

Windows 的登录、聊天、管理和照片窗口使用右上角圆角按钮，Mac 保留左上角红黄绿按钮。图标、问号和术语共用窗口内延时提示。每个窗口只维护一组显示和收起计时器，空闲时不轮询。照片周围留出 7 个逻辑像素的白边。关闭、Esc 或单击图外只关闭照片。转发时先用 Esc 退回照片。预览窗口只接收附件状态和操作，主会话保留权限校验、缓存和下载。关闭时释放附加窗口，视频保留原生播放器。Windows 11 优先使用 DWM 圆角，Windows 10 随显示比例裁剪。

语音只保留一个频道，切换时保留闭麦和关闭扬声器状态。按键说话默认选择 F8。启用前先检查麦克风状态和系统权限。独立扬声器静音只关闭本机播放。关闭主窗可能保留托盘语音，使用离开语音或完全退出结束连接。丢失设备时从其他设备撤销会话。

点其他成员的聊天或语音头像发起私聊，也可以从搜索查找成员。通话管理员直接在语音名单里选择成员，设置或解除管理员闭麦、移到允许进入的频道。桌面悬浮窗提供相同操作。解除限制保留个人闭麦。服务端按当前通话、角色优先级与目标频道复核权限。

## Chat and management

Messages and voice rosters show a platform family when the server provides one. Never infer a device from the last signed-in session. Messages keep the original platform. The `DeviceMarks.xcassets` source also supplies Android and Slint vectors.

Bilibili BV links keep the exact source text and canonicalize only the player URL. Desktop uses a viewport-bound system browser child for the player. The MinGW bundle includes a pinned x64 WebView2 loader alongside the EXE. MSVC links it statically. An unavailable runtime leaves the original link usable. Set `RBLE_PREVIEW_EMBED=1` along with the preview directory to test a live player. This contacts Bilibili. Normal screenshot generation uses offline samples.

The Rust session waits for the server-assigned message ID before moving to the end. An edit or another member's post leaves the reader in place. Follow nested quotes and use the return button once per level. In the desktop composer, Ctrl+End jumps to the latest message. Mobile users can swipe left to reply.

Use the magnifier in a chat, DM or topic to search loaded messages. Windows accepts Ctrl+F and macOS accepts Command+F. Enter moves to an older match, Shift+Enter to a newer one, and Escape closes the search. The shared finder scans visible text across formatting, author names and displayed card fields after a 160 ms debounce. It excludes retracted posts, quote previews, hidden URLs and internal mention references. Queries stay in memory. New snapshots update the count without moving to a different match.

Each sign-in retains up to 32 reading positions keyed by channel, instance and topic. The UI reports a stable message ID and offset after scrolling settles. Previous pages are read through the same authorized endpoint as regular chat. Restoration stops at 256 messages or 1.5 seconds of additional reads and uses the nearest available message if necessary. The first post of a topic stays available. The clients also keep up to 16 inactive drafts in memory. Only the marker is shown in conversation lists. Sign-out clears this state.

Windows and Mac open Management in its own native window. The server checks each operation. Only an account with the built-in Owner role may change the default Member permissions, and the Owner mask stays locked. Desktop and mobile check `can_edit_permissions` before offering the editor. Permission changes never grant file upload implicitly through the media upload setting.

Use `RBLE_PREVIEW_HINTS=1` to check pointer delivery, multiline help and dismissal. Use `RBLE_PREVIEW_CALLS=1` for direct messages and moderation in the floating roster. Both options need `RBLE_PREVIEW_DIR` and a development build.

Developer builds with the `preview` feature can render synthetic examples by setting `RBLE_PREVIEW_DIR`. The gallery fixture exercises a separate native window and verifies the white border, navigation, forwarding chooser and close paths without a user session. Add `RBLE_PREVIEW_SETTINGS=1` to exercise the gear, avatar menu, shortcuts, navigation and draft retention in both call states. At the default window size, `RBLE_PREVIEW_STUDIO=1` drags all four guides, checks the one-pixel limit and separates overlapping handles. Add `RBLE_PREVIEW_COMPACT=1` and `SLINT_SCALE_FACTOR=1.25` to check short names, emoji and badges at the minimum width. Run again with `RBLE_PREVIEW_NAVIGATION=1` to test variable-height navigation and measure the restored offset. In the isolated voice sandbox, run the desktop preview smoke test, the iOS simulator with `--navigation` and Android's VoiceTest to exercise nested replies, message search, draft isolation and reading restoration while connected over UDP. Keep the loopback test account and its storage separate from public screenshots.

## Installer updates

Desktop preview 6 and later and public Android build 7 and later check `updates-preview-v3.json` at the fixed HTTPS release origin. Older preview builds continue to use the signed V2 feed. The build-time `RBLE_RELEASE_CHANNEL` can also select `beta` or `stable`. Joining a community never changes this choice. The V3 signature covers the channel, start time, rollout in basis points, minimum build, icon pack version, hashes and expiration. A local random bucket makes rollout stable without sending a device or account ID. Clients remember the newest verified manifest to reject replay and reject changes to published package bytes. A community's `release.changed` event only prompts a fresh check of the official feed. Starting with preview 15, desktop checks 12 seconds after launch and every 30 minutes. Android checks in the foreground about every six hours. A 15-minute retry follows a failed check. Local debug, internal and UI-test builds skip automatic checks.

Full installers use the standard packaging commands above. Run the same installer script with a final `--delta-target` to prepare the alternate desktop installer used for patch generation. Validate and notarize both Mac packages. The signed feed authenticates each installed dictionary, patch and reconstructed artifact separately. Any unavailable or incompatible patch falls back to the full installer.

Windows schedules an automatic installation after 30 seconds without a call. Voice, reconnection, edits, game mode and file operations defer installation. Rble starts the per-user installer with `/S /RBLEAUTO`. The installer waits for the old process to exit, then relaunches the app. A normal `/S` installation leaves Rble closed. On Mac, confirm in the system installer. An unprivileged signed helper checks the new app, its signing requirement and the package receipt before reopening it. Android uses the system installer. All downloads and patch operations run outside the voice executor.

Choosing **立即安装** during a call saves one short-lived handoff in the system credential store after verification. Windows also passes `/RBLEVOICE` to setup. Only the installer or signed Mac helper starts the new client with `--after-update-call`. Credentials never enter installer arguments. The client consumes the record once, checks the target build, server, account, channel instance, access and other active calls, then joins muted. Only a restored session in the original room can resume an open mic within five minutes after the normal permission check. The record expires after 15 minutes. Push-to-talk always restarts released. Preview 14 cannot save this state for its own upgrade.

## iOS

Use Apple Silicon, Xcode 27, stable Rust, CMake and Bun. The main app, the Rust audio library and the Live Activity extension target iOS 18.0. The independent Watch app requires watchOS 26. The Rust build directory includes the deployment target to keep CMake from reusing newer object files. Set `DEVELOPER_DIR` for this terminal when multiple Xcode versions are installed. Keep `SDKROOT` platform-relative so Xcode can also build for Simulator. The app target is `com.chaozj.rble`. The Xcode build phase compiles the appropriate Rust static library. Release builds collect third-party notices using cargo-about.

```sh
xcrun --sdk iphoneos --show-sdk-version
xcrun --sdk iphonesimulator --show-sdk-version
rustup target add aarch64-apple-ios aarch64-apple-ios-sim --toolchain stable
xcodebuild -project clients/ios/Rble.xcodeproj -scheme Rble -configuration Debug \
  -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' CODE_SIGNING_ALLOWED=NO build
```

Use an authorized Apple team to archive. Keep signing keys and profiles outside source control. Verify microphone and local network usage strings, privacy declarations, interruptions, background voice and headset changes on a device. Keep `MARKETING_VERSION` at `0.2.0`. Increment `CURRENT_PROJECT_VERSION` together for the phone, Live Activity and Watch targets. Export for external TestFlight testing with automatic build renumbering disabled. Keep the owner group and assign each new build to the existing public beta group. This beta is unavailable in France.

On iOS 18, `AVAssetWriterInput` requests samples on per-track queues. On iOS 26 and newer, the encoder uses asynchronous providers and receivers. Both paths share the frame limit, video size and bitrate budget, AAC track, MP4 streaming layout and poster generation. The app listens for route changes on both versions. On iOS 26 it also observes changes to available inputs.

While a channel is active, the phone uses its audio background mode for playback or capture. Returning from another app revalidates the audio session and checks both enabled endpoints for driver callbacks. Healthy streams stay open. Only an in-flight handshake gets a short background task. With both audio directions disabled iOS may suspend the process. A long suspension can still expire the server session. Reconnection targets the same channel and keeps the original entry time.

In iOS build 18, one RemoteIO audio unit owns the active call's capture and playback buses. Swift selects the session category and route. Rust opens only the enabled buses at the negotiated hardware rate and converts them to and from 48 kHz off the I/O thread. Listening on the phone speaker uses media playback. A live microphone uses `.playAndRecord` and `.default` with Rble's existing echo control and noise suppression. [Apple documents lower output levels](https://developer.apple.com/documentation/avfaudio/avaudiosession/mode-swift.struct/voicechat) when using chat mode without VoiceProcessingIO.

Selecting a Bluetooth microphone requires a hands-free input and output. The app closes the local audio gates, releases the phone override and waits up to 1.8 seconds for stable HFP ports, sample rate, buffer duration and channel counts. A2DP supports listening. It cannot supply microphone audio. If device callbacks stop after a switch, the client reopens the unit once. In 语音设置, 刷新语音数据 samples callback activity and shows cumulative callbacks with non-silent PCM. Quiet rooms can have active callbacks with no audible signal. No PCM, device names or port identifiers are saved in diagnostics.

When iOS interrupts a call, the app closes both audio directions. Only listening may resume automatically, and only with permission from iOS and an unmuted output. A disconnected headset leaves both directions off until the user explicitly enables them again. A missing interruption-ended notification can be recovered via 恢复通话音频. An inactive permission sheet defers consent until the scene is active. Leaving the app, dismissing the check, switching rooms or losing the route cancels a pending request.

Run the following against a dedicated **Debug simulator** with the isolated loopback server and its private test directory. The app checks actual audio output and never opens the microphone. The suspension tests briefly pause only the verified simulator process. They require a server with a 30-second timeout.

```sh
bun clients/ios/smoke.ts "$SIMULATOR_UDID" "$SANDBOX" --background
bun clients/ios/smoke.ts "$SIMULATOR_UDID" "$SANDBOX" --background --activity --screenshots
bun clients/ios/smoke.ts "$SIMULATOR_UDID" "$SANDBOX" --suspend
bun clients/ios/smoke.ts "$SIMULATOR_UDID" "$SANDBOX" --expire
bun clients/ios/smoke.ts "$SIMULATOR_UDID" "$SANDBOX" --admin
```

On a device, repeat with the screen locked, a Bluetooth headset, an incoming phone call, background audio in another app, permission changes in Settings and Wi-Fi to cellular handover. Compare the reconnect counter and room entry time. Check the remote participant can actually hear speech in both directions. The simulator cannot validate radio handover or physical audio routing.

For a physical routing check, use two distinct accounts. Test the earpiece and loudspeaker with the phone on a desk before and after opening the mic. Switch to an HFP headset in both orders (connected before joining, connected mid-call). Alternate speaking and listening, verify the remote participant hears the headset microphone, and try push-to-talk. Disconnect during speech and confirm both directions pause. Explicitly choose the speaker, confirm listening returns with the mic off, then reconnect the headset. Repeat after screen lock and an interruption. Record only the build, OS, route type, negotiated sample rate, callback status and changes in the two signal counts.

The optional VoiceActivity WidgetKit extension requires a separate signing identifier under the app team. It shows the channel, member count and entry time on the Lock Screen and expanded Dynamic Island. Compact mode shows the number of participants and duration. The system renders the clock without per-second client updates. Disable the activity in 语音设置 or iOS Settings. The in-app banner remains available independently. The widget does not run the voice connection.

## 聊天附件和头像

在开启直传的服务上，拥有上传权限的成员可在个人资料中更换或恢复默认头像。混合频道中可以选择图片或视频，上传完成后点发送，单条消息最多 4 个附件。点草稿附件旁的叉号移除。文字和引用可以与附件组合。普通成员没有卡片发送入口。当前账号再次发送有权复用的相同素材时，服务器核对所有变体、摘要与元数据后引用原对象。已确认的对象占用配额。手机全屏预览，桌面图片在独立窗口内缩放、翻页和转发。通话中预览视频时静音。旧消息里的外链需要单独确认。桌面可粘贴浏览器复制的图片、系统截图和本地图片文件。图片进入与文件选择相同的本地压缩和直传流程。取消、切换账号或离开原会话会废弃过期的粘贴结果。

编辑器提供加粗、斜体、删除线、引用和代码等控件。输入 @ 后从有权提及的候选中选择，成员编号可区分同名用户。私聊只对所在服务器的两个有效成员开放。读到末尾才发送已读。论坛中楼主和每条回帖使用独立楼层，撤回不重排其他楼层。

- 桌面选择 JPEG、PNG、WebP 图片或兼容的 MP4、MOV、WebM 视频。Windows 优先用系统媒体转码器，macOS 安装包带有使用 AVFoundation 的独立编码工具。系统解码器无法打开视频时可以使用本机 FFmpeg（含 libx264、AAC）和 ffprobe，限制解码和编码线程，转码进程以较低优先级运行。
- iOS 与 Android 使用系统照片选择器，仅访问选中项目。系统在应用私有目录内按方向缩放照片。iOS 使用 AVFoundation，Android 使用 Media3 在后台重新编码视频。输出为 720p 级别的 MP4，保留已有音轨，不会在转换失败时改传原片。
- 共享 Rust 内核按质量 72 生成有损 WebP，保留透明通道。聊天图片最长边 2560 像素，缩略图 480，视频封面 640，头像居中裁切至不超过 512。每次只对压缩后的主文件和缩略图或封面申请直传。视频上限 256 MiB 和 1 小时。MP4 索引位于媒体数据之前。消息只带已确认的上传 ID 或外链。桌面和手机按需加载可见预览，最多同时处理 3 个任务。
- 磁盘缓存按服务器和账号隔离，没有固定容量上限。头像、缩略图、封面和点开过的图片、视频会复用本机副本。发送端在对象确认或服务端确认复用后，将本机压缩成品存入相同的缓存，首次查看自己发出的内容也无需再次下载。同一进程的多个视图同时打开同一份素材时共用一次下载。重新打开完整附件时核对授权、大小和 SHA-256。缓存写入失败不影响已成功的上传。
- 桌面在「音频与显示」、iOS 在「设置」、Android 在「我的」查看或清理当前账号的媒体缓存。已登录用户在服务器关闭媒体存储时仍能清理。清理会回收异常退出留下的临时预览，保留正在播放的内容和已保存的频道文件。内存与 GPU 纹理单独设限。开启本机诊断后，完整预览的来源会记为 `preview_disk` 或 `preview_downloaded`，不包含附件 ID、路径或链接。
- 私有回环联调的 `voice_attachments` 会启动独立测试进程 `media_relaunch`，以同一普通成员重新登录，读取头像、缩略图、封面及完整图片和视频。首次冷读预期共 5 次对象下载，新进程不再下载。测试还会撤回消息，检查本机副本不能绕过权限。使用一次性测试目录，不要传入真实账号或缓存。
- 全部上传和编解码均在音频回调之外执行。使用 `cargo test --locked -p rble-core --lib pictures::video -- --ignored` 验证本机 FFmpeg 和 MP4/WebM 预处理。

## 装扮与资源更新

多头衔与徽章分别记忆顺序，各最多 16 件。头像、头像框、气泡框、资料卡背景和界面背景每类一件。发放给用户组时，绑定会随成员进出而生效或收回，批量授予个人则按当时的有效成员发放。同一件装扮可有多条授权，只能佩戴一次。

头衔支持纯图片、彩色文字和图文叠加。图片保持比例，最多 19 个逻辑像素高。相邻头衔留出 2 个逻辑像素。文字的前景色和背景色可分别配置。聊天气泡直接使用带透明度的原图。布局为最短消息预留边角和伸缩区，四角大小与消息长度无关。

按本人视角上传尖角朝右的底图。显示他人的气泡时镜像底图，交换左右文字留白，文字保持正向。拖动「字」设置文字位置，拖动圆点调整底图相对字号的比例。字框由 `style.text_box` 记录原图像素坐标和边长。文字与链接分别选色。拖动原图上的两横两竖来标记拉伸区。分割线和白色手柄都可拖动。四角固定，中心至少保留一个原图像素，调整时不修改文字内边距。桌面预览还能拖动图层、等比缩放和双击重置。

在桌面「管理中心 → 装扮管理」或手机管理中心维护七类装扮。目录编辑与发放分别需要第 5、6 位权限。选择 PNG、JPEG 或 WebP 后，客户端去除源文件元数据，生成静态 WebP 和可选的动画变体，通过 `media/prepare` 直传或复用。动态 WebP 的静态首帧、图层与角标按需下载，气泡按上右下左的顺序解释边距。游戏态使用静态基图。当前动效限每边 1024 像素、2 至 36 帧、累计 2400 万像素，最长边降采样至 320，帧间隔至少 100 ms。其他声明格式使用兼容的静态基图。

登录默认服务器后，共享内核独立检查同通道的 `resources-<channel>-v1.json`。四端内置相同的 Ed25519 公钥，验证原始载荷、`rble.resources.v1` 类型、通道、修订、有效期和各图像 SHA-256。仅提供配色、内置字体选项、欢迎文字、静态欢迎图、静态与动态背景。社区配置优先，成员已佩戴的背景优先。素材文件名来自摘要，所有文件解码成功后才原子替换签名清单。旧清单过期后仍用于阻止降级。不会加载代码。管理员可继续通过社区云控分发自己的素材。选择其他服务器不会触发这份官方主题请求。

诊断只包含社区配置与资源修订号、背景与动效的有无。单独验签不改变安装包更新和 iOS TestFlight 流程。

## 频道文件

从服务器打开「文件」查看可见频道的目录。从频道打开则定位到当前浏览的频道，与语音所在频道相互独立。文件不限扩展名，单个文件 1 字节至 256 MiB。上传需第 23 位权限，下载继承频道浏览权限。文件仅保存到用户选择的位置，客户端不会自动打开或执行。请先确认来源再打开。

文件管理器每次显示一个任务。文件传输与语音在独立的执行线程运行，加入语音、切换频道和重连均不会中断文件任务。下载按 1 MiB 分段鉴权，在落盘前复核摘要。四端不对上传、下载或预览做速率限制。语音成员旁的毫秒数来自已有的往返探测，可查看传输方式与近期上行质量。采样不足时省略丢包和迟到率。

## Voice tests

本机诊断每 5 秒汇总一次通话状态。UDP 收发操作失败或超时计入 `udp_io_errors`，长度不合规或未通过验证的数据报计入 `udp_rejected`。两项都与本地队列丢弃、服务端上行统计和播放补偿分开记录。计数随本次语音连接重建而清零，不能直接换算成听感卡顿或公网丢包率。日志不保存语音内容。

语音优先于界面和后台任务。48 kHz 单声道，默认每包 10 ms，允许时目标码率 64 kbps。语音数据优先使用经过认证的 UDP。网络恶化时回退至 TLS 隧道并继续探测。音频设备回调只做必要的转换、无锁队列和唤醒，Opus、AEC、降噪及混音由独立线程处理。

```sh
cargo test --locked -p rble-core -p rble-desktop
cargo test --release --locked -p rble-core --test quality -- --ignored --nocapture --test-threads=1
cargo test --release --locked -p rble-core --test latency duplex:: -- --ignored --nocapture --test-threads=1
cargo test --release --locked -p rble-core --test latency bursts:: -- --ignored --nocapture --test-threads=1
cargo test --release --locked -p rble-core --test latency mixing_budget -- --ignored --nocapture --test-threads=1
```

Use an idle host. `quality` uses synthetic input by default. An optional private `RBLE_TEST_SPEECH` fixture contains little-endian 48 kHz mono f32 samples. The duplex simulation checks nine input/output period combinations at three relative clock rates. The longer suite checks 81 three-minute cases, including simultaneously drifting senders. Hardware and live relay tests are opt-in and require dedicated fixtures. Never run a service-interruption test against a public server.

`interrupted_playout` replays 1,728 deterministic delivery schedules with 44–104 ms stalls. Compare `slow` (originals at or above 110 ms) alongside decoded originals, skipped originals and 10 ms concealment ticks. One of the six clock settings uses the reorder grace of a stable 960-sample device. All five clocks in the live relay test remain strict. The outage simulation requires at least 98% of received originals for each reordered case and 99.5% for every other case.

`two_queued_successors` delays one packet in every 29 by 26 ms after a stall. Its 252 cases include a 15 ms callback and require 98% retention in each case. For the driver, relay and playout tests, sort the durations and read P99 at zero-based index `floor(n × 0.99)`. With 1,200 samples, 12 at or over the limit fail the check.

Run `cargo test --locked --release -p rble-core --test latency paced_opus_relay -- --ignored --nocapture --test-threads=1` in the isolated test environment with `RBLE_TEST_ROOT` set. Two temporary members stay connected over authenticated UDP during three eight-second runs. Compare raw speech, suppression with a silent far end, and simultaneous speech. The last run decodes returning UDP audio for a simulated loudspeaker with 20 ms playout and 60 ms acoustic delay. Each direction must receive at least 99% of packets with zero local queue drops and P99 under 30 ms. These checks do not require a microphone or loudspeaker.

Read `capture clock` for drift from the nominal 10 ms sender cadence and the longest interval between inputs. Each `simulated playout` line replays the same arrivals through the mixer with a strict callback clock, without reorder grace. At 48 kHz the five block sizes are 128, 256, 480, 512 and 960 samples. Timing includes one input block, measured signal shift and playout. P99 must stay below 110 ms at every size. Compare original frames with 10 ms concealment ticks, samples trimmed by the mixer and the change in mean delay between the first and last 80 originals. These are synthetic software measurements.

With a private, loopback-only `RBLE_TEST_ROOT` and a 48 kHz output device, run `cargo test --locked --release -p rble-core --lib driver_clocked_relay -- --ignored --nocapture --test-threads=1`. The test creates two disposable members, sends synthetic voice through the isolated encrypted relay and uses real output callbacks as a clock. The driver receives only digital silence. No microphone opens.

Each endpoint has a separate single-worker voice runtime. Compare `Driver send queue`, `Driver transport`, `Driver socket to event` and `Driver event to mixer` to locate stalls. Transport includes packet processing and scheduling on both endpoints. `Driver gaps` counts 10 ms concealment decisions by the last completed stage. One late frame can cause more than one decision and still play. The per-frame probes compile only for tests.

If the listener is short of 1,200 originals at the end of the driver test, it keeps listening for up to 4.5 seconds after closing the audio device. `Driver UDP` reports delivery within the trial, extra arrivals and frames still missing. Only the trial counts toward acceptance. Uplink counts come from the latest server heartbeat and include probes. Compare them with local queue drops, socket errors, rejected datagrams and transport fallbacks.

For the local sound check, `cargo test --locked -p rble-core --lib sound_check::` uses synthetic input. Add `-- --include-ignored --test-threads=1` to play three seconds of digital silence on the default output. Both variants leave the microphone closed.

The test observes samples accepted by the device callback after age and channel checks. It fails on rejected samples and reports software shortfalls separately from native xruns. Its timing includes worker wake-up. Release of push-to-talk, mute, room changes and leave invalidate queued microphone packets directly at dispatch.

Keep the arrival timestamp from `Voice::next_timed` through `Engine::receive`. Passing a new timestamp would give a stalled packet a second 50 ms queue budget. Start the engine with the current roster visit and call `switch_channel` on every confirmed visit change, even if rapid moves return to the same channel. Local send and receive drops count queue pressure and expiry. Mutes, PTT releases and moves intentionally invalidate queued samples.

Capture and playback track progress independently. On a stall longer than 50 ms, clear the affected filter and pending audio before accepting the next utterance. Voice UDP requests the RFC 4594 expedited forwarding class when supported. Verify marking on the local interface separately from congestion tests. No system QoS policy is required.

With a digitally silent output reference the DSP bypasses AEC3 until actual sound starts. A short crossfade protects ongoing speech. After one second of render silence, both input paths must be quiet before bypassing again. The mixer keeps only a sequence number, a timestamp and a count of healthy ticks between talkspurts. Several short consecutive calls can establish enough evidence to reduce the next turn's startup by 10 ms.

Record original frame retention, combined PLC/FEC, device underruns and P50/P95/P99 separately. The local relay test measures pre-encode through post-decode. Only paired physical input and output recordings on a calibrated timebase establish acoustic latency. See the [measurement guide](https://github.com/isTrih/rble-docs/blob/main/guides/en/latency.md).

## Notices

Preserve [upstream licensing](../LICENSE), platform package notices and [Fluent Emoji credits](assets/fluent/README.md) and [OpenMoji credits](assets/openmoji/README.md). 3D glyphs are decoded individually with a bounded cache. The unmodified OpenMoji font provides a Unicode fallback. No global font installation is required. Desktop icons include [Lucide](assets/lucide/LICENSE.txt).
