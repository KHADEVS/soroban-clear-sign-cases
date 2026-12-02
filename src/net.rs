//! Minimal HTTP helpers for Horizon and Soroban RPC (used only by the fetch tools).
use serde_json::{json, Value};

pub const HORIZON: &str = "https://horizon.stellar.org";
pub const RPC: &str = "https://mainnet.sorobanrpc.com";

/// One HTTP client with time limits: without them a dropped connection blocks a tool forever.
fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(20))
            .timeout_read(std::time::Duration::from_secs(120))
            .timeout_write(std::time::Duration::from_secs(60))
            .user_agent("soroban-clear-sign-cases")
            .build()
    })
}

pub fn get_json(url: &str) -> Result<Value, String> {
    agent()
        .get(url)
        .call()
        .map_err(|e| format!("GET {url}: {e}"))?
        .into_json()
        .map_err(|e| format!("GET {url}: {e}"))
}

pub fn rpc(method: &str, params: Value) -> Result<Value, String> {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let v: Value = agent()
        .post(RPC)
        .send_json(body)
        .map_err(|e| format!("{method}: {e}"))?
        .into_json()
        .map_err(|e| format!("{method}: {e}"))?;
    if let Some(err) = v.get("error") {
        return Err(format!("{method}: {err}"));
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| format!("{method}: no result"))
}
