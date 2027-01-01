# ClusterFuzzLite builder image for rhoella-rs (rhoella/rhoella#466).
# The base image carries the latest nightly Rust toolchain and cargo-fuzz
# on PATH (docs/build-integration/rust_lang.md). ClusterFuzzLite copies
# the repository into the build context, so no git clone happens here.
FROM gcr.io/oss-fuzz-base/base-builder-rust

COPY . $SRC/rhoella-rs
WORKDIR $SRC/rhoella-rs
COPY ./.clusterfuzzlite/build.sh $SRC/
