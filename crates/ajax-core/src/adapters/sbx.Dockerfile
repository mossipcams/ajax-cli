ARG BASE=docker/sandbox-templates:shell
FROM ${BASE}
USER root
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
      git-lfs pkg-config libsqlite3-dev fd-find file sqlite3 zip xxd bsdextrautils netcat-openbsd iproute2 iputils-ping shellcheck tmux python-is-python3 python3-venv python3-yaml python3-numpy python3-pil python3-pytest \
    && rm -rf /var/lib/apt/lists/* \
    && ln -s /usr/bin/fdfind /usr/local/bin/fd
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH CARGO_PROFILE_DEV_DEBUG=line-tables-only
RUN mkdir -p /opt/ajax /opt/rustup /opt/cargo/bin \
    && chown -R agent:agent /opt/ajax /opt/rustup /opt/cargo
USER agent
ARG AJAX_HARNESSES="@anthropic-ai/claude-code@2.1.355 \
      @anthropic-ai/claude-agent-sdk@0.3.331 \
      @agentclientprotocol/claude-agent-acp@0.112.0 \
      @agentclientprotocol/codex-acp@2.12.0 \
      @openai/codex@0.172.0 \
      acpx@0.22.0 \
      @earendil-works/pi-coding-agent@1.6.0 \
      @cursor/sdk@1.4.2 \
      opencode-ai@1.19.6"
RUN set -eu \
    && npm install -g $AJAX_HARNESSES \
    && npm_root="$(npm root -g)" \
    && target="$npm_root/@anthropic-ai/claude-code/bin/claude.exe" \
    && if [ ! -f "$target" ]; then echo "missing claude binary: $target" >&2; exit 1; fi \
    && find "$npm_root" -path '*/claude-agent-sdk-linux-*/claude' -type f -print0 | xargs -0 -r -n1 ln -sf "$target" \
    && claude --version \
    && npm cache clean --force
LABEL ajax.harnesses="$AJAX_HARNESSES"
RUN mkdir -p /opt/ajax && ln -s "$(npm root -g)/@anthropic-ai/claude-agent-sdk" /opt/ajax/claude-agent-sdk \
    && ln -s "$(npm root -g)/@cursor/sdk" /opt/ajax/cursor-sdk
COPY . /tmp/ctx
USER root
RUN if [ -d /tmp/ctx/pi-acp ]; then \
      R="$(npm root -g)" \
      && cp -a /tmp/ctx/pi-acp "$R/pi-acp" \
      && chown -R agent:agent "$R/pi-acp" \
      && ln -s "$R/pi-acp/dist/index.js" /usr/local/bin/pi-acp; \
    fi \
  && if [ -f /tmp/ctx/ajax ]; then install -m 755 /tmp/ctx/ajax /usr/local/bin/ajax; fi \
  && rm -rf /tmp/ctx
USER agent
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.100.1 --component clippy --component rustfmt --no-modify-path
RUN set -eu \
    && case "$(dpkg --print-architecture)" in arm64) NEXTEST=linux-arm ;; *) NEXTEST=linux ;; esac \
    && curl -fsSL "https://get.nexte.st/latest/$NEXTEST" -o /tmp/nextest.tar.gz \
    && tar zxf /tmp/nextest.tar.gz -C /opt/cargo/bin \
    && rm -f /tmp/nextest.tar.gz
RUN set -eu \
    && curl -fsSL "https://github.com/fallow-rs/cargo-fallow/releases/download/v0.5.0/cargo-fallow-0.5.0-$(uname -m)-unknown-linux-musl.tar.gz" -o /tmp/cargo-fallow.tar.gz \
    && mkdir -p /tmp/cargo-fallow-extract \
    && tar zxf /tmp/cargo-fallow.tar.gz -C /tmp/cargo-fallow-extract \
    && cp "/tmp/cargo-fallow-extract/cargo-fallow-0.5.0-$(uname -m)-unknown-linux-musl/cargo-fallow" /opt/cargo/bin/cargo-fallow \
    && chmod 755 /opt/cargo/bin/cargo-fallow \
    && rm -rf /tmp/cargo-fallow.tar.gz /tmp/cargo-fallow-extract
RUN set -eu \
    && curl -fsSL "https://github.com/rtk-ai/rtk/releases/latest/download/rtk-$(uname -m)-unknown-linux-musl.tar.gz" -o /tmp/rtk.tar.gz \
    && mkdir -p /tmp/rtk-extract \
    && tar zxf /tmp/rtk.tar.gz -C /tmp/rtk-extract \
    && cp /tmp/rtk-extract/rtk /opt/cargo/bin/rtk \
    && chmod 755 /opt/cargo/bin/rtk \
    && rm -rf /tmp/rtk.tar.gz /tmp/rtk-extract
RUN npm install -g pnpm @ast-grep/cli
USER root
RUN mkdir -p /opt/cursor && chown agent:agent /opt/cursor
USER agent
RUN curl -fsSL https://cursor.com/install | HOME=/opt/cursor bash
USER root
RUN ln -s /opt/cursor/.local/bin/cursor-agent /usr/local/bin/cursor-agent \
    && ln -s /opt/cursor/.local/bin/cursor-agent /usr/local/bin/agent
RUN printf 'export PATH="%s"\n' "$PATH" > /etc/profile.d/ajax-path.sh
USER agent
