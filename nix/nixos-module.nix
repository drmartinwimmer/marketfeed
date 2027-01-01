self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.marketfeed-server;
  settingsFormat = pkgs.formats.json { };

  cacheConfigPath =
    if cfg.cacheConfig != null then
      settingsFormat.generate "marketfeed-cache.json" cfg.cacheConfig
    else
      cfg.cacheConfigFile;

  portMatch = builtins.match ".*:([0-9]+)$" cfg.bind;
  parsedPort = if portMatch == null then null else lib.toInt (builtins.head portMatch);

  execArgs =
    [
      "--bind"
      (lib.escapeShellArg cfg.bind)
      "--cache-db"
      (lib.escapeShellArg cfg.cacheDb)
      "--max-body-bytes"
      (toString cfg.maxBodyBytes)
    ]
    ++ lib.optionals (cacheConfigPath != null) [
      "--cache-config"
      (lib.escapeShellArg (toString cacheConfigPath))
    ]
    ++ lib.optionals (cfg.secretsFile != null) [
      "--secrets-file"
      "%d/secrets.json"
    ]
    ++ lib.optionals (cfg.writeTokenFile != null) [
      "--write-token-file"
      "%d/write-token"
    ]
    ++ map lib.escapeShellArg cfg.extraArgs;

  defaultDataDir = "/var/lib/marketfeed-server";
  useStateDirectory = cfg.dataDir == defaultDataDir;
in
{
  options.services.marketfeed-server = {
    enable = lib.mkEnableOption "marketfeed-server cache-only HTTP daemon";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.marketfeed-server;
      defaultText = lib.literalExpression "inputs.marketfeed.packages.\${pkgs.stdenv.hostPlatform.system}.marketfeed-server";
      description = "The marketfeed-server package to run.";
    };

    bind = lib.mkOption {
      type = lib.types.str;
      default = "127.0.0.1:18742";
      example = "0.0.0.0:18742";
      description = "Socket address (`<ip>:<port>`) on which marketfeed-server listens.";
    };

    maxBodyBytes = lib.mkOption {
      type = lib.types.ints.positive;
      default = 33554432;
      description = "Maximum accepted HTTP request body size in bytes (defaults to 32 MiB).";
    };

    dataDir = lib.mkOption {
      type = lib.types.str;
      default = defaultDataDir;
      description = "Directory used to store marketfeed-server state (SQLite cache archive).";
    };

    cacheDb = lib.mkOption {
      type = lib.types.str;
      default = "${cfg.dataDir}/cache.sqlite";
      defaultText = lib.literalExpression ''"\${config.services.marketfeed-server.dataDir}/cache.sqlite"'';
      description = "Path to the SQLite cache database file owned by marketfeed-server.";
    };

    cacheConfig = lib.mkOption {
      type = lib.types.nullOr settingsFormat.type;
      default = null;
      example = lib.literalExpression ''
        {
          marketstack = {
            daily_quota = 500;
          };
        }
      '';
      description = ''
        Declarative `cache.json` policy configuration rendered to JSON in the Nix store.
        Mutually exclusive with `cacheConfigFile`.
      '';
    };

    cacheConfigFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      description = ''
        Path to an existing `cache.json` policy configuration file.
        Mutually exclusive with `cacheConfig`.
      '';
    };

    secretsFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      example = "/run/secrets/marketfeed-secrets.json";
      description = ''
        Path to a `secrets.json` file containing upstream provider API credentials and an
        optional `server_write_token`. Loaded via systemd `LoadCredential` so root-owned
        secret files work without changing ownership.
      '';
    };

    writeTokenFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      example = "/run/secrets/marketfeed-write-token";
      description = ''
        Path to a file containing the bearer token authorizing write endpoints (`import` and
        `update`), overriding `server_write_token` in `secretsFile`. Loaded via systemd
        `LoadCredential`.
      '';
    };

    logLevel = lib.mkOption {
      type = lib.types.str;
      default = "info";
      example = "info,marketfeed_server=debug";
      description = "`RUST_LOG` filter directive controlling structured server logging.";
    };

    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Whether to open the TCP port parsed from `bind` in the NixOS firewall.";
    };

    user = lib.mkOption {
      type = lib.types.str;
      default = "marketfeed-server";
      description = "User account under which marketfeed-server runs.";
    };

    group = lib.mkOption {
      type = lib.types.str;
      default = "marketfeed-server";
      description = "Group under which marketfeed-server runs.";
    };

    extraArgs = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = "Additional command-line arguments passed to marketfeed-server.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = !(cfg.cacheConfig != null && cfg.cacheConfigFile != null);
        message = "services.marketfeed-server: `cacheConfig` and `cacheConfigFile` are mutually exclusive.";
      }
      {
        assertion = !cfg.openFirewall || parsedPort != null;
        message = "services.marketfeed-server: `openFirewall = true` requires `bind` to end with `:<port>` (got `${cfg.bind}`).";
      }
    ];

    users.users = lib.mkIf (cfg.user == "marketfeed-server") {
      marketfeed-server = {
        isSystemUser = true;
        group = cfg.group;
        home = cfg.dataDir;
        description = "marketfeed-server daemon user";
      };
    };

    users.groups = lib.mkIf (cfg.group == "marketfeed-server") {
      marketfeed-server = { };
    };

    networking.firewall.allowedTCPPorts = lib.mkIf cfg.openFirewall [ parsedPort ];

    systemd.services.marketfeed-server = {
      description = "marketfeed cache-only HTTP server";
      wantedBy = [ "multi-user.target" ];
      after = [ "network-online.target" ];
      wants = [ "network-online.target" ];

      environment = {
        RUST_LOG = cfg.logLevel;
        XDG_CONFIG_HOME = cfg.dataDir;
        XDG_DATA_HOME = cfg.dataDir;
      };

      serviceConfig = {
        Type = "simple";
        User = cfg.user;
        Group = cfg.group;
        ExecStart = "${lib.getExe cfg.package} ${lib.concatStringsSep " " execArgs}";
        Restart = "on-failure";
        RestartSec = 5;

        StateDirectory = lib.mkIf useStateDirectory "marketfeed-server";
        StateDirectoryMode = lib.mkIf useStateDirectory "0750";
        ReadWritePaths = lib.optionals (!useStateDirectory) [ cfg.dataDir ];

        LoadCredential =
          lib.optionals (cfg.secretsFile != null) [ "secrets.json:${cfg.secretsFile}" ]
          ++ lib.optionals (cfg.writeTokenFile != null) [ "write-token:${cfg.writeTokenFile}" ];

        UMask = "0077";
        NoNewPrivileges = true;
        PrivateTmp = true;
        PrivateDevices = true;
        ProtectSystem = "strict";
        ProtectHome = true;
        ProtectKernelTunables = true;
        ProtectKernelModules = true;
        ProtectKernelLogs = true;
        ProtectControlGroups = true;
        ProtectClock = true;
        ProtectHostname = true;
        LockPersonality = true;
        MemoryDenyWriteExecute = true;
        RestrictNamespaces = true;
        RestrictRealtime = true;
        RestrictSUIDSGID = true;
        RestrictAddressFamilies = [
          "AF_INET"
          "AF_INET6"
          "AF_UNIX"
        ];
        CapabilityBoundingSet = "";
        AmbientCapabilities = "";
        SystemCallArchitectures = "native";
        SystemCallFilter = [
          "@system-service"
          "~@privileged"
        ];
      };
    };
  };
}
