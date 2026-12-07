#!/usr/bin/env bash
# Usage: build-linux.sh <out_file> [git-rev=HEAD]
# Builds a committed snapshot (never the working tree) like the release job: ubuntu:22.04, Rust 1.93.0.
set -euo pipefail
out=$1 rev=${2:-HEAD}
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
# Reuse the local image: rebuilding re-resolves ubuntu:22.04 on Docker Hub, which fails offline.
docker image inspect supa-dev-builder >/dev/null 2>&1 || docker build -t supa-dev-builder - <<'EOF'
FROM ubuntu:22.04
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    libx11-dev libxi-dev libxcursor-dev libxrandr-dev libxinerama-dev libgl1-mesa-dev libxkbcommon-dev \
    libwayland-dev pkg-config build-essential curl ca-certificates && rm -rf /var/lib/apt/lists/*
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.93.0
ENV PATH=/root/.cargo/bin:$PATH CARGO_TARGET_DIR=/target
EOF
# Source goes in as a tar on stdin and the binary comes out on stdout, so no host paths are mounted.
# tar -m stamps files with extraction time: archive mtimes are commit times and could fool cargo's freshness check.
git -C "$repo" -c core.autocrlf=false archive "$rev" | docker run --rm -i \
    -v supa-dev-cargo-registry:/root/.cargo/registry -v supa-dev-target:/target supa-dev-builder \
    bash -c 'mkdir /src && tar -xm -C /src && cd /src && cargo build --release --locked >&2 && cat /target/release/supa-dev' \
    > "$out.part"
mv "$out.part" "$out"
chmod +x "$out"
echo "built $(git -C "$repo" rev-parse --short "$rev") -> $out" >&2
