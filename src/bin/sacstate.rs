//! sacstate
//! Are the Stellar Asset Contracts counted in survey/todos.json live or archived today?
//!
//! `todos` counts a contract as deployed when Soroban RPC returns its instance, and RPC returns
//! an archived instance too. This reads each instance again and tells the two apart: it is live
//! while the ledger has not passed its `liveUntilLedgerSeq`, and archived after that. Two more
//! readings are taken for each contract, so that the split does not rest on one field: whether
//! Horizon lists the contract for its asset, and what the RPC answers when a call to `symbol()`
//! is simulated (for an archived instance, its transaction data lists the entry to restore).
//!
//! Writes survey/sac-state.json and survey/SAC-STATE.md.
use serde_json::{json, Value};
use soroban_clear_sign_cases::chain::{get_json_retry, instance_key, rpc_retry, simulate_raw};
use soroban_clear_sign_cases::net::{HORIZON, RPC};
use std::fmt::Write as _;
use std::fs;
use stellar_xdr::{
    Limits, ReadXdr, ScAddress, SorobanTransactionData, SorobanTransactionDataExt, WriteXdr,
};

/// Simulates `symbol()` and returns how many archived entries the RPC's transaction data lists
/// for restoration before the call.
fn entries_to_restore(contract: &ScAddress) -> Result<usize, String> {
    let res = simulate_raw(contract, "symbol")?;
    let data = SorobanTransactionData::from_xdr_base64(
        res["transactionData"]
            .as_str()
            .ok_or("simulation returned no transaction data")?,
        Limits::none(),
    )
    .map_err(|e| e.to_string())?;
    Ok(match data.ext {
        SorobanTransactionDataExt::V0 => 0,
        SorobanTransactionDataExt::V1(ext) => ext.archived_soroban_entries.len(),
    })
}

fn main() {
    let todos: Value = serde_json::from_str(
        &fs::read_to_string("survey/todos.json").expect("survey/todos.json is read"),
    )
    .expect("survey/todos.json is JSON");

    let mut rows: Vec<Value> = Vec::new();
    let mut ledgers: Vec<u64> = Vec::new();
    let mut failed = false;
    for row in todos["same_code_assets"].as_array().into_iter().flatten() {
        let code = row["code"].as_str().unwrap_or_default();
        let counted: Vec<&Value> = row["deployed"].as_array().into_iter().flatten().collect();
        let mut contracts: Vec<Value> = Vec::new();
        for chunk in counted.chunks(100) {
            let ids: Vec<ScAddress> = chunk
                .iter()
                .map(|d| {
                    d["contract"]
                        .as_str()
                        .unwrap_or_default()
                        .parse()
                        .expect("a contract ID")
                })
                .collect();
            let keys: Vec<String> = ids
                .iter()
                .map(|id| instance_key(id).to_xdr_base64(Limits::none()).unwrap())
                .collect();
            let res = match rpc_retry("getLedgerEntries", json!({ "keys": keys })) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("code {code}: {e}");
                    failed = true;
                    continue;
                }
            };
            let latest = res["latestLedger"].as_u64().unwrap_or(0);
            ledgers.push(latest);
            for ((d, id), key) in chunk.iter().zip(&ids).zip(&keys) {
                let entry = res["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|e| e["key"] == *key);
                // No answer for a key means no instance at all. An answer without a lifetime
                // is not guessed at: it is recorded as unknown and fails the run.
                let (state, live_until) = match entry {
                    None => ("absent", None),
                    Some(e) => match e["liveUntilLedgerSeq"].as_u64() {
                        None => ("unknown", None),
                        Some(l) if l >= latest => ("live", Some(l)),
                        Some(l) => ("archived", Some(l)),
                    },
                };
                if state == "unknown" {
                    eprintln!("code {code}: no lifetime for {}", d["contract"]);
                    failed = true;
                }
                let listed = match get_json_retry(&format!(
                    "{HORIZON}/assets?asset_code={code}&asset_issuer={}",
                    d["issuer"].as_str().unwrap_or_default()
                )) {
                    Ok(a) => json!(a["_embedded"]["records"][0]["contract_id"] == d["contract"]),
                    Err(e) => {
                        eprintln!("code {code}: {e}");
                        failed = true;
                        Value::Null
                    }
                };
                let (simulated, to_restore) = match entries_to_restore(id) {
                    Ok(n) => (json!("succeeds"), json!(n)),
                    Err(e) => (json!(format!("fails: {e}")), Value::Null),
                };
                contracts.push(json!({
                    "contract": d["contract"], "issuer": d["issuer"],
                    "home_domain": d["home_domain"], "trustlines": d["trustlines"],
                    "called_in_sample": d["called_in_sample"],
                    "state": state, "live_until_ledger": live_until,
                    "horizon_lists_contract": listed,
                    "symbol_call_simulated": simulated, "entries_to_restore": to_restore,
                }));
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
        let count = |s: &str| contracts.iter().filter(|c| c["state"] == s).count();
        eprintln!(
            "code {code}: {} counted, {} live, {} archived, {} absent",
            contracts.len(),
            count("live"),
            count("archived"),
            count("absent")
        );
        rows.push(json!({
            "code": code, "counted": contracts.len(),
            "live": count("live"), "archived": count("archived"), "absent": count("absent"),
            "most_held": contracts.first().map(|c| c["state"].clone()),
            "contracts": contracts,
        }));
    }
    if failed {
        eprintln!("not every contract could be read: nothing written");
        std::process::exit(1);
    }

    let first = ledgers.iter().min().copied().unwrap_or(0);
    let last = ledgers.iter().max().copied().unwrap_or(0);
    let closed_at = get_json_retry(&format!("{HORIZON}/ledgers/{last}"))
        .ok()
        .and_then(|l| l["closed_at"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let total = |k: &str| rows.iter().filter_map(|r| r[k].as_u64()).sum::<u64>();
    // Contracts in a given state that also pass a test on their other readings.
    let with = |state: &str, test: &dyn Fn(&Value) -> bool| {
        rows.iter()
            .flat_map(|r| r["contracts"].as_array().into_iter().flatten())
            .filter(|c| c["state"] == state && test(c))
            .count()
    };
    let listed = |c: &Value| c["horizon_lists_contract"] == true;
    let restores = |c: &Value| {
        c["symbol_call_simulated"] == "succeeds" && c["entries_to_restore"].as_u64() > Some(0)
    };
    let plain =
        |c: &Value| c["symbol_call_simulated"] == "succeeds" && c["entries_to_restore"] == 0;
    let out = json!({
        "rpc": RPC, "horizon": HORIZON,
        "ledgers_read_at": [first, last], "last_ledger_closed_at": closed_at,
        "counted": total("counted"), "live": total("live"),
        "archived": total("archived"), "absent": total("absent"),
        "live_listed_by_horizon": with("live", &listed),
        "archived_listed_by_horizon": with("archived", &listed),
        "live_simulated_without_restoration": with("live", &plain),
        "archived_simulated_with_restoration": with("archived", &restores),
        "codes": rows,
    });
    fs::write(
        "survey/sac-state.json",
        serde_json::to_string_pretty(&out).unwrap() + "\n",
    )
    .unwrap();

    let mut md = String::new();
    let _ = writeln!(md, "# Live or archived: the Stellar Asset Contracts of `TODOS.md`\n\nGenerated by `cargo run --release --bin sacstate` from `todos.json`, at ledgers {first} to {last} (the last one closed at {closed_at}). Machine-readable copy: `sac-state.json`.\n\n`TODOS.md` counts a Stellar Asset Contract as deployed when Soroban RPC returns its contract instance, and RPC returns an archived instance too. Each instance was read again here: it is live while the ledger has not passed its `liveUntilLedgerSeq`, and archived after that.\n\nOf the {} contracts counted, {} were live, {} archived and {} had no instance left.\n\nTwo other readings were taken for each contract. Horizon's asset list gave the contract ID for {} of the {} live ones and {} of the {} archived ones, so a count made from Horizon can be lower than the one in `TODOS.md`. A call to `symbol()` was simulated on each: for {} of the {} live ones it succeeded with nothing to restore, and for {} of the {} archived ones it succeeded with the instance listed for restoration in the transaction data the RPC returned.{}\n\n| Code | Counted in `TODOS.md` | Live | Archived | The most held one is |\n| --- | --- | --- | --- | --- |",
        total("counted"), total("live"), total("archived"), total("absent"),
        with("live", &listed), total("live"), with("archived", &listed), total("archived"),
        with("live", &plain), total("live"), with("archived", &restores), total("archived"),
        if with("archived", &restores) > 0 { " A wallet can therefore still be asked to sign a call to an archived contract." } else { "" });
    for r in out["codes"].as_array().into_iter().flatten() {
        let _ = writeln!(
            md,
            "| `{}` | {} | {} | {} | {} |",
            r["code"].as_str().unwrap_or_default(),
            r["counted"],
            r["live"],
            r["archived"],
            r["most_held"].as_str().unwrap_or("-")
        );
    }
    fs::write("survey/SAC-STATE.md", md).unwrap();
}
