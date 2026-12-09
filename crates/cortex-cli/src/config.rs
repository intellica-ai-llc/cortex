//! Configuration is read from one TOML file. Anything missing or malformed stops start-up.
use cortex_gateway::po_api::AgentCred;
use cortex_security::approval::Verifier;
use cortex_security::po_policy::Policy;
use ed25519_dalek::VerifyingKey;
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_bind")]
    pub bind: String,
    /// SHA-256 (hex) of the admin token. Without it, admin endpoints stay closed.
    pub admin_token_sha256: Option<String>,
    #[serde(default = "default_ttl")]
    pub max_approval_ttl_secs: u64,
    pub policy: PolicyCfg,
    pub agent_keys: Vec<AgentKeyCfg>,
    /// approver name -> ed25519 public key (hex)
    pub approver_keys: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyCfg {
    pub currency: String,
    pub auto_limit_minor: u64,
    pub vendors: Vec<String>,
    pub agents: Vec<String>,
    pub approvers: Vec<String>,
    /// requester -> highest order total in minor units
    pub requesters: HashMap<String, u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentKeyCfg {
    pub agent: String,
    pub requester: String,
    /// SHA-256 (hex) of the agent's API key
    pub sha256: String,
}

fn default_bind() -> String {
    "127.0.0.1:8787".into()
}
fn default_ttl() -> u64 {
    900
}

pub struct Parts {
    pub policy: Policy,
    pub verifier: Verifier,
    pub agents: HashMap<[u8; 32], AgentCred>,
    pub admin: Option<[u8; 32]>,
}

fn hex32(s: &str, what: &str) -> Result<[u8; 32], String> {
    hex::decode(s)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| format!("{what}: expected 64 hex characters"))
}

impl Config {
    pub fn load(path: &str) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
        toml::from_str(&text).map_err(|e| format!("invalid config: {e}"))
    }

    pub fn into_parts(self) -> Result<Parts, String> {
        let p = &self.policy;
        if p.currency.is_empty() || p.vendors.is_empty() || p.agents.is_empty() || p.approvers.is_empty() || p.requesters.is_empty() {
            return Err("policy needs currency, vendors, agents, approvers and requesters".into());
        }
        if self.agent_keys.is_empty() {
            return Err("at least one agent key is required".into());
        }
        let mut agents = HashMap::new();
        for k in &self.agent_keys {
            if !p.agents.contains(&k.agent) || !p.requesters.contains_key(&k.requester) {
                return Err(format!("agent key for {} must name a policy agent and requester", k.agent));
            }
            let d = hex32(&k.sha256, "agent key sha256")?;
            if agents.insert(d, AgentCred { agent: k.agent.clone(), requester: k.requester.clone() }).is_some() {
                return Err("duplicate agent key".into());
            }
        }
        let mut keys = HashMap::new();
        for (name, pk) in &self.approver_keys {
            let vk = VerifyingKey::from_bytes(&hex32(pk, "approver key")?).map_err(|_| format!("invalid public key for {name}"))?;
            keys.insert(name.clone(), vk);
        }
        if p.approvers.iter().any(|a| !keys.contains_key(a)) {
            return Err("every policy approver needs a public key".into());
        }
        let admin = self.admin_token_sha256.as_deref().map(|s| hex32(s, "admin token sha256")).transpose()?;
        let policy = Policy {
            agents: p.agents.iter().cloned().collect(),
            requesters: p.requesters.clone(),
            approvers: p.approvers.iter().cloned().collect(),
            vendors: p.vendors.iter().cloned().collect(),
            currency: p.currency.clone(),
            auto_limit: p.auto_limit_minor,
        };
        Ok(Parts { policy, verifier: Verifier::new(keys, self.max_approval_ttl_secs), agents, admin })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> String {
        let pk = hex::encode(ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]).verifying_key().to_bytes());
        let h = "11".repeat(32);
        format!(
            r#"
admin_token_sha256 = "{h}"
[policy]
currency = "TTD"
auto_limit_minor = 100000
vendors = ["acme"]
agents = ["bot"]
approvers = ["bob"]
[policy.requesters]
ann = 1000000
[[agent_keys]]
agent = "bot"
requester = "ann"
sha256 = "{h}"
[approver_keys]
bob = "{pk}"
"#
        )
    }

    #[test]
    fn valid_config_loads() {
        let c: Config = toml::from_str(&sample()).unwrap();
        assert_eq!(c.bind, "127.0.0.1:8787");
        assert!(c.into_parts().is_ok());
    }

    #[test]
    fn broken_configs_are_refused() {
        let bad_hash = sample().replace(&"11".repeat(32), "zz");
        let c: Config = toml::from_str(&bad_hash).unwrap();
        assert!(c.into_parts().is_err());
        let unknown_agent = sample().replace("agent = \"bot\"\nrequester", "agent = \"other\"\nrequester");
        let c: Config = toml::from_str(&unknown_agent).unwrap();
        assert!(c.into_parts().is_err());
        assert!(toml::from_str::<Config>("surprise = 1").is_err());
    }
}
