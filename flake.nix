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
      self,
      nixpkgs,
      rust-overlay,
      flake-utils,
      ...
    }:
    let
      nixosModule = import ./nix/nixos-module.nix self;
    in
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
          meta.mainProgram = "marketfeed";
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
          meta.mainProgram = "marketfeed-server";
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
        }
        // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
          nixos-module =
            let
              evalDefault = nixpkgs.lib.nixosSystem {
                inherit system;
                modules = [
                  nixosModule
                  {
                    system.stateVersion = "25.05";
                    services.marketfeed-server.enable = true;
                  }
                ];
              };
              evalFull = nixpkgs.lib.nixosSystem {
                inherit system;
                modules = [
                  nixosModule
                  {
                    system.stateVersion = "25.05";
                    services.marketfeed-server = {
                      enable = true;
                      bind = "0.0.0.0:9090";
                      maxBodyBytes = 67108864;
                      logLevel = "debug";
                      openFirewall = true;
                      cacheConfig = {
                        marketstack = {
                          daily_quota = 500;
                        };
                      };
                      secretsFile = "/run/secrets/marketfeed-secrets.json";
                      writeTokenFile = "/run/secrets/marketfeed-write-token";
                    };
                  }
                ];
              };
              defaultSvc = evalDefault.config.systemd.services.marketfeed-server.serviceConfig;
              defaultEnv = evalDefault.config.systemd.services.marketfeed-server.environment;
              fullSvc = evalFull.config.systemd.services.marketfeed-server.serviceConfig;
              fullPorts = evalFull.config.networking.firewall.allowedTCPPorts;
              # Evaluate ExecStart strings with unsafeDiscardStringContext so this fast module check
              # does not force a duplicate Rust build while still validating the real default package.
              defaultExecStart = builtins.unsafeDiscardStringContext defaultSvc.ExecStart;
              fullExecStart = builtins.unsafeDiscardStringContext fullSvc.ExecStart;
            in
            pkgs.runCommand "nixos-module-check" { } ''
              printf '%s\n' ${nixpkgs.lib.escapeShellArg defaultExecStart} | grep -q -- "/bin/marketfeed-server --bind 127.0.0.1:18742"
              printf '%s\n' ${nixpkgs.lib.escapeShellArg defaultExecStart} | grep -q -- "--cache-db /var/lib/marketfeed-server/cache.sqlite"
              printf '%s\n' ${nixpkgs.lib.escapeShellArg defaultExecStart} | grep -q -- "--max-body-bytes 33554432"
              test ${nixpkgs.lib.escapeShellArg defaultEnv.RUST_LOG} = "info"
              test ${nixpkgs.lib.escapeShellArg defaultSvc.StateDirectory} = "marketfeed-server"

              printf '%s\n' ${nixpkgs.lib.escapeShellArg fullExecStart} | grep -q -- "--bind 0.0.0.0:9090"
              printf '%s\n' ${nixpkgs.lib.escapeShellArg fullExecStart} | grep -q -- "--max-body-bytes 67108864"
              printf '%s\n' ${nixpkgs.lib.escapeShellArg fullExecStart} | grep -q -- "--cache-config "
              printf '%s\n' ${nixpkgs.lib.escapeShellArg fullExecStart} | grep -q -- "--secrets-file %d/secrets.json"
              printf '%s\n' ${nixpkgs.lib.escapeShellArg fullExecStart} | grep -q -- "--write-token-file %d/write-token"
              printf '%s\n' ${nixpkgs.lib.escapeShellArg (builtins.concatStringsSep " " fullSvc.LoadCredential)} | grep -q "secrets.json:/run/secrets/marketfeed-secrets.json"
              printf '%s\n' ${nixpkgs.lib.escapeShellArg (builtins.concatStringsSep " " fullSvc.LoadCredential)} | grep -q "write-token:/run/secrets/marketfeed-write-token"
              test ${nixpkgs.lib.escapeShellArg (builtins.concatStringsSep "," (map toString fullPorts))} = "9090"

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
    )
    // {
      nixosModules = {
        default = nixosModule;
        marketfeed-server = nixosModule;
      };

      overlays.default = final: _prev: {
        marketfeed = self.packages.${final.stdenv.hostPlatform.system}.marketfeed;
        marketfeed-server = self.packages.${final.stdenv.hostPlatform.system}.marketfeed-server;
      };
    };
}
