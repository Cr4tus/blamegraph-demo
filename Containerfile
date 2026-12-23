# Linux with perf and Rust, for trying the gate locally in Podman. See the README.
FROM docker.io/library/rust:1-bookworm
RUN apt-get update \
 && apt-get install -y --no-install-recommends linux-perf git \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --create-home --uid 1000 bg \
 && mkdir -p /target /work \
 && chown bg:bg /target /work
USER bg
