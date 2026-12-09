mod config;

use clap::{Parser, Subcommand};
use cortex_gateway::po_api::{self, AppState, NoBackend};
use cortex_security::approval::{Approval, Context};
use ed25519_dalek::SigningKey;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::sync::Arc;

#[derive(Parser)]
#[command(name = "cortex", about = "Cortex: governed AI agent access to ERP")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the server
    Serve {
        #[arg(short, long, default_value = "cortex.toml")]
        config: String,
    },
    /// Print a random token (give it to an agent or admin; keep only its hash)
    GenToken,
    /// Read a token from stdin and print its SHA-256 for the config file
    HashToken,
    /// Print a new approver key pair (keep the secret; put the public key in the config)
    ApproverKeygen,
    /// Sign an approval (secret key in env CORTEX_APPROVER_SECRET)
    Approve {
        #[arg(long)]
        approver: String,
        /// action_hash returned by the propose call
        #[arg(long)]
        action_hash: String,
        #[arg(long, default_value_t = 600)]
        ttl: u64,
    },
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    match Cli::parse().command {
        Commands::Serve { config } => {
            let parts = config::Config::load(&config).and_then(|c| {
                let bind = c.bind.clone();
                c.into_parts().map(|p| (bind, p))
            })?;
            let (bind, p) = parts;
            let state = AppState::new(p.policy, p.verifier, p.agents, p.admin, Arc::new(NoBackend));
            let listener = tokio::net::TcpListener::bind(&bind).await?;
            tracing::warn!("no ERP backend is configured yet: approved orders will not execute");
            tracing::info!("Cortex listening on {bind}");
            axum::serve(listener, po_api::router(state)).await?;
        }
        Commands::GenToken => println!("{}", hex::encode(rand::random::<[u8; 32]>())),
        Commands::HashToken => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            println!("{}", hex::encode(Sha256::digest(s.trim().as_bytes())));
        }
        Commands::ApproverKeygen => {
            let k = SigningKey::generate(&mut rand::rngs::OsRng);
            println!("secret: {}", hex::encode(k.to_bytes()));
            println!("public: {}", hex::encode(k.verifying_key().to_bytes()));
        }
        Commands::Approve { approver, action_hash: h, ttl } => {
            let secret: [u8; 32] = hex::decode(std::env::var("CORTEX_APPROVER_SECRET")?.trim())?
                .try_into()
                .map_err(|_| "secret must be 64 hex characters")?;
            let hash: [u8; 32] = hex::decode(h.trim())?.try_into().map_err(|_| "action hash must be 64 hex characters")?;
            let t = now();
            let ctx = Context { action_hash: hash, approver, nonce: rand::random(), issued_at: t, expires_at: t + ttl };
            let a = Approval::sign(ctx, &SigningKey::from_bytes(&secret));
            println!(
                "{}",
                serde_json::json!({
                    "approver": a.ctx.approver, "nonce": hex::encode(a.ctx.nonce),
                    "issued_at": a.ctx.issued_at, "expires_at": a.ctx.expires_at,
                    "signature": hex::encode(a.signature),
                })
            );
        }
    }
    Ok(())
}
