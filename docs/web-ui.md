# Web UI

This is the specification of workbench's web UI. It covers what the UI
shows, who may do what, and how each piece works on the front.

- [`web-ui/index.html`](web-ui/index.html) is the static mockup of every
  screen.
- `workbench-web` implements it.
- `services.workbench.front` sets it up.

## Premises

- The UI has one address, `https://<domain>`. Every other name hangs off
  it:

  | Name | Leads to |
  |---|---|
  | `https://<ws>--<app>.<domain>` | an app of a workspace, for each app with an address |
  | `https://<ws>.<domain>` | the workspace's panel |
  | `<ws>.<domain>`, over SSH | the workspace |

  One certificate covers `<domain>` and `*.<domain>`.
- A workspace is a VM. Apps are what runs in it, opened from outside it,
  in the browser or from a terminal. A workspace has none, one or several
  apps, and none of them is its main one. See [Apps](#apps).
- Single sign-on guards everything. Keycloak, through oauth2-proxy, guards
  the UI and every workspace. Nobody reaches a workspace's app without
  signing in, whatever the app does about accounts. A terminal gets in
  with a computer set up from the UI; see [From a terminal](#from-a-terminal).
- Three roles come from the directory's groups:
  - A person sees and controls the workspaces they own.
  - Members of the self-service groups also create their own, within a
    quota.
  - Admins see and control all of them. An admin is a member of the admin
    groups or a name in the Nix configuration.
- There is no database. State comes from the front's registry and every
  node at once, as [multi-node.md](multi-node.md) describes. Each node
  reports what `workbench status` collects there, from the configs,
  systemd and the VMs' sockets. The front also writes a few files: the
  quotas, the closed nodes and the UI's paired devices. A host on its own
  is a front and its one node, on one machine.
- The server renders every page, and the browser hydrates it. The UI is a
  Leptos app in Rust. The same components, compiled to WebAssembly, take
  over in the browser for live updates, dialogs and keyboard shortcuts.
  Actions are server functions, and their forms post without JavaScript
  too. One crate, `workbench-model`, compiled for both sides, holds what
  the browser and the server exchange and the checks on it.
- The UI works on a phone. The same pages work at 360 px wide: the list
  becomes the page, and the side panel becomes its own screen.
- The UI is dark or light, following the system's setting.

## Identity

```
browser ──► nginx ──auth_request──► oauth2-proxy ──OIDC──► Keycloak
              │
              ├─ <domain>              ──► workbench web   (unix socket)
              ├─ <ws>--<app>.<domain>  ──► that app in the VM  (after an owner check)
              └─ <ws>.<domain>         ──► 302 to <domain>/?w=<ws>

ssh ──► workbench-connect ──WebSocket──► nginx ──► workbench web ──► <ws>:22
                                        <domain>/connect/ssh/<ws>, no SSO:
                                        a device's credential, the owner check
```

- oauth2-proxy is the Keycloak client.
  - It lives at `/oauth2/` on every host name, so no workspace name is
    reserved.
  - Its cookie, `_workbench_auth`, is set on `.<domain>`, so one sign-in
    covers the UI and all workspaces.
  - It runs with `--set-xauthrequest`.
- The user is Keycloak's `preferred_username`. It must be the person's
  LDAP uid, the same name workspaces have as `owner`. nginx takes it from
  `X-Auth-Request-Preferred-Username` and passes it to `workbench-web` as
  `X-Workbench-User`, overwriting whatever the browser sent.
- The groups are the ID token's `groups` claim. Keycloak's client has a
  group membership mapper (`full.path=false`), and the realm reads the
  groups from LDAP. nginx passes `X-Auth-Request-Groups` as
  `X-Workbench-Groups`, a comma-separated list, and overwrites it like the
  user. workbench never talks to LDAP itself.
- Sessions are checked again every 5 minutes (`--cookie-refresh=5m`).
  oauth2-proxy refreshes the tokens with Keycloak, so a person removed
  from a group, or from the directory, loses what it gave within minutes.
  The session lives in Redis on the front. The cookie is only a small
  ticket, so it survives the refresh without nginx passing a new one back.
- `workbench-web` listens only on unix sockets that nginx's group can
  reach, so nobody can forge those headers.
- Signing out is `/oauth2/sign_out`. It also ends the Keycloak session
  (`--backend-logout-url`).

### Workspaces behind SSO

All apps of all workspaces share one virtual host, `*.<domain>`. A
workspace made at run time, or an app added to one, needs no nginx reload.

The virtual host reads the workspace's name and the app's id from the host
name, `<ws>--<app>`. Workspace names have no `--` and app ids have no
dash, so the name splits only one way. A host name without an app is sent
to the workspace's panel.

Every other request goes through an `auth_request` to `workbench-web`'s
authorization socket (`/run/workbench-web/authz.sock`, `GET /authz`). The
check gets the two names and the browser's cookies. Then it:

1. Asks oauth2-proxy (`/oauth2/auth`) who the cookie belongs to and which
   groups they are in.
2. Answers:

   | Answer | When |
   |---|---|
   | `401` | nobody is signed in; nginx redirects to `/oauth2/start?rd=<the URL>` |
   | `403` | the user may not use the workspace (see [who may what](#who-may-what)), or the workspace hasn't the app |
   | `200` | otherwise |

   A workspace has an app when the app is in its config, or when the
   running VM has it and its next start leaves it out.
3. With a `200`, returns two headers:
   - `X-Workbench-Upstream`: the app's address (`<ip>:<port>`, from the
     registry). nginx proxies to it.
   - `X-Workbench-Cookie`: the cookies minus `_workbench_auth*`. nginx
     sends these to the app instead of the browser's.

The app never sees the SSO cookie. Code running in a workspace therefore
can't replay it against the UI or another workspace.

nginx tells the app the request came over https, in `X-Forwarded-Proto`,
even when a proxy in front of it terminates TLS and nginx sees http.
Browsers always come over https, and T3 Code checks that a DPoP proof
names the URL it was sent to.

#### An app's own clients

A desktop or phone app can't sign on. It has no browser to follow
Keycloak's pages, and no SSO cookie. An app whose `nativeClients` says how
its clients reach it lets them in with what the app checks itself. T3
Code's `nativeClients` does.

nginx passes the request's method and URI in `X-Workbench-Method` and
`X-Workbench-Uri`. With nobody signed in, the check answers `200`, for no
one named, when the request is one of these:

- A request to one of the app's `paths`, which a client reaches before it
  has a credential. For T3 Code these are its discovery,
  `/.well-known/t3/environment`, and its token exchange, `/oauth/token`,
  which takes a one-time link's token.
- A request with one of the app's `headers` or `query` parameters, not
  empty. For T3 Code these are `Authorization`, a bearer or DPoP-bound
  token, `wsTicket`, a WebSocket's, and `token`, the audio it reads aloud.
- A request below one of the app's `signedPaths`, with something there: a
  signed URL, whose path carries its credential. Media elements and
  uploads send no header. For T3 Code these are `/api/assets`, its images,
  videos and files, and `/api/attachments/upload`, where an attachment's
  bytes go.
- A CORS preflight: `OPTIONS` with `Access-Control-Request-Method`. It
  carries no credential and shows nothing.

Anything else is `401`. Such a request for a workspace or an app that
doesn't exist is `401` too, so no one here can tell them apart. The app's
own sign-in is then all that guards those requests. A request with the SSO
cookie is decided as above. A one-time link is made only for those who may
use the workspace, so a client's credential comes from one of them.

#### Cookies an app sets

An app's answers can't set a cookie for the whole domain. nginx makes
every `Domain` its host's, so a workspace's app can't put an SSO cookie of
its choosing in a browser that way. Script in the app still can, since the
workspaces share the domain. The most it does is sign that browser in as
the app's owner, never as the person who opened it.

#### Caching and the denied page

The check caches what oauth2-proxy says about the SSO cookie, the user and
the groups for 10 s per SSO cookie. The app's cookies are not part of the
key. The decision and the address are made for each request, from that
answer and the workspace's record.

On a 403, nginx shows the UI's `/denied` page at the app's address, styled
from `https://<domain>`. The page says "isn't yours". For a workspace of
the viewer's, it says instead that the workspace has no such app, with a
link to its panel. The check always answers `403`; the page then has its own status:
`403` for someone else's workspace, `404` for an app the workspace
hasn't, and `503` while it moves.

The check lives in `workbench-web`, not in nginx. That keeps the registry,
the groups, the admin list and the owner rule in one tested place. The
tunnel to a workspace's SSH server asks the same check.

#### Where the check reads from

The owner, the address and the apps come from the registry, never from a
node. An app answers while its VM runs, even when its node's API doesn't.

An app the record no longer has still opens while the running VM has it,
until the VM restarts. The check tells this from a state collected within
the last second, whoever asked for it. It collects one when it has none.

While a workspace moves, its VM is down. The check answers `403`, and the
`/denied` page says so, with a `503`: "`<ws>` is moving to another node. Its
apps answer again once the move is done."

An app without an address has nothing there. The check answers `403`, as
for an app the workspace hasn't, and the page says the app is reached
from a terminal.

### Who may what

| | Sees and controls | Creates |
|---|---|---|
| Owner of a workspace from the Nix configuration | that workspace | — |
| Owner of a workspace made at run time | that workspace, while in a self-service group | — |
| Member of `front.selfService.groups` | their own | their own, within their quota |
| Admin: in `front.adminGroups`, or named in `front.admins` | every workspace, the host page with its nodes, the quotas, the memory and the moves of workspaces made at run time | their own, within their quota |

A workspace made at run time is reachable by its owner only while the
owner is in a self-service group. Leaving the group cuts the owner off at
the next session refresh, before the reconciliation below stops the VM.

## Apps

An app is what runs in a workspace and is opened from outside it. There
are two kinds:

- An app with a port opens in a browser, at its own address,
  `<ws>--<app>.<domain>`. Each app is an origin of its own, so their
  cookies never mix.
- An app without a port, such as herdr's runtimes, is reached over SSH
  through the front, from a terminal on the person's own computer.

The fleet offers apps in `services.workbench.fleet.apps`. Each workspace
says which it has, from none to all. Unless it says otherwise, a workspace
has the apps whose `default` is true.

| App | Id | Reached | Default |
|---|---|---|---|
| T3 Code | `t3code` | in the browser | every workspace has it |
| Herdr | `herdr` | from a terminal | workspaces opt in |
| Herdr app | `herdrcore` | from a terminal | workspaces opt in |

An app is a bundle the node shares with the guest at `config/apps/<id>`.
It holds:

- `bin/serve`. The guest agent runs it at every boot as the owner, as a
  unit of its own, `workspace-app-<id>`. An app with an address gets
  `APP_PORT` and `APP_URL`. `XDG_RUNTIME_DIR` points at the owner's user
  manager, which lingers. Its environment includes the forges' git
  settings, so its git reaches them through the agent.
- `bin/open-link`, if the app has a sign-in of its own. It prints a
  one-time link that signs a browser in to the app.

systemd restarts a server when it ends. A oneshot app's `serve`, such as
Herdr app's, starts what it runs as user services and ends. Its unit stays
active.

### What waits for a restart

The VM keeps what it booted with until it restarts. The record and the
node's template say what the next start boots: the workspace's packages
and its apps, each at a version. `workbench run` writes what it boots to
`<runtimeDir>/booted.json` on the node. The difference between the two is
everything that waits for a restart. The front computes it in one place,
`workbench_model::apps::changes`:

| Change | Comes from | The panel says |
|---|---|---|
| `appAdded` | an app in the record, not in the VM | "T3 Code comes with the next restart." It doesn't open until then. |
| `appRemoved` | an app in the VM, not in the record | "T3 Code goes with the next restart." It still opens until then. |
| `appUpdated` | another bundle, port or kind (oneshot) | "A new version of T3 Code comes with the next restart." |
| `packages` | another packages bundle: what is on the PATH | "New packages come with the next restart." |

The agent is separate from the packages. A newer workbench brings a newer
agent with the next start, and that is not a change.

A VM that doesn't run has no changes: its next start boots the record,
whatever it holds. Each app's stage follows from the changes: ready,
coming, going or updating, and whether it opens now. The UI renders the
stages and decides nothing. Anything else a restart brings later, such as
memory, becomes one more kind of change.

A VM started by a node from before apps left `<runtimeDir>/app` instead.
It runs no app the node knows of, so its apps come with its next restart.

## From a terminal

An app without an address is reached over SSH, from a terminal on the
person's own computer. Only HTTPS to the front sits between them. There is
no key to register and no port to open. The computer gets in with a
credential the UI gave it, which stands in for single sign-on.

### Certificate authorities

The front has two SSH CAs in `<stateDir>/ssh`, which
`workbench-ssh-ca.service` makes once:

- the host CA, root's;
- the user CA, which only `workbench-web` reads.

At every start, the front signs the workspace's host key for
`<ws>.<domain>`. The front keeps the host key in `<stateDir>/ssh/hosts/<ws>`
and gives it to the node. The node's `workbench run` shares it root-only
in the secrets share.

The guest's sshd serves that host key. It trusts the user CA's keys for
the owner only. `ssh/principals/<owner>`, in the config share, is the one
`AuthorizedPrincipalsFile`, and it holds the owner's name. A certificate
therefore never signs in as another account, root included. The owner's
keys from the Nix configuration work as well.

### Pairing

1. A workspace's Connect page, behind single sign-on, makes a pairing
   code. The code works once, for 10 minutes, for the person signed in. It
   lives in `workbench-web`'s memory.
2. On their computer, the person runs:

   ```sh
   curl -fsSL https://<domain>/connect/install.sh | sh -s -- <code>
   ```

   The script downloads `workbench-connect` for the computer's
   architecture and runs `workbench-connect setup <code>`, which installs
   it in `~/.local/bin`.
3. `setup` trades the code for a device credential, with
   `POST /connect/pair`. The credential works for 30 days or until
   revoked, while the person signs in to the UI at least every 7 days. The
   UI keeps its hash, never the credential, in
   `/var/lib/workbench-web/devices.json`, with:
   - its person, their groups, and when single sign-on last reported them;
   - its label;
   - when it was made and last used.

   A person has at most 32 devices.
4. `setup` writes `~/.config/workbench`:
   - the credential, `0600`;
   - an ed25519 key pair;
   - `known_hosts`, with `@cert-authority *.<domain>` and the host CA;
   - `ssh_config`, which it includes at the top of `~/.ssh/config`. For
     `Host *.<domain>`, it sets the person as `User`,
     `workbench-connect tunnel %h` as `ProxyCommand`, the key, its
     certificate and those `known_hosts`.

### Certificates

`POST /connect/cert`, with the credential, signs the computer's public key
with the user CA. The certificate lasts 8 hours and has the person as its
one principal.

ssh loads its certificate before it runs `ProxyCommand`, so the tunnel
would renew it too late. Instead, `ssh_config` has
`Match exec "workbench-connect login"`. ssh runs it while it reads its
configuration. It gets a new certificate when the current one ends within
15 minutes.

### The tunnel

`GET /connect/ssh/<ws>` is a WebSocket, with the credential, to port 22 of
the workspace's VM. Only the VM's node and the front reach that port.

- At every connection, the tunnel asks the access check's owner rule,
  through the same function, with the person and the groups single sign-on
  last gave them. It also checks that the VM runs.
- While the connection is open, it asks the device and the owner rule
  again every 30 seconds. It closes once either says no, so revoking a
  device ends its sessions.
- Then sshd lets in the person the certificate names, by name. An admin
  passes the tunnel to someone else's workspace, but not sshd.

These endpoints are on a socket of their own, `connect.sock`, which nginx
reaches without single sign-on. Each endpoint checks what it is given:

| Endpoint | Checks |
|---|---|
| `GET /connect/install.sh`, `/connect/bin/workbench-connect-<arch>-linux` | nothing: nginx serves them from the store, and they hold no secret |
| `POST /connect/pair` | the code |
| `POST /connect/cert` | the credential |
| `GET /connect/ssh/<ws>` | the credential, the owner rule and that the VM runs |

### Git accounts

`/forges`, from the user's menu, lists the fleet's forges, such as
GitHub. Each shows Connect, or the person's login there with Disconnect.

- Connect sends the person to sign in at the forge, with a state the UI
  keeps in memory: it works once, for 10 minutes, for them.
- The forge sends them back to `/forges/<forge>/callback` with a code.
  The UI writes it in a request and runs `workbench-forge@<person>`, which
  exchanges it as root. The UI never holds a token.
- Disconnect runs the same unit, which deletes the link and revokes the
  tokens it held. The person's tokens on other fronts keep working.

A forge with `required`, the default, comes first. Until the person
connects it, New workspace, the list and an app's open page show it with
Connect, which comes back to where they were. Create, Open and the links
for another device or the desktop app are refused until then.

git in the person's workspaces then signs in with it; see
[contracts.md](contracts.md#forge-credentials).

### Devices

`/devices`, from the user's menu, and the Connect page list the person's
devices. Each shows when it was set up, when it was last used and until
when it works. Both pages revoke devices.

Every visit to the UI, the panel included, records the person's groups for
their devices, as single sign-on reports them then. A device whose person
hasn't signed in for 7 days stops working until they do. Someone removed
from the directory or from a group loses the way in from a terminal within
a week, as they lost it in the browser.

### Herdr and Herdr app

- Herdr, `herdr`, runs the TUI's server, `herdr server`, as any app does.
  `herdr --remote <ws>.<domain>` attaches to it.
- Herdr app, `herdrcore`, is oneshot. It imports the workspace's
  environment and secrets into the owner's user manager. Then it runs
  `hc server start`, which starts herdr-core's core as a user service, and
  its terminals' holders after it. herdr-app's Add machine and
  `hc machine add <ws>.<domain>` reach it.

Their commands find themselves over SSH. bash reads the guest's
`/etc/set-environment` for SSH commands, and that file puts the
workspace's tools first on the `PATH`.

`herdr update` and `hc update` say that a newer one comes with the
workspace's host.

## Screens

```
https://<domain>/                    Workspaces
https://<domain>/?w=<ws>             Workspaces, with <ws> in the side panel
https://<domain>/w/<ws>/open/<app>   Open <app> of <ws>
https://<domain>/w/<ws>/connect         Connect to <ws> over SSH, from a terminal
https://<domain>/w/<ws>/connect/<app>   Connect to <app> of <ws>, from a terminal
https://<domain>/devices             The person's devices
https://<domain>/forges              The person's Git accounts
https://<domain>/w/<ws>/apps         The apps of a workspace made at run time
https://<domain>/w/<ws>/memory       The memory of a workspace made at run time
https://<domain>/w/<ws>/console      Serial console
https://<domain>/host                The nodes and the quotas (admins)
https://<domain>/new                 New workspace (self-service)
https://<domain>/w/<ws>/destroy      Destroy a workspace made at run time
https://<domain>/w/<ws>/move         Move a workspace to another node (admins)
```

### Workspaces (`/`)

The top bar has:

- the mark;
- a field that finds a workspace by name (`Ctrl K` or `/`);
- the user's menu (**Your devices**, **Sign out**).

The sidebar has **Workspaces**, **Host** (admins only), and, under
**Yours**, the user's workspaces with their status dot.

The main area lists workspaces grouped by state: Failing, Unreachable,
Changing, Starting, Running, Stopped. Changing covers Restarting, Stopping
and Moving. Chips filter by All, Running and Stopped. Admins also get a
chip for **Mine** and an Owner column.

A row has the status dot, the name, a short note, the memory and one
primary action. The note is, for example, its apps, "T3 Code after a
restart", "no apps", "booting" or "since Nov 3".

| State | Primary action |
|---|---|
| Running, with an app with an address | **Open**, its first such app, with a one-time link the first time from this browser |
| Starting, with an app | **Open** (the app may already answer) |
| Running or Starting without one, Failing | **Console** |
| Stopped | **Start** |
| Stopping, Restarting | none; the row says what it waits for |
| Moving | none: "until it's there" |
| Unreachable | none: "waiting for its node" |

A line along the bottom edge of each row shows its memory. Its length is
what the VM holds now, out of the most it may grow to. The line is sage
while running, amber while starting and red while failing. A stopped,
moving or unreachable workspace has no line.

#### The side panel

The side panel shows the selected workspace, in this order:

- name, status and since when;
- what waits for a restart;
- Owner (admins);
- Node (admins);
- Memory: a meter with a tick at the boot size. For an admin on a
  workspace made at run time, **Edit…** sits at its right. It opens the
  memory form in a dialog, or its page without JavaScript.
- Disk on its node;
- its apps;
- the actions.

The apps:

- Each app has **Open `<app>`**. The first is primary (`↵`).
- An app that signs browsers in has a ⋯ menu with **Open on another
  device…** and **Open with a new link**. An app with a desktop app also
  has **Open in `<it>`** there.
- An app that comes with the next restart shows "T3 Code · after a
  restart", disabled.
- A workspace made at run time has **Edit…** there. Without apps, it shows
  a dashed box, "No apps yet. Use its console until it has one.", with
  **Add app…**. A workspace from the Nix configuration says only "No apps".
- An app without an address has **Connect to `<app>`…** instead, which
  leads to its Connect page. An admin on someone else's workspace sees
  "`<app>` · from `<owner>`'s terminal", disabled, since SSH to it signs in
  as its owner.

The actions:

- **Start `<ws>`**, when stopped.
- **Console** (`C`).
- **Restart…** (`R`), unless the workspace is stopped. It is primary when
  something waits for it.
- **Stop…**, set apart at the bottom below a rule, plain. Its dialog says
  what it costs.
- **Destroy…**, at the other end of that row, in red, only for a
  workspace made at run time.

On a phone, the panel is a page of its own (`/?w=<ws>` with the list
hidden), reached by tapping a row.

| Key | Does |
|---|---|
| `J`, `K` | move |
| `↵` | opens |
| `C` | opens the console |
| `R` | restarts |
| `/`, `Ctrl K` | focuses the command field |

Shortcuts never act on their own: Restart and Stop still open their
dialog.

#### States

A workspace's state comes from its unit, the VM and the agent, as its node
reports them:

| Unit `ActiveState`/`SubState` | VM | Agent | Shown as |
|---|---|---|---|
| `active`/`running` | `Running` | answers | **Running** |
| `activating`, or `active` and the agent doesn't answer | | | **Starting** |
| `deactivating` | | | **Stopping**, or **Restarting** after a restart |
| `inactive` | | | **Stopped** |
| `failed`, or `activating`/`auto-restart` | | | **Failing** |

The unit has `Restart=always`, so a VM that keeps crashing cycles through
`activating`/`auto-restart`. That is Failing, not Starting. A state always
has a label, never only a color.

Two more states come from the registry and the nodes, never from systemd:

| Registry, node | Shown as |
|---|---|
| a move under way | **Moving** |
| its node doesn't answer, or is of another build | **Unreachable** |

Owners see these states as anyone does, with nothing about nodes. That
holds even in what a refusal says: "Its node, a, doesn't answer" reads
"Its node doesn't answer" for anyone but an admin.

What each case shows:

- Loading: skeleton rows, the first time only.
- Empty: "You don't have a workspace yet", what a workspace is, and **New
  workspace** for whoever may create one. Everyone else is told that an
  admin creates it.
- Starting: "booting". A workspace takes longer on its first boot after an
  update, while it copies the apps onto its disk.
- Failing: a notice in the panel, "Won't stay up. Restarted 3 times. See
  its console.", with **Console** and **Restart…**.
- Waiting for a restart: what the next start changes, as above, with
  **Restart…** primary.
- Lost connection: when the live updates drop, a bar says "Reconnecting…
  As of 10:42". Actions stay enabled. They are plain
  forms, and their answer says if they failed.
- Moving: a note in the panel, "Moving to another node. Down while its
  disk is copied.". Its actions,
  its apps included, show disabled.
- Unreachable: a note, "Its node doesn't answer. What it shows is what it
  last said. Its actions wait until its node is back.". Its last known
  details are greyed, and its actions are disabled. The UI keeps in memory
  what each workspace's node last said of it. An action posted anyway is
  refused: "`<ws>`'s node doesn't answer".

### Open an app (`/w/<ws>/open/<app>`)

Some apps have accounts of their own on top of single sign-on. T3 Code,
for one, lets a browser in only after it follows a one-time link. The UI
gets that link from the app and sends the browser to it, so the person
never copies a credential:

1. **Open `<app>`** posts the workspace and the app to `/api/open`, in a
   new tab.
2. `workbench-web` asks the workspace's node for a link. The node asks the
   guest agent (`op: "open-link"`, over vsock). The agent runs the app's
   `bin/open-link` as the owner, which prints one URL and nothing else on
   stdout.
3. The URL must be on the app's own origin. `workbench-web` answers
   `303 See Other` to it, with `Cache-Control: no-store`. The link is
   never shown and never logged.
4. The browser records in `localStorage` that it opened `<ws>/<app>`. The
   next time, **Open** is just the app's address. **Open with a new
   link**, in the ⋯ menu, signs it in again.

**Open on another device…** asks for the same link as data. A dialog shows
its QR code and the link to copy. The link works once, and whoever has it
gets in. The dialog needs JavaScript; without it, the menu item leads to
the open page. A phone's browser signs on. T3 Code's phone app can't, so
it reaches the app as one of its own clients.

**Open in `<desktop>`** is for an app whose `nativeClients.desktop` names
its desktop app. It asks `/api/desktop-link` for a fresh link inside the
address that opens the desktop app, and goes there. For T3 Code, that
address is `t3code://pair?pairingUrl=<the link, URL-encoded>`. The browser
hands it to the desktop app, which pairs with the link and reaches the app
as one of its own clients. Without JavaScript, the menu item leads to the
open page.

The `GET` of `/w/<ws>/open/<app>` is a page with one button. It opens
nothing, so link previews don't spend links. An app without
`bin/open-link` opens at its address. The agent's `ping` answer names the
apps that have the hook.

The open page shows these errors:

| Situation | Message | Action |
|---|---|---|
| Stopped | "`<ws>` is stopped." | **Start `<ws>`** |
| It comes with the next restart | "`<app>` comes with the next restart of `<ws>`." | **Restart `<ws>`…** |
| The agent doesn't answer | "`<app>` isn't answering in `<ws>` yet." | **Try again**, **Console** |
| The hook failed | "`<app>` couldn't make a sign-in link." Its stderr under Details. | **Try again**, **Console** |
| Not a URL of the app | "`<app>` didn't return a link." | **Try again** |
| 90 s without an answer | "`<app>` didn't answer within 90 seconds." | **Try again** |

### The apps of a workspace (`/w/<ws>/apps`)

A workspace made at run time changes its apps in a dialog from its panel,
**Edit…** or **Add app…**. Without JavaScript, it uses this page. The
form has a checkbox per app that `front.selfService.apps` offers, then
**Save** or **Save and restart**. A stopped workspace has only **Save**.
Nothing on the workspace's disk changes. A workspace from the Nix
configuration has its apps set there.

On save:

1. `workbench-web` writes the request to
   `<stateDir>/self-service/requests/<ws>.apps.json` and starts
   `workbench-apps@<ws>.service`.
2. The unit runs `workbench self-service apps <ws>` as root on the front.
   Under the registry's lock, it checks that the apps are offered, puts
   them in the record, and writes how it went to `results/<ws>.apps.json`.
3. The node asks nothing of it: the next start brings the apps.
4. **Save and restart** then restarts the workspace. **Save** leaves the
   change waiting for the next start, and the panel says so.

A workspace's apps change one request at a time. Another request while
one runs is refused, since it would join that run. An outcome older than
the request counts for nothing.

Every deploy makes the nodes' configs again from their template. It keeps
what each workspace was given: the image its disk was made from, and its
memory.

### The memory of a workspace (`/w/<ws>/memory`, admins)

A workspace made at run time has a maximum memory, which its owner picked
on **New workspace**. An admin changes it from the panel's **Edit…**, in a
dialog, or on this page. The range is:

- from the boot size to `front.selfService.maxMemoryGiB`;
- or `auto`, where that setting is `auto` too: as far as its node has
  memory, read at every start.

A size beyond its node's memory is refused. The form ends in **Save** or
**Save and restart**; a stopped workspace has only **Save**.

The VM boots with its boot memory. The node plugs in more as it runs
short, up to that maximum. That maximum is the only cap: T3 Code leaves
its agents' memory to the VM.

A workspace from the Nix configuration has its memory set there. Its owner
sees the memory, not the page.

The change goes the same way as apps:

1. `workbench-web` writes `<stateDir>/self-service/requests/<ws>.memory.json`
   and starts `workbench-memory@<ws>.service`.
2. The unit runs `workbench self-service memory <ws>` as root on the
   front. Under the registry's lock, it checks the limits, puts the
   maximum in the record, and writes how it went to
   `results/<ws>.memory.json`.
3. The node boots the workspace with a boot size no larger than the
   maximum.

One change runs at a time, and **Save** leaves it for the next start.
Later deploys keep it.

### Connect to an app (`/w/<ws>/connect/<app>`)

For an app without an address, the owner sees the way back, under
**Workspaces**, and the app's name. Anyone else, an admin included, gets
`403`: the workspace's SSH server takes only its owner's certificates.

1. **Set this computer up**:
   `curl -fsSL https://<domain>/connect/install.sh | sh -s -- <code>`. The
   page makes a new code every time it renders. **Copy** says "Copied"
   once the clipboard took the command, and otherwise selects it. A
   computer needs this once, on Linux.
2. **Reach `<app>`**: the steps of the app's `connect`, with `@host@` as
   `<ws>.<domain>` and commands between backticks:

   | App | Step |
   |---|---|
   | Herdr | `herdr --remote <ws>.<domain>` |
   | Herdr app | herdr-app's Add machine, or `hc machine add <ws>.<domain>` |
   | any other | `ssh <ws>.<domain>` |

   A first step that ends in its one command shows it in a box with
   **Copy**. The rest are text.
3. **Your devices**, as on `/devices`, each with **Revoke**.

`/w/<ws>/connect` is the same page for the workspace itself, whatever its
apps: its step is `ssh <ws>.<domain>`. The owner's panel leads to it with
**SSH…**.

Once the viewer has a computer set up, reaching the app comes first.
Setting another one up folds under **Another computer?**.

The page is `no-store`, since its code is the viewer's. Its referrer
policy is the UI's, `same-origin`. The UI moves within one document, and
`no-referrer` would send its forms with `Origin: null`.

These requests make no code:

| Request | Answer |
|---|---|
| an app with an address | `404` |
| an app the workspace hasn't | `404` |
| from a workspace's page, not a person following a link: `Sec-Fetch-Site` other than `same-origin` or `none`, and not a navigation to a document | `403` |

The `403` keeps a workspace from spending the viewer's codes in the
background.

### Start, stop and restart

| Action | Confirmation | The dialog says |
|---|---|---|
| **Start** | none | — |
| **Restart** | dialog | Stops: everything running in the VM; open app tabs drop for about a minute. Keeps: everything on its disk. Brings: its apps and packages, as the host has them now. |
| **Stop** | dialog, red button | Stops: the VM and its apps. Keeps: everything on its disk. Lasts: stopped until someone starts it, even after a host reboot. |
| **Destroy** | its page, typing the name | Deletes the disk and everything on it, for good. Only for a workspace made at run time, by its owner or an admin, as `workbench destroy` on the front; a declared one is `workbench destroy` on its node. |

Without JavaScript, **Restart…** and **Stop…** are links to
`/w/<ws>/restart` and `/w/<ws>/stop`. Those pages have the same text and
button.

After a confirm, the page comes back with the row in its new state. The
live updates carry it to the end. An action on a workspace that is already
changing state is refused with "`<ws>` is already restarting".

A stopped workspace stays stopped. Stop asks the node, which writes
`<stateDir>/.stopped/<ws>` before it stops the unit. The unit has
`ConditionPathExists=!<stateDir>/.stopped/%i`, so a reboot of the node
skips it. Start removes the file first. `workbench start` and
`workbench stop` on the node do the same from the shell.

### Console (`/w/<ws>/console`)

The console page is the VM's serial console in the browser, for the owner
and admins. It shows what the guest prints while it boots, the `ttyS0`
login, and the boot menu of a workspace whose new generation doesn't
boot.

- A terminal fills the page, under a bar with the workspace, its state,
  **Restart…** and the number of people watching ("2 connected").
- The console is shared. `workbench-node` keeps one connection to the
  serial socket per running VM and keeps the last 256 KiB of output. It
  fans the output out to every viewer. The front relays each browser's
  WebSocket to it, `GET /workspaces/<ws>/console?viewer=<name>`. Everyone
  types into the same console.
- New viewers first get the kept output, so opening the console of a VM
  that just failed shows why. A workspace deleted and made again with the
  same name starts with none of it. The viewers of the one before are let
  go.
- **Restart with console** restarts the VM with the console open, for the
  boot menu. systemd-boot waits `boot.loader.timeout` seconds, 1 by
  default.
- When the VM stops, the terminal says so. It reconnects when the VM
  starts.
- `workbench console` on the node attaches to the same shared console,
  `/run/workbench-node/console.sock`, when `workbench-node` runs.
  Otherwise it attaches to the serial socket. Both give the same output,
  viewers and input.
- A node that doesn't answer is a `502`. A workspace that is moving has no
  console until it's there.

### New workspace (`/new`)

Members of the self-service groups and admins see **New workspace** in the
bar and the empty state. It leads to a page with one form:

| Field | Rule |
|---|---|
| Name | `<slug>` or `<slug>-<suffix>`. The slug is the uid with `.` and `_` turned into `-`: `samuel.silva` makes `samuel-silva` or `samuel-silva-data`. It is still a workspace name, a DNS label of at most 28 characters, so a uid with a dot never becomes a host name. |
| SSH keys | pasted, one per line, `<type> <key> [comment]`; the directory has no SSH keys to take |
| Memory | the most the VM grows to, from the boot size up to `front.selfService.maxMemoryGiB`. Where that is `auto`: up to the largest node's, and `auto` too, which the form starts with. |
| Disk | from 16 GiB up to `front.selfService.maxDiskGiB` |
| Apps | checkboxes of `front.selfService.apps`, with those whose `default` is true checked. None is fine, and they can change later. |
| Node | Admins only. Every node, with its free memory, its workspaces' total maximum memory and its free disk, a closed one too. A closed, unreachable or other-build node is listed, says which, and can't be picked. The field starts on the node placement takes when the form loads: the open node with the most memory free. Anyone else's workspace goes where placement puts it. |

The page says how many workspaces of their quota the person has left.
**Create** refuses, saying why:

- a name taken by any workspace, a disk or a config;
- a name outside the rule;
- a quota already used;
- limits beyond the front's;
- a node that is closed ("Node b is closed: it takes no new
  workspaces."), doesn't answer or is of another build.

The admin's pick is the request's `node`. A pick from anyone else is
ignored.

The quota is how many workspaces made at run time a person may own.
`front.selfService.quota` sets it for everyone, 1 unless set. An admin
sets a per-person quota on the host page, in
`<stateDir>/self-service/quotas/quotas.json`, without a rebuild.
Workspaces from the Nix configuration don't count.

#### How a workspace is made

`workbench-web` has no privilege. It writes the request to
`<stateDir>/self-service/requests/<ws>.json` and starts
`workbench-create@<ws>.service`. polkit lets it start that unit and
nothing else. The unit runs `workbench self-service create <ws>` as root
on the front. Under the registry's lock, it:

1. Checks the request again: the name rule, the quota, the limits, and
   that the name is free.
2. Runs `front.selfService.environmentCommand <owner>` and keeps what it
   prints as the workspace's secret environment, in its secrets directory
   on the front. If the command fails or prints nothing, the request is
   refused with "Your workspace has no credential for its app yet. Ask an
   admin." No workspace is made without one.
3. Picks the node: the admin's, or the one placement takes. Then it picks
   the first free address in the upper half of that node's subnet, `.128`
   to `.254`. The Nix configuration declares its workspaces below `.128`.
4. Takes the name and the address with a `pending` record in the
   registry.
5. Asks the node to make the workspace, with `PUT /workspaces/<ws>`. The
   node makes:
   - the VM's user, `wb-<ws>`, as a userdb record in `/run/userdb`. With
     `users.mutableUsers = false`, NixOS deletes users added any other way.
   - its tap, as systemd-networkd files in `/run/systemd/network`;
   - the config in `<stateDir>/configs/<ws>.json`;
   - the disk.
6. Makes the record whole and starts the workspace on the node.

`workbench-node-setup.service` runs on each node at boot and whenever a
deploy changes its template. It makes each config again from the
template:

- The node's paths, the packages and the apps' bundles change.
- The workspace's own settings don't: its address, its VM user, its apps
  and the image its disk came from.
- An app no longer offered goes. A config from before apps gets every app
  offered, which was its one.

A running VM keeps what it booted with, and the panel shows what its
restart brings. The service then puts the userdb records and network
files back from the configs, since `/run` is empty at boot. It starts the
workspaces that aren't stopped. At every start, the node renders the
config again from the front's record, which has the apps and the memory
people changed.

The answer to the form is the list, with the new workspace selected and
booting. A refused request gets the form again, with the reason from
`<stateDir>/self-service/results/<ws>.json`.

`self-service/` is root's. The UI writes only in `requests/` and
`quotas/`. Root reads them without following links, so the UI can't point
root elsewhere.

A create that dies halfway leaves its `pending` record. The next create,
destroy or `workbench-front-setup` cleans it up, with what the node made
of it. A pending record whose node doesn't answer stays, its name and
address taken, until the node answers. A name whose secrets directory or
host key is still on the front is taken.

A node reads `/etc/workbench` and then `<stateDir>/configs`. The Nix
configuration can declare a name after someone made it at run time. A name
in both loads from neither, so neither workspace starts on the other's
disk until one of them goes. Workspaces from the Nix configuration show in
the UI as they are, without **Destroy**.

### Leaving

A person removed from the self-service groups, or from the directory,
never signs in again to say so. A timer on the front,
`workbench-self-service-reconcile`, asks instead. For each owner of a
workspace made at run time, it runs `front.selfService.ownerCommand <owner>`:

| Exit | Means |
|---|---|
| 0 | they stay |
| 1 | they left |
| anything else, such as the directory being down | nothing is decided |

For an owner who left, the timer marks each of their workspaces
`<stateDir>/.left/<ws>` on the front. It stops them through their node,
which keeps them stopped across its reboots. It does so at every pass
while they run, whoever started them. The list shows "owner left · disk
kept". Disks stay until an admin destroys them.

An owner who comes back gets the mark removed. The workspaces the timer
had stopped start again. Those the owner had stopped themselves stay
stopped.

### Host (`/host`, admins)

The host page has a section per node, then the quotas. Each node's
section has:

- The node's name and state: **up**, **closed**, **unreachable** or
  **other build**, with the reason for an admin. An open node has
  **Close `<node>`**. A closed one has **Reopen `<node>`**, whether it
  answers or not: a node closed for maintenance and down says both, and
  reopens. The front keeps a closed node in `<stateDir>/closed/<node>`. A
  closed node runs what it has, and takes neither new workspaces nor
  moves.
- Its memory, from what the node says of itself: `/proc/meminfo` and its
  `/run/vmkit/memory/<pool>.json`. One bar of its total shows what each
  pool holds (`committedBytes`), what it is waiting for (`pendingBytes`),
  the reserve, and what's free. A row per pool shows those numbers. The
  row adds "denied 4 min ago" when `deniedAt` is recent, and "no data
  from `<pool>` since 10:12" when its `updatedAt` is over 30 s old.
- Its disk: "Disk free · 412 of 900 GiB · Workspaces' max memory · 48 GiB"
- Every workspace the registry has on it, running or not, and the disks
  it has that the registry doesn't. Each shows its owner, its memory (now,
  boot and most) and its disk. Each workspace made at run time has
  **Move…**. A declared one says "declared in Nix", since Nix places it.

The quotas list each person who owns a workspace made at run time or has
a quota of their own. Each row shows how many they own and their quota,
which the admin changes in place. A uid field adds someone.

### Move a workspace (`/w/<ws>/move`, admins)

**Move…** opens a dialog, or this page without JavaScript. It says: "Now on
`<node>`. Down while its disk is copied, about 6 min per 40 GiB. Its IP
changes." The disk is copied through the front, and the workspace starts
on the new node if it ran; its disk and apps stay the same. Below that is
a choice of the open nodes of the same build other than its own, each
with its memory and disk free, and **Move `<ws>`**. With no such node, it
says "No node can take it now." and the button is disabled. A declared workspace's page says to
change its `node` in Nix and deploy.

On submit:

1. `workbench-web` writes `<stateDir>/self-service/requests/<ws>.move.json`,
   `{"node": "<node>"}`, through `Fleet::ask_move`, and starts
   `workbench-move@<ws>.service`.
2. The unit runs the move as root, in the phases
   [multi-node.md](multi-node.md) describes. It writes how it went to
   `results/<ws>.move.json`.
3. The outcome shows as a create's does: the host page once the workspace
   is there, or this page again with the reason. Reasons include "Node b
   is closed: it takes no moves." and a move that went back.

The UI refuses before asking:

- a declared workspace;
- a move to its own node;
- a node that takes no moves;
- a workspace already moving, or whose node doesn't answer.

A workspace has one move at a time. The UI waits 11 minutes. A move the
unit hasn't finished by then says so, and the list shows the workspace
Moving until it's there.

### Errors

| Status | Where | Shows |
|---|---|---|
| 403 | `<domain>/w/<ws>/…`, for a workspace that isn't yours | the same page as for one that doesn't exist, so names don't leak |
| 403 | `<ws>--<app>.<domain>`, from the authorization check | "This workspace isn't yours", then "Signed in as bob", with **Sign out** and a link to the UI |
| 404 | `<ws>--<app>.<domain>`, for a workspace of the viewer's | "`<ws>` has no app `<app>`", with a link to its panel; "`<ws>` has no address for `<app>`" for an app reached from a terminal |
| 502 | anywhere the registry can't be read | "Couldn't read the workspaces", with the error under Details |

A node that doesn't answer is not an error: its workspaces are
Unreachable.

## The service

`workbench-web.service` runs `workbench-web` on the front as its own user,
`workbench-web`. It reads the front's settings file
(`/etc/workbench-front.json`) from `WORKBENCH_FRONT` or `--front <file>`.
It runs on `workbench::fleet::front::Fleet`: the registry and the nodes.
It needs no privilege:

- It reads `<stateDir>/registry/` and the declared records. It asks every
  node's API: `<address>:7910` through WireGuard, or, for the node on the
  same machine, `/run/workbench-node/api.sock`, as the node's
  `socketGroup`, `workbench`.
- What people may make is the front settings' `selfService`: its limits,
  apps and paths. `auto` is the largest node's memory.
- A polkit rule lets it start `workbench-create@`, `workbench-destroy@`,
  `workbench-apps@`, `workbench-memory@` and `workbench-move@`, and
  nothing else. The nodes start, stop and restart workspaces.
- It writes `<stateDir>/closed/`, where Close and Reopen go, and the
  requests and the quotas in `<stateDir>/self-service/`.
- It reaches guests' apps and SSH servers at the registry's addresses,
  through WireGuard or the taps of its own node.
- It listens on `/run/workbench-web/ui.sock`,
  `/run/workbench-web/authz.sock` and `/run/workbench-web/connect.sock`,
  `0660` with nginx's group.
- It reads the user CA's private key, which it signs people's keys with.
  It keeps the paired devices in its state directory,
  `/var/lib/workbench-web`.

Every `POST` must have `Origin: https://<domain>`. The workspaces are
sibling subdomains, so they are the same site, and `SameSite` cookies
don't stop them. The `Origin` check does.

### What each action calls

| Action | Underneath |
|---|---|
| List | `Fleet::list`: the registry, and every node's `GET /workspaces` at once, 8 s each, which collects the configs, `systemctl show`, cloud-hypervisor's `Info` and an agent `ping`; with `Fleet::nodes_view`, every node's `GET /host` |
| Start, Stop, Restart | `Fleet::control`: the node's `POST /workspaces/<ws>/<verb>`, which writes or removes the stop marker and runs `systemctl`; a stop's `workbench shutdown` presses the power button and waits up to 90 s |
| Create | the request file, `systemctl start workbench-create@<ws>`, up to 10 min; its `node` is an admin's pick |
| Destroy | `systemctl start workbench-destroy@<ws>` |
| Apps | the request file, `systemctl start workbench-apps@<ws>`, which changes the record, then a restart if asked |
| Memory | the request file, `systemctl start workbench-memory@<ws>`, which changes the record, then a restart if asked |
| Quota | `<stateDir>/self-service/quotas/quotas.json`, written in place |
| Open | `Fleet::open_link`: the node's `POST /workspaces/<ws>/open-link`, the agent's `open-link` over vsock, 90 s |
| Connect | a code in memory; `devices.json`; `ssh-keygen -s` with the user CA; a TCP connection to `<ip>:22` |
| Git accounts | a sign-in state in memory; the request file, `systemctl start workbench-forge@<person>`, which exchanges the forge's code or disconnects, as root; `<stateDir>/forges/<forge>/<person>.account.json` |
| Console | `Fleet::console`: the node's console WebSocket, relayed |
| Access check, tunnel | `Fleet::config`, the registry: the owner, the address and the apps |
| Host | `Fleet::nodes_view`, and the list |
| Close, Reopen | `Fleet::set_closed`: `<stateDir>/closed/<node>` |
| Move | `Fleet::ask_move`: the request file, `systemctl start workbench-move@<ws>`, its outcome |

### Live updates

`GET /events` is a server-sent event stream. While anyone listens, the
server collects the state every 2 s. Whenever something changed, it sends
each listener what they may see, as JSON.

A collection runs apart from whatever asks for it. While one runs, every
page and stream gets the last state, so a node slow to answer slows none
of them. Only these wait for a new collection:

- the first collection;
- the answer to an action;
- a page asked for when the last state is over 5 s old and no one looked
  at it since.

All but the first wait at most 3 s.

The hydrated page renders the list and side panels from the stream and
keeps the selection. Without JavaScript, the page is a plain page, current
when loaded.

## Endpoints

| Method | Path | Answer |
|---|---|---|
| `GET` | `/` | the Workspaces page; `?w=<ws>` selects one |
| `GET` | `/events` | event stream of the list |
| `GET` | `/api/workspaces` | the user's workspaces as JSON; all of them for admins, with each one's `node` |
| `GET` | `/w/<ws>/start`, `/w/<ws>/stop`, `/w/<ws>/restart` | confirmation pages |
| `GET` | `/w/<ws>/open/<app>` | the app's open page |
| `POST` | `/api/control` | server function: `ws` and `action` (`start`, `stop`, `restart`); `303` to `/?w=<ws>` from a form |
| `POST` | `/api/open` | server function: `ws`, `app`; `303` to the app's link |
| `POST` | `/api/device-link` | server function: `ws`, `app`; the link and its QR code as JSON |
| `POST` | `/api/desktop-link` | server function: `ws`, `app`; the address that opens the app's desktop app with a fresh link, as JSON |
| `GET` | `/w/<ws>/apps` | the apps page of a workspace made at run time |
| `POST` | `/api/apps` | server function: `ws`, `apps[<i>]`, `restart`; `303` to `/?w=<ws>` |
| `GET` | `/w/<ws>/memory` | the memory page, admins |
| `POST` | `/api/memory` | server function, admins: `ws`, `memory_gib`, `restart`; `303` to `/?w=<ws>` |
| `GET` | `/new` | the New workspace page |
| `POST` | `/api/create` | server function: `name`, `ssh_keys`, `memory_gib`, `disk_gib`, `apps[<i>]`, and an admin's `node`; `303` to `/?w=<ws>` |
| `GET` | `/w/<ws>/destroy` | the Destroy page |
| `POST` | `/api/destroy` | server function: `ws`, `confirm`, the name typed again; `303` to `/` |
| `POST` | `/api/quota` | server function, admins: `user`, `quota`; `303` to `/host` |
| `GET` | `/w/<ws>/console` | the console page |
| `GET` | `/w/<ws>/console/socket` | WebSocket to the node's shared console |
| `GET` | `/host` | the nodes and the quotas, admins |
| `POST` | `/api/node` | server function, admins: `node`, `closed` (`true` closes, `false` reopens); `303` to `/host` |
| `GET` | `/w/<ws>/move` | the Move page, admins |
| `POST` | `/api/move` | server function, admins: `ws`, `node`; `303` to `/host`, or to `/w/<ws>/move?error=<why>` |
| `GET` | `/denied` | the page nginx shows at an app's address it refused |
| `GET` | `/w/<ws>/connect` | the Connect page of the workspace's SSH server, its owner's |
| `GET` | `/w/<ws>/connect/<app>` | the Connect page of an app without an address, its owner's |
| `GET` | `/api/connect` | server function: `ws`, `app`; a new code and the viewer's devices |
| `GET` | `/devices` | the viewer's devices |
| `POST` | `/api/revoke-device` | server function: `id`, `back`; `303` to `back` |
| `GET` | `/forges` | the viewer's Git accounts; `?error=<why>&forge=<id>` says why a connection failed |
| `GET` | `/api/forges` | server function: the fleet's forges, and as whom the viewer connected each |
| `GET` | `/forges/<forge>/connect` | `303` to the forge's sign-in, with a state that works once, for 10 minutes, for the viewer; `?back=` is the UI's page to come back to |
| `GET` | `/forges/<forge>/callback` | where the forge sends the viewer back: their code goes to `workbench-forge@<person>`; `303` to `back`, or `/forges` |
| `POST` | `/api/disconnect-forge` | server function: `forge`; `303` to `/forges` |
| `GET` | `/authz` | on `authz.sock` only, for nginx |
| `GET` | `/connect/install.sh`, `/connect/bin/<file>` | without SSO: the script that sets a computer up, and `workbench-connect` |
| `POST` | `/connect/pair` | without SSO, on `connect.sock`: `{"code", "label"}` for `{"credential", "user", "domain", "hostCa", "expires"}` |
| `POST` | `/connect/cert` | without SSO, with the credential: `{"publicKey"}` for `{"certificate", "validBefore"}` |
| `GET` | `/connect/ssh/<ws>` | without SSO, with the credential: the WebSocket to `<ip>:22` |

`/api/workspaces` gives an owner a workspace like this. An admin also gets
its `node`, and its `state` can also be `moving` or `unreachable`:

```json
{
  "name": "alice",
  "owner": "alice",
  "url": "https://alice.ws.example.com",
  "state": "running",
  "since": "2026-11-16T09:12:00Z",
  "apps": [
    { "id": "t3code", "name": "T3 Code", "url": "https://alice--t3code.ws.example.com", "openLink": true },
    { "id": "herdr", "name": "Herdr", "connect": ["In a terminal: `herdr --remote @host@`"] }
  ],
  "changes": [{ "kind": "packages" }],
  "memoryBytes": 3435973836,
  "bootMemoryBytes": 2147483648,
  "maxMemoryBytes": 17179869184,
  "diskBytes": 68719476736,
  "diskUsedBytes": 44023414784
}
```

## The Nix module

```nix
services.workbench.front = {
  enable = true;
  virtualHost = { forceSSL = true; useACMEHost = "ws.example.com"; };
  admins = [ "alice" ];
  adminGroups = [ "workbench-admins" ];
  oidc = {
    issuerUrl = "https://sso.example.com/realms/example";
    clientId = "workbench";
    clientSecretFile = "/run/secrets/workbench-oidc";
    cookieSecretFile = "/run/secrets/workbench-cookie";
  };
  selfService = {
    enable = true;
    groups = [ "workbench" ];
    quota = 1;
    maxMemoryGiB = 16;
    maxDiskGiB = 128;
    apps = [ "t3code" ];
    # Prints the workspace's secret environment for an owner; fails or
    # prints nothing when there is none.
    environmentCommand = "/run/current-system/sw/bin/workspace-env";
    # Exits 0 while an owner may keep their workspaces.
    ownerCommand = "/run/current-system/sw/bin/workspace-owner";
  };
};
```

The front and every node import `services.workbench.fleet` alike. A host
on its own also imports `services.workbench.node`. See the README and
[multi-node.md](multi-node.md). The front module sets up:

- `workbench-web.service`, with `WORKBENCH_FRONT`;
- oauth2-proxy;
- the nginx virtual host for `<domain>`, with `/connect/` outside single
  sign-on;
- the nginx virtual host for every app, with `auth_request`;
- the SSH CAs;
- the group of the local node's API;
- the polkit rule.

A front always has the web UI.

The Keycloak client is a confidential OIDC client with:

- one redirect URI, `https://<domain>/oauth2/callback`;
- a mapper that puts the LDAP uid in `preferred_username`;
- a group membership mapper, `full.path=false`, in the ID token and
  userinfo.

A sign-in that starts at a workspace's address comes back through that
callback, then to the workspace.

`environmentCommand` and `ownerCommand` run as root on the front, with the
owner as their one argument. The front decides what a credential is and
where people are listed; the module knows neither.

## Tests

- Rust:
  - the authorization rule, the `authz` answer and its cookie filter;
  - the state derivation, what waits for a restart, and each app's stage;
  - the open link check;
  - the console fan-out;
  - the pages and server functions, against a fake front;
  - apps without an address, and oneshot ones;
  - the host key and its certificate;
  - codes that work once and not for long;
  - credentials that expire, are revoked and are kept as hashes;
  - certificates for the person by name;
  - the tunnel, end to end, refusing another person's credential, a
    revoked one or none, and a VM that doesn't run;
  - the name rule, the SSH key check, the quota, the request's validation
    and the address picked.
- `workbench-connect`: what it tells ssh, the include it puts first, and
  when it renews its certificate.
- Rust, against fake nodes:
  - the list merging every node, with Moving and Unreachable and what an
    unreachable node last said;
  - nodes for admins only;
  - the access check and the tunnel from the registry while a node's API
    is down;
  - New workspace's nodes and the admin's pick;
  - Close and Reopen;
  - Move, its refusals and its outcome;
  - the console relayed.
- NixOS, `checks.workspaces`, a host on its own. It has OpenLDAP with the
  users and groups, Dex reading it with its LDAP connector, oauth2-proxy
  and the UI, so groups come from the directory as in production. It
  signs in as alice and as bob, and checks:
  - each reaches only their own workspace and gets 403 on the other's;
  - the app never sees the SSO cookie;
  - stop survives a reboot of the unit's condition;
  - opening an app redirects to a link on its origin.

  For self-service, it checks:
  - alice, in the group, creates a workspace and reaches its app;
  - she takes the app away, which waits for a restart and goes with it,
    and adds it back;
  - a config from before apps gets its app back;
  - bob, outside the group, can't create;
  - the quota refuses alice's second;
  - a failing credential command refuses the request;
  - taking alice out of the group cuts her off at the next refresh, and
    the timer stops her VM.
- NixOS, from a terminal:
  - alice and bob, as users of the client, set their computers up with a
    code from the Connect page, by `install.sh`;
  - `ssh <ws>.<domain>` reaches each one's workspace through the tunnel,
    by certificates both ways;
  - bob's credential doesn't reach alice's workspace, nor does it once he
    revoked it;
  - in both guests, herdr's server and herdr-core's core run;
  - `herdr machine add` and `herdr --machine` reach the server without a
    terminal;
  - `hc ls` over SSH sees the core the unit started;
  - a pane or terminal of each has the workspace's environment and
    secrets.
- NixOS, across machines: `checks.multi-node` gives its front the same
  OpenLDAP, Dex and oauth2-proxy, and a client. It checks:
  - signed in, bob reaches an app of his workspace on `b` through the
    front's nginx, and its SSH server through workbench-connect's tunnel;
  - an admin's pick in New workspace lands on `b`;
  - with `b`'s `workbench-node` stopped, its workspaces are Unreachable in
    `/api/workspaces`, and their apps still answer;
  - with `b` closed on the host page, a new workspace goes to `a`;
  - Move from the UI takes one from `b` to `a`, with its data.

## Later

- Credentials issued on demand, through the credential provider's own
  API, instead of a command that reads them.
- A page per workspace, with tabs: Console, then secrets, SSH keys, port
  previews and the NixOS config. The name in the panel links to it.
- A terminal in the UI, like the console's, for an app without an
  address, besides the person's own.
- workbench-connect for macOS and Windows.

## Open

- Whether cloud-hypervisor's serial socket takes more than one client.
  The shared console doesn't need it, but `workbench console` without
  `workbench-node` does.
- T3 Code's `serve` and `openLink` are the workbench module's, around
  `t3 serve` and `t3 auth pairing create --json`. t3code-nix's NixOS
  module is for a shared host, with one server per person.
- An app can't use paths under `/oauth2/`, because oauth2-proxy has them.
- An app's own clients get in with what the app checks itself. Anyone on
  the network reaches the app's sign-in. A T3 Code session lasts 30 days
  and outlives its person's access to the workspace. The workbench doesn't
  revoke T3 Code's sessions when someone leaves; T3 Code's settings and
  `t3 auth session revoke` do. A workspace made at run time is stopped all
  the same when its owner leaves.
- A device's credential stands in for single sign-on for up to 7 days
  after the person last signed in to the UI. Someone removed from the
  directory, or from a group, keeps the way in from a terminal until then,
  with the groups single sign-on last gave them, unless their device is
  revoked. Only its person revokes it. The reconciliation timer still
  stops their workspaces made at run time.
- `ProxyCommand workbench-connect tunnel %h` hands the host name to a
  shell, as any `ProxyCommand` with `%h` does. OpenSSH 9.6 and later, and
  the distributions' fixes for CVE-2023-51385, refuse a name with shell
  characters first. An older ssh doesn't.
- A computer whose `herdr` or `hc` is of another generation than the
  workspace's offers to copy its own into the guest's `~/.local/bin`,
  apart from the version the host decides. herdr asks in a terminal and
  refuses without one. `hc machine add --install` copies it without
  asking.
- The name rule is a prefix. Someone whose slug is `samuel` may take
  `samuel-silva` before `samuel.silva` does. Names are first come.
