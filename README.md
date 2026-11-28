# rhoella-rs

The Rust port of [rhoella](https://github.com/rhoella/rhoella) — a
minimal Fluent (FTL) engine for Metanorma (from the Greek ῥοία: the
flow). Conformance contract: the vendored `testsuite/` snapshots
rhoella/rhoella's testsuite at a pinned ref; CI re-verifies the
snapshot against the SSOT and runs the parity + conformance suites.

    cargo test
