#!/usr/bin/env bash
set -euo pipefail
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
source "$root/linux/core-env.sh"
if ! command -v cargo >/dev/null; then
  export RUSTUP_HOME="$root/target/linux-toolchain/rustup"
  export CARGO_HOME="$root/target/linux-toolchain/cargo"
  export PATH="$CARGO_HOME/bin:$PATH"
fi
# The app's own workspace (`app/`), apart from the engine's precision features.
export CARGO_TARGET_DIR="${NEGS_UI_TARGET_DIR:-$root/app/target}"
read -r -a toolchain <<< "${NEGS_TOOLCHAIN-+1.100.0}"
command="$1"
shift
exec cargo "${toolchain[@]}" "$command" --manifest-path "$root/app/Cargo.toml" "$@"
