{
  description = "skiff — a keyboard-driven web skiff (CEF in one process)";

  # The same nixpkgs revision the machine's own configuration uses, by rev: a different channel would
  # download a second copy of the world for no reason, and the CEF runtime libraries have to agree with
  # the rest of the system anyway.
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/a349d4b3ce421fa2a68b233bf13609665ebf0884";

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };

      # What libcef.so links against at run time (measured with `ldd`, 2026-12-14). CEF is a chromium:
      # it wants glib/gtk's stack, NSS for TLS, ALSA, and the X11/Wayland plumbing. These are runtime
      # needs of the distribution, not of our code — the packaged build ships them via a wrapper.
      cefRuntime = with pkgs; [
        alsa-lib atk at-spi2-core cairo cups dbus expat
        glib gtk3 libdrm libgbm libxkbcommon libx11 libxcb libxcomposite libxdamage libxext
        libxfixes libxrandr libxrender libglvnd mesa nspr nss pango systemd
      ];

      # Precompiled release artifacts staged in the nix store (`nix/build-prebuilt.sh` rewrites the
      # two file URLs and hashes). The package below only lays out CEF and wraps the binary; it does
      # not compile Rust inside a builder.
      prebuilt = builtins.fromJSON (builtins.readFile ./nix/prebuilt.json);
      skiffdSrc = pkgs.fetchurl {
        name = "skiffd";
        inherit (prebuilt.skiffd) url hash;
      };
      cefSrc = pkgs.fetchurl { inherit (prebuilt.cef) url hash; };
      skiffVersion = "0.3.10";
      skiff = pkgs.callPackage ./nix/package.nix {
        inherit skiffdSrc cefSrc;
        version = skiffVersion;
      };
    in {
      packages.${system} = {
        skiff = skiff;
        default = skiff;
      };
      devShells.${system}.default = pkgs.mkShell {
        # TypeScript is the console's UI language (crates/skiff-panel/ui/build.sh -> tsc);
        # node is the launcher runtime tsc needs.
        packages = with pkgs; [ cargo rustc cmake ninja clang pkg-config rustfmt clippy nodejs typescript esbuild ];
        buildInputs = cefRuntime;
        shellHook = ''
          export CEF_PATH="$HOME/.local/share/cef"
          # libcef.so itself, then its runtime deps. The distribution dir is found by globbing the
          # version CEF_PATH holds, the same way skiff-window finds it.
          export LD_LIBRARY_PATH="$(ls -d "$CEF_PATH"/*/cef_linux_* 2>/dev/null | tail -1):${pkgs.lib.makeLibraryPath cefRuntime}:$LD_LIBRARY_PATH"
          export CARGO_BUILD_BUILD_DIR="$PWD/target/.build"
          echo "skiff dev shell — CEF at $CEF_PATH (run: skiffd cef --features window)"
        '';
      };
    };
}
