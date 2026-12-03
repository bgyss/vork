# Same glibc baseline as the Linux vork distribution.
FROM ghcr.io/astral-sh/uv:0.9.17 AS uv
FROM ubuntu:22.04@sha256:b000e69a50ff940390233025e7a337fb8469b509e2334fa4d018ac30f3e18cdb
COPY --from=uv /uv /usr/local/bin/uv
RUN apt-get update && apt-get install -y --no-install-recommends \
    binutils ca-certificates curl clang-15 llvm-15 libc++-15-dev libc++abi-15-dev \
    libunwind-15-dev libclang-common-15-dev libc6-dev make \
    && rm -rf /var/lib/apt/lists/*
RUN curl -fsSLo /tmp/cmake.tar.gz https://github.com/Kitware/CMake/releases/download/v3.31.10/cmake-3.31.10-linux-x86_64.tar.gz \
    && echo '3cb3dd247b6a1de2d0f4b20c6fd4326c9024e894cebc9dc8699758887e566ca7  /tmp/cmake.tar.gz' | sha256sum -c \
    && mkdir /opt/cmake && tar -xzf /tmp/cmake.tar.gz --strip-components=1 -C /opt/cmake \
    && rm /tmp/cmake.tar.gz
ENV UV_PYTHON_INSTALL_DIR=/opt/python PATH=/opt/cmake/bin:/usr/local/bin:/usr/bin:/bin
RUN uv python install 3.12.12
WORKDIR /source
ENTRYPOINT ["uv", "run", "--offline", "--no-project", "--python", "3.12.12", "python", "scripts/build-vdb"]
