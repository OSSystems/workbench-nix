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
  "hostPort": 5003,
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
| `hostPort` | The vsock port on the host where git in the guest reaches the fleet's forges, through its node; see [Forge credentials](#forge-credentials). |
| `apps` | The apps the VM boots with: each one's `id`, `name`, `port` and `url`. An app with no address, which people reach from a terminal, has no `port` or `url`. An app whose `serve` starts what it runs and ends has `oneshot`. Its bundle is `config/apps/<id>`. |

## The shares

Besides `workspace.json`, the config share, `/run/workspace/config`, holds:

| Path | What |
|---|---|
| `app` | The workspace's packages. `sw/` is on everyone's PATH. `bin/workspace-agent` starts `agent/bin/workspace-agent`. `bin/serve` only waits: guests set up before apps run it as the owner, and a newer workbench leaves it as it is. |
| `agent` | The agent, `bin/workspace-agent`. A host from before the agent was separate shares no `agent`; its `app/bin/workspace-agent` is the agent. With forges in the fleet, also `gitconfig`, which sends git to the agent; see [Forge credentials](#forge-credentials). |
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
- git's include of `agent/gitconfig`, in `GIT_CONFIG_COUNT`,
  `GIT_CONFIG_KEY_0` and `GIT_CONFIG_VALUE_0`;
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
| The mount namespace a thread's commands run in, pinned once a boot | `/run/wb/namespaces/<thread>` |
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
script goes on another. The root half then enters the thread's mount
namespace with `nsenter` and goes back, with `setpriv`, to the caller's uid,
gid and groups, in their directory, with `WB_THREAD` set to the thread.

A thread has one mount namespace, whose `/` is the thread's root by
`pivot_root`:

- A command can make user namespaces, which Linux refuses in a `chroot`.
  The sandboxes of browsers and `bwrap` need them.
- What one entry mounts, the thread's other entries see, and the guest and
  other threads don't. What the guest mounts under a directory it shares
  shows in the thread.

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

## Forge credentials

A workspace reaches a forge, such as GitHub, as its owner, with no sign-in
inside it. The person connects the forge once, in the web UI. Then git, in
each of their workspaces, goes through its node, which puts the owner's
credential in each request. The guest never holds the credential.

### In the guest

With forges in the fleet, the agent bundle starts the agent with
`--git-port=7920`. The agent listens on `127.0.0.1:7920`, the guest's
loopback, and relays each connection to the host's `hostPort` over vsock.

The config share's `agent/gitconfig` sends git there. For GitHub it is:

```ini
[url "http://127.0.0.1:7920/github.com/"]
insteadOf = https://github.com/
insteadOf = git@github.com:
insteadOf = ssh://git@github.com/
```

It reaches git everywhere in the workspace:

- The agent puts the include in each app's environment. That covers the
  apps, among them T3 Code's server, which clones, from the restart that
  brings the agent, whatever the owner's NixOS.
- `nixosModules.guest` includes it in `/etc/gitconfig`. That covers the
  rest of NixOS, such as SSH sessions, once the owner's NixOS has a module
  from after forges.
- `wb-thread-exec` adds the same include to a root's `/etc/gitconfig` when
  it sets the root up after a boot, unless that file is a link. That covers
  the threads: T3 Code's terminals and agents.
- git ignores an include whose file is missing, so a host without forges
  changes nothing.

git keeps the forge's own URLs: `git remote -v` says
`https://github.com/…`, and the rewrite happens at each use. A forge's SSH
URLs go there too, as T3 Code's clone tries SSH first. To keep SSH for a
forge, use a host alias from `~/.ssh/config`, which the rewrite does not
match.

Anything in the guest can go through the agent, as the owner: the VM is
the boundary, and everything in it, agents included, acts as the owner.
Nothing in it can take the credential away.

### The exchange

Each connection is HTTP/1.1. A request's path names the forge by host, as
git names it, then one of git's requests on a repository:

| Request | |
|---|---|
| `GET /<host>/<repo>/info/refs?service=git-upload-pack` or `git-receive-pack` | goes on |
| `POST /<host>/<repo>/git-upload-pack`, `git-receive-pack` | goes on |
| `GET` or `POST /<host>/<repo>/…/info/lfs/…` | goes on, for Git LFS |
| anything else | `403` |

`<repo>` is at least an owner and a name, such as `acme/app.git`. The node
sends a request on with `Authorization`, the owner's credential, and with
the headers git's request may carry: `Accept`, `Accept-Encoding`,
`Content-Encoding`, `Content-Length`, `Content-Type`, `Git-Protocol` and
`User-Agent`. Bodies go both ways as streams. A redirect on the forge comes
back as a path through the agent.

When the node sends nothing on, it answers in `text/plain`, which git shows
as `remote: <why>`:

| Status | Why |
|---|---|
| `403` | `github.com isn't connected. Connect it at https://<domain>/forges` |
| `403` | the forge refused the owner's token, which the node forgets |
| `404` | the host isn't one of the fleet's forges |
| `502` | the front or the forge didn't answer, or the front refused, with why |

### On the host

- `workbench-node` serves HTTP on `<vsock socket>_<hostPort>` for each
  running VM. The socket is the VM user's, `0600`, as the memory daemon's
  control socket is. cloud-hypervisor forwards the guest's connections
  there, which only that VM reaches, so the socket names the workspace and
  nothing in the request is trusted to.
- It asks the front for the owner's credential, `POST /forge-credential/<ws>`
  with the `host`. The front answers only for a workspace that the registry
  has on the asking node and that isn't moving away from it, as for
  `POST /start/<ws>`. Its answer has the credential and the forge's
  address, or why there is none.
- The node keeps a credential until 5 minutes before it ends. While the
  front doesn't answer, it goes on with one that still works. When the
  forge refuses a `GET`'s token, the node asks the front again and sends
  the request once more.
- A node broken into gets the credentials of its own workspaces' owners,
  as it gets their secrets.

### On the front

`fleet.forges.github` names the fleet's GitHub App: its client ID, its
slug, and its client secret in a file on the front, root's. Its `url` and
`apiUrl` are GitHub's unless set. The App:

- has user tokens that expire, GitHub's default: an access token lasts 8
  hours, a refresh token 6 months;
- calls back to `https://<domain>/forges/github/callback`;
- may read and write Contents and Workflows, and read Metadata. Without
  Workflows, GitHub refuses a push that changes `.github/workflows`;
- is installed on the organization's repositories. A person's own
  repositories need it on their account too.

A token reaches only what the App's permissions, its installations and
the person's own access all allow.

- Git accounts, `/forges` in the user's menu, connects and disconnects
  each forge of the fleet. It says as whom each is connected, and links to
  installing the App on the person's account.
- With `required`, the default, a person connects GitHub before making a
  workspace or opening an app of one. New workspace, the list and an app's
  open page ask for it first, the UI refuses the rest until then, and
  Connect comes back to where they were.
- Connecting is GitHub's web flow. `workbench-web` hands the callback's
  code to root in `self-service/requests/<person>.forge.json`, and runs
  `workbench-forge@<person>`, which exchanges it with the App's secret.
- `<stateDir>/forges/github/<person>.json`, root's, `0600`, holds the
  refresh token, and the access token until 5 minutes before it ends.
  `<person>.account.json`, `0644`, holds their login there and since when,
  for the web UI. The person is their single sign-on user, the name their
  workspaces have as `owner`. A workspace can't be named `forges`.
- Each refresh gives a new refresh token. The front refreshes under a lock
  per person, and writes the new token before it answers.
- Disconnecting deletes both files and revokes, at GitHub, the access
  token and one more that the refresh token is spent on, which ends it.
  The person's tokens on other fronts that share the App keep working.

### Later

- `gh`, for T3 Code's pull requests. It talks to GitHub's API, which the
  node doesn't carry, and T3 Code puts its own `gh` first on its `PATH`.
  Until then, `gh auth login` in the workspace signs it in.
- GitHub Enterprise Server, GitLab and Forgejo.
