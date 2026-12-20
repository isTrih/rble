# Rble for Android

Kotlin and Jetpack Compose for Android 10 or newer. Starting with build 13, one signed APK covers Android 10–13 and newer releases. The OS must support 64-bit ARM apps (`arm64-v8a`). A phone running a 32-bit OS cannot install it. Get the APK from the [download page](https://istrih.github.io/rble-docs/downloads/). Signing credentials remain outside this repository.

原生端与桌面及 iOS 共用 Rust 账号会话、TLS、WebSocket、UDP 语音、Opus、降噪、回声消除和频道消息协议。Kotlin 负责系统授权、前台通话通知、界面与 Keystore。JNI 只传命令和界面状态，音频数据留在 Rust 和系统音频设备之间。

## Build on macOS or Linux

Install JDK 21, Bun, CMake, a C/C++ toolchain, stable Rust and Android command-line tools. Set `JAVA_HOME` and `ANDROID_HOME` and review the Android SDK terms. Use the checked-in Gradle wrapper. From the repository root run

```sh
rustup target add aarch64-linux-android --toolchain stable
sdkmanager 'platform-tools' 'platforms;android-37.2' 'build-tools;37.0.0' 'build-tools;36.0.0' 'ndk;29.0.14206865'
cargo fetch --locked
cd clients/android
./gradlew assembleDebug assembleDebugAndroidTest testDebugUnitTest lintDebug
```

Gradle passes the minimum API (29) to the NDK build. The native task checks the Android ELF note, ARM64 JNI exports and 16 KiB page alignment. `bun --no-env-file check-apk.ts debug` also verifies the packaged minimum and target (37). The application requests local network access on Android 17+ only when you choose that option in the server editor. The app checks TLS even for local servers.

## Platform differences

- Android 10 and 11 use the speaker switch, the system-selected wired or USB device, and voice-capable Bluetooth SCO when available. Android 12+ uses the communication device API. Both the sound check and calls prefer a headset and otherwise start on speaker.
- Android 10 uses a media playback foreground service. Android 11+ adds the microphone service type only during capture. Recording permission is required on every supported release. Android 13+ requests notification permission separately.
- On devices with Picture in Picture, Android 10 and 11 enter on a user-initiated switch away from a connected call. Android 12+ uses system auto-entry. The call service works independently of the window.
- Hiding the app preview is off by default. On Android 10–12L, turning it on also blocks screenshots. Android 13+ can hide just the task preview.

## Release checks

```sh
cargo install cargo-about --locked --version 0.9.3 --features cli
./gradlew assembleRelease
bun --no-env-file check-apk.ts release
```

Only the default release uses the public package name. It is unsigned. For a local, non-debuggable test package use `./gradlew assembleRelease -PrbleInternal=true`. It uses an isolated `.internal` application ID and the local development signing key. It cannot update a public release. Do not distribute that key or package through a public release channel. Keep production signing separate.

## Updates and local storage

The public build checks Rble object storage for a signed manifest while the app is in the foreground. The Rust worker uses the installed APK as a zstd dictionary when it matches the signed base. Kotlin independently checks the new package name, build, signing certificate, expiry and SHA-256. The system installer receives a temporary read-only URI for the verified APK. On Android 17 and later it asks the system installer directly, so users can choose **Only this time**. Android 10–16 can open the app-specific installation setting after confirmation. The app never grants itself permission or resumes installation without another explicit choice. Neither debug nor internal builds fetch public updates.

Open 我的 → 媒体缓存 to view or clear this server account's cached media. Disk usage has no fixed cap. The app verifies access before displaying a cached item. Channel files saved to a document provider are independent of this cache.

## Phone checks

From the upper left of the sign-in screen, open **连接与声音**. Tap **检测连接** to check account HTTPS, the voice TLS greeting and one UDP round trip. No account or microphone access is needed. Tap **录 3 秒并回放** to grant microphone access and listen to a three-second Opus sample. Compare the output label with the actual device. The sample stays in memory and is discarded on completion, cancellation or interruption. The upper-right **关于 Rble** button opens the privacy guide and license information.

1. Confirm the server hostname. Log in to the test community and tap **连接语音**. On Android 13+, grant notifications to see your channel, headcount, elapsed time and call controls. Recording starts only when enabled. Denying microphone access must still allow listening.
2. Switch between two accessible channels. The call keeps its microphone and output choices. Tap a participant to adjust local playback. Try **消息**, reply to a message and check the shared pins. A voice-only room has no composer.
3. Test both muted and open microphone with another device. Switch apps and lock the screen for at least a minute. Verify the session and clock, UDP status and both directions on return. Press-to-talk must release on departure from the foreground. Disconnect a headset and take a phone call. The microphone must never automatically reopen after interruption.
4. End the session from the notification and the in-app control in separate runs. Verify service removal, wake lock release and absence of background recording. Check device-specific battery restrictions and physical audio latency separately.

## Photos and clips

The system photo picker needs no blanket storage or photo library permission. Media3 transcodes picked videos to a 720p-class AVC/AAC MP4 on a dedicated background looper, preserving audio when present. Rust validates the fast-start layout, encodes stills and posters as quality-72 WebP, and sends the outputs directly to S3. A failed or cancelled export never uploads the original. Channel files retain their original bytes. The picker and in-flight draft belong to one channel visit. Switching tabs preserves the draft, leaving the channel clears it. Images are resolved through authorized metadata and decoded only while the corresponding row is visible.

## Isolated instrumentation

The instrumented tests use a dedicated ARM64 emulator with a disposable local Rble installation. `DeviceCheckTest` requires only the development CA and runs before the host supplies an invitation. It covers denied microphone access, stale callbacks, network errors, local playback, focus loss, backgrounding and cancellation. `VoiceTest` also needs a temporary invitation fixture in app-private storage. The host harness injects fixtures over standard input. The test creates a random local member, exercises the real TLS and voice stack, and logs out. It does not use an external test account. Debug builds restrict the test CA to the emulator host alias. Both release variants exclude that trust path.

Only rotating session grants are saved, protected with an app-scoped Android Keystore AES-GCM key and hostname-bound associated data. Device credentials and the SQLite cache live in no-backup storage. Permissions and a secure connection are required independently of the local audio controls.
