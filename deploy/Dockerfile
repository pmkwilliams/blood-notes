# syntax=docker/dockerfile:1
# blood-notes-server. Build from the repository root:
#   docker build -f deploy/Dockerfile -t blood-notes-server .

FROM debian:trixie-slim AS build
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates clang curl git lld \
    && rm -rf /var/lib/apt/lists/*

# Blood 0.0.19. The digests are pinned here, so a changed release fails the build.
RUN set -eu; \
    case "$(uname -m)" in \
      x86_64)  arch=x86_64; sum=1ed9c1a22f26a5de04901a0cd2ac4e5dc86fc74dc1151231d30cc01f88a1b9c8 ;; \
      aarch64) arch=arm64;  sum=248d179c4d42c238a05ab8508b5de2c9ee32782290532274e8056393e46d1e90 ;; \
      *) echo "Blood has no release for $(uname -m)" >&2; exit 1 ;; \
    esac; \
    name="blood-0.0.19-linux-$arch.tar.gz"; \
    mkdir /tmp/blood; cd /tmp/blood; \
    curl -fsSLO "https://github.com/anomalyco/blood/releases/download/v0.0.19/$name"; \
    curl -fsSL -o install.sh https://github.com/anomalyco/blood/raw/v0.0.19/tools/install/install.sh; \
    echo "$sum  $name" > SHA256SUMS.txt; \
    sh install.sh --version 0.0.19 --archive "$name" --checksums SHA256SUMS.txt; \
    rm -rf /tmp/blood
ENV PATH="/root/.blood/bin:${PATH}"

WORKDIR /src
COPY workspace.blood package.lock ./
COPY blood ./blood
# The machine that runs this may have an older CPU than the one that builds it.
RUN blood pkg fetch && BLOOD_CPU=generic blood build bn_server.main --release -o /blood-notes-server

FROM debian:trixie-slim
COPY --from=build /blood-notes-server /usr/local/bin/blood-notes-server
RUN mkdir /data
ENV PORT=8787 BLOOD_NOTES_DB=/data/blood-notes.db
EXPOSE 8787
# No VOLUME line: Railway refuses it. Mount a volume at /data to keep the notes.
CMD ["blood-notes-server"]
