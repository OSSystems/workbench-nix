# The Ubuntu a T3 thread starts from in a workspace: a read-only root,
# under each thread's own overlay. A squashfs, so a guest mounts it as it
# is, keeps a copy of it on its disk, and never starts a service: no
# kernel, no boot loader, a policy-rc.d that refuses them all. Its debs
# are those of nixpkgs' Ubuntu 24.04 snapshot.
{ pkgs, ... }:

let
  inherit (pkgs) lib vmTools;

  # vmTools installs with `dpkg --force-all … || true`: the checks below
  # are what catches a postinst that failed.
  root = vmTools.diskImageFuns.ubuntu2404x86_64 {
    size = 4096;
    extraPackages = [
      "adduser"
      "apt"
      "base-files"
      "build-essential"
      "ca-certificates"
      "debianutils"
      "git"
      "hostname"
      "less"
      "ncurses-base"
      "ncurses-bin"
      "procps"
      "python3"
      "sudo"
      "ubuntu-keyring"
      "xz-utils"
    ];
    postInstall = ''
      printf '#!/bin/sh\nexit 101\n' > /mnt/usr/sbin/policy-rc.d
      chmod 755 /mnt/usr/sbin/policy-rc.d
      # Installs flush the disk far less. A power loss can damage what one
      # installed, in its thread only.
      echo force-unsafe-io > /mnt/etc/dpkg/dpkg.cfg.d/workbench
      cat > /mnt/etc/apt/sources.list.d/ubuntu.sources <<EOF
      Types: deb
      URIs: http://archive.ubuntu.com/ubuntu/
      Suites: noble noble-updates noble-backports
      Components: main restricted universe multiverse
      Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg

      Types: deb
      URIs: http://security.ubuntu.com/ubuntu/
      Suites: noble-security
      Components: main restricted universe multiverse
      Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
      EOF

      in_root() {
        PATH=/usr/bin:/bin:/usr/sbin:/sbin ${pkgs.coreutils}/bin/chroot /mnt "$@"
      }
      audit=$(in_root dpkg --audit)
      if [ -n "$audit" ]; then
        echo "$audit" >&2
        exit 1
      fi
      in_root apt-get check
      in_root sudo -u nobody true
      in_root python3 -c 'import ssl'
    '';
  };
in
vmTools.runInLinuxVM (
  pkgs.runCommand "ubuntu-24.04-thread-base.sqfs"
    {
      nativeBuildInputs = [ pkgs.squashfsTools ];
      preVM = ''
        diskImage=$(pwd)/disk-image.qcow2
        ${pkgs.qemu-utils}/bin/qemu-img create -f qcow2 -F qcow2 -b ${root}/disk-image.qcow2 $diskImage
      '';
      memSize = 2048;
      passthru = { inherit root; };
    }
    ''
      mkdir /mnt
      ${pkgs.util-linux}/bin/mount -t ext4 -o ro /dev/vda /mnt
      mksquashfs /mnt $out -comp zstd -noappend -no-progress -e lost+found inst
    ''
)
