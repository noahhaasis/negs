# AppImage compatibility baseline: Ubuntu 24.04 LTS. Binaries built here need
# at most its glibc, and take Wayland, X11, xkbcommon, fontconfig and the
# Vulkan loader and drivers from the host. See docs/linux-distribution.md.
FROM ubuntu:24.04@sha256:24737cef17f4e22b1977df7d9a05e77c4e28b7da5b8911f8d8ccda136bf3573c
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        build-essential pkg-config git curl ca-certificates xz-utils \
        python3 patchelf file desktop-file-utils squashfs-tools cmake \
        libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev \
        libfontconfig-dev libfreetype-dev libdbus-1-dev zlib1g-dev \
    && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN curl -sSfLo /tmp/rustup-init https://static.rust-lang.org/rustup/archive/1.29.1/x86_64-unknown-linux-gnu/rustup-init \
    && echo 'dda7234360b7f578ca8b0ddcb80145646fa61a67c1720a5abc7051b35c9fcb71  /tmp/rustup-init' | sha256sum -c \
    && chmod +x /tmp/rustup-init && /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain 1.100.0 \
    && rm /tmp/rustup-init && rustc -vV
