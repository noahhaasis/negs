# source me: cargo on PATH + the project's fast release profile, blood on PATH
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:/opt/homebrew/opt/rustup/bin:$PATH"
for t in "$HOME"/.rustup/toolchains/*/bin; do command -v cargo >/dev/null || export PATH="$t:$PATH"; done
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_INCREMENTAL=true CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=false MACOSX_DEPLOYMENT_TARGET=14.0
