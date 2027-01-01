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
  version = "0.3.0";
  src = lib.cleanSourceWith {
    src = root;
    filter = path: _type:
      let base = builtins.baseNameOf (toString path); in
      !(builtins.elem base [ ".git" ".cargo-home" "target" ".github" ]);
  };
  cargoLock.lockFile = ../../Cargo.lock;
  # Packaging ships the full feature set (rasi, KDL, RTL shaping, SVG text, AVIF, JPEG XL).
  buildFeatures = [ "full" ];
  nativeBuildInputs = [ pkg-config ];
  buildInputs = [ dav1d libxkbcommon ];
  # Unit tests run in CI; the Nix sandbox has no Wayland session or desktop fonts.
  doCheck = false;
  postInstall = ''
    install -d $out/share/doc/foto $out/share/licenses/foto
    install -m644 README.md config.example.toml config.example.kdl $out/share/doc/foto/
    install -m644 LICENSE $out/share/doc/foto/LICENSE
    install -m644 LICENSE assets/fonts/JetBrainsMonoNerdFont-OFL.txt $out/share/licenses/foto/
    cp -R docs $out/share/doc/foto/docs
    install -d $out/share/doc/foto/assets/fonts $out/share/doc/foto/examples $out/share/doc/foto/scripts
    cp -R assets/fonts/. $out/share/doc/foto/assets/fonts/
    cp -R examples/rofi $out/share/doc/foto/examples/rofi
    install -m755 scripts/modi-demo.sh $out/share/doc/foto/scripts/modi-demo.sh
  '';
  meta = {
    description = "Keyboard-driven Wayland launcher, dmenu replacement, and image/wallpaper browser";
    license = lib.licenses.gpl3Plus;
    mainProgram = "foto";
    platforms = lib.platforms.linux;
  };
}
