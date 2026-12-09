{
  description = "Pick and clean up Git worktrees across projects";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";

  nixConfig = {
    extra-substituters = [ "https://tarik02-git-yard.cachix.org" ];
    extra-trusted-public-keys = [
      "tarik02-git-yard.cachix.org-1:l60zkenz0GrTqa6XWMLzU4M72SG1O/2Y2YY479w435s="
    ];
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAllSystems (
        pkgs:
        let
          gitYard =
            {
              pkgs,
              portable ? false,
            }:
            pkgs.rustPlatform.buildRustPackage {
              pname = "git-yard";
              version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package.version;
              src = self;
              cargoLock.lockFile = ./Cargo.lock;
              nativeBuildInputs = [ pkgs.buildPackages.installShellFiles ];
              # The libc crate links iconv on Apple platforms. Portable macOS
              # releases take the static archive, searched before Darwin's
              # default dylib paths, so only system libraries stay dynamic.
              env.RUSTFLAGS = nixpkgs.lib.optionalString (
                portable && pkgs.stdenv.hostPlatform.isDarwin
              ) "-L native=${pkgs.pkgsStatic.libiconv.dev}/lib";
              nativeCheckInputs = [ pkgs.buildPackages.git ];
              postInstall = nixpkgs.lib.optionalString (pkgs.stdenv.buildPlatform.canExecute pkgs.stdenv.hostPlatform) ''
                installShellCompletion --cmd git-yard \
                  --bash <($out/bin/git-yard completions bash) \
                  --zsh <($out/bin/git-yard completions zsh) \
                  --fish <($out/bin/git-yard completions fish)
              '';
              meta.mainProgram = "git-yard";
            };
        in
        {
          default = gitYard { inherit pkgs; };
          release =
            if pkgs.stdenv.hostPlatform.isLinux then
              gitYard { pkgs = pkgs.pkgsStatic; }
            else
              gitYard {
                inherit pkgs;
                portable = true;
              };
        }
        // nixpkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
          # Fully static musl binary that runs on any Linux of the same
          # architecture, without Nix.
          static = self.packages.${pkgs.stdenv.hostPlatform.system}.release;
        }
      );

      # `nix run .#playground` starts a shell in a throwaway world with a
      # fake forge and a second machine; `nix run .#record -- TAPE` records
      # a VHS tape in a fresh one. See playground/README.md.
      apps = forAllSystems (
        pkgs:
        let
          gitYard = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
          script =
            name: file: extra:
            pkgs.writeShellApplication {
              inherit name;
              runtimeInputs = [
                pkgs.bashInteractive
                pkgs.coreutils
                pkgs.git
              ]
              ++ extra;
              text = ''
                export GIT_YARD_BIN="''${GIT_YARD_BIN:-${nixpkgs.lib.getExe gitYard}}"
                exec ${./playground}/${file} "$@"
              '';
            };
          app = program: {
            type = "app";
            program = nixpkgs.lib.getExe program;
          };
        in
        {
          playground = app (script "git-yard-playground" "playground.sh" [ ]);
          record = app (script "git-yard-record" "record.sh" [ pkgs.vhs ]);
          attach = app (script "git-yard-attach" "attach.sh" [ pkgs.gnused ]);
        }
      );

      homeManagerModules.default = import ./nix/home-manager.nix self;
      homeManagerModules.git-yard = self.homeManagerModules.default;

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
          packages = [
            pkgs.clippy
            pkgs.rustfmt
            pkgs.rust-analyzer
          ];
        };
      });
    };
}
