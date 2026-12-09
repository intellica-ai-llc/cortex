# Cortex

A self-hosted control point between AI agents and ERP systems: policy, human approval, execution and evidence for every write.

**Status: early development. Not for production or real data.** Purchase orders pass through policy and signed approval, but there is no ERP connector yet, state is kept in memory, and there is no TLS. Bind it to a trusted machine only.

## Try it

    cargo build
    cp cortex.example.toml cortex.toml     # fill in the values; the file explains how
    cargo run -p cortex-cli -- serve

Helpers: `gen-token`, `hash-token`, `approver-keygen`, `approve` (see `--help`).

Flow: the agent calls `propose`, gets a decision and `action_hash`; if approval is needed the approver signs that hash with `approve`; the agent calls `execute` with the proposal id and approval.

## Layout

- `crates/`: the six core crates
- `experimental/`: earlier modules, not built or supported
- `docs/SPEC.md`: requirements and status; `docs/ARC42.md`: design; `docs/PLAN.md`: next steps
- `docs/archive/`: earlier design documents; their claims are not verified
