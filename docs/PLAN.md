# Cortex delivery plan

## Start here (engineers and new chats)
1. Read `SPEC.md` (requirements), `ARC42.md` (design), then this file.
2. Take the first unchecked item. One item is one zip, small enough for one session.
3. Each round: research standards and competitors, record changes in `SPEC.md`, build, test, tick the item, add a log line.
4. Done means `cargo build` and `cargo test` pass and each claimed requirement has a test.
5. Work on `main`. Files go at their repo paths so `unzip -o` applies them.

## 1.0 means
Self-hosted, single organisation, purchase orders in Odoo 19, installable from the README, externally reviewed and piloted. It does not mean multi-ERP or SaaS.

## Zips
- [x] 1  Cleanup, spec, CI
- [x] 2a Plan, arc42, policy engine (not wired in)
- [x] 2b Approver-signed, expiring, single-use approvals bound to a parameter hash (R3)
- [x] 2c Server wired: identity, policy, approval; admin auth; old direct-execute path removed (R1, R4, R13)
- [ ] 3a MCP 2026-07-28 tool endpoint (R5)
- [ ] 3b OAuth/OIDC identity for agent and user (R5, R12)
- [ ] 4a Odoo connector with test instance; Cortex computes totals (R10, R13)
- [ ] 4b Idempotency, partial-failure recovery, cancel (R6, R7)
- [ ] 5a Durable signed hash-chained log, intent before execution (R8, R9)
- [ ] 5b Offline verifier (R9)
- [ ] 6a Approver web page showing server-derived facts (R14)
- [ ] 6b Attack tests and dependency audit (R11)
- [ ] 7a Packaging, TLS, backup and restore, health and metrics, runbook
- [ ] 7b Demo, docs, licence review
- [ ] 8  External security review, one pilot, fixes, tag 1.0

Show the demo to outside people after 5b. Do not call it production ready before 8.

## Log
- Zip 2a: approval binding is widely recommended, so it is not a differentiator on its own. Added R12 to R14.
- Zip 2b: agent approval flaws are now a research topic (approval laundering, what-you-see-is-what-you-sign). Approver-held keys added so the server cannot forge approvals; policy re-checked when an approval is used, to prevent drift.
- Zip 2c: purchase orders run only through propose then execute. Open items: unauthenticated callers currently get a body-validation error before a 401 (6b); approvals and proposals live in memory, so a restart forgets them (5a); agent keys bind one fixed requester until OAuth (3b); a backend failure spends the proposal and approval until recovery exists (4b).
