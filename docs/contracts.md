# Contracts

This page describes what the host exchanges with a workspace's guest. The
tests in `src/launch.rs` and `src/agent.rs` pin it. The two sides change at
different paces:

- `nixosModules.guest` reads `workspace.json`. A guest keeps the module at
  the version its owner last rebuilt with, which may be a few releases
  behind the host. So `workspace.json` changes with care: fields are added,
  never renamed or removed, and readers ignore fields they do not know.
- The host shares the agent at every start, so the agent, and its
  requests, are the version of the host that started the VM. They change
  with workbench. A host newer than the VM's agent finds no app it knows
  in the agent, and says the apps come with the VM's next restart.

What workbench exchanges with other vmkit controllers on the host (the
memory pool status files, the control channel's `stats` request) is
vmkit's contract, in vmkit's `docs/contracts.md`.

## `workspace.json`

The host writes `/run/workspace/config/workspace.json`, in the config
share, at every start. The agent and `nixosModules.guest` set the guest up
from it.

```json
{
  "name": "alice",
  "owner": "alice",
  "url": "https://alice.ws.example.com",
  "ip": "10.232.0.10",
  "gateway": "10.232.0.1",
  "nameservers": ["1.1.1.1", "8.8.8.8"],
  "appPort": 3773,
  "controlPort": 5001,
  "agentPort": 5002,
  "apps": [
    { "id": "t3code", "name": "T3 Code", "port": 3773, "url": "https://alice--t3code.ws.example.com" }
  ]
}
```

| Field | Meaning |
|---|---|
| `name` | The workspace, and the guest's host name. |
| `owner` | The person's user name in the guest. The apps run as this user. |
| `url` | The workspace's address, which leads to its panel. |
| `ip`, `gateway`, `nameservers` | The guest's `/32` address, the host address it routes through, and DNS. |
| `appPort` | The first app's port, or 0. Guests from before apps read it; nothing reads it now. |
| `controlPort` | The vsock port on the host that the agent reports memory to. |
| `agentPort` | The vsock port the agent listens on for the host. |
| `apps` | The apps the VM boots with: each one's `id`, `name`, `port` and `url`. An app with no address, which people reach from a terminal, has no `port` or `url`. An app whose `serve` starts what it runs and ends has `oneshot`. Its bundle is `config/apps/<id>`. |

## The shares

Besides `workspace.json`, the config share, `/run/workspace/config`, holds:

| Path | What |
|---|---|
| `app` | The workspace's packages. `sw/` is on everyone's PATH. `bin/workspace-agent` starts `agent/bin/workspace-agent`. `bin/serve` only waits: guests set up before apps run it as the owner, and a newer workbench leaves it as it is. |
| `agent` | The agent, `bin/workspace-agent`. A host from before the agent was separate shares no `agent`; its `app/bin/workspace-agent` is the agent. |
| `apps/<id>` | An app's bundle: `bin/serve`, and `bin/open-link` when it signs browsers in. |
| `store-paths`, `registration` | The closure of all of them, which the guest copies into its store. |
| `authorized_keys/<owner>`, `environment` | The owner's SSH keys and the non-secret environment. |
| `ssh/user-ca.pub` | The host's user CA. sshd trusts it (`TrustedUserCAKeys`) for keys signed for the owner by name. |
| `ssh/principals/<owner>` | The owner's name, the one principal a certificate signs in with (`AuthorizedPrincipalsFile`). No other account has one. |

The secrets share, `/run/workspace/secrets`, holds:

- a copy of the workspace's secrets directory, with its `environment` file;
- the host's `ssh-host/`: the guest's SSH host key,
  `ssh_host_ed25519_key`, readable by root only, with its public key and a
  certificate for the workspace's address. The host CA signs it at every
  start, and sshd serves it as one of its host keys. A secrets directory's
  own `ssh-host` is not copied.

The agent starts each app at boot with `systemd-run`, as the unit
`workspace-app-<id>`. The unit runs the app's `bin/serve` as the owner, in
their home, with:

- the environment and secret environment files;
- the packages first on `PATH`;
- `XDG_RUNTIME_DIR` of the owner's user manager, and ordered after it;
- `APP_PORT` and `APP_URL`, for an app with an address.

A server has `Restart=always`. A oneshot app is `Type=oneshot` with
`RemainAfterExit`. The owner lingers, so their user manager runs from boot;
`nixosModules.guest` enables lingering unless the system's configuration
says otherwise. The agent waits for the owner's account, which the guest
makes as it boots. An agent that restarts leaves the units it finds.

## Threads

The config share's `app/threads` holds:

| Path | What |
|---|---|
| `bin/wb-thread-exec` | Runs a command in the root of the T3 thread in `T3CODE_THREAD_ID`; without one, runs it as it is. |
| `bin/wb-shell` | `wb-thread-exec --shell`: the caller's login shell, as the accounts of the root it runs in say. T3 Code's `SHELL` and `T3CODE_TERMINAL_SHELL`. |
| `bin/wb-claude`, `bin/wb-codex` | `claude` and `codex`, from the `PATH`, through `wb-thread-exec`. |
| `t3code-policy.json` | T3 Code's managed policy: those two as its agents' `binaryPath`, unlocked. |

`nixosModules.guest` sets the guest up for threads:

- It lets `wheel` run any `/nix/store/*-wb-thread-exec/bin/wb-thread-exec`
  as root, with `closefrom_override` and without `use_pty`.
- It writes `/etc/wb/threads`, which tells `wb-thread-exec` the guest is
  set up, since the owner can't read sudoers. Without `/etc/wb/threads`,
  as in a guest with an older `nixosModules.guest`, `wb-thread-exec` runs
  commands as they are.
- It links `/etc/t3code/policy.json` to
  `/run/workspace/config/app/threads/t3code-policy.json`. When a host no
  longer shares `threads`, the link leads nowhere, and T3 Code takes that
  as no policy.

The guest keeps the rest:

| What | Where |
|---|---|
| A thread's `upper` and `work` | `/var/lib/wb/threads/<thread>` |
| A thread's root, mounted once a boot | `/run/wb/threads/<thread>` |
| A base's copy | `/var/lib/wb/bases/<name>` |
| A base, mounted | `/run/wb/bases/<name>` |
| A project's layer: its `upper`, `setup` and `base` | `/var/lib/wb/layers/<key>` |
| A layer's build log, and `.failed` if its script failed | `/var/lib/wb/layers/<key>.log`, `<key>.failed` |

A thread's root is an overlay of its base, with the guest's `/dev`,
`/proc`, `/sys`, `/tmp`, `/home`, `/nix/store`, `/run/user` and
`/run/workspace`. Its `base` names the store path of the squashfs it
started from. The guest keeps a copy of that squashfs because the store has
only what the VM booted with.

The base's own accounts stay, and the caller joins them:

- the base's `useradd` adds the caller, with their primary group and those
  of their groups the base has;
- `/etc/sudoers.d/90-workbench` gives them passwordless sudo;
- a login shell the base lacks becomes `/bin/bash`.

### A project's layer

A repository may hold `.workbench/setup`, a script that prepares the system
its project needs, such as `apt-get install` or a file in `/etc`:

- A new thread whose first entry is inside the repository starts on the
  layer the script builds. Its root is an overlay of its own `upper` on
  the layer, on the base.
- The repository is the nearest directory up from the caller's with a
  `.git`. The caller opens the script, not root.
- The key of a layer is the sha256 of the base's store path and the
  script. An edited script or a new base makes a new layer; two
  repositories with the same script share one.
- The script runs once per key, as root, on the base alone, within 30
  minutes. It sees `/dev`, `/proc`, `/sys`, a read-only `/nix/store`, an
  empty `/tmp` and the guest's `resolv.conf` and `hosts`, but not `/home`
  or the repository. Without a `#!`, `/bin/sh` runs it.
- Threads that start together wait for one build. apt's lists and
  archives, `/tmp` and the guest's files stay out of the layer, and the
  layer never changes after.
- A thread keeps its layer, recorded in its `layer`, for good. A thread
  with no repository, no script, or one made before layers has none.
- When the script fails, the thread starts with no layer and says so on
  stderr. The key's `.failed` keeps the next threads from running it
  again until someone removes it.
- A layer goes when no thread is on it and none has started on it for 7
  days.

`wb-thread-exec` passes the caller's environment to its root half on a
descriptor, because sudo would drop or rewrite some of it. The setup
script goes on another. The root half
then enters with `chroot` and `setpriv`: back to the caller's uid, gid and
groups, in their directory, with `WB_THREAD` set to the thread.

## The agent

The agent listens on vsock port `agentPort`. Only the host reaches it,
through cloud-hypervisor's vsock socket (`CONNECT <port>`, as vmkit
describes), so the agent trusts what it is asked.

| | Request, from the host | Answer, from the agent |
|---|---|---|
| Format | One JSON object on one line, ended by `\n` | One JSON object on one line, ended by `\n` |
| Size | At most 64 KiB | At most 1 MiB |
| Timing | Within 10 s of connecting | Then the agent closes the connection |

```json
{"op":"open-link","args":["t3code"]}
```

| Field | Meaning |
|---|---|
| `op` | The operation. |
| `args` | The operation's arguments; absent for none. |

```json
{"stdout":"https://alice--t3code.ws.example.com/pair#token=…\n","exitCode":0}
```

| Field | Meaning |
|---|---|
| `openLinks` | In the answer to `ping`: the apps with a sign-in hook. Absent when none. |
| `stdout`, `stderr` | What the operation's command printed, each cut at 64 KiB; absent when empty. |
| `exitCode` | How it exited; always present, `0` for an operation without a command. |
| `error` | Why the request failed; absent on success. When present, the other fields say nothing. |

The agent reports these failures in `error`:

- `no request`: nothing arrived within 10 s;
- `invalid JSON`;
- `unknown op`;
- an operation's own reasons, such as an unknown owner, no such app, an
  app without an address or a sign-in hook, or a command that did not
  finish in time.

### `ping`

`ping` takes no arguments. The reply is `{"exitCode":0}`, with `openLinks`
naming the apps whose bundle has `bin/open-link`. The host's
`workbench status` and the web UI use it to show whether the agent is up
and which apps sign browsers in.

### `open-link`

`open-link` takes one argument, an app the VM booted with. It runs the
app's `bin/open-link` as the owner, in their home, for at most 60 s, with:

- `HOME`, `USER`, `LOGNAME` and `WORKSPACE_URL`;
- `APP_URL` (the app's `url`) and `APP_PORT`;
- a `PATH` with the packages' `sw/bin` first.

It replies with what the hook printed and its exit code. The hook prints
one URL on the app's own origin, and the host checks that before it uses
it.
