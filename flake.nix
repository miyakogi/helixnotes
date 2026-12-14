{
  description = "HelixNotes (local Markdown notes app) with Nix flake";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = import nixpkgs { inherit system; };

        cargoToml = builtins.fromTOML (builtins.readFile ./src-tauri/Cargo.toml);
        pname = cargoToml.package.name;
        version = cargoToml.package.version;
      in
      {
        packages.default = pkgs.rustPlatform.buildRustPackage {
          inherit pname version;
          src = ./.;

          # Crates come straight from Cargo.lock, so releases need no Rust hash bump.
          cargoLock.lockFile = ./src-tauri/Cargo.lock;

          pnpmDeps = pkgs.fetchPnpmDeps {
            inherit pname version;
            src = ./.;
            fetcherVersion = 4;
            # Changes whenever pnpm-lock.yaml does: run packaging/nix/update-pnpm-hash.sh.
            hash = "sha256-sEynpuppgE3H9ChXsFfyZJxg3qBvCvUrNE0lqGv4V+o=";
          };

          nativeBuildInputs = with pkgs; [
            cargo-tauri.hook

            pnpmConfigHook
            pnpm
            nodejs

            pkg-config
            jq
            moreutils
            wrapGAppsHook3
          ];

          buildInputs =
            with pkgs;
            lib.optionals stdenv.hostPlatform.isLinux [
              webkitgtk_4_1
              libayatana-appindicator
            ];

          cargoRoot = "src-tauri";
          buildAndTestSubdir = self.packages.${system}.default.cargoRoot;

          # Deactivate the upstream update mechanism
          postPatch = ''
            jq '
              .bundle.createUpdaterArtifacts = false |
              .plugins.updater = {"active": false, "pubkey": "", "endpoints": []}
            ' \
            src-tauri/tauri.conf.json | sponge src-tauri/tauri.conf.json
          '';

          meta = with pkgs.lib; {
            description = "HelixNotes desktop application";
            homepage = "https://helixnotes.com/";
            license = licenses.agpl3Plus;
            platforms = platforms.linux ++ platforms.darwin;
            mainProgram = "helixnotes";
          };
        };

        devShells.default = pkgs.mkShell {
          packages = with pkgs; [
            nodejs
            pnpm
            rustc
            cargo
            rustfmt
            clippy
            pkg-config
            clang
            mold
            webkitgtk_4_1
            libayatana-appindicator
            gtk3
            libsoup_3
            openssl
          ];
        };

        formatter = pkgs.nixfmt;
      }
    );
}
