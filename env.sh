# Source this to use the project's private toolchain.
G1FLEET="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export RUSTUP_HOME="$G1FLEET/.toolchain/rustup" CARGO_HOME="$G1FLEET/.toolchain/cargo"
export PATH="$CARGO_HOME/bin:$PATH" UNITREE_SDK2_PATH="$G1FLEET/vendor/unitree_sdk2"
