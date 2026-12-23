# Precompiled skiff package: the release binary built by `cargo build --release` is the input;
# nix only lays out the CEF distribution next to it and writes the wrapper that sets CEF_PATH and
# LD_LIBRARY_PATH. Nothing is compiled inside a nix builder, so the Rust cache and CEF distribution
# stay where the developer's toolchain already put them.
{
  pkgs,
  lib,
  skiffdSrc,
  cefSrc,
  version ? "0.3.10",
  cefVersion ? "158.0.7",
}:
let
  # What libcef.so links against at run time (measured with `ldd`): glib/gtk's stack, NSS for TLS,
  # ALSA, X11/Wayland plumbing. CEF ships the distribution, nixpkgs ships the system libraries.
  cefRuntime = with pkgs; [
    alsa-lib
    atk
    at-spi2-core
    cairo
    cups
    dbus
    expat
    glib
    gtk3
    libdrm
    libgbm
    libxkbcommon
    libx11
    libxcb
    libxcomposite
    libxdamage
    libxext
    libxfixes
    libxrandr
    libxrender
    libglvnd
    mesa
    nspr
    nss
    pango
    systemd
  ];
  # The files libcef reads at boot; include/ and libcef_dll/ are build-time only. The minimal
  # tarball keeps binaries under Release/ and data under Resources/; the install phase flattens
  # them into the one directory cef-dll-sys would have produced.
  cefReleaseFiles = [
    "libcef.so"
    "libvk_swiftshader.so"
    "libvulkan.so.1"
    "vk_swiftshader_icd.json"
    "v8_context_snapshot.bin"
  ];
  cefResourceFiles = [
    "locales"
    "icudtl.dat"
    "resources.pak"
    "chrome_100_percent.pak"
    "chrome_200_percent.pak"
  ];
in
pkgs.stdenvNoCC.mkDerivation {
  pname = "skiff";
  inherit version;

  dontUnpack = true;
  nativeBuildInputs = [ pkgs.makeWrapper ];

  buildPhase = ''
    runHook preBuild
    mkdir -p cef
    tar -xjf ${cefSrc} -C cef
    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall
    mkdir -p $out/bin $out/libexec/skiff $out/share/skiff/cef/${cefVersion}
    install -Dm755 ${skiffdSrc} $out/libexec/skiff/skiffd

    dist=$(find cef -mindepth 1 -maxdepth 1 -type d | head -n 1)
    [ -n "$dist" ] && [ -d "$dist/Release" ] || { echo "unexpected CEF layout in ${cefSrc}" >&2; exit 1; }
    dest=$out/share/skiff/cef/${cefVersion}/cef_linux_x86_64
    mkdir -p "$dest"
    for f in ${lib.concatStringsSep " " cefReleaseFiles}; do
      cp -a "$dist/Release/$f" "$dest/"
    done
    for f in ${lib.concatStringsSep " " cefResourceFiles}; do
      cp -a "$dist/Resources/$f" "$dest/"
    done

    makeWrapper $out/libexec/skiff/skiffd $out/bin/skiffd \
      --set CEF_PATH "$out/share/skiff/cef" \
      --prefix LD_LIBRARY_PATH : "$dest:${lib.makeLibraryPath cefRuntime}"
    runHook postInstall
  '';

  meta = {
    description = "Keyboard-driven web skiff (CEF in one process) — precompiled release package";
    mainProgram = "skiffd";
    platforms = [ "x86_64-linux" ];
  };
}
