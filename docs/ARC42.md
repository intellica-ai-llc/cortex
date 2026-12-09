# Cortex architecture (arc42)

Target design. See `SPEC.md` for what is met; supersedes everything in `archive/`.

## 1. Goals
No unauthorised ERP write; evidence verifiable without trusting the server; simple to self-host.

## 2. Constraints
Rust; self-hosted; Odoo 19 JSON-2; MCP 2026-07-28; one organisation per install.

## 3. Context
Agent → (MCP) → Cortex → (JSON-2) → Odoo. Approvers use Cortex directly, never through the agent. An identity provider authenticates people and agents. Auditors read exported logs.

## 4. Solution strategy
One request path, deny by default, decisions made by deterministic code and never by a model. Text filtering is a hint, not a control.

## 5. Building blocks
| Crate | Responsibility |
|---|---|
| cortex-cli | start-up, configuration, keys |
| cortex-gateway | MCP endpoint and the single request path |
| cortex-security | identity, policy, approval |
| cortex-integration | Odoo connector; sole holder of ERP credentials |
| cortex-provenance | log and verifier |
| cortex-core | shared types |

Other modules in these crates are legacy until the plan uses or removes them.

## 6. Runtime
Endpoints (2c): `POST /v1/purchase-orders/propose`, `POST /v1/purchase-orders/execute`, `/admin/kill`, `/admin/revive`, `/health`. Propose returns a decision and an `action_hash`; execute needs the proposal id and, above the auto limit, an approver signature over that hash.

authenticate → validate → compute total → policy → (approval) → log intent → execute → log outcome.
Deny, expiry or a logging failure stops before execution. A timeout after execution is reconciled with Odoo before any retry.

## 7. Deployment
One Cortex binary beside Odoo and a database, TLS in front, signing key supplied at run time.

## 8. Cross-cutting
Money in integer minor units. Fail closed. Secrets never in the repo or logs. Every requirement has a test.

## 9. Decisions
| ADR | Decision | Why / revisit |
|---|---|---|
| 1 | Six core crates; the rest in experimental | One provable path first |
| 2 | Plain typed Rust policy | Small rule set; evaluate Cedar when users need to author rules |
| 3 | Odoo 19 first | Self-hostable test ERP |
| 4 | Authority = agent ∩ user | Agent cannot exceed the person it acts for |
| 5 | Approver signs with a personal key; Cortex stores only public keys | A compromised server cannot forge approvals. Approver signing UI is zip 6a; until then approvals are signed by tooling |

## 10. Quality scenarios
Changed parameters after approval: rejected. Same request twice: one order. Edited log entry: verifier fails.

## 11. Risks and debt
The server today still executes without policy or approval, uses a placeholder key and has open admin endpoints (fixed in 2c). A compromised Cortex host could forge new log entries; consider external anchoring of the chain head.

## 12. Glossary
Requester: the person an agent acts for. Intent record: log entry written before execution.
