---
title: 更新
description: Paseo 如何发布版本、稳定版与测试版渠道的区别，以及如何提前获取更新。
nav: 更新
---

# 更新 {#updates}

[Rust/GPUI 桌面客户端](https://github.com/Dvitash/paseo/blob/main/docs/development.md#native-desktop)从源码构建。更新时请重新构建，或使用 [Linux 原生客户端同步](https://github.com/Dvitash/paseo/blob/main/docs/spark-install.md#native-desktop)。以下发布渠道适用于 CLI 和移动应用。

大多数版本在稳定版渠道发布。测试版是候选版本，让你在新内容推送给所有人之前先行测试。

## 版本号 {#version-numbers}

Paseo 遵循带预发布标签的[语义化版本](https://semver.org)。

稳定版看起来是这样：

```
v0.1.90
```

同一版本的测试版看起来是这样：

```
v0.1.90-beta.1
```

如果某个版本需要更多测试，我们会发布更多测试版：

```
v0.1.92-beta.1
v0.1.92-beta.2
v0.1.92-beta.3
```

版本准备就绪后，最终的稳定版标签是 `v0.1.92`，而不是 `v0.1.93`。这些测试版是通往同一个稳定版本的检查点。

## 稳定版渠道 {#stable-channel}

稳定版是默认渠道，适合大多数用户。

## 测试版渠道 {#beta-channel}

测试版渠道让你在稳定版发布前试用预发布版本。

测试版是提前获得修复和新功能的最佳方式。如果遇到 bug，请报告；测试版的反馈让稳定版更加可靠。

### 如何加入测试版渠道 {#how-to-join-the-beta-channel}

| 平台          | 获取测试版的方式                                                                                 |
| ------------- | ------------------------------------------------------------------------------------------------ |
| iOS 和 iPadOS | 加入 [Paseo TestFlight 测试版](https://testflight.apple.com/join/Y5HpSQjJ)。                     |
| Android       | 从 [GitHub releases 页面](https://github.com/getpaseo/paseo/releases)的预发布版本下载 APK。      |
| CLI           | 运行 `npm install -g @getpaseo/cli@beta`。直接运行 `npm install -g @getpaseo/cli` 仍使用稳定版。 |

## 应用商店 {#app-stores}

CLI 版本 通常最先提供。App Store 和 Play Store 的版本需要经过审核，可能会滞后。

App Store 和 Play Store 的商店页面只提供稳定版构建。在 iOS 上，[TestFlight 测试版](https://testflight.apple.com/join/Y5HpSQjJ)就是测试版渠道。每个测试版都会在通过 Apple 的测试版审核后上传到 TestFlight，稳定版也会上传到那里，所以 TestFlight 测试者始终使用最新构建。Android 没有 Play Store 测试版，请从 GitHub 安装测试版 APK。

## 出现问题怎么办 {#what-to-do-if-something-breaks}

如果测试版出现问题，请为你的平台重新安装稳定版。

如果你需要一个尚未发布到稳定版的修复，请留在测试版并报告问题。测试版中发现的大多数问题都会在稳定版发布前修复。
