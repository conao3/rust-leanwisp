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
      url = "github:conao3/rust-leankeel/a5815bf6a1432902444e14514e26b9421ea0a1f0";
      inputs.nixpkgs.follows = "nixpkgs";
      inputs.leanfran.follows = "leanfran";
    };
    leanfran = {
      url = "github:conao3/lean-leanfran/420a7dce66dda3cbfd03b884d453cb8de63a0fc6";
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
          leanfran = inputs.leanfran.packages.${system}.leanfran;
          syntax = pkgs.stdenv.mkDerivation {
            pname = "leanwisp-syntax";
            version = "0.3.1";
            src = ./native;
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
            version = "0.3.1";
            src = ./.;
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
