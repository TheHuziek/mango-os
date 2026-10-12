{
  description = "Entorno de desarrollo para Kernel en Rust (RISC-V 64GC)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay.url = "github:oxalica/rust-overlay";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, rust-overlay, flake-utils, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        overlays = [ (import rust-overlay) ];
        pkgs = import nixpkgs {
          inherit system overlays;
        };

        # Herramienta de Rust Nightly con soporte para bare-metal y RISC-V
        rustToolchain = pkgs.rust-bin.nightly.latest.default.override {
          extensions = [ "rust-src" "llvm-tools-preview" ];
          targets = [ "riscv64gc-unknown-none-elf" ];
        };
      in
      {
        devShells.default = pkgs.mkShell {
          buildInputs = with pkgs; [
            rustToolchain
            qemu        # Emulador qemu-system-riscv64
            gdb         # Para depuración remota con QEMU
          ];

          # Variables de entorno opcionales o mensajes de bienvenida
          shellHook = ''
            echo "🚀 Entorno Nix para Kernel RISC-V (Rust) cargado."
            echo "• Rust: $(rustc --version)"
            echo "• QEMU: $(qemu-system-riscv64 --version | head -n 1)"
          '';
        };
      }
    );
}