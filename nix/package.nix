{
  lib,
  pkgs,
  rustPlatform,
  pkg-config,
  patchelf,
  desktop-file-utils,
  cmake,
  protobuf,
  perl,
  openssl,
  alsa-lib,
  callPackage,
}: let
  cargoToml = lib.importTOML ../Cargo.toml;
  runtimeLibs = import ./runtime-libs.nix pkgs;
  # Video previews and playback.
  ffmpeg = callPackage ./ffmpeg.nix {};
in
  rustPlatform.buildRustPackage {
    pname = "copiale";
    inherit (cargoToml.workspace.package) version;

    src = lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions [
        ../Cargo.toml
        ../Cargo.lock
        ../crates
        ../vendor
      ];
    };
    cargoLock = {
      lockFile = ../Cargo.lock;
      # One hash per git repository.
      outputHashes = {
        "libsignal-core-0.1.0" = "sha256-BCFfeRO+wh84qwZBMFlbPKZKNHEsTsPuWvlk8OdGMnc=";
        "libsqlite3-sys-0.36.0" = "sha256-RddpAS3oi3CHao+Z5Y95kbn4sUs3gNeLhxaKROK7tIk=";
        "presage-store-sqlite-0.8.0-dev" = "sha256-u7FnMYszU1FqeS8Xe3dGYlyBRpDARMoDFOIDYGkRGtw=";
        "spqr-1.5.3" = "sha256-7uLf2e8ImUZ0z2nzA+JYmoeODtOYyhuHtRHQAb2/FsA=";
      };
    };
    cargoBuildFlags = ["--package" "copiale"];
    # Keep bundled SQLCipher and vendored OpenSSL; nixpkgs forces system libs.
    dontCargoUseSystemLibs = true;

    nativeBuildInputs = [
      pkg-config
      patchelf
      desktop-file-utils
      cmake # libsignal (boring-sys)
      protobuf # libsignal, presage: protoc
      perl # SQLCipher build
      rustPlatform.bindgenHook # boring-sys
    ];
    # OpenSSL: SQLCipher's crypto provider. ALSA: videos' sound.
    buildInputs = runtimeLibs ++ [openssl ffmpeg alsa-lib];

    # Tests run in the dev shell (`cargo test --workspace`).
    doCheck = false;

    postInstall = ''
      desktop-file-validate ${../packaging/linux/page.codeberg.korba.Copiale.desktop}
      install -Dm644 ${../packaging/linux/page.codeberg.korba.Copiale.desktop} \
        $out/share/applications/page.codeberg.korba.Copiale.desktop
      install -Dm644 ${../packaging/linux/page.codeberg.korba.Copiale.svg} \
        $out/share/icons/hicolor/scalable/apps/page.codeberg.korba.Copiale.svg
    '';

    # Let the binary find the libraries GPUI dlopens.
    postFixup = ''
      patchelf --add-rpath ${lib.makeLibraryPath runtimeLibs} $out/bin/copiale
    '';

    meta = {
      description = "A fast, minimalist native desktop client for Signal";
      homepage = "https://codeberg.org/korba/copiale";
      license = lib.licenses.agpl3Only;
      mainProgram = "copiale";
      platforms = lib.platforms.linux;
    };
  }
