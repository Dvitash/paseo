---
title: 何时使用 Paseo 浏览器
description: 在已连接的浏览器宿主和独立浏览器工具之间进行选择。
nav: 何时使用
---

# 何时使用 {#when-to-use}

如果 `browser_list_hosts` 列出了兼容的宿主，并且你希望 Agent 在该宿主的工作区标签页中操作，请使用 [Paseo 浏览器工具](/docs/browser)。

独立自动化、无头 CI 或未连接浏览器宿主时，请使用 Playwright 或 agent-browser。daemon 和 Rust/GPUI 桌面应用都不会启动浏览器宿主。
