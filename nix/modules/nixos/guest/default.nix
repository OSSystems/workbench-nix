# What makes a NixOS system a workspace. The host shares the closure of
# its packages and apps, the workspace's settings and its secrets over
# virtiofs; at every boot this module mounts them, copies the closure into
# the guest's own store, and sets the network, the owner, SSH and the agent
# up from them. The agent runs the apps. Everything else is the owner's: it is imported by the system the
# host builds for a new disk, and by the flake the owner rebuilds after.
{
  config,
  lib,
  pkgs,
  modulesPath,
  ...
}:

let
  configDir = "/run/workspace/config";
  secretsDir = "/run/workspace/secrets";
  hostStore = "/run/workspace/host/nix/store";
  workspaceJSON = "${configDir}/workspace.json";
  # Who the system's configuration says lingers, or not: the owner's choice.
  lingerJSON = pkgs.writeText "workspace-linger.json" (
    builtins.toJSON (
      lib.mapAttrs (_: u: u.linger) (lib.filterAttrs (_: u: u.linger != null) config.users.users)
    )
  );
  app = "${configDir}/app";
  jq = lib.getExe pkgs.jq;

  share = tag: {
    device = tag;
    fsType = "virtiofs";
    options = [
      "ro"
      "nodev"
      "nosuid"
    ];
  };

  template = pkgs.runCommand "workspace-nixos-template" { } ''
    mkdir $out
    substitute ${./template/flake.nix} $out/flake.nix \
      --replace-fail @release@ ${config.system.nixos.release}
    substitute ${./template/configuration.nix} $out/configuration.nix \
      --replace-fail @stateVersion@ ${config.system.stateVersion}
  '';

  # Copies store paths from the host's share into /nix/store, which NixOS
  # mounts read-only; the remount stays in this unit's mount namespace.
  copyPaths = pkgs.writeShellScript "workspace-copy-paths" ''
    set -eu
    if ${pkgs.util-linux}/bin/mountpoint -q /nix/store; then
      ${pkgs.util-linux}/bin/mount -o remount,bind,rw /nix/store
    fi
    for path in "$@"; do
      echo "copying $path"
      rm -rf "$path"
      cp -a "${hostStore}/''${path#/nix/store/}" "$path"
    done
  '';

in
{
  imports = [ (modulesPath + "/profiles/qemu-guest.nix") ];

  boot = {
    loader = {
      systemd-boot.enable = lib.mkDefault true;
      efi.canTouchEfiVariables = lib.mkDefault false;
      timeout = lib.mkDefault 1;
    };
    growPartition = true;
    kernelParams = [ "console=ttyS0" ];
    kernelModules = [
      "virtiofs"
      "virtio_mem"
    ];
  };

  fileSystems = {
    "/" = {
      device = "/dev/disk/by-label/nixos";
      fsType = "ext4";
      autoResize = true;
    };
    "/boot" = {
      device = "/dev/disk/by-label/ESP";
      fsType = "vfat";
      options = [
        "fmask=0077"
        "dmask=0077"
      ];
    };
    ${configDir} = share "config";
    ${secretsDir} = share "secrets";
    ${hostStore} = share "store";
  };

  networking = {
    hostName = lib.mkDefault "";
    useDHCP = false;
    useNetworkd = true;
    # The host decides what reaches a workspace and what it reaches.
    firewall.enable = lib.mkDefault false;
  };

  nix.settings.experimental-features = [
    "nix-command"
    "flakes"
  ];
  security.sudo.wheelNeedsPassword = lib.mkDefault false;
  documentation.nixos.enable = lib.mkDefault false;

  # T3 threads, where the host shares them at config/app/threads: the
  # owner runs wb-thread-exec as root, with the descriptor that carries
  # their environment, and in their own terminal. /etc/wb/threads tells
  # wb-thread-exec the guest is set up; a policy file the host no longer
  # shares is no policy.
  security.sudo.extraConfig = lib.mkAfter ''
    Defaults!/nix/store/*-wb-thread-exec/bin/wb-thread-exec closefrom_override, !use_pty
    %wheel ALL=(root) NOPASSWD: /nix/store/*-wb-thread-exec/bin/wb-thread-exec
  '';
  environment.etc = {
    "wb/threads".text = "T3 threads run in roots of their own, through wb-thread-exec.\n";
    "t3code/policy.json".source = "${app}/threads/t3code-policy.json";
  };

  # Agents on the workspace's NixOS, where its threads are off: prebuilt
  # binaries, Python wheels and npm native modules find a loader and
  # common libraries, and shebangs such as `#!/bin/bash` find their
  # interpreter on the PATH. Thread roots have their own.
  programs.nix-ld = {
    enable = lib.mkDefault true;
    # Added to the module's own: zlib, openssl, curl, systemd and more.
    libraries = with pkgs; [
      expat
      glib
      icu
      krb5
      libffi
      libxcrypt
      ncurses
      sqlite
    ];
  };
  services.envfs.enable = lib.mkDefault true;
  # What Claude Code reads first, its managed memory on Linux: how this
  # machine differs from the systems agents know. A thread's root has
  # its own /etc, so only agents on the NixOS read it.
  environment.etc."claude-code/CLAUDE.md".text = lib.mkDefault ''
    # This machine is NixOS

    - There is no apt, dnf or brew. Don't install packages into the system.
    - A tool for a moment: `nix shell nixpkgs#<package> -c <command>`, or
      `nix run nixpkgs#<package>`. Find a package by name with
      `nix search nixpkgs <name>`.
    - A project's environment: its flake's devShell, `nix develop`, or its
      shell.nix, `nix-shell`.
    - Which package has a file: `nix-locate <path>` if it is installed;
      otherwise ask.
    - Never search /nix/store with `find`, and never write a /nix/store
      path into a file: they change with every build.
    - The system is declarative: a change goes in the owner's NixOS
      configuration, /etc/nixos, and takes effect with `nixos-rebuild`.
      Don't edit files in /etc.
  '';

  # The host signs a host key for the workspace's address, and the keys of
  # the person it is for; the owner's keys from the Nix configuration work
  # as well.
  services.openssh = {
    enable = true;
    authorizedKeysFiles = [ "${configDir}/authorized_keys/%u" ];
    settings = {
      PasswordAuthentication = lib.mkDefault false;
      KbdInteractiveAuthentication = lib.mkDefault false;
      TrustedUserCAKeys = "${configDir}/ssh/user-ca.pub";
      # Only the owner has a principal, their name: a certificate never
      # signs in as another account, root included.
      AuthorizedPrincipalsFile = "${configDir}/ssh/principals/%u";
    };
    extraConfig = ''
      HostKey ${secretsDir}/ssh-host/ssh_host_ed25519_key
      HostCertificate ${secretsDir}/ssh-host/ssh_host_ed25519_key-cert.pub
    '';
  };

  environment.extraInit = ''
    PATH="${app}/sw/bin:$PATH"
  '';

  systemd.services = {
    workspace-network = {
      description = "Workspace address, route, DNS and hostname";
      wantedBy = [ "systemd-networkd.service" ];
      before = [ "systemd-networkd.service" ];
      unitConfig = {
        DefaultDependencies = false;
        RequiresMountsFor = [ configDir ];
      };
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
      };
      script = ''
        mkdir -p /run/systemd/network
        {
          printf '[Match]\nType=ether\nKind=!*\n\n[Network]\nAddress=%s/32\n' "$(${jq} -r .ip ${workspaceJSON})"
          printf 'LinkLocalAddressing=no\nIPv6AcceptRA=no\n'
          ${jq} -r '.nameservers[] | "DNS=" + .' ${workspaceJSON}
          printf '\n[Route]\nGateway=%s\nGatewayOnLink=yes\n' "$(${jq} -r .gateway ${workspaceJSON})"
        } > /run/systemd/network/10-workspace.network
        ${jq} -j .name ${workspaceJSON} > /proc/sys/kernel/hostname
      '';
    };

    # The host's closure is copied, not mounted at /nix/store: the store is
    # the owner's, and a path the next closure drops must not stay
    # registered without its files.
    workspace-store = {
      description = "Copy the app's closure into the store";
      unitConfig.RequiresMountsFor = [
        configDir
        hostStore
      ];
      path = [ config.nix.package ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
      };
      script = ''
        invalid=$(xargs nix-store --check-validity --print-invalid < ${configDir}/store-paths)
        if [ -n "$invalid" ]; then
          ${pkgs.util-linux}/bin/unshare --mount ${copyPaths} $invalid
        fi
        nix-store --load-db < ${configDir}/registration
        ln -sfn "$(readlink ${app})" /nix/var/nix/gcroots/workspace-app
        rm -f /nix/var/nix/gcroots/workspace-agent
        if [ -e ${configDir}/agent ]; then
          ln -sfn "$(readlink ${configDir}/agent)" /nix/var/nix/gcroots/workspace-agent
        fi
        rm -f /nix/var/nix/gcroots/workspace-app-*
        for bundle in ${configDir}/apps/*; do
          if [ -e "$bundle" ]; then
            ln -sfn "$(readlink "$bundle")" "/nix/var/nix/gcroots/workspace-app-''${bundle##*/}"
          fi
        done
      '';
    };

    # The owner's account and, on a new disk, the flake they rebuild from.
    # The owner lingers, so their user manager runs from boot for the
    # apps, unless the owner's configuration says otherwise.
    workspace-init = {
      description = "Workspace owner and NixOS configuration";
      wantedBy = [ "multi-user.target" ];
      after = [ "systemd-logind.service" ];
      wants = [ "systemd-logind.service" ];
      unitConfig.RequiresMountsFor = [ configDir ];
      path = [
        pkgs.shadow
        config.systemd.package
      ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
      };
      script = ''
        owner=$(${jq} -r .owner ${workspaceJSON})
        name=$(${jq} -r .name ${workspaceJSON})
        if ! id "$owner" >/dev/null 2>&1; then
          useradd --create-home --groups wheel --shell /run/current-system/sw/bin/bash "$owner"
        fi
        if ${jq} -e --arg o "$owner" 'has($o) | not' ${lingerJSON} >/dev/null; then
          loginctl enable-linger "$owner"
        fi
        if [ ! -e /etc/nixos/flake.nix ]; then
          mkdir -p /etc/nixos
          sed "s/@name@/$name/g" ${template}/flake.nix > /etc/nixos/flake.nix
          sed "s/@owner@/$owner/g" ${template}/configuration.nix > /etc/nixos/configuration.nix
        fi
      '';
    };

    # It runs each app as a unit of its own, workspace-app-<id>.
    workspace-agent = {
      description = "Workspace agent: memory reports, apps and host requests";
      wantedBy = [ "multi-user.target" ];
      requires = [ "workspace-store.service" ];
      after = [ "workspace-store.service" ];
      serviceConfig = {
        ExecStart = "${app}/bin/workspace-agent";
        Restart = "always";
        RestartSec = 2;
      };
    };
  };
}
