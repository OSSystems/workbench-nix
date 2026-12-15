# wb-thread-exec: a command in the root of its T3 thread, in a guest. The
# guest's sudo runs it as root, by a rule for any `*-wb-thread-exec` of
# the store: its name is the contract.
{
  pkgs,
  base ? pkgs.callPackage ../thread-base.nix { },
  ...
}:

let
  inherit (pkgs) lib;
in
pkgs.writeShellApplication {
  name = "wb-thread-exec";
  text =
    builtins.replaceStrings
      [ "@out@" "@base@" "@env@" "@jq@" "@path@" ]
      [
        (placeholder "out")
        "${base}"
        (lib.getExe' pkgs.coreutils "env")
        (lib.getExe pkgs.jq)
        (lib.makeBinPath [
          pkgs.coreutils
          pkgs.findutils
          pkgs.util-linux
        ])
      ]
      (builtins.readFile ./wb-thread-exec.sh);
  meta.description = "Runs a command in the root of its T3 thread";
}
