# The fleet

This guide shows how workbench runs on several machines: what each part
does, and what people and admins see of it. The specification,
[multi-node.md](multi-node.md), has the decisions behind it and every
request and file.

The pictures come from `checks.multi-node`. It has a front, nodes `a` and
`b`, and made-up people: `alice` and `bob` own workspaces, and `carol` is
an admin. `nix run .#screenshots` takes them again into `docs/fleet`.

- [A front and its nodes](#a-front-and-its-nodes)
- [Three machines](#three-machines)
- [What people see](#what-people-see)
- [Where a new workspace goes](#where-a-new-workspace-goes)
- [Starting a workspace](#starting-a-workspace)
- [A node that doesn't answer](#a-node-that-doesnt-answer)
- [Closing a node](#closing-a-node)
- [Moving a workspace](#moving-a-workspace)
- [From a terminal](#from-a-terminal)
- [From one host to a fleet](#from-one-host-to-a-fleet)

## A front and its nodes

```mermaid
flowchart TB
    people(["people: a browser, a terminal"])
    subgraph front["front"]
        direction LR
        nginx["nginx, oauth2-proxy"] --> web["workbench-web"]
        api["workbench-front<br/>the registry, CAs, secrets"]
    end
    subgraph a["node a: 10.232.0.0/24"]
        na["workbench-node<br/>VMs and disks"]
    end
    subgraph b["node b: 10.232.1.0/24"]
        nb["workbench-node<br/>VMs and disks"]
    end
    people -- HTTPS --> front
    front <-- WireGuard --> a
    front <-- WireGuard --> b
```

The front is the one machine people reach. It signs them in and serves
the UI and every app's address. It also keeps everything that decides:

- the registry of who owns each workspace and which node it is on
- the SSH CAs and host keys
- the secrets
- the paired computers
- the quotas

A node runs workspaces' VMs and keeps their disks. Only the front reaches
it. The front tells it what each start needs, at every start.

WireGuard joins them hub and spoke, on `wg-workbench`, UDP port 51820.
Each node is a peer of the front and of nothing else, so nodes never
reach each other. A node keeps its tunnel up, so the front needs no
node's address. Two APIs run through the tunnel:

| API | Port | Who asks it |
|---|---|---|
| `workbench-node`, on each node | TCP 7910 | the UI |
| `workbench-front`, on the front | TCP 7911 | each node, for its starts |

The front and its nodes are one build, deployed together. Each request
between them carries the package's build, and a request from another
build is refused.

A host on its own is a front and a node on one machine. It reaches its
node through Unix sockets, without WireGuard.

## Three machines

[examples/fleet](../examples/fleet) is a fleet of three machines: the
front, and nodes `a` and `b`. Each is a `nixosConfiguration` of its own.
`checks.fleet` evaluates them, so they stay valid for the module.

```text
examples/fleet/
├── flake.nix     # nixosConfigurations.front, .a and .b
├── fleet.nix     # the same on every machine
├── front.nix     # the front's role
├── node-a.nix    # node a's
├── node-b.nix    # node b's
└── hardware/     # each machine's hardware-configuration.nix: yours
```

Every machine imports the module, the one fleet, its role and its
hardware:

```nix
# flake.nix
machine = name: nixpkgs.lib.nixosSystem {
  system = "x86_64-linux";
  modules = [
    workbench.nixosModules.default
    ./fleet.nix            # the same on every machine
    ./${name}.nix          # this machine's role
    ./hardware/${name}.nix
  ];
};
nixosConfigurations = {
  front = machine "front";
  a = machine "node-a";
  b = machine "node-b";
};
```

The fleet is what all machines must agree on: the domain, the tunnel,
the nodes and the workspaces. A machine learns of the others only from
it. So the fleet is one file, imported alike and deployed to all of them.

```nix
# fleet.nix, in short
services.workbench.fleet = {
  domain = "ws.example.com";
  front.wireguard = {
    publicKey = "FRONT_PUBLIC_KEY=";
    endpoint = "front.example.com:51820";   # where nodes reach the front
  };
  nodes = {
    a = { subnet = "10.232.0"; wireguard = { address = "10.231.0.10"; publicKey = "A_PUBLIC_KEY="; }; };
    b = { subnet = "10.232.1"; wireguard = { address = "10.231.0.11"; publicKey = "B_PUBLIC_KEY="; }; };
  };
  workspaces = {
    alice = { node = "a"; owner = "alice"; ip = "10.232.0.10"; };
    bob = { node = "b"; owner = "bob"; ip = "10.232.1.10"; };
  };
};
```

A role is what only one machine has. The front has the UI, single
sign-on, the certificate and self-service. A node has its name, the
interface its workspaces go out through, and its own private key.

```nix
# front.nix, in short
services.workbench.front = {
  enable = true;
  virtualHost = { forceSSL = true; useACMEHost = "ws.example.com"; };
  wireguard.privateKeyFile = "/run/secrets/wireguard";
  oidc = { … };
  selfService = { … };
};

# node-a.nix
services.workbench.node = {
  enable = true;
  name = "a";                                # its name in the fleet's nodes
  network.externalInterface = "enp6s0";
  wireguard.privateKeyFile = "/run/secrets/wireguard";
};
```

| | `fleet.nix`, every machine | `front.nix` | `node-*.nix` |
|---|---|---|---|
| Domain, apps, packages, workspaces and their nodes | ✓ | | |
| Each node's subnet and tunnel address | ✓ | | |
| WireGuard | every public key, the front's endpoint | its private key | its private key |
| Web UI, single sign-on, certificate, self-service | | ✓ | |
| Its name, the workspaces' NAT interface | | | ✓ |

### Keys

Each machine has a WireGuard key pair. The private key stays on the
machine, in a file `systemd-network` can read, such as a sops secret.
The public key goes in the fleet:

```sh
wg genkey | tee wireguard.key | wg pubkey   # the public key, for fleet.nix
```

### Deploying

Deploy all three from one commit and one `flake.lock`. Each request
between the front and a node carries the package's build, and both sides
refuse a request from another build. A node left behind keeps running
its VMs. It takes no new workspace, and its starts wait until it catches
up.

```sh
nixos-rebuild switch --flake .#front --target-host root@front.example.com
nixos-rebuild switch --flake .#a --target-host root@node-a.example.com
nixos-rebuild switch --flake .#b --target-host root@node-b.example.com
```

Each node brings `wg-workbench` up to the front's endpoint and keeps it
up. The front takes each node as a peer by its public key. `alice`
starts on `a` and `bob` on `b`, and each asks the front for its start.
On the front, `wg show wg-workbench` shows a handshake with each node,
and the host page has a section for each:

![The host page, for an admin: a section per node, with its state, memory, disk and workspaces, Close, and Move… on each workspace made in the UI](fleet/host.png)

A declared workspace has no Move… there: its node is its `node` in Nix.

### Another node

To plug in node `c`:

1. Make a key pair on it.
2. In `fleet.nix`, add `nodes.c` with a subnet and a tunnel address no
   other node has.
3. Add a `node-c.nix` with `name = "c"`.
4. Add `c = machine "node-c";` to the flake.
5. Deploy every machine.

The front then peers with `c`, and the host page shows it once it
answers. New workspaces may go there from then on. No existing workspace
moves by itself.

The front may be a node too. Add `nodes.front` to the fleet, and turn
`node` on in `front.nix` with `name = "front"`. The front then reaches
its own node through Unix sockets, without WireGuard. A host on its own
is exactly that, with no other node and no key at all.

## What people see

Owners see nothing of nodes. Their workspaces are where they always
were. A workspace being moved shows Moving, and one whose node doesn't
answer shows Unreachable.

![alice's workspaces, as an owner sees them](fleet/list.png)

Admins see every workspace. Its panel shows its node and address.

![carol, an admin: bob's workspace, on node b](fleet/panel-admin.png)

## Where a new workspace goes

A workspace made in the UI goes to the node an admin picks in New
workspace. Without a pick, it goes to the open node with the most free
memory: its `MemAvailable`, less what no workspace grows into.

That node must have free:

- the workspace's boot memory
- its disk size, on disk
- as much memory as the workspace may grow to

Otherwise the request is refused. The node is picked once, when the
workspace is made, and kept in the registry.

Owners pick nothing. An admin's New workspace lists every node with its
free memory, its workspaces' total maximum and its free disk. The node
placement would take is preselected. A closed node, a node that doesn't
answer and a node of another build can't be picked.

![New workspace, for an admin: Node, with each node's free memory, how far its workspaces may grow together and its free disk](fleet/new-admin.png)

A declared workspace's node is its `node` in the fleet, with an `ip` in
that node's subnet.

## Starting a workspace

Every start asks the front. The front answers a node only for that
node's own workspaces, and only from its tunnel address:

```mermaid
sequenceDiagram
    participant N as node: workbench run
    participant F as front: workbench-front
    N->>F: POST /start/<ws>, as root, from its WireGuard address
    F->>F: the registry: <ws> is on this node, and not moving away?
    F-->>N: its record, its secrets, its host key and a certificate, the user CA
    N->>N: the shares in a tmpfs, then cloud-hypervisor
```

A node holds a workspace's secrets only while it runs, in its runtime
directory, never on its disk. If the front refuses a start or can't be
reached, the node tries again every 10 seconds. A node that reboots
while its front is down waits, with its workspaces, until the front is
back.

## A node that doesn't answer

Its workspaces show Unreachable, and their actions wait. Their apps
still answer while their VMs run, because the front checks who may open
an app in its registry, not on the node. The tunnel to SSH refuses,
since the front can't tell whether their VMs run.

![bob's workspace, whose node doesn't answer, as bob sees it: Unreachable, its actions waiting](fleet/unreachable.png)

![The host page: node b doesn't answer, and says why](fleet/host-unreachable.png)

## Closing a node

An admin closes a node on the host page. A closed node keeps running
what it has, and takes neither new workspaces nor moves until Reopen.
The front keeps it closed across reboots, in
`/var/lib/workbench/closed/<node>`.

To empty a node, for maintenance or to unplug it, close it and move its
workspaces away.

![The host page: node b closed, and Reopen b](fleet/host-closed.png)

## Moving a workspace

An admin moves a workspace made in the UI to an open node of the same
build. Either use Move… on the host page, or run
`workbench move <ws> <node>` on the front.

![Move…: the open nodes of the same build it may go to, with their free memory and disk](fleet/move.png)

`workbench-move@<ws>` runs the move on the front, in phases the registry
keeps. A front that restarts in the middle picks the move up where it
was.

```mermaid
flowchart LR
    reserve["reserve<br/>an address on the destination"] --> stop["stop<br/>on the source"] --> copy["copy<br/>the disk's data, sha256 on both sides"] --> switch["switch<br/>the record's node and address"] --> start["start<br/>on the destination"] --> clean["clean up<br/>the source's disk"]
```

When a move fails:

- Before the switch, it goes back. The destination's copy is deleted,
  and the workspace starts again on the source if it ran.
- At the start on the destination, it switches back first, then goes
  back the same way.
- If the front restarts in the middle, the move goes back when it was
  before the switch, and goes on when it was after it.

The source's disk is deleted last. Only the disk's data travels, through
the front. 40 GiB at 1 Gb/s takes about 6 minutes, and the workspace is
down and shows Moving for that time.

![A workspace being moved: down, its actions waiting until it's there](fleet/moving.png)

A move gives the workspace an address in the new node's subnet. The
guest reads it from `workspace.json` as it boots.

A declared workspace moves when its `node` and `ip` change in Nix. At
the deploy, the front finds its disk on another node and moves it
through the same phases.

## From a terminal

People reach a workspace's SSH server through the front, from their own
computer, with nothing but HTTPS between them. The workspace's Connect
page makes a pairing code. `workbench-connect`, a static binary, trades
that code for a credential of that computer's.

![A workspace's Connect page: the pairing command](fleet/connect.png)

```mermaid
sequenceDiagram
    participant S as ssh, workbench-connect
    participant F as front: workbench-web
    participant V as the VM's sshd, on its node
    S->>F: POST /connect/cert, the credential
    F-->>S: the computer's key signed by the user CA, for 8 hours
    S->>F: WebSocket /connect/ssh/<ws>, the credential
    F->>F: the device, the owner, the VM runs: the registry's address
    F->>V: TCP to <ip>:22, through the node's tunnel
    S-->>V: SSH, end to end: the user certificate, the host's from the host CA
```

The front passes the session's bytes and can't read them. While the
tunnel is open, the front checks the device and the owner again every 30
seconds. Your devices lists the paired computers and can revoke them.
Revoking a computer ends its sessions.

![Your devices: the computers paired](fleet/devices.png)

## From one host to a fleet

A host on its own already is a front and a node. Its first deploy as a
fleet makes a record of each workspace made in its UI, and restarts no
VM. A host that becomes the node of a new front moves its configs there
with `workbench front import`. The README's [From one host to a front
and a node](../README.md#from-one-host-to-a-front-and-a-node) has the
steps.
