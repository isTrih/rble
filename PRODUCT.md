# Rble

<!-- impeccable:product-schema 1 -->

## Platform

adaptive

## Users

Rble 服务自建语音社区。成员在游戏或团队协作时通话和收发频道消息，管理员负责身份、权限、频道、社区装扮与运行维护。

## Product Purpose

语音质量和低延迟是首要验收条件。服务端由社区自行掌控。成员进入频道即接入语音，切换时保留本人的闭麦、关闭扬声器与音量偏好。

## Operating Context

生产环境是 Linux。Windows 10 22H2+ x64 和 macOS 26+ 共享 Slint 桌面端。iOS 18+ 与 watchOS 26+ 使用 SwiftUI。Android 10+ 使用 Compose，仅支持 arm64-v8a。各端共用 Rust 协议和语音层。暂不发布 Web 用户端。

## Capabilities and Constraints

- 一个账号在同一语音服务器只保留一个活跃语音连接。关闭窗口可保留语音。游戏模式使用静态基图。
- 排版分类不可进入。混合频道支持公共置顶，纯语音频道拒绝文字消息。
- 独立管理台使用简体中文和英文。所有管理操作由服务端逐项校验权限。管理员可以查看成员 IP，普通成员只能查看自己的完整 IP。
- 媒体与装扮使用对象键。用户媒体不得流经语音或身份服务。文档区分已验证的能力和规划。

## Brand Commitments

品牌为 Rble。关于页标注三氢 @istrih、开源仓库和数据来源。保留原项目和第三方许可。界面优先显示操作和状态，较长的术语说明按需展开。
