# rhoella CLI container image (ghcr.io/rhoella/rhoella).
#
# The linux/amd64 release binaries (rhoella, rhoella-lsp, rhoella-mcp)
# from the GitHub Release on debian:bookworm-slim with ca-certificates.
# Built and pushed by .github/workflows/container.yml, which stages this
# Dockerfile beside the three binaries in an empty build context.
# ENTRYPOINT is `rhoella`, so CLI arguments pass straight through:
#
#   docker run --rm -v "$PWD:/work" ghcr.io/rhoella/rhoella:0.3.81 lint /work/catalog.ftl
#   docker run --rm ghcr.io/rhoella/rhoella:0.3.81 version
#
# The base image is pinned by digest (the debian:bookworm-slim index
# digest at 2026-12-19); refresh the digest and the tag together.
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c

ARG VERSION=dev
LABEL org.opencontainers.image.title="rhoella" \
      org.opencontainers.image.description="The rhoella CLI: Fluent (FTL) and MessageFormat 2 lint, validate, format, extract, XLIFF 2.2 and ICU MF1 migration, with the rhoella-lsp language server and rhoella-mcp server." \
      org.opencontainers.image.source="https://github.com/rhoella/rhoella-rs" \
      org.opencontainers.image.url="https://github.com/rhoella/rhoella-rs" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.licenses="BSD-2-Clause"

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*

COPY rhoella rhoella-lsp rhoella-mcp /usr/local/bin/
RUN chmod 755 /usr/local/bin/rhoella /usr/local/bin/rhoella-lsp /usr/local/bin/rhoella-mcp

ENTRYPOINT ["rhoella"]
CMD ["--help"]
