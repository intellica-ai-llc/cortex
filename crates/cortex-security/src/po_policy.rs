//! Deny-by-default policy for purchase orders (spec R1, R2, R12).
//! Pure logic: not yet wired into the request path.
//! Callers must pass an authenticated identity and a server-computed total (R13).
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default)]
pub struct Policy {
    pub agents: HashSet<String>,
    /// User -> highest order total (minor units) they may request.
    pub requesters: HashMap<String, u64>,
    pub approvers: HashSet<String>,
    pub vendors: HashSet<String>,
    pub currency: String,
    /// Totals above this need human approval.
    pub auto_limit: u64,
}

#[derive(Debug)]
pub struct Order<'a> {
    pub agent: &'a str,
    pub requester: &'a str,
    pub vendor: &'a str,
    pub currency: &'a str,
    pub total_minor: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    NeedsApproval,
    Deny(&'static str),
}

impl Policy {
    /// Authority is the intersection of what the agent and the user may do.
    pub fn decide(&self, o: &Order) -> Decision {
        use Decision::*;
        if !self.agents.contains(o.agent) {
            return Deny("unknown agent");
        }
        let Some(&limit) = self.requesters.get(o.requester) else {
            return Deny("unknown requester");
        };
        if !self.vendors.contains(o.vendor) {
            return Deny("vendor not approved");
        }
        if o.currency != self.currency {
            return Deny("currency not allowed");
        }
        if o.total_minor == 0 {
            return Deny("empty order");
        }
        if o.total_minor > limit {
            return Deny("over requester limit");
        }
        if o.total_minor > self.auto_limit {
            NeedsApproval
        } else {
            Allow
        }
    }

    /// Segregation of duties: neither the requester nor the agent may approve.
    pub fn may_approve(&self, approver: &str, o: &Order) -> bool {
        self.approvers.contains(approver) && approver != o.requester && approver != o.agent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> Policy {
        Policy {
            agents: ["bot".into()].into(),
            requesters: [("ann".to_string(), 10_000)].into(),
            approvers: ["ann".into(), "bob".into(), "bot".into()].into(),
            vendors: ["acme".into()].into(),
            currency: "TTD".into(),
            auto_limit: 1_000,
        }
    }

    fn order(total_minor: u64) -> Order<'static> {
        Order { agent: "bot", requester: "ann", vendor: "acme", currency: "TTD", total_minor }
    }

    #[test]
    fn thresholds() {
        let p = policy();
        assert_eq!(p.decide(&order(1_000)), Decision::Allow);
        assert_eq!(p.decide(&order(1_001)), Decision::NeedsApproval);
        assert_eq!(p.decide(&order(10_000)), Decision::NeedsApproval);
        assert!(matches!(p.decide(&order(10_001)), Decision::Deny(_)));
        assert!(matches!(p.decide(&order(0)), Decision::Deny(_)));
    }

    #[test]
    fn denies_unknowns() {
        let p = policy();
        for o in [
            Order { agent: "x", ..order(5) },
            Order { requester: "x", ..order(5) },
            Order { vendor: "x", ..order(5) },
            Order { currency: "USD", ..order(5) },
        ] {
            assert!(matches!(p.decide(&o), Decision::Deny(_)), "{o:?}");
        }
        assert!(matches!(Policy::default().decide(&order(5)), Decision::Deny(_)));
    }

    #[test]
    fn segregation_of_duties() {
        let (p, o) = (policy(), order(5_000));
        assert!(p.may_approve("bob", &o));
        assert!(!p.may_approve("ann", &o));
        assert!(!p.may_approve("bot", &o));
        assert!(!p.may_approve("eve", &o));
    }
}
