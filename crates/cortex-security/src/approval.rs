//! Approvals signed by the approver, bound to one exact order (spec R3).
//! The server holds only approvers' public keys, so it cannot forge an approval.
//! Not yet wired into the request path (zip 2c).
use crate::po_policy::{Decision, Order, Policy};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;

const ACTION_TAG: &[u8] = b"cortex.po.v1";
const APPROVAL_TAG: &[u8] = b"cortex.approval.v1";

fn put(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(bytes);
}

/// Hash of every order field that matters, with unambiguous encoding.
pub fn action_hash(o: &Order) -> [u8; 32] {
    let mut b = Vec::new();
    put(&mut b, ACTION_TAG);
    for s in [o.agent, o.requester, o.vendor, o.currency] {
        put(&mut b, s.as_bytes());
    }
    b.extend_from_slice(&o.total_minor.to_be_bytes());
    Sha256::digest(&b).into()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub action_hash: [u8; 32],
    pub approver: String,
    pub nonce: [u8; 16],
    pub issued_at: u64,
    pub expires_at: u64,
}

impl Context {
    pub fn new(o: &Order, approver: &str, issued_at: u64, ttl_secs: u64) -> Self {
        Self {
            action_hash: action_hash(o),
            approver: approver.to_string(),
            nonce: rand::random(),
            issued_at,
            expires_at: issued_at.saturating_add(ttl_secs),
        }
    }

    /// The exact bytes the approver signs.
    pub fn bytes(&self) -> Vec<u8> {
        let mut b = Vec::new();
        put(&mut b, APPROVAL_TAG);
        put(&mut b, &self.action_hash);
        put(&mut b, self.approver.as_bytes());
        put(&mut b, &self.nonce);
        b.extend_from_slice(&self.issued_at.to_be_bytes());
        b.extend_from_slice(&self.expires_at.to_be_bytes());
        b
    }
}

#[derive(Debug, Clone)]
pub struct Approval {
    pub ctx: Context,
    pub signature: [u8; 64],
}

impl Approval {
    /// Done on the approver's side, never by the server.
    pub fn sign(ctx: Context, key: &SigningKey) -> Self {
        let signature = key.sign(&ctx.bytes()).to_bytes();
        Self { ctx, signature }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ApprovalError {
    UnknownApprover,
    BadSignature,
    ActionMismatch,
    NotYetValid,
    Expired,
    LifetimeTooLong,
    PolicyDenied,
    NotAuthorisedToApprove,
    Replay,
    Internal,
}

pub struct Verifier {
    keys: HashMap<String, VerifyingKey>,
    max_ttl_secs: u64,
    /// nonce -> expiry; pruned as entries expire.
    used: Mutex<HashMap<[u8; 16], u64>>,
}

impl Verifier {
    pub fn new(keys: HashMap<String, VerifyingKey>, max_ttl_secs: u64) -> Self {
        Self { keys, max_ttl_secs, used: Mutex::new(HashMap::new()) }
    }

    /// Check an approval against the order and current policy, then burn it.
    /// Policy and approver rights are re-checked now, not at issue time.
    pub fn verify_and_consume(
        &self,
        policy: &Policy,
        order: &Order,
        a: &Approval,
        now: u64,
    ) -> Result<(), ApprovalError> {
        use ApprovalError::*;
        let key = self.keys.get(&a.ctx.approver).ok_or(UnknownApprover)?;
        key.verify_strict(&a.ctx.bytes(), &Signature::from_bytes(&a.signature))
            .map_err(|_| BadSignature)?;
        if a.ctx.action_hash != action_hash(order) {
            return Err(ActionMismatch);
        }
        if a.ctx.issued_at > now {
            return Err(NotYetValid);
        }
        if now >= a.ctx.expires_at {
            return Err(Expired);
        }
        if a.ctx.expires_at.saturating_sub(a.ctx.issued_at) > self.max_ttl_secs {
            return Err(LifetimeTooLong);
        }
        if matches!(policy.decide(order), Decision::Deny(_)) {
            return Err(PolicyDenied);
        }
        if !policy.may_approve(&a.ctx.approver, order) {
            return Err(NotAuthorisedToApprove);
        }
        let mut used = self.used.lock().map_err(|_| Internal)?;
        used.retain(|_, exp| *exp > now);
        if used.contains_key(&a.ctx.nonce) {
            return Err(Replay);
        }
        used.insert(a.ctx.nonce, a.ctx.expires_at);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn policy() -> Policy {
        Policy {
            agents: ["bot".into()].into(),
            requesters: [("ann".to_string(), 10_000)].into(),
            approvers: ["ann".into(), "bob".into(), "bot".into()].into(),
            vendors: ["acme".into(), "evil".into()].into(),
            currency: "TTD".into(),
            auto_limit: 1_000,
        }
    }
    fn order(total_minor: u64) -> Order<'static> {
        Order { agent: "bot", requester: "ann", vendor: "acme", currency: "TTD", total_minor }
    }
    fn key() -> SigningKey {
        SigningKey::generate(&mut rand::rngs::OsRng)
    }
    fn setup() -> (Verifier, SigningKey) {
        let bob = key();
        let keys = [("bob".to_string(), bob.verifying_key())].into();
        (Verifier::new(keys, 900), bob)
    }
    fn approve(o: &Order, k: &SigningKey) -> Approval {
        Approval::sign(Context::new(o, "bob", 1_000, 600), k)
    }
    const NOW: u64 = 1_100;

    #[test]
    fn valid_approval_works_once() {
        let (v, k) = setup();
        let (p, o) = (policy(), order(5_000));
        let a = approve(&o, &k);
        assert_eq!(v.verify_and_consume(&p, &o, &a, NOW), Ok(()));
        assert_eq!(v.verify_and_consume(&p, &o, &a, NOW), Err(ApprovalError::Replay));
    }

    #[test]
    fn changed_parameters_are_rejected() {
        let (v, k) = setup();
        let p = policy();
        let a = approve(&order(5_000), &k);
        let evil = Order { vendor: "evil", ..order(5_000) };
        for o in [order(5_001), evil] {
            assert_eq!(v.verify_and_consume(&p, &o, &a, NOW), Err(ApprovalError::ActionMismatch));
        }
    }

    #[test]
    fn time_limits() {
        let (v, k) = setup();
        let (p, o) = (policy(), order(5_000));
        let a = approve(&o, &k);
        assert_eq!(v.verify_and_consume(&p, &o, &a, 999), Err(ApprovalError::NotYetValid));
        assert_eq!(v.verify_and_consume(&p, &o, &a, 1_600), Err(ApprovalError::Expired));
        let long = Approval::sign(Context::new(&o, "bob", 1_000, 5_000), &k);
        assert_eq!(v.verify_and_consume(&p, &o, &long, NOW), Err(ApprovalError::LifetimeTooLong));
    }

    #[test]
    fn signature_checks() {
        let (v, k) = setup();
        let (p, o) = (policy(), order(5_000));
        let forged = approve(&o, &key());
        assert_eq!(v.verify_and_consume(&p, &o, &forged, NOW), Err(ApprovalError::BadSignature));
        let mut tampered = approve(&o, &k);
        tampered.ctx.expires_at += 1;
        assert_eq!(v.verify_and_consume(&p, &o, &tampered, NOW), Err(ApprovalError::BadSignature));
        let stranger = Approval::sign(Context::new(&o, "eve", 1_000, 600), &key());
        assert_eq!(v.verify_and_consume(&p, &o, &stranger, NOW), Err(ApprovalError::UnknownApprover));
    }

    #[test]
    fn requester_and_agent_cannot_approve() {
        let (ann, bot) = (key(), key());
        let keys = [("ann".to_string(), ann.verifying_key()), ("bot".to_string(), bot.verifying_key())].into();
        let v = Verifier::new(keys, 900);
        let (p, o) = (policy(), order(5_000));
        for (who, k) in [("ann", &ann), ("bot", &bot)] {
            let a = Approval::sign(Context::new(&o, who, 1_000, 600), k);
            assert_eq!(v.verify_and_consume(&p, &o, &a, NOW), Err(ApprovalError::NotAuthorisedToApprove));
        }
    }

    #[test]
    fn policy_is_rechecked_at_use() {
        let (v, k) = setup();
        let o = order(5_000);
        let a = approve(&o, &k);
        let mut p = policy();
        p.vendors.clear();
        assert_eq!(v.verify_and_consume(&p, &o, &a, NOW), Err(ApprovalError::PolicyDenied));
        let mut p = policy();
        p.approvers.remove("bob");
        assert_eq!(v.verify_and_consume(&p, &o, &a, NOW), Err(ApprovalError::NotAuthorisedToApprove));
    }

    #[test]
    fn one_winner_under_concurrency() {
        let (v, k) = setup();
        let (v, p) = (Arc::new(v), Arc::new(policy()));
        let a = Arc::new(approve(&order(5_000), &k));
        let wins: usize = (0..16)
            .map(|_| {
                let (v, p, a) = (v.clone(), p.clone(), a.clone());
                std::thread::spawn(move || v.verify_and_consume(&p, &order(5_000), &a, NOW).is_ok())
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().unwrap() as usize)
            .sum();
        assert_eq!(wins, 1);
    }

    #[test]
    fn hash_encoding_is_unambiguous() {
        let a = Order { agent: "ab", requester: "c", ..order(1) };
        let b = Order { agent: "a", requester: "bc", ..order(1) };
        assert_ne!(action_hash(&a), action_hash(&b));
    }
}
