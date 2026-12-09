# Cortex

A self-hosted control point between AI agents and ERP systems: policy, human approval, execution and evidence for every write.

**Status: early development. Not for production or real data.** The current server runs a text filter and then executes; it does not yet enforce roles or approval, uses a placeholder signing key and has unauthenticated admin endpoints. Bind it to a trusted machine only.

## Build

    cargo build --workspace
    cargo test --workspace

## Layout

- `crates/`: the six core crates
- `experimental/`: earlier modules, not built or supported
- `docs/SPEC.md`: what we are building and how we prove it
- `docs/archive/`: earlier design documents; their claims are not verified
