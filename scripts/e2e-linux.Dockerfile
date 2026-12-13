# Linux E2E on any machine with Docker: Ubuntu 24.04 with an X server (Xvfb), a window manager,
# the AT-SPI bus and agent-desktop. The container builds Querybook from the mounted checkout
# (its target folder lives in a volume, not in yours) and runs scripts/e2e-windows-linux.mjs.
#
#   docker build -t querybook-e2e-linux -f scripts/e2e-linux.Dockerfile scripts
#   docker run --rm --shm-size=1g -v "$PWD":/src -v querybook-linux-target:/src/target \
#     -v querybook-linux-cargo:/root/.cargo/registry querybook-e2e-linux
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8
# The release workflow's build libraries, then the desktop the test drives.
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl xz-utils build-essential pkg-config perl \
      libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libayatana-appindicator3-dev libxdo-dev \
      xvfb openbox dbus-x11 at-spi2-core fonts-dejavu-core \
 && rm -rf /var/lib/apt/lists/*
# Node 24 (node:sqlite) with agent-desktop; Rust with the wasm target and Trunk, as in release.yml.
ARG NODE=24.15.0 TRUNK=0.21.14 AGENT_DESKTOP=1.3.0
RUN curl -fsSL "https://nodejs.org/dist/v$NODE/node-v$NODE-linux-$(dpkg --print-architecture | sed s/amd64/x64/).tar.xz" \
      | tar -xJ -C /usr/local --strip-components=1 \
 && npm install -g "agent-desktop@$AGENT_DESKTOP"
ENV CARGO_HOME=/root/.cargo PATH=/root/.cargo/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal -t wasm32-unknown-unknown \
 && curl -fsSL "https://github.com/trunk-rs/trunk/releases/download/v$TRUNK/trunk-$(uname -m)-unknown-linux-gnu.tar.gz" \
      | tar -xz -C /usr/local/bin
# WebKitGTK in a container: no namespaces for its sandbox, no GPU.
ENV WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1 \
    GDK_BACKEND=x11 DISPLAY=:99
WORKDIR /src
# Querybook's single-instance check and agent-desktop both need the session bus.
CMD ["sh", "-c", "npx --yes @tauri-apps/cli@2.12.4 build --no-bundle && export XDG_RUNTIME_DIR=$(mktemp -d) && (Xvfb :99 -screen 0 1600x1000x24 -nolisten tcp &) && sleep 1 && exec dbus-run-session -- sh -c 'openbox & sleep 1; node scripts/e2e-windows-linux.mjs target/release/querybook'"]
