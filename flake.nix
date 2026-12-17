{
  description = "foto — keyboard-driven Wayland launcher, dmenu replacement, and image/wallpaper browser";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in {
      packages = forAllSystems (pkgs:
        let foto = pkgs.callPackage ./packaging/nix { }; in {
          inherit foto;
          default = foto;
        });
      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.system}.default}/bin/foto";
        };
      });
    };
}
