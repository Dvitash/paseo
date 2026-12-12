---
title: 故障排查
description: 排查原生桌面应用连接错误、找不到 Provider 以及环境不一致的问题。
nav: 常见问题
---

# 故障排查 {#troubleshooting}

## 原生桌面应用无法连接 {#native-desktop-cannot-connect}

在 daemon 主机上运行 `paseo daemon status`。Rust/GPUI 桌面应用不会启动 daemon。检查客户端的 `PASEO_URL`，它必须指向可访问的 WebSocket 地址，例如本地 daemon 的 `ws://127.0.0.1:6767/ws`。如果从源码构建，请将 `bridge.mjs` 放在 `paseo-native` 旁边，并确保 Node 可用。

## Paseo 找不到我的 Provider {#paseo-cant-find-my-provider}

你已经安装的 Provider 显示为 **未安装**。

Paseo 启动的是你已经安装的 Agent CLI，它并不自带这些 CLI（参见 [Provider](/docs/providers)）。所以它必须在自己的 `PATH` 中找到命令。如果你的 shell 只在特定条件下才把该位置加入 `PATH`，Paseo 就可能找不到它。

### 查看 Paseo 看到的内容 {#see-what-paseo-sees}

打开 **设置 → 你的主机 → Providers**，点击该 Provider，然后点击 **诊断报告**。重要的几行：

- **Resolved path**：Paseo 找到二进制文件的位置，或 `not found`。
- **Daemon PATH**：Paseo 正在搜索的 `PATH`。把它和新终端中 `echo $PATH` 的结果进行比较。
- **Version**：二进制文件是否真的能运行。

在终端或 Agent 中，可以向受影响的 daemon 请求同样的诊断信息：

```bash
paseo provider diagnostic <provider>
paseo --host <host:port> provider diagnostic <provider> --json
```

当受影响的 daemon 不是 CLI 默认的本地 daemon 时，请使用全局的 `--host` 选项。

最常见的情况是：显示 `not found`，并且 **Daemon PATH** 中缺少你的二进制文件所在的目录。也就是说，这个目录在你终端的 `PATH` 中，却不在 Paseo 的 `PATH` 中。

### 修复 {#fix-it}

在启动 daemon 前，将命令添加到 [daemon 的 PATH](#why-paseos-environment-can-differ-from-your-terminal)。

如果你更想直接固定路径，请在 `~/.paseo/config.json` 中设置二进制文件路径：

```json
{
  "agents": {
    "providers": {
      "claude": {
        "command": ["/absolute/path/to/claude"]
      }
    }
  }
}
```

`command` 的格式是 `[binary, ...args]`，它会完全替换该 Provider 的默认启动命令。用 `which -a claude` 查找真实路径。`type -a claude` 还能告诉你 `claude` 是否只是一个 shell 别名或函数；这些都不起作用，因为 Paseo 直接运行二进制文件，所以请使用它指向的路径。编辑后重新加载配置（见[下文](#i-changed-configjson-but-nothing-happened)）。

关于替代端点、多个配置、自定义二进制文件和 ACP Agent，请参见[自定义 Provider](/docs/custom-providers)。各 Agent 的安装链接见[支持的 Provider](/docs/supported-providers)。

## Paseo 的环境为何可能与终端不同 {#why-paseos-environment-can-differ-from-your-terminal}

只要 Paseo 运行你的工具、Agent 或终端，就可能出现同样的不一致：你每天都在用的命令被报告为 `command not found`。

daemon 继承启动它的终端或服务的环境。服务管理器可能不会加载你的 shell 配置或版本管理器（asdf、mise、nvm）。请在服务环境中设置 `PATH`，或配置 Provider 的绝对路径。更改桌面客户端的 `PATH` 不会影响 daemon。

## 查看日志 {#reading-the-logs}

- **daemon**：`~/.paseo/daemon.log`（如果你设置了自定义 home，则是 `$PASEO_HOME/daemon.log`）。

## 我修改了 config.json，但什么都没发生 {#i-changed-configjson-but-nothing-happened}

编辑后重新加载文件：

```bash
paseo reload
```

Paseo 会应用可以在运行时安全生效的设置，并列出需要重启的路径。JSON 无效或 schema 错误时，不会应用任何内容；修复报告的错误后再次运行该命令。如果某个改动的设置由启动时的环境变量或参数决定，reload 会单独报告它。

只有当 reload 要求时才运行 `paseo daemon restart`。在应用中，打开 **设置 → 主机 → 守护进程** 并使用 **重启 Daemon**。正在运行的 Agent 会继续运行，客户端会自动重连。

## 仍然无法解决？ {#still-stuck}

- [自定义 Provider](/docs/custom-providers)：端点、多个配置、二进制文件、ACP Agent。
- [配置](/docs/configuration)：`config.json`、环境变量、日志。
- [报告问题](https://github.com/getpaseo/paseo/issues)。
