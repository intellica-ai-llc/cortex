//! The purchase-order request path (spec R1, R2, R3, R4, R12, R13).
//! authenticate -> validate -> compute total -> policy -> approval -> execute.
//! Everything is denied unless a check passes. Execution only ever happens in
//! `execute`, after policy and (when required) a valid approval.
use async_trait::async_trait;
use axum::{
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use cortex_security::approval::{action_hash, Approval, Context, Verifier};
use cortex_security::po_policy::{Decision, Order, Policy};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const PROPOSAL_TTL_SECS: u64 = 900;
const MAX_PENDING: usize = 10_000;
const MAX_LINES: usize = 100;

#[derive(Clone, Debug)]
pub struct AgentCred {
    pub agent: String,
    /// The user this agent key acts for. Real user delegation arrives with OAuth (zip 3b).
    pub requester: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub description: String,
    pub qty: u32,
    pub unit_minor: u64,
}

/// What Cortex will do, built only from authenticated identity and the validated payload.
#[derive(Clone, Debug)]
pub struct Proposal {
    pub id: String,
    pub agent: String,
    pub requester: String,
    pub vendor: String,
    pub currency: String,
    pub total_minor: u64,
    pub lines: Vec<Line>,
}

impl Proposal {
    pub fn order(&self) -> Order<'_> {
        Order {
            agent: &self.agent,
            requester: &self.requester,
            vendor: &self.vendor,
            currency: &self.currency,
            total_minor: self.total_minor,
        }
    }
}

/// The only way an order reaches an ERP. Implemented by connectors (zip 4a).
#[async_trait]
pub trait PoBackend: Send + Sync {
    async fn create(&self, p: &Proposal) -> Result<String, String>;
}

/// Default: nothing configured, so nothing executes.
pub struct NoBackend;

#[async_trait]
impl PoBackend for NoBackend {
    async fn create(&self, _: &Proposal) -> Result<String, String> {
        Err("no ERP backend configured".into())
    }
}

struct Pending {
    p: Proposal,
    expires_at: u64,
    claimed: bool,
}

#[derive(Clone)]
pub struct AppState {
    policy: Arc<Policy>,
    verifier: Arc<Verifier>,
    agents: Arc<HashMap<[u8; 32], AgentCred>>,
    admin: Option<[u8; 32]>,
    backend: Arc<dyn PoBackend>,
    pending: Arc<Mutex<HashMap<String, Pending>>>,
    killed: Arc<AtomicBool>,
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl AppState {
    /// `agents` maps the SHA-256 of an agent's API key to its identity.
    /// `admin` is the SHA-256 of the admin token; without it admin endpoints stay closed.
    pub fn new(
        policy: Policy,
        verifier: Verifier,
        agents: HashMap<[u8; 32], AgentCred>,
        admin: Option<[u8; 32]>,
        backend: Arc<dyn PoBackend>,
    ) -> Self {
        Self::with_clock(policy, verifier, agents, admin, backend, Arc::new(unix_now))
    }

    pub fn with_clock(
        policy: Policy,
        verifier: Verifier,
        agents: HashMap<[u8; 32], AgentCred>,
        admin: Option<[u8; 32]>,
        backend: Arc<dyn PoBackend>,
        now: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Self {
            policy: Arc::new(policy),
            verifier: Arc::new(verifier),
            agents: Arc::new(agents),
            admin,
            backend,
            pending: Arc::new(Mutex::new(HashMap::new())),
            killed: Arc::new(AtomicBool::new(false)),
            now,
        }
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/v1/purchase-orders/propose", post(propose))
        .route("/v1/purchase-orders/execute", post(execute))
        .route("/admin/kill", post(kill))
        .route("/admin/revive", post(revive))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(state)
}

type Reply = (StatusCode, Json<Value>);

fn err(code: StatusCode, msg: &str) -> Reply {
    (code, Json(json!({ "error": msg })))
}

fn token_digest(h: &HeaderMap) -> Option<[u8; 32]> {
    let v = h.get("authorization")?.to_str().ok()?;
    let t = v.strip_prefix("Bearer ")?;
    Some(Sha256::digest(t.as_bytes()).into())
}

fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn authenticate(s: &AppState, h: &HeaderMap) -> Option<AgentCred> {
    s.agents.get(&token_digest(h)?).cloned()
}

fn admin_ok(s: &AppState, h: &HeaderMap) -> bool {
    match (s.admin, token_digest(h)) {
        (Some(a), Some(d)) => ct_eq(&a, &d),
        _ => false,
    }
}

async fn kill(State(s): State<AppState>, h: HeaderMap) -> Reply {
    if !admin_ok(&s, &h) {
        return err(StatusCode::UNAUTHORIZED, "admin token required");
    }
    s.killed.store(true, Ordering::SeqCst);
    (StatusCode::OK, Json(json!({ "status": "killed" })))
}

async fn revive(State(s): State<AppState>, h: HeaderMap) -> Reply {
    if !admin_ok(&s, &h) {
        return err(StatusCode::UNAUTHORIZED, "admin token required");
    }
    s.killed.store(false, Ordering::SeqCst);
    (StatusCode::OK, Json(json!({ "status": "revived" })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeReq {
    vendor: String,
    currency: String,
    lines: Vec<Line>,
}

async fn propose(State(s): State<AppState>, h: HeaderMap, Json(req): Json<ProposeReq>) -> Reply {
    if s.killed.load(Ordering::SeqCst) {
        return err(StatusCode::SERVICE_UNAVAILABLE, "kill switch active");
    }
    let Some(cred) = authenticate(&s, &h) else {
        return err(StatusCode::UNAUTHORIZED, "invalid credentials");
    };
    if req.lines.is_empty() || req.lines.len() > MAX_LINES {
        return err(StatusCode::BAD_REQUEST, "1 to 100 lines required");
    }
    if req.vendor.is_empty() || req.vendor.len() > 64 || req.currency.is_empty() || req.currency.len() > 8 {
        return err(StatusCode::BAD_REQUEST, "invalid vendor or currency");
    }
    // R13: the total comes from the lines, never from the caller.
    let mut total: u64 = 0;
    for l in &req.lines {
        if l.qty == 0 || l.description.len() > 200 {
            return err(StatusCode::BAD_REQUEST, "invalid line");
        }
        let Some(t) = (l.qty as u64).checked_mul(l.unit_minor).and_then(|x| total.checked_add(x)) else {
            return err(StatusCode::BAD_REQUEST, "total overflows");
        };
        total = t;
    }
    let p = Proposal {
        id: hex::encode(rand::random::<[u8; 16]>()),
        agent: cred.agent,
        requester: cred.requester,
        vendor: req.vendor,
        currency: req.currency,
        total_minor: total,
        lines: req.lines,
    };
    let decision = match s.policy.decide(&p.order()) {
        Decision::Deny(reason) => {
            tracing::info!(agent = %p.agent, reason, "proposal denied");
            return (StatusCode::FORBIDDEN, Json(json!({ "decision": "deny", "reason": reason })));
        }
        Decision::Allow => "allow",
        Decision::NeedsApproval => "needs_approval",
    };
    let now = (s.now)();
    let hash = hex::encode(action_hash(&p.order()));
    let body = json!({
        "decision": decision, "proposal_id": p.id, "total_minor": p.total_minor,
        "action_hash": hash, "expires_at": now + PROPOSAL_TTL_SECS,
    });
    let Ok(mut map) = s.pending.lock() else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "internal error");
    };
    map.retain(|_, v| v.expires_at > now);
    if map.len() >= MAX_PENDING {
        return err(StatusCode::TOO_MANY_REQUESTS, "too many pending proposals");
    }
    map.insert(p.id.clone(), Pending { p, expires_at: now + PROPOSAL_TTL_SECS, claimed: false });
    (StatusCode::OK, Json(body))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalReq {
    approver: String,
    nonce: String,
    issued_at: u64,
    expires_at: u64,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecReq {
    proposal_id: String,
    approval: Option<ApprovalReq>,
}

fn unclaim(s: &AppState, id: &str) {
    if let Ok(mut m) = s.pending.lock() {
        if let Some(e) = m.get_mut(id) {
            e.claimed = false;
        }
    }
}

fn parse_approval(a: ApprovalReq, p: &Proposal) -> Option<Approval> {
    let nonce: [u8; 16] = hex::decode(a.nonce).ok()?.try_into().ok()?;
    let signature: [u8; 64] = hex::decode(a.signature).ok()?.try_into().ok()?;
    let ctx = Context {
        action_hash: action_hash(&p.order()),
        approver: a.approver,
        nonce,
        issued_at: a.issued_at,
        expires_at: a.expires_at,
    };
    Some(Approval { ctx, signature })
}

async fn execute(State(s): State<AppState>, h: HeaderMap, Json(req): Json<ExecReq>) -> Reply {
    if s.killed.load(Ordering::SeqCst) {
        return err(StatusCode::SERVICE_UNAVAILABLE, "kill switch active");
    }
    let Some(cred) = authenticate(&s, &h) else {
        return err(StatusCode::UNAUTHORIZED, "invalid credentials");
    };
    let now = (s.now)();
    // Claim the proposal so concurrent executes cannot both proceed.
    let p = {
        let Ok(mut map) = s.pending.lock() else {
            return err(StatusCode::INTERNAL_SERVER_ERROR, "internal error");
        };
        match map.get_mut(&req.proposal_id) {
            Some(e) if e.p.agent == cred.agent => {
                if e.expires_at <= now {
                    map.remove(&req.proposal_id);
                    return err(StatusCode::GONE, "proposal expired");
                }
                if e.claimed {
                    return err(StatusCode::CONFLICT, "proposal already in use");
                }
                e.claimed = true;
                e.p.clone()
            }
            _ => return err(StatusCode::NOT_FOUND, "unknown proposal"),
        }
    };
    let remove = |s: &AppState| {
        if let Ok(mut m) = s.pending.lock() {
            m.remove(&p.id);
        }
    };
    // Policy is decided again now; it may have changed since the proposal.
    match s.policy.decide(&p.order()) {
        Decision::Deny(reason) => {
            remove(&s);
            return (StatusCode::FORBIDDEN, Json(json!({ "decision": "deny", "reason": reason })));
        }
        Decision::NeedsApproval => {
            let Some(a) = req.approval.and_then(|a| parse_approval(a, &p)) else {
                unclaim(&s, &p.id);
                return err(StatusCode::FORBIDDEN, "valid approval required");
            };
            if let Err(e) = s.verifier.verify_and_consume(&s.policy, &p.order(), &a, now) {
                unclaim(&s, &p.id);
                tracing::warn!(?e, "approval rejected");
                return (StatusCode::FORBIDDEN, Json(json!({ "error": "approval rejected", "reason": format!("{e:?}") })));
            }
        }
        Decision::Allow => {}
    }
    // Checks passed: the proposal is spent whatever the backend does.
    remove(&s);
    match s.backend.create(&p).await {
        Ok(reference) => (StatusCode::OK, Json(json!({ "status": "executed", "erp_reference": reference }))),
        Err(e) => {
            tracing::error!(error = %e, "backend failed");
            err(StatusCode::BAD_GATEWAY, "backend failed")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use ed25519_dalek::SigningKey;
    use std::sync::atomic::AtomicUsize;
    use tower::ServiceExt;

    struct Counting(Arc<AtomicUsize>);
    #[async_trait]
    impl PoBackend for Counting {
        async fn create(&self, _: &Proposal) -> Result<String, String> {
            Ok(format!("PO{}", self.0.fetch_add(1, Ordering::SeqCst) + 1))
        }
    }

    fn digest(t: &str) -> [u8; 32] {
        Sha256::digest(t.as_bytes()).into()
    }

    struct T {
        app: Router,
        calls: Arc<AtomicUsize>,
        bob: SigningKey,
    }

    fn setup() -> T {
        let policy = Policy {
            agents: ["bot".into(), "bot2".into()].into(),
            requesters: [("ann".to_string(), 10_000)].into(),
            approvers: ["bob".into(), "ann".into()].into(),
            vendors: ["acme".into()].into(),
            currency: "TTD".into(),
            auto_limit: 1_000,
        };
        let (bob, ann) = (SigningKey::generate(&mut rand::rngs::OsRng), SigningKey::generate(&mut rand::rngs::OsRng));
        let keys = [("bob".to_string(), bob.verifying_key()), ("ann".to_string(), ann.verifying_key())].into();
        let agents = [
            (digest("k-bot"), AgentCred { agent: "bot".into(), requester: "ann".into() }),
            (digest("k-bot2"), AgentCred { agent: "bot2".into(), requester: "ann".into() }),
        ]
        .into();
        let calls = Arc::new(AtomicUsize::new(0));
        let st = AppState::with_clock(
            policy,
            Verifier::new(keys, 900),
            agents,
            Some(digest("admin")),
            Arc::new(Counting(calls.clone())),
            Arc::new(|| 1_000),
        );
        T { app: router(st), calls, bob }
    }

    async fn call(app: &Router, path: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
        let mut r = Request::post(path).header("content-type", "application/json");
        if let Some(t) = token {
            r = r.header("authorization", format!("Bearer {t}"));
        }
        let resp = app.clone().oneshot(r.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let code = resp.status();
        let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        (code, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    fn po(unit: u64, qty: u32) -> Value {
        json!({ "vendor": "acme", "currency": "TTD", "lines": [{ "description": "x", "qty": qty, "unit_minor": unit }] })
    }
    const PROPOSE: &str = "/v1/purchase-orders/propose";
    const EXEC: &str = "/v1/purchase-orders/execute";

    fn approval(t: &T, who: &SigningKey, name: &str, hash_hex: &str) -> Value {
        let hash: [u8; 32] = hex::decode(hash_hex).unwrap().try_into().unwrap();
        let ctx = Context { action_hash: hash, approver: name.into(), nonce: rand::random(), issued_at: 1_000, expires_at: 1_600 };
        let _ = t;
        let a = Approval::sign(ctx, who);
        json!({ "approver": name, "nonce": hex::encode(a.ctx.nonce), "issued_at": 1_000, "expires_at": 1_600, "signature": hex::encode(a.signature) })
    }

    #[tokio::test]
    async fn rejects_missing_or_bad_credentials() {
        let t = setup();
        assert_eq!(call(&t.app, PROPOSE, None, po(100, 1)).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(call(&t.app, PROPOSE, Some("nope"), po(100, 1)).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(call(&t.app, EXEC, Some("nope"), json!({"proposal_id":"x"})).await.0, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn denied_orders_never_execute() {
        let t = setup();
        let bad = json!({ "vendor": "evil", "currency": "TTD", "lines": [{ "description": "x", "qty": 1, "unit_minor": 100 }] });
        assert_eq!(call(&t.app, PROPOSE, Some("k-bot"), bad).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call(&t.app, PROPOSE, Some("k-bot"), po(10_001, 1)).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call(&t.app, EXEC, Some("k-bot"), json!({"proposal_id":"guess"})).await.0, StatusCode::NOT_FOUND);
        assert_eq!(t.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn caller_cannot_set_total_or_identity() {
        let t = setup();
        let mut b = po(100, 1);
        b["total_minor"] = json!(1);
        assert!(call(&t.app, PROPOSE, Some("k-bot"), b).await.0.is_client_error());
        let mut b = po(100, 1);
        b["requester"] = json!("someone");
        assert!(call(&t.app, PROPOSE, Some("k-bot"), b).await.0.is_client_error());
        let (c, v) = call(&t.app, PROPOSE, Some("k-bot"), po(3_000, 2)).await;
        assert_eq!((c, v["total_minor"].as_u64()), (StatusCode::OK, Some(6_000)));
        let (c, _) = call(&t.app, PROPOSE, Some("k-bot"), po(u64::MAX, 2)).await;
        assert_eq!(c, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn small_order_runs_once() {
        let t = setup();
        let (_, v) = call(&t.app, PROPOSE, Some("k-bot"), po(500, 1)).await;
        assert_eq!(v["decision"], "allow");
        let id = v["proposal_id"].as_str().unwrap();
        assert_eq!(call(&t.app, EXEC, Some("k-bot"), json!({ "proposal_id": id })).await.0, StatusCode::OK);
        assert_eq!(call(&t.app, EXEC, Some("k-bot"), json!({ "proposal_id": id })).await.0, StatusCode::NOT_FOUND);
        assert_eq!(t.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn large_order_needs_a_bound_single_use_approval() {
        let t = setup();
        let (_, v) = call(&t.app, PROPOSE, Some("k-bot"), po(5_000, 1)).await;
        assert_eq!(v["decision"], "needs_approval");
        let (id, hash) = (v["proposal_id"].as_str().unwrap(), v["action_hash"].as_str().unwrap());
        // no approval, and self-approval by the requester
        assert_eq!(call(&t.app, EXEC, Some("k-bot"), json!({ "proposal_id": id })).await.0, StatusCode::FORBIDDEN);
        let ann = SigningKey::generate(&mut rand::rngs::OsRng);
        let bad = approval(&t, &ann, "ann", hash);
        assert_eq!(call(&t.app, EXEC, Some("k-bot"), json!({ "proposal_id": id, "approval": bad })).await.0, StatusCode::FORBIDDEN);
        assert_eq!(t.calls.load(Ordering::SeqCst), 0);
        // valid approval
        let good = approval(&t, &t.bob, "bob", hash);
        let (c, _) = call(&t.app, EXEC, Some("k-bot"), json!({ "proposal_id": id, "approval": good.clone() })).await;
        assert_eq!(c, StatusCode::OK);
        // the same approval cannot be used for an identical new order
        let (_, v2) = call(&t.app, PROPOSE, Some("k-bot"), po(5_000, 1)).await;
        let id2 = v2["proposal_id"].as_str().unwrap();
        let (c, _) = call(&t.app, EXEC, Some("k-bot"), json!({ "proposal_id": id2, "approval": good })).await;
        assert_eq!(c, StatusCode::FORBIDDEN);
        assert_eq!(t.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn approval_for_one_order_does_not_cover_another() {
        let t = setup();
        let (_, a) = call(&t.app, PROPOSE, Some("k-bot"), po(5_000, 1)).await;
        let (_, b) = call(&t.app, PROPOSE, Some("k-bot"), po(6_000, 1)).await;
        let ap = approval(&t, &t.bob, "bob", a["action_hash"].as_str().unwrap());
        let (c, _) = call(&t.app, EXEC, Some("k-bot"), json!({ "proposal_id": b["proposal_id"], "approval": ap })).await;
        assert_eq!(c, StatusCode::FORBIDDEN);
        assert_eq!(t.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn another_agent_cannot_use_my_proposal() {
        let t = setup();
        let (_, v) = call(&t.app, PROPOSE, Some("k-bot"), po(500, 1)).await;
        let (c, _) = call(&t.app, EXEC, Some("k-bot2"), json!({ "proposal_id": v["proposal_id"] })).await;
        assert_eq!(c, StatusCode::NOT_FOUND);
        assert_eq!(t.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn admin_endpoints_need_the_admin_token() {
        let t = setup();
        assert_eq!(call(&t.app, "/admin/kill", None, json!({})).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(call(&t.app, "/admin/kill", Some("k-bot"), json!({})).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(call(&t.app, PROPOSE, Some("k-bot"), po(100, 1)).await.0, StatusCode::OK);
        assert_eq!(call(&t.app, "/admin/kill", Some("admin"), json!({})).await.0, StatusCode::OK);
        assert_eq!(call(&t.app, PROPOSE, Some("k-bot"), po(100, 1)).await.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(call(&t.app, "/admin/revive", Some("admin"), json!({})).await.0, StatusCode::OK);
        assert_eq!(call(&t.app, PROPOSE, Some("k-bot"), po(100, 1)).await.0, StatusCode::OK);
    }
}
