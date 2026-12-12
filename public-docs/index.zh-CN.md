---
title: 快速上手
description: 安装 Paseo，随时随地运行编程 Agent。
nav: 快速上手
---

# 快速上手 {#getting-started}

Paseo 是一个 Agent 开发环境，用于运行编程 Agent、编辑文件、审查改动和测试你的工作。Agent 运行在你的机器上；桌面端、移动端、网页端和 CLI 客户端让你随时随地工作。在下面选择安装方式。

## 原生桌面应用 {#native-desktop}

这个分支使用 `packages/native` 中的 Rust/GPUI 客户端。先单独启动 daemon，然后按[桌面构建说明](https://github.com/Dvitash/paseo/blob/main/docs/development.md#native-desktop)执行 `packages/native/build.sh` 并启动 `paseo-native`。将 `PASEO_URL` 设为 daemon 的 WebSocket 地址，例如本机的 `ws://127.0.0.1:6767/ws`。从 Spark 分发 Linux 构建时，请参阅[原生客户端同步说明](https://github.com/Dvitash/paseo/blob/main/docs/spark-install.md#native-desktop)。

## 服务器 / CLI {#server--cli}

在仓库根目录安装并启动这个分支的 daemon：

```bash
scripts/spark/install.sh
~/.local/opt/paseo-own/bin/paseo
```

Paseo 会在本地启动 daemon，然后询问是否启用端到端加密中继并打印配对二维码。如果你拒绝，可以通过 TCP、Tailscale 或其他 VPN 手动输入 daemon 地址。

daemon 还可以自己提供浏览器网页应用，这样你无需托管版应用也能使用完整界面。参见[自托管网页界面](/docs/web-ui)。

配置和本地状态位于 `PASEO_HOME` 下（默认为 `~/.paseo`）。

## Docker {#docker}

在服务器、开发机、NAS 设备或家庭实验室主机上，运行官方镜像：

```bash
docker run -d --name paseo \
  -p 6767:6767 \
  -e PASEO_PASSWORD=change-me \
  -v "$PWD/paseo-home:/home/paseo" \
  -v "$PWD:/workspace" \
  ghcr.io/getpaseo/paseo:latest
```

然后打开 `http://localhost:6767`。

该镜像运行 daemon 并提供内置的网页界面。它不包含 Agent CLI，因此请用你使用的 Agent 扩展它。Compose、反向代理、Agent 安装和安全方面的示例见 [Docker](/docs/docker)。

## 接下来 {#where-next}

- [运行并行任务](/docs/parallel-development)：在桌面应用中使用独立的 worktree、审查 diff 并测试改动。
- [连接](/docs/connectivity)：通过中继或 Tailscale 连接。
- [Docker](/docs/docker)：在容器中运行 daemon 和内置网页界面。
- [工作区](/docs/workspaces)：Paseo 所围绕的项目、工作区和会话模型。
- [Provider](/docs/providers)：什么是 Provider，以及 Paseo 如何封装现有 CLI。
- [编排](/docs/orchestration)：让一个 Agent 把工作委派给其他 Provider 和模型。
- [插件](/docs/plugins)：添加受信任的本地界面、侧边栏操作、daemon 行为和 Composer 附件。
- [CLI 参考](/docs/cli)：所有命令。
- [自托管网页界面](/docs/web-ui)：从你自己的 daemon 提供浏览器应用。
- [GitHub 仓库](https://github.com/getpaseo/paseo)
- [报告问题](https://github.com/getpaseo/paseo/issues)

## 前置条件 {#prerequisites}

Paseo 管理其他 Agent，本身并不附带 Agent。要让它发挥作用，请先自行安装至少一个 Provider CLI，并确认它能使用你的凭据正常工作。完整列表见[支持的 Provider](/docs/supported-providers)。

你还需要安装并认证 [GitHub CLI](https://cli.github.com/)（`gh`）。Paseo 用它实现感知 PR 的 worktree 和一些编排功能。
