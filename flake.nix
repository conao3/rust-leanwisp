{
  description = "Leanwisp: Rust source formatter for Lean 4";
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
    treefmt-nix = {
      url = "github:numtide/treefmt-nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    leankeel = {
      url = "github:conao3/rust-leankeel";
      inputs.nixpkgs.follows = "nixpkgs";
      inputs.leanfran.follows = "leanfran";
    };
    leanfran = {
      url = "github:conao3/lean-leanfran";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };
  outputs =
    inputs:
    inputs.flake-parts.lib.mkFlake { inherit inputs; } {
      systems = [
        "x86_64-linux"
        "aarch64-darwin"
      ];
      imports = [ inputs.treefmt-nix.flakeModule ];
      perSystem =
        { pkgs, system, ... }:
        let
          version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package.version;
          leanfran = inputs.leanfran.packages.${system}.leanfran;
          syntax = pkgs.stdenv.mkDerivation {
            pname = "leanwisp-syntax";
            inherit version;
            src = pkgs.lib.fileset.toSource {
              root = ./native;
              fileset = pkgs.lib.fileset.unions [
                ./native/Format.lean
                ./native/lake-manifest.json
                ./native/lakefile.toml
              ];
            };
            nativeBuildInputs = [
              pkgs.lean4
              pkgs.makeWrapper
            ];
            buildPhase = "export HOME=$TMPDIR; lake build";
            installPhase = ''
              install -Dm755 .lake/build/bin/leanwisp-syntax $out/bin/leanwisp-syntax
              wrapProgram $out/bin/leanwisp-syntax --set LEAN_SYSROOT ${pkgs.lean4}
            '';
          };
        in
        {
          treefmt = {
            projectRootFile = "flake.nix";
            programs.nixfmt.enable = true;
            programs.rustfmt.enable = true;
            programs.ruff-check.enable = true;
            programs.ruff-format.enable = true;
          };
          devShells.default = pkgs.mkShell {
            packages = [
              pkgs.cargo
              pkgs.rustc
              pkgs.clippy
              pkgs.rustfmt
              pkgs.rust-analyzer
              pkgs.lean4
              pkgs.gnumake
              pkgs.python315
              leanfran
              inputs.leankeel.packages.${system}.default
            ];
            LEANFRAN_CLI = "${leanfran}/bin/leanfran";
            LEANWISP_SYNTAX = "${syntax}/bin/leanwisp-syntax";
          };
          packages.default = pkgs.rustPlatform.buildRustPackage {
            pname = "leanwisp";
            inherit version;
            src = pkgs.lib.fileset.toSource {
              root = ./.;
              fileset = pkgs.lib.fileset.difference (pkgs.lib.fileset.unions [
                ./.leanfran
                ./Cargo.lock
                ./Cargo.toml
                ./build.rs
                ./flake.lock
                ./lean
                ./lean-toolchain
                ./native/Format.lean
                ./native/lake-manifest.json
                ./native/lakefile.toml
                ./src
                ./tests
              ]) (pkgs.lib.fileset.maybeMissing ./lean/.lake);
            };
            cargoLock.lockFile = ./Cargo.lock;
            nativeBuildInputs = [ pkgs.makeWrapper ];
            nativeCheckInputs = [ pkgs.lean4 ];
            LEANFRAN_OFFLINE = "1";
            LEANWISP_SYNTAX = "${syntax}/bin/leanwisp-syntax";
            postInstall = "wrapProgram $out/bin/leanwisp --set LEANWISP_SYNTAX ${syntax}/bin/leanwisp-syntax --prefix PATH : ${
              pkgs.lib.makeBinPath [ pkgs.lean4 ]
            }";
            meta = {
              mainProgram = "leanwisp";
              license = pkgs.lib.licenses.asl20;
            };
          };
        };
    };
}
