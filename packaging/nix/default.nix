{ lib
, rustPlatform
, pkg-config
, dav1d
, libxkbcommon
}:
let
  root = ../..;
in
rustPlatform.buildRustPackage {
  pname = "foto";
  version = "0.1.0";
  src = lib.cleanSourceWith {
    src = root;
    filter = path: _type:
      let base = builtins.baseNameOf (toString path); in
      !(builtins.elem base [ ".git" ".cargo-home" "target" ".github" ]);
  };
  cargoLock.lockFile = ../../Cargo.lock;
  # Packaging ships the full feature set (rasi, KDL, SVG text, AVIF, JPEG XL).
  buildFeatures = [ "full" ];
  nativeBuildInputs = [ pkg-config ];
  buildInputs = [ dav1d libxkbcommon ];
  # Unit tests run in CI; the Nix sandbox has no Wayland session or desktop fonts.
  doCheck = false;
  meta = {
    description = "Keyboard-driven Wayland launcher, dmenu replacement, and image/wallpaper browser";
    license = lib.licenses.gpl3Plus;
    mainProgram = "foto";
    platforms = lib.platforms.linux;
  };
}
