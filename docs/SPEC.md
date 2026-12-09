# Cortex specification v2 (checkpoint 2c)

## Goal
An agent can propose an ERP write. Nothing reaches the ERP unless policy allows it and any required human approval is given. Every decision leaves verifiable evidence.

## First use case
Create and confirm a purchase order in Odoo Community 19, through the JSON-2 API (`/json/2/<model>/<method>`, bearer API key).

## Required path
identify caller → validate input → policy → approval → record intent → execute → record outcome

## Requirements (each needs an automated test; none is met end to end; R1 and R2 have policy-level tests only)
| ID | Requirement | Zip |
|----|-------------|-----|
| R1 | Deny by default; a denied call never reaches a connector | 2 (done in 2c, tested) |
| R2 | Policy covers role, amount, vendor and requester ≠ approver | 2 |
| R3 | Approval is signed by the approver's own key, expires, is single-use and bound to a hash of the exact parameters; policy is re-checked when used (library done in 2b, not yet wired in) | 2 |
| R4 | Keys are loaded from outside the code; admin endpoints need authentication | 2 (done in 2c for the server path; log signing key comes in 5a) |
| R5 | MCP 2026-07-28 stateless requests and its OAuth authorization | 3 |
| R6 | A retry never creates a second order. JSON-2 commits each call separately, so confirm must be recoverable after a partial failure | 4 |
| R7 | A confirmed order can be cancelled under the same controls | 4 |
| R8 | If intent cannot be recorded, do not execute | 5 |
| R9 | Signed, hash-chained log; an offline verifier detects edits, removals and reordering | 5 |
| R10 | The agent never holds ERP credentials | 4 |
| R11 | Attack tests: injection, parameter swapping, replay, self-approval | 6 |
| R12 | Effective authority is what both the agent and the requester may do | 3 |
| R13 | Totals and vendor are derived by Cortex from the actual payload, never taken on the agent's word | 4 (total computed from lines in 2c; vendor check against ERP data in 4a) |
| R14 | The approver sees server-derived facts, not only the agent's description | 6 |

## Out of scope for now
Model routing, agent councils, memory, research swarms, other ERPs.

## Positioning (hypothesis, re-tested every round)
Self-hosted MCP gateways already exist, and at least one Odoo MCP server already offers gated writes. Cortex must therefore show more than a gate: ERP business rules, transaction-bound approval, safe retry and reversal, and evidence an auditor can verify without trusting Cortex.
