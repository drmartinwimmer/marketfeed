{
  description = "Typed Rust client library and CLI for financial market and currency data sources";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs =
    {
      nixpkgs,
      rust-overlay,
      flake-utils,
      ...
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        overlays = [ (import rust-overlay) ];
        pkgs = import nixpkgs {
          inherit system overlays;
        };
        toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
        rustPlatform = pkgs.makeRustPlatform {
          cargo = toolchain;
          rustc = toolchain;
        };
        cargoManifest = ./crates/marketfeed-cli/Cargo.toml;
        marketfeedVersion =
          if builtins.pathExists cargoManifest then
            (builtins.fromTOML (builtins.readFile cargoManifest)).package.version
          else
            "0.0.0";
        marketfeedPackage = rustPlatform.buildRustPackage {
          pname = "marketfeed";
          version = marketfeedVersion;
          src = ./.;
          cargoLock.lockFile = ./Cargo.lock;
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = [ pkgs.sqlite ];
          cargoBuildFlags = [
            "-p"
            "marketfeed-cli"
          ];
          cargoTestFlags = [
            "-p"
            "marketfeed-cli"
          ];
        };
        marketfeedServerPackage = rustPlatform.buildRustPackage {
          pname = "marketfeed-server";
          version = marketfeedVersion;
          src = ./.;
          cargoLock.lockFile = ./Cargo.lock;
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = [ pkgs.sqlite ];
          cargoBuildFlags = [
            "-p"
            "marketfeed-server"
          ];
          cargoTestFlags = [
            "-p"
            "marketfeed-server"
          ];
        };
        devShell = pkgs.mkShell {
          buildInputs = [
            toolchain
            pkgs.cargo-audit
            pkgs.taplo
            pkgs.prettier
          ];
        };
      in
      {
        devShells.default = devShell;

        checks = {
          inherit devShell;
          envrc =
            pkgs.runCommand "envrc-check"
              {
                nativeBuildInputs = [
                  pkgs.shellcheck
                  toolchain
                  pkgs.cargo-audit
                  pkgs.taplo
                  pkgs.prettier
                ];
              }
              ''
                shellcheck -s bash ${./.envrc}

                grep -q 'strict_env' ${./.envrc}
                grep -q 'watch_file rust-toolchain.toml' ${./.envrc}
                grep -q 'IN_NIX_SHELL' ${./.envrc}

                expected_channel="$(sed -nE 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' ${./rust-toolchain.toml})"
                test -n "$expected_channel"
                rustc_version="$(rustc --version)"
                echo "$rustc_version"
                case "$expected_channel" in
                  [0-9]*)
                    echo "$rustc_version" | grep -q "rustc $expected_channel"
                    ;;
                esac

                cargo --version
                rustfmt --version
                cargo clippy --version
                cargo-audit --version
                taplo --version
                prettier --version

                touch "$out"
              '';
        };

        packages = {
          default = marketfeedPackage;
          marketfeed = marketfeedPackage;
          marketfeed-server = marketfeedServerPackage;
        };

        apps = {
          default = flake-utils.lib.mkApp {
            drv = marketfeedPackage;
          };
          marketfeed = flake-utils.lib.mkApp {
            drv = marketfeedPackage;
          };
          marketfeed-server = flake-utils.lib.mkApp {
            drv = marketfeedServerPackage;
          };
        };
      }
    );
}
