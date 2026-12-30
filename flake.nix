{
  description = "zeshicast — Raycast-like launcher + notification daemon for Wayland/niri";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  # Structure linter (module cycles, wide directories, ...). Not following our
  # nixpkgs: it builds with its own rust-overlay toolchain pin.
  inputs.deslop-please.url = "github:deterministic-machines/deslop-please/v0.3.0";

  # Prebuilt x86_64-linux packages from CI (Q4.3). Applies to `nix build` /
  # `nix run` on this flake (Nix asks once, or set accept-flake-config); a
  # system that uses the flake as an input adds the same two lines to
  # `nix.settings` instead — see the README.
  nixConfig = {
    extra-substituters = [ "https://zeshicast.cachix.org" ];
    extra-trusted-public-keys = [
      "zeshicast.cachix.org-1:9k2D8swRlc37eU3btozmayHyiGWZCsW1onatwBkkl9I="
    ];
  };

  outputs = { self, nixpkgs, deslop-please, ... }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
      pkgsFor = system: import nixpkgs { inherit system; };
      commonRuntimePackages = pkgs:
        with pkgs; [
          wl-clipboard
          xclip
          wireplumber
          networkmanager
          iproute2
          brightnessctl
          bluez
          wtype
          grim
          slurp
        ];

      zeshicastFor = pkgs:
        pkgs.rustPlatform.buildRustPackage {
          pname = "zeshicast";
          version = (nixpkgs.lib.importTOML ./Cargo.toml).package.version;
          src = ./.;
          cargoLock.lockFile = ./Cargo.lock;
          buildFeatures = [ "gui" "layer-shell" ];
          nativeBuildInputs = with pkgs; [ pkg-config wrapGAppsHook4 makeWrapper ];
          # `setsid` for the run_capped test of a pipe holder outside the group.
          nativeCheckInputs = with pkgs; [ util-linux ];
          buildInputs = with pkgs; [
            gtk4
            gtk4-layer-shell
            glib
            graphene
            gdk-pixbuf
            pango
            cairo
            wayland
            sqlite
          ];
          # Runtime tools the launcher shells out to. wl-clipboard (clipboard
          # copy / image paste-back) and wtype (Enter pastes a clipboard or
          # snippet row into the previous window, Q1.3) are core; the rest
          # (niri, wpctl, nmcli, …) come from the user's graphical session.
          preFixup = ''
            gappsWrapperArgs+=(--prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.wl-clipboard pkgs.wtype ]})
          '';
          # Wrapped by hand, as a shell script: before the wrapper changes a
          # variable it saves the old value (`+value`, `-` when unset) so the
          # launcher can give it back to the programs it starts.
          dontWrapGApps = true;
          postFixup = ''
            save=""
            seen=" "
            for ((i = 0; i < ''${#gappsWrapperArgs[@]}; i++)); do
              case "''${gappsWrapperArgs[i]}" in
                --set | --set-default | --prefix | --suffix)
                  name="''${gappsWrapperArgs[i + 1]}"
                  [[ $seen == *" $name "* ]] && continue
                  seen+="$name "
                  save+="if [ -n \"\''${$name+x}\" ]; then export ZESHICAST_ORIG_$name=\"+\''$$name\"; "
                  save+="else export ZESHICAST_ORIG_$name=-; fi"$'\n'
                  ;;
              esac
            done
            for bin in $out/bin/*; do
              wrapProgramShell "$bin" --inherit-argv0 --run "$save" "''${gappsWrapperArgs[@]}"
            done
          '';
          # The launcher's desktop entry: an app-menu entry and the handler
          # for `zeshicast://` links (MimeType=x-scheme-handler/zeshicast, Q1.5).
          postInstall = ''
            install -Dm0644 packaging/zeshicast-gtk.desktop \
              $out/share/applications/zeshicast-gtk.desktop
            substituteInPlace $out/share/applications/zeshicast-gtk.desktop \
              --replace-fail "@BIN@" "$out/bin"
          '';
          meta = {
            description =
              "Raycast-like launcher + freedesktop notification daemon for Wayland/niri";
            mainProgram = "zeshicast-gtk";
            license = pkgs.lib.licenses.mit;
          };
        };

      zeshicastModuleOptions = { lib, pkgs }: {
        enable = lib.mkEnableOption
          "zeshicast launcher daemon and notification server";
        package = lib.mkOption {
          type = lib.types.package;
          default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
          defaultText = lib.literalExpression "zeshicast.packages.\${system}.default";
          description = "The zeshicast package to use.";
        };
        extraRuntimePackages = lib.mkOption {
          type = lib.types.listOf lib.types.package;
          default = [ ];
          example = lib.literalExpression ''
            with pkgs; [
              wireplumber
              networkmanager
              iproute2
              brightnessctl
              bluez
              wtype
              grim
              slurp
              xclip
            ]
          '';
          description = ''
            Extra command-line tools made available to zeshicast runtime
            integrations. The package wrapper already includes wl-clipboard
            and wtype;
            add tools here for audio, networking, brightness, Bluetooth,
            screenshot, typing, and fallback clipboard actions.
          '';
        };
      };
    in
    {
      devShells = forAllSystems (system:
        let pkgs = pkgsFor system;
        in {
          default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
              pkg-config
              gtk4
              gtk4-layer-shell
              glib
              graphene
              gdk-pixbuf
              pango
              cairo
              wayland
              wayland-protocols
              sqlite
            ] ++ commonRuntimePackages pkgs;
          };
          # Default shell plus the structure linter (R9.5). Separate because
          # building deslop-please takes its own pinned Rust toolchain, which
          # every `nix develop` should not pay for.
          lint = pkgs.mkShell {
            inputsFrom = [ self.devShells.${system}.default ];
            packages = [ deslop-please.packages.${system}.default ];
          };
        });

      packages = forAllSystems (system:
        let pkgs = pkgsFor system;
        in {
          default = zeshicastFor pkgs;
          zeshicast = zeshicastFor pkgs;
        });

      # `mkZeshicastExtension { id; src; capabilities; }`: an extension
      # directory in the store, checked by `--extension-lint --allow` (Q5.6).
      lib = forAllSystems (system:
        let pkgs = pkgsFor system;
        in {
          mkZeshicastExtension = pkgs.callPackage ./nix/mkZeshicastExtension.nix {
            zeshicast = self.packages.${system}.default;
          };
        });

      # Builds the extension template through mkZeshicastExtension.
      checks = forAllSystems (system: {
        # Structure lint, plain build, against the allowlist (R9.5). It reads
        # the source tree only (no cargo, no network), so it is hermetic. The
        # `gui` code is linted by a CI leg under `nix develop`.
        deslop = (pkgsFor system).runCommand "zeshicast-deslop" { } ''
          cd ${./.}
          ${deslop-please.packages.${system}.default}/bin/deslop-please \
            --allow .deslop-please.allow
          touch $out
        '';
        # The modules evaluate, and the NixOS unit keeps the session's PATH.
        modules =
          let
            pkgs = pkgsFor system;
            nixos = nixpkgs.lib.nixosSystem {
              modules = [
                self.nixosModules.default
                {
                  nixpkgs.hostPlatform = system;
                  system.stateVersion = "25.11";
                  services.zeshicast = {
                    enable = true;
                    extraRuntimePackages = [ pkgs.grim ];
                  };
                }
              ];
            };
            unit = nixos.config.systemd.user.services.zeshicast;
            # Home Manager is not an input: its two options are enough here.
            home = nixpkgs.lib.evalModules {
              specialArgs = { inherit pkgs; };
              modules = [
                self.homeManagerModules.default
                ({ lib, ... }: {
                  options.home.packages = lib.mkOption { type = lib.types.listOf lib.types.package; };
                  options.systemd.user.services = lib.mkOption { type = lib.types.attrsOf lib.types.attrs; };
                  config.services.zeshicast.enable = true;
                })
              ];
            };
            homeUnit = home.config.systemd.user.services.zeshicast;
            exec = "${nixpkgs.lib.getExe self.packages.${system}.default} --daemon";
          in
          assert !(unit.environment ? PATH);
          assert unit.serviceConfig.ExecStart == exec;
          assert homeUnit.Service.ExecStart == exec;
          assert builtins.elem pkgs.grim nixos.config.environment.systemPackages;
          pkgs.runCommand "zeshicast-modules" { } "touch $out";
        extension-template = self.lib.${system}.mkZeshicastExtension {
          id = "example.template";
          src = ./packaging/examples/extension-template;
          capabilities = [ "shell" "open_url" "clipboard_write" ];
        };
      });

      # `nix run github:zeshi09/zeshicast` launches the GTK launcher.
      apps = forAllSystems (system: {
        default = {
          type = "app";
          program = "${self.packages.${system}.default}/bin/zeshicast-gtk";
        };
      });

      # NixOS module: installs the package and runs the resident daemon (warm
      # launcher index + freedesktop notification server + clipboard capture) as
      # a systemd *user* service tied to the graphical session.
      nixosModules.default = { config, lib, pkgs, ... }:
        let cfg = config.services.zeshicast;
        in {
          options.services.zeshicast = zeshicastModuleOptions { inherit lib pkgs; };

          config = lib.mkIf cfg.enable {
            environment.systemPackages = [ cfg.package ] ++ cfg.extraRuntimePackages;

            systemd.user.services.zeshicast = {
              description = "zeshicast launcher daemon + notification server";
              documentation = [ "https://github.com/zeshi09/zeshicast" ];
              partOf = [ "graphical-session.target" ];
              after = [ "graphical-session.target" ];
              wantedBy = [ "graphical-session.target" ];
              # NixOS gives every user unit a PATH of five basic packages, which
              # replaces the session's: no `sh`, no `niri`, none of the user's
              # programs. With an empty list the session's PATH applies; it has
              # extraRuntimePackages from systemPackages above.
              path = lib.mkForce [ ];
              # Hardening (P4.1, вариант B). Зеркален
              # packaging/zeshicast-gtk.service -- держать в синхроне.
              #
              # Демон запускает приложения пользователя, а systemd применяет эти
              # директивы и к его потомкам: mount namespace, seccomp, W^X и
              # границы capabilities наследуются через fork+exec. Поэтому здесь
              # остались только те настройки, которые не меняют поведение
              # запущенного приложения; всё, что меняло, перечислено в
              # docs/security.md вместе с тем, что именно ломалось.
              serviceConfig = {
                ExecStart = "${lib.getExe cfg.package} --daemon";
                Restart = "on-failure";
                RestartSec = 2;
                # Retries slow down to one in 30 s: no display yet, or a
                # palette opened without a daemon still in use (exit 75).
                RestartSteps = 5;
                RestartMaxDelaySec = 30;
                # A daemon started some other way is running already.
                RestartPreventExitStatus = 3;
                # R1.2: keep applications launched from the palette alive across
                # a daemon restart. R5.1 replaces this with a transient scope
                # per application. Mirrored in packaging/zeshicast-gtk.service.
                KillMode = "process";
                # Единственное намеренное отличие запуска из палитры: setuid и
                # файловые capabilities не срабатывают (sudo/pkexec оттуда не
                # запустятся). Всё остальное обязано вести себя как из шелла.
                NoNewPrivileges = true;
                ProtectClock = true;
                ProtectHostname = true;
                ProtectKernelTunables = true;
                ProtectKernelModules = true;
                ProtectControlGroups = true;
              };
            };
          };
        };

      # Home Manager module: installs the package and defines the same daemon as
      # a systemd user service using Home Manager's unit-file schema.
      homeManagerModules.default = { config, lib, pkgs, ... }:
        let cfg = config.services.zeshicast;
        in {
          options.services.zeshicast = zeshicastModuleOptions { inherit lib pkgs; };

          config = lib.mkIf cfg.enable {
            home.packages = [ cfg.package ] ++ cfg.extraRuntimePackages;

            systemd.user.services.zeshicast = {
              Unit = {
                Description = "zeshicast launcher daemon + notification server";
                Documentation = [ "https://github.com/zeshi09/zeshicast" ];
                PartOf = [ "graphical-session.target" ];
                After = [ "graphical-session.target" ];
              };
              # Hardening (P4.1, вариант B). Зеркален
              # packaging/zeshicast-gtk.service -- держать в синхроне.
              # Почему здесь так мало, объяснено там же и в docs/security.md.
              Service = {
                ExecStart = "${lib.getExe cfg.package} --daemon";
                Restart = "on-failure";
                RestartSec = 2;
                # Retries slow down to one in 30 s: no display yet, or a
                # palette opened without a daemon still in use (exit 75).
                RestartSteps = 5;
                RestartMaxDelaySec = 30;
                # A daemon started some other way is running already.
                RestartPreventExitStatus = 3;
                # R1.2: keep applications launched from the palette alive across
                # a daemon restart. R5.1 replaces this with a transient scope
                # per application. Mirrored in packaging/zeshicast-gtk.service.
                KillMode = "process";
                # Единственное намеренное отличие запуска из палитры: setuid и
                # файловые capabilities не срабатывают.
                NoNewPrivileges = true;
                ProtectClock = true;
                ProtectHostname = true;
                ProtectKernelTunables = true;
                ProtectKernelModules = true;
                ProtectControlGroups = true;
              };
              Install.WantedBy = [ "graphical-session.target" ];
            };
          };
        };
    };
}
