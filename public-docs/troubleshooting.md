---
title: Troubleshooting
description: Diagnose native desktop connection errors, missing providers, and environment mismatches.
nav: Common problems
order: 90
category: Troubleshooting
---

# Troubleshooting

## Native desktop cannot connect

Run `paseo daemon status` on the daemon machine. The Rust/GPUI desktop does not start a daemon. Check `PASEO_URL` on the client; it must point at a reachable WebSocket endpoint such as `ws://127.0.0.1:6767/ws` for a local daemon. If you built from source, keep `bridge.mjs` beside `paseo-native` and make sure Node is available.

## Paseo can't find my provider

A provider you've installed shows as **Not installed**.

Paseo launches the agent CLIs you've already installed, it doesn't bundle them (see [Providers](/docs/providers)). So it has to find the command on its own `PATH`. If your shell only adds that location to `PATH` under certain conditions, Paseo can miss it.

### See what Paseo sees

Open **Settings → your host → Providers**, tap the provider, then tap **Diagnostic report**. The rows that matter:

- **Resolved path** — where Paseo found the binary, or `not found`.
- **Daemon PATH** — the `PATH` Paseo is searching. Compare it to `echo $PATH` in a fresh terminal.
- **Version** — whether the binary actually runs.

From a terminal or agent, request the same diagnostic from the affected daemon:

```bash
paseo provider diagnostic <provider>
paseo --host <host:port> provider diagnostic <provider> --json
```

Use the global `--host` option when the affected daemon is not the CLI's default local daemon.

`not found` together with a **Daemon PATH** that's missing your binary's directory is the common case: that directory is on your terminal's `PATH` but not on Paseo's.

### Fix it

Add the command to the [daemon’s PATH](#why-paseos-environment-can-differ-from-your-terminal) before starting it.

If you'd rather pin it directly, set the binary path in `~/.paseo/config.json`:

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

`command` is `[binary, ...args]` and fully replaces the default launch command for that provider. Find the real path with `which -a claude`. `type -a claude` also tells you if `claude` is only a shell alias or function, those won't work, Paseo runs the binary directly, so use the path it points to. Reload the configuration after editing (see [below](#i-changed-configjson-but-nothing-happened)).

For alternative endpoints, multiple profiles, custom binaries, and ACP agents, see [Custom providers](/docs/custom-providers). For per-agent install links, see [Supported providers](/docs/supported-providers).

## Why Paseo's environment can differ from your terminal

The same mismatch shows up anywhere Paseo runs your tools, an agent, or a terminal, reporting `command not found` for something you use every day.

The daemon inherits the environment of the terminal or service that starts it. A service manager may not load your shell configuration or version managers (asdf, mise, nvm). Set `PATH` in the service environment or configure the absolute provider path. Changing the desktop client’s `PATH` does not change the daemon’s.

## Reading the logs

- **Daemon** — `~/.paseo/daemon.log` (`$PASEO_HOME/daemon.log` if you've set a custom home).

## I changed config.json but nothing happened

Reload the file after editing:

```bash
paseo reload
```

Paseo applies runtime-safe settings and names any paths that require a restart. Invalid JSON or a schema error applies nothing; fix the reported error and run the command again. If a launch environment variable or flag owns a changed setting, reload reports it separately.

Run `paseo daemon restart` only when reload requests it. In the app, open **Settings → Host → Daemon** and use **Restart daemon**. Running agents keep going, and clients reconnect automatically.

## Still stuck?

- [Custom providers](/docs/custom-providers) — endpoints, profiles, binaries, ACP agents.
- [Configuration](/docs/configuration) — `config.json`, environment variables, logging.
- [Report an issue](https://github.com/getpaseo/paseo/issues).
