# T3 threads in roots of their own: two threads install packages that
# conflict, each sees its own across entries and a restart, project layers,
# commands outside a thread run as they are, old threads go, and T3 Code
# runs its shell and agents through wb-thread-exec.
{
  pkgs,
  flake,
  ...
}:
let
  inherit (pkgs) lib;

  sshKey = pkgs.runCommand "threads-test-ssh-key" { nativeBuildInputs = [ pkgs.openssh ]; } ''
    mkdir $out
    ssh-keygen -q -t ed25519 -N "" -C test -f $out/id
  '';

  # Two packages that conflict, as libcurl4-gnutls-dev and
  # libcurl4-openssl-dev do: the guest has no network.
  probe =
    name: other:
    pkgs.runCommand "wb-probe-${name}.deb" { nativeBuildInputs = [ pkgs.dpkg ]; } ''
      mkdir -p pkg/DEBIAN pkg/usr/share/wb-probe
      cat > pkg/DEBIAN/control <<EOF
      Package: wb-probe-${name}
      Version: 1.0
      Architecture: all
      Maintainer: workbench <workbench@example.com>
      Conflicts: wb-probe-${other}
      Description: probe ${name}
      EOF
      echo ${name} > pkg/usr/share/wb-probe/which
      dpkg-deb --root-owner-group --build pkg $out
    '';
  debs = pkgs.linkFarm "wb-probe-debs" [
    {
      name = "a.deb";
      path = probe "a" "b";
    }
    {
      name = "b.deb";
      path = probe "b" "a";
    }
  ];
in
pkgs.testers.runNixOSTest {
  name = "threads";

  nodes.host = {
    imports = [ flake.nixosModules.default ];
    virtualisation = {
      memorySize = 6144;
      cores = 4;
      diskSize = 30720;
      # The store is an overlay here. Without this a directory can have the
      # inode number of a file on another device; virtiofs shows the guest
      # one device, and its cp takes the two for hard links.
      fileSystems."/nix/store".options = [ "xino=on" ];
    };
    environment.systemPackages = [ pkgs.openssh ];

    services.workbench = {
      front = {
        enable = true;
        virtualHost = { };
        oidc = {
          issuerUrl = "https://sso.example.com/realms/example";
          clientSecretFile = "${pkgs.writeText "client-secret" "secret"}";
          cookieSecretFile = "${pkgs.writeText "cookie-secret" "0123456789abcdef0123456789abcdef"}";
        };
      };
      node = {
        enable = true;
        name = "host";
        network.externalInterface = "eth1";
      };
      fleet = {
        domain = "ws.test";
        nodes.host = {
          subnet = "10.232.0";
          wireguard.address = "10.231.0.10";
        };
        memory = {
          bootMiB = 2048;
          maxGiB = 3;
        };
        workspaces.alice = {
          node = "host";
          owner = "alice";
          ip = "10.232.0.10";
          diskGiB = 16;
          cpus = 2;
          sshAuthorizedKeys = [ (builtins.readFile "${sshKey}/id.pub") ];
          extraPackages = [
            debs
            pkgs.bubblewrap
            # The base has no mount.
            pkgs.util-linux
            pkgs.strace
          ];
        };
      };
    };
  };

  testScript = ''
    import shlex

    ssh_opts = "-i /root/id -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=30 -o BatchMode=yes"
    threads = "/run/workspace/config/app/threads/bin"
    exec_ = f"{threads}/wb-thread-exec"
    debs = "${debs}"

    start_all()
    host.succeed("test -c /dev/kvm || (echo 'this test needs nested KVM' >&2; false)")
    host.succeed("install -m 0600 ${sshKey}/id /root/id")

    def guest(cmd, check=True):
        run = host.succeed if check else host.fail
        return run(f"ssh -n {ssh_opts} alice@10.232.0.10 {shlex.quote(cmd)}")

    def thread(id, cmd, check=True):
        return guest(f"T3CODE_THREAD_ID={id} {exec_} bash -c {shlex.quote(cmd)}", check)

    # The guest copies the app's closure first.
    def booted():
        host.wait_until_succeeds(f"ssh {ssh_opts} alice@10.232.0.10 true", timeout=900)
        guest("timeout 900 sh -c 'until systemctl is-active workspace-agent.service workspace-app-t3code.service; do sleep 5; done'")

    host.wait_for_unit("workbench@alice.service")
    booted()

    with subtest("two threads install packages that conflict, each its own"):
        guest("test -e /etc/wb/threads")
        thread("a", f"sudo apt-get install -y {debs}/a.deb")
        thread("b", f"sudo apt-get install -y {debs}/b.deb")
        assert thread("a", "cat /usr/share/wb-probe/which").strip() == "a"
        assert thread("b", "cat /usr/share/wb-probe/which").strip() == "b"
        thread("a", "dpkg -s wb-probe-a >/dev/null && ! dpkg -s wb-probe-b 2>/dev/null")
        thread("b", "dpkg -s wb-probe-b >/dev/null && ! dpkg -s wb-probe-a 2>/dev/null")
        # In one root, they would.
        thread("a", f"! sudo dpkg -i {debs}/b.deb")
        guest("test ! -e /usr/share/wb-probe")

    with subtest("dpkg flushes no file it installs, as the base asks"):
        def flushed(option=""):
            trace = "${lib.getExe pkgs.strace} -f -y -e trace=fsync,fdatasync -o /tmp/dpkg.trace"
            thread("a", f"sudo {trace} dpkg {option} -i {debs}/a.deb && sudo chmod a+r /tmp/dpkg.trace")
            return thread("a", "grep -c /usr/share/wb-probe/ /tmp/dpkg.trace || true").strip() != "0"

        assert flushed("--no-force-unsafe-io")
        assert not flushed()

    with subtest("a thread's command runs as its caller, where they are, with their environment"):
        probe = "id -u; id -g; pwd; printf '%s\\n' \"$FOO\"; printenv T3CODE_THREAD_ID; cat /proc/self/cgroup"
        # From one session, as is its cgroup.
        outside, inside = guest(
            f"cd /tmp && export FOO='a b' T3CODE_THREAD_ID=a"
            f" && sh -c {shlex.quote(probe)} && echo --"
            f" && {exec_} sh -c {shlex.quote(probe)}"
        ).split("--\n")
        assert inside == outside, (inside, outside)
        assert guest(f"T3CODE_THREAD_ID=a {exec_} printf '<%s>' 'x y' z") == "<x y><z>"
        guest(f"T3CODE_THREAD_ID=a {exec_} sh -c 'exit 7'; test $? = 7")
        assert thread("a", "id -un").strip() == "alice"
        assert thread("a", "getent passwd $(id -u) | cut -d: -f7").strip() == "/bin/bash"
        # The base's accounts stay, for the packages that chown to them.
        thread("a", "getent passwd _apt && getent group adm")
        thread("a", "sudo -n true && test -x /usr/sbin/policy-rc.d && test ! -e /etc/NIXOS")

    with subtest("a thread's commands can sandbox, in a mount namespace all its entries share"):
        assert thread("a", "unshare --user --map-root-user id -u").strip() == "0"
        bwrap = "${lib.getExe pkgs.bubblewrap} --unshare-all --ro-bind / / --proc /proc --dev /dev"
        assert thread("a", f"{bwrap} cat /usr/share/wb-probe/which").strip() == "a"
        thread("a", "sudo ${pkgs.util-linux}/bin/mount -t tmpfs tmpfs /mnt && sudo touch /mnt/a")
        thread("a", "test -e /mnt/a")
        thread("b", "test ! -e /mnt/a")
        guest("test ! -e /mnt/a")
        # Its / is its root, with none of the guest's mounts under it.
        assert thread("a", "findmnt -n -o FSTYPE /").strip() == "overlay"
        thread("a", "! findmnt -rno TARGET | grep ^/run/wb")
        guest("mountpoint -q /run/wb/threads/a && test -e /etc/NIXOS")
        # What the guest mounts later shows, as it did.
        guest("mkdir ~/later && sudo mount -t tmpfs tmpfs ~/later && sudo touch ~/later/x")
        thread("a", "test -e ~/later/x")
        guest("sudo umount ~/later && rmdir ~/later")
        # Mounted by a wb-thread-exec from before namespaces.
        guest("sudo umount /run/wb/namespaces/a")
        assert thread("a", "cat /usr/share/wb-probe/which").strip() == "a"
        guest(
            f"{{ T3CODE_THREAD_ID=n3 {exec_} true & p1=$!; T3CODE_THREAD_ID=n4 {exec_} true & p2=$!;"
            f" T3CODE_THREAD_ID=n3 {exec_} true & p3=$!; }} && wait $p1 && wait $p2 && wait $p3"
        )

    with subtest("without a thread, a command runs as it is"):
        guest(f"{exec_} test -e /etc/NIXOS")
        # But for what a shell script sets.
        env = "env | grep -v -e ^SHLVL= -e ^_= | sort"
        outside, inside = guest(f"{env} && echo -- && {exec_} sh -c {shlex.quote(env)}").split("--\n")
        assert inside == outside, (inside, outside)
        guest(f"T3CODE_THREAD_ID= {exec_} test -e /etc/NIXOS")

    layers = "/var/lib/wb/layers"

    def within(dir, id, cmd):
        return guest(f"cd {dir} && T3CODE_THREAD_ID={id} {exec_} bash -c {shlex.quote(cmd)}")

    def setup_script(dir, text):
        guest(f"mkdir -p {dir}/.git {dir}/.workbench && printf '%s\\n' {shlex.quote(text)} > {dir}/.workbench/setup")

    def layer_dirs():
        return int(guest(f"sudo find {layers} -mindepth 1 -maxdepth 1 -type d | wc -l").strip())

    def runs():
        return int(guest(f"sudo sh -c 'cat {layers}/*.log' | grep -c '^ran$' || true").strip())

    with subtest("a project's threads start on the layer its .workbench/setup builds, once"):
        setup_script("~/proj", f"#!/bin/sh\necho ran\napt-get install -y {debs}/a.deb")
        guest(
            f"cd ~/proj/.workbench"
            f" && {{ T3CODE_THREAD_ID=p1 {exec_} true & p1=$!; T3CODE_THREAD_ID=p2 {exec_} true & p2=$!; }}"
            f" && wait $p1 && wait $p2"
        )
        for id in ["p1", "p2"]:
            assert within("~/proj", id, "cat /usr/share/wb-probe/which").strip() == "a"
        assert layer_dirs() == 1
        assert runs() == 1
        key = guest("sudo cat /var/lib/wb/threads/p1/layer").strip()
        assert key == guest("sudo cat /var/lib/wb/threads/p2/layer").strip()
        guest(f"sudo test ! -e {layers}/{key}/upper/var/lib/apt/lists")
        guest(f"sudo test ! -e {layers}/{key}/upper/tmp/setup")
        guest(f"sudo test ! -e {layers}/{key}/upper/home")
        guest("test ! -e /usr/share/wb-probe")

    with subtest("what a thread installs over its layer is its own"):
        within("~/proj", "p2", f"sudo apt-get install -y {debs}/b.deb")
        assert within("~/proj", "p2", "cat /usr/share/wb-probe/which").strip() == "b"
        assert within("~/proj", "p1", "cat /usr/share/wb-probe/which").strip() == "a"

    with subtest("an edited script makes a new layer, and the old threads keep theirs"):
        setup_script("~/proj", f"#!/bin/sh\necho ran\napt-get install -y {debs}/b.deb")
        assert within("~/proj", "p3", "cat /usr/share/wb-probe/which").strip() == "b"
        assert within("~/proj", "p1", "cat /usr/share/wb-probe/which").strip() == "a"
        assert layer_dirs() == 2
        assert runs() == 2

    with subtest("a script that fails leaves its threads with no layer, and isn't run again"):
        setup_script("~/broken", "echo ran; exit 3")
        within("~/broken", "f1", "! dpkg -s wb-probe-a 2>/dev/null")
        within("~/broken", "f2", "! dpkg -s wb-probe-a 2>/dev/null")
        assert runs() == 3
        guest(f"sudo sh -c 'cat {layers}/*.log' | grep -q '^== exit 3$'")
        assert layer_dirs() == 2
        for id in ["f1", "f2"]:
            assert guest(f"sudo cat /var/lib/wb/threads/{id}/layer").strip() == ""

    with subtest("outside a repository, or in one with no script, a thread has no layer"):
        guest("mkdir -p ~/plain/.git")
        within("~/plain", "n1", "! dpkg -s wb-probe-a 2>/dev/null")
        within("/tmp", "n2", "! dpkg -s wb-probe-a 2>/dev/null")
        for id in ["n1", "n2"]:
            assert guest(f"sudo cat /var/lib/wb/threads/{id}/layer").strip() == ""

    with subtest("a thread keeps its root, its base and its layer across a restart"):
        base = guest("sudo cat /var/lib/wb/threads/a/base").strip()
        guest(f"sudo test -f /var/lib/wb/bases/{base.split('/')[-1]}")
        host.succeed("workbench restart alice")
        booted()
        assert thread("a", "cat /usr/share/wb-probe/which").strip() == "a"
        assert thread("b", "cat /usr/share/wb-probe/which").strip() == "b"
        assert thread("p1", "cat /usr/share/wb-probe/which").strip() == "a"
        assert thread("p3", "cat /usr/share/wb-probe/which").strip() == "b"
        assert layer_dirs() == 2

    with subtest("threads not entered for 30 days go, with the bases no thread is on"):
        guest("sudo mkdir /var/lib/wb/threads/old /var/lib/wb/threads/recent")
        guest("sudo touch -d '31 days ago' /var/lib/wb/threads/old /var/lib/wb/threads/b")
        guest("sudo touch /var/lib/wb/bases/x-unused.sqfs")
        guest(f"sudo mkdir -p {layers}/x-unused/upper && sudo touch {layers}/x-unused.log")
        guest(f"sudo touch -d '8 days ago' {layers}/x-unused.lock {layers}/{key}.lock")
        thread("c", "true")
        guest(f"sudo test ! -e {layers}/x-unused")
        guest(f"sudo test ! -e {layers}/x-unused.log")
        guest(f"sudo test ! -e {layers}/x-unused.lock")
        guest(f"sudo test -d {layers}/{key}/upper")
        guest("sudo test ! -e /var/lib/wb/threads/old")
        guest("sudo test ! -e /var/lib/wb/bases/x-unused.sqfs")
        guest("sudo test -d /var/lib/wb/threads/recent")
        # Mounted since the restart.
        guest("sudo test -d /var/lib/wb/threads/b")
        guest(f"sudo test -f /var/lib/wb/bases/{base.split('/')[-1]}")

    with subtest("T3 Code runs its shell and agents in their thread"):
        pid = guest("systemctl show -P MainPID workspace-app-t3code.service").strip()
        env = dict(
            line.split("=", 1)
            for line in guest(f"sudo cat /proc/{pid}/environ | tr '\\0' '\\n'").splitlines()
            if "=" in line
        )
        assert env["SHELL"] == f"{threads}/wb-shell", env["SHELL"]
        assert env["T3CODE_TERMINAL_SHELL"] == f"{threads}/wb-shell"
        # The server says it loaded the policy once it is up.
        t3 = "T3CODE_HOME=~/.t3 timeout 60 /run/workspace/config/app/sw/bin/t3 policy show"
        guest(f"timeout 300 sh -c 'until {t3} | grep -q \"loaded this policy\"; do sleep 2; done'")
        policy = guest(t3)
        assert "Managed by workbench" in policy, policy
        assert "loaded this policy" in policy, policy
        assert "-workbench-threads/bin/wb-codex" in policy, policy
        assert "-workbench-threads/bin/wb-claude" in policy, policy
        assert thread("a", f"{threads}/wb-shell -c 'cat /usr/share/wb-probe/which'").strip() == "a"
        # Outside a thread, the guest's own login shell.
        login = guest("getent passwd $(id -u) | cut -d: -f7").strip()
        assert guest(f"{threads}/wb-shell -c 'echo $0'").strip() == login
        path = shlex.quote(env["PATH"])
        for agent in ["claude", "codex"]:
            guest(f"T3CODE_THREAD_ID=a PATH={path} {threads}/wb-{agent} --version")
  '';
}
