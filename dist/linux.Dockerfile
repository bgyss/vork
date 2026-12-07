FROM rust:1.96.0-slim AS rust
# Compile the optional reader against the same libav ABI as the L4 workers.
# Only headers and pkg-config metadata enter the older glibc build environment.
FROM ubuntu:24.04 AS avheaders
RUN apt-get update && apt-get install -y --no-install-recommends libavformat-dev && mkdir /headers && cd / && cp -a --parents usr/include/*/libav* usr/lib/*/pkgconfig/libav*.pc usr/lib/*/pkgconfig/libswresample.pc /headers/
FROM ubuntu:22.04 AS build
COPY --from=avheaders /headers/ /
RUN apt-get update && apt-get install -y --no-install-recommends build-essential ca-certificates pkg-config clang libclang-dev python3 && rm -rf /var/lib/apt/lists/*
COPY --from=rust /usr/local/cargo /usr/local/cargo
COPY --from=rust /usr/local/rustup /usr/local/rustup
ENV PATH=/usr/local/cargo/bin:$PATH CARGO_HOME=/usr/local/cargo RUSTUP_HOME=/usr/local/rustup CARGO_TARGET_DIR=/target
WORKDIR /src
# Resolve the checkout's Rust channel once, before the per-commit build step.
COPY rust-toolchain.toml ./
RUN rustc --version
COPY dist/slang.json ./dist/
COPY scripts/install-slang ./scripts/
RUN python3 scripts/install-slang /opt/slang
ENV VORK_SLANGC=/opt/slang/bin/slangc
ARG VORK_SHADER_CACHE=dist/empty-shader-cache
COPY ${VORK_SHADER_CACHE} /shader-cache
ARG VORK_BUILD_COMMIT
# Compile with the checkout visible only to this step. Drop the private Cargo
# products and downloads before BuildKit snapshots the release outputs.
RUN --mount=type=bind,target=/src,rw \
    mkdir -p /target /release/licenses && test -n "$VORK_BUILD_COMMIT" \
    && VORK_BUILD_COMMIT="$VORK_BUILD_COMMIT" python3 scripts/build-with-shader-cache --cache /shader-cache -- cargo build --locked --release -p vork-cli --message-format=json-render-diagnostics > /target/build.jsonl \
    && strip --strip-unneeded /target/release/vork \
    && python3 scripts/linux-build-receipt.py --requirements dist/linux-build.json /target/build.jsonl /target/release/vork /target/release/vork-build.json \
    && mv /target/release/vork /target/release/vork-build.json /target/release/vork-slang-filesystem /release/ \
    && cp crates/vork-render/src/ltc/LICENSE.ltc crates/vork-render/src/ltc/LICENSE.three /release/licenses/ \
    && cp crates/vork-render/src/ltc/README.md /release/licenses/LTC.md \
    && rm -rf /target "$CARGO_HOME/registry" "$CARGO_HOME/git"
RUN /release/vork --version && objdump -T /release/vork | sed -n 's/.*(GLIBC_\([0-9.]*\)).*/\1/p' | sort -Vu | tail -1
FROM ubuntu:22.04 AS smoke
RUN apt-get update && apt-get install -y --no-install-recommends libstdc++6 libgcc-s1 && rm -rf /var/lib/apt/lists/*
COPY --from=build /release/vork /usr/local/bin/vork
RUN vork --version
FROM scratch AS artifact
COPY --from=build /shader-cache /shader-cache
COPY --from=smoke /usr/local/bin/vork /vork
COPY --from=build /release/vork-build.json /vork-build.json
COPY --from=build /release/vork-slang-filesystem /vork-slang-filesystem
COPY --from=build /release/licenses /licenses
