//! todos [ledgers] [quick] [--cache <file>] [--events-cache <file>]
//! Mainnet data for four open items (TODOs) of the draft:
//! 1. §5.3, which Stellar Asset Contract functions users sign: every transaction of a sample of
//!    ledgers (root calls and authorization trees), plus every `clawback`, `set_authorized` and
//!    `set_admin` event of the RPC window traced back to the operation that emitted it.
//! 2. §3.1, token symbols: `symbol()` of every Wasm contract seen that exports it, simulated.
//!    A token is seen through a call in the sample, a `transfer` event of any form in the sampled
//!    transactions, or a SEP-41 `transfer` event anywhere in the window (three topics; those of a
//!    Stellar Asset Contract carry a fourth, the asset).
//! 3. §5.3, the issuer: issued assets that reuse the code of an asset seen (and `XLM`), and how
//!    many of them have a deployed Stellar Asset Contract (live or archived: `sacstate` tells
//!    the two apart).
//! 4. §3, formats: the parameter types of the Wasm functions called in the sample.
//!
//! The ledger sample and the tracing of the events take the longest. With `--cache <file>` the
//! sample is saved to that file, or read from it when the file exists, and `--events-cache
//! <file>` does the same for the events, so a later step can be run again without them.
//!
//! Writes survey/todos.json and survey/TODOS.md.
use serde_json::{json, Value};
use soroban_clear_sign_cases::chain::{
    get_entries, get_json_retry, instance_key, ledger_transactions, operations, parse_asset,
    resolve, rpc_retry, simulate_call, source_account, spec_section, ContractRecord,
};
use soroban_clear_sign_cases::net::{HORIZON, RPC};
use soroban_clear_sign_cases::render::{asset_contract_id, network_id, MAINNET};
use soroban_clear_sign_cases::spec::{text, type_name, Spec};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use stellar_xdr::{
    ContractEvent, ContractEventBody, HostFunction, Limits, OperationBody, ReadXdr, ScAddress,
    ScSymbol, ScVal, SorobanAuthorizedFunction, SorobanAuthorizedInvocation, SorobanCredentials,
    TransactionEnvelope, WriteXdr,
};

type Key = (String, String);

/// The SAC functions the draft names, listed even when absent.
const SAC_FUNCTIONS: [&str; 10] = [
    "transfer",
    "approve",
    "burn",
    "trust",
    "transfer_from",
    "burn_from",
    "mint",
    "clawback",
    "set_admin",
    "set_authorized",
];
/// Events traced over the whole window (issuer-only functions; classic operations emit them too).
const TRACED_EVENTS: [&str; 3] = ["clawback", "set_authorized", "set_admin"];
/// The origin given to an event of a traced name that a Stellar Asset Contract did not emit.
const NOT_SAC: &str = "not a Stellar Asset Contract (a Wasm contract's own event)";
/// Codes checked for other issued assets with the same code, besides those seen.
const WELL_KNOWN: [&str; 8] = ["XLM", "USDC", "EURC", "USDT", "BTC", "ETH", "AQUA", "yXLM"];

#[derive(Default)]
struct Sample {
    ledgers: Vec<u32>,
    txs: u64,
    soroban_txs: u64,
    /// (contract, function) -> place -> count. Places: "root call" or "auth <root|sub> <creds>".
    places: BTreeMap<Key, BTreeMap<String, u64>>,
    /// (contract, function) -> addresses that signed for it (op source for root calls).
    signers: BTreeMap<Key, BTreeSet<String>>,
    examples: BTreeMap<Key, Vec<String>>,
    /// `transfer` events of any form in the sampled transactions, and the contracts that emitted them.
    transfer_events: u64,
    transfer_contracts: BTreeSet<String>,
    /// Contracts of the sampled events whose address is the Stellar Asset Contract address of an
    /// asset the event names (CAP-67 uses that address even when no contract is deployed).
    asset_addresses: BTreeSet<String>,
}

impl Sample {
    /// Maps keyed by a pair are written as lists of entries, since JSON keys are strings.
    fn to_json(&self) -> Value {
        json!({
            "ledgers": self.ledgers, "txs": self.txs, "soroban_txs": self.soroban_txs,
            "places": self.places.iter().collect::<Vec<_>>(),
            "signers": self.signers.iter().collect::<Vec<_>>(),
            "examples": self.examples.iter().collect::<Vec<_>>(),
            "transfer_events": self.transfer_events, "transfer_contracts": self.transfer_contracts,
            "asset_addresses": self.asset_addresses,
        })
    }

    fn from_json(v: &Value) -> Result<Self, serde_json::Error> {
        fn entries<T: serde::de::DeserializeOwned>(
            v: &Value,
        ) -> Result<BTreeMap<Key, T>, serde_json::Error> {
            Ok(serde_json::from_value::<Vec<(Key, T)>>(v.clone())?
                .into_iter()
                .collect())
        }
        Ok(Sample {
            ledgers: serde_json::from_value(v["ledgers"].clone())?,
            txs: serde_json::from_value(v["txs"].clone())?,
            soroban_txs: serde_json::from_value(v["soroban_txs"].clone())?,
            places: entries(&v["places"])?,
            signers: entries(&v["signers"])?,
            examples: entries(&v["examples"])?,
            transfer_events: serde_json::from_value(v["transfer_events"].clone())?,
            transfer_contracts: serde_json::from_value(v["transfer_contracts"].clone())?,
            asset_addresses: serde_json::from_value(v["asset_addresses"].clone())?,
        })
    }

    /// Notes the contracts that emitted a `transfer` event in a sampled transaction.
    fn record_events(&mut self, events: &[String], net: &[u8; 32]) {
        let transfer = ScVal::Symbol(ScSymbol("transfer".try_into().unwrap()));
        for e in events {
            let Ok(ev) = ContractEvent::from_xdr_base64(e, Limits::none()) else {
                continue;
            };
            let ContractEventBody::V0(body) = &ev.body;
            let Some(id) = &ev.contract_id else { continue };
            let id = ScAddress::Contract(id.clone()).to_string();
            if names_its_asset(&id, &body.topics, net) {
                self.asset_addresses.insert(id.clone());
            }
            if body.topics.first() == Some(&transfer) {
                self.transfer_events += 1;
                self.transfer_contracts.insert(id);
            }
        }
    }
}

/// Whether `contract` is the Stellar Asset Contract address of an asset (`native` or
/// `CODE:ISSUER`) that one of the event's topics names.
fn names_its_asset(contract: &str, topics: &[ScVal], net: &[u8; 32]) -> bool {
    topics.iter().any(|t| match t {
        ScVal::String(s) => std::str::from_utf8(s.0.as_slice())
            .ok()
            .and_then(|a| parse_asset(a).ok())
            .is_some_and(|a| asset_contract_id(net, &a) == contract),
        _ => false,
    })
}

fn creds(c: &SorobanCredentials, op_source: &str) -> (String, String) {
    let who = |a: &ScAddress| match a {
        ScAddress::Account(_) | ScAddress::MuxedAccount(_) => "G",
        _ => "C",
    };
    match c {
        SorobanCredentials::SourceAccount => ("source_account".into(), op_source.to_owned()),
        SorobanCredentials::Address(a) => (
            format!("address({})", who(&a.address)),
            a.address.to_string(),
        ),
        SorobanCredentials::AddressV2(a) => (
            format!("address_v2({})", who(&a.address)),
            a.address.to_string(),
        ),
        SorobanCredentials::AddressWithDelegates(a) => (
            format!(
                "address_with_delegates({})",
                who(&a.address_credentials.address)
            ),
            a.address_credentials.address.to_string(),
        ),
    }
}

fn key_of(c: &stellar_xdr::InvokeContractArgs) -> Key {
    (
        c.contract_address.to_string(),
        text(c.function_name.0.as_slice()),
    )
}

impl Sample {
    fn note(&mut self, k: Key, place: String, signer: &str, hash: &str) {
        *self
            .places
            .entry(k.clone())
            .or_default()
            .entry(place)
            .or_default() += 1;
        self.signers
            .entry(k.clone())
            .or_default()
            .insert(signer.to_owned());
        let ex = self.examples.entry(k).or_default();
        if ex.len() < 3 && !ex.iter().any(|h| h == hash) {
            ex.push(hash.to_owned());
        }
    }

    fn walk(
        &mut self,
        inv: &SorobanAuthorizedInvocation,
        cred: &str,
        signer: &str,
        depth: u32,
        hash: &str,
    ) {
        if let SorobanAuthorizedFunction::ContractFn(c) = &inv.function {
            let place = format!("auth {} {cred}", if depth == 0 { "root" } else { "sub" });
            self.note(key_of(c), place, signer, hash);
        }
        for sub in inv.sub_invocations.iter() {
            self.walk(sub, cred, signer, depth + 1, hash);
        }
    }

    fn record(&mut self, env: &TransactionEnvelope, hash: &str) {
        let mut soroban = false;
        for op in operations(env) {
            let OperationBody::InvokeHostFunction(ihf) = &op.body else {
                continue;
            };
            let HostFunction::InvokeContract(c) = &ihf.host_function else {
                continue;
            };
            soroban = true;
            let op_source = source_account(env, &op);
            self.note(key_of(c), "root call".into(), &op_source, hash);
            for a in ihf.auth.iter() {
                let (cred, signer) = creds(&a.credentials, &op_source);
                self.walk(&a.root_invocation, &cred, &signer, 0, hash);
            }
        }
        if soroban {
            self.soroban_txs += 1;
        }
    }
}

/// A filter on contract events whose first topic is `name`, followed by exactly `more` other
/// topics, or by any number of them when `more` is `None`.
fn topic_filter(name: &str, more: Option<usize>) -> Value {
    let topic = ScVal::Symbol(ScSymbol(name.try_into().unwrap()))
        .to_xdr_base64(Limits::none())
        .unwrap();
    let mut topics = vec![topic];
    match more {
        Some(k) => topics.extend(std::iter::repeat_n("*".to_owned(), k)),
        None => topics.push("**".to_owned()),
    }
    json!([{ "type": "contract", "topics": [topics] }])
}

/// Every event of the ledgers `[start, end)` that matches `filters`, read `step` ledgers at a time.
///
/// The RPC scans a bounded number of ledgers per request and then returns what it found, so
/// following its cursor until a short page stops early (an earlier version of this tool read
/// about 14 hours of a week that way). It also refuses a cursor together with a ledger range.
/// Each request therefore names its range, and a range whose page comes back full, or that
/// exceeds the RPC's processing limit, is read again in two halves.
fn events_in(filters: &Value, start: u64, end: u64, step: u64) -> Result<Vec<Value>, String> {
    fn range(filters: &Value, start: u64, end: u64, out: &mut Vec<Value>) -> Result<(), String> {
        let params = json!({
            "startLedger": start, "endLedger": end,
            "filters": filters, "pagination": { "limit": 10000 }
        });
        let full = match rpc_retry("getEvents", params) {
            Ok(res) => {
                let evs = res["events"].as_array().cloned().unwrap_or_default();
                if evs.len() < 10000 {
                    out.extend(evs);
                    return Ok(());
                }
                true
            }
            Err(e) if e.contains("processing limit") => false,
            Err(e) => return Err(e),
        };
        if end - start < 2 {
            return Err(format!(
                "ledger {start}: {}",
                if full {
                    "10000 matching events or more"
                } else {
                    "over the RPC's processing limit"
                }
            ));
        }
        let mid = start + (end - start) / 2;
        range(filters, start, mid, out)?;
        range(filters, mid, end, out)
    }
    let mut out = Vec::new();
    let mut s = start;
    while s < end {
        let e = (s + step).min(end);
        range(filters, s, e, &mut out)?;
        s = e;
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(out)
}

/// An event of the window: ledger, transaction hash, operation index, contract, and whether
/// the contract is the address of an asset the event names.
type WindowEvent = (u64, String, usize, String, bool);

/// Every event of `window` whose first topic is `name`.
fn events_named(
    name: &str,
    window: (u64, u64),
    net: &[u8; 32],
) -> Result<Vec<WindowEvent>, String> {
    let evs = events_in(&topic_filter(name, None), window.0, window.1, 10000)?;
    Ok(evs
        .iter()
        .map(|e| {
            let contract = e["contractId"].as_str().unwrap_or_default().to_owned();
            let topics: Vec<ScVal> = e["topic"]
                .as_array()
                .map(|ts| {
                    ts.iter()
                        .filter_map(|t| ScVal::from_xdr_base64(t.as_str()?, Limits::none()).ok())
                        .collect()
                })
                .unwrap_or_default();
            let asset = names_its_asset(&contract, &topics, net);
            (
                e["ledger"].as_u64().unwrap_or(0),
                e["txHash"].as_str().unwrap_or_default().to_owned(),
                e["operationIndex"].as_u64().unwrap_or(0) as usize,
                contract,
                asset,
            )
        })
        .collect())
}

/// Where an event came from: a classic operation (its type) or a contract call (how the SAC
/// function was reached and who signed for it).
fn origin(
    env: &TransactionEnvelope,
    op_index: usize,
    contract: &str,
    function: &str,
) -> (String, Option<String>) {
    let ops = operations(env);
    let Some(op) = ops.get(op_index) else {
        return ("operation not found".into(), None);
    };
    let OperationBody::InvokeHostFunction(ihf) = &op.body else {
        return (format!("classic {}", op.body.name()), None);
    };
    let op_source = source_account(env, op);
    if let HostFunction::InvokeContract(c) = &ihf.host_function {
        if c.contract_address.to_string() == contract
            && text(c.function_name.0.as_slice()) == function
        {
            // Who authorized the root call: the entry whose root is this very call.
            let entry = ihf.auth.iter().find(|a| {
                matches!(&a.root_invocation.function,
                    SorobanAuthorizedFunction::ContractFn(f) if f == c)
            });
            return match entry {
                Some(a) => {
                    let (cred, signer) = creds(&a.credentials, &op_source);
                    (
                        format!("contract call, root call, auth {cred}"),
                        Some(signer),
                    )
                }
                None => (
                    "contract call, root call, no authorization entry".into(),
                    None,
                ),
            };
        }
    }
    fn find(
        inv: &SorobanAuthorizedInvocation,
        contract: &str,
        function: &str,
        depth: u32,
    ) -> Option<u32> {
        if let SorobanAuthorizedFunction::ContractFn(c) = &inv.function {
            if c.contract_address.to_string() == contract
                && text(c.function_name.0.as_slice()) == function
            {
                return Some(depth);
            }
        }
        inv.sub_invocations
            .iter()
            .find_map(|s| find(s, contract, function, depth + 1))
    }
    for a in ihf.auth.iter() {
        if let Some(depth) = find(&a.root_invocation, contract, function, 0) {
            let (cred, signer) = creds(&a.credentials, &op_source);
            let place = if depth == 0 { "root" } else { "sub" };
            return (format!("contract call, auth {place} {cred}"), Some(signer));
        }
    }
    let root = match &ihf.host_function {
        HostFunction::InvokeContract(c) => format!(
            "{}.{}",
            short(&c.contract_address.to_string()),
            text(c.function_name.0.as_slice())
        ),
        _ => "a contract creation".into(),
    };
    (
        format!("contract call, made by a contract under {root} (not in the signed tree)"),
        None,
    )
}

/// What is read from the events of the window, independently of the sample.
struct WindowEvents {
    /// Per traced event name: counts by origin.
    traced: BTreeMap<String, Value>,
    /// The contracts behind the traced events, and those of them that are the address of an
    /// asset the event names.
    contracts: BTreeSet<String>,
    asset_addresses: BTreeSet<String>,
    /// SEP-41 `transfer` events (three topics) and the contracts that emitted them.
    sep41_transfers: u64,
    sep41_contracts: BTreeSet<String>,
}

impl WindowEvents {
    fn to_json(&self, window: (u64, u64)) -> Value {
        json!({
            "window": [window.0, window.1], "traced": self.traced, "contracts": self.contracts,
            "asset_addresses": self.asset_addresses,
            "sep41_transfers": self.sep41_transfers, "sep41_contracts": self.sep41_contracts,
        })
    }

    /// The events and the window they were read over.
    fn from_json(v: &Value) -> Result<(Self, (u64, u64)), serde_json::Error> {
        Ok((
            WindowEvents {
                traced: serde_json::from_value(v["traced"].clone())?,
                contracts: serde_json::from_value(v["contracts"].clone())?,
                asset_addresses: serde_json::from_value(v["asset_addresses"].clone())?,
                sep41_transfers: serde_json::from_value(v["sep41_transfers"].clone())?,
                sep41_contracts: serde_json::from_value(v["sep41_contracts"].clone())?,
            },
            serde_json::from_value(v["window"].clone())?,
        ))
    }
}

/// The events from the cache file when it exists; otherwise read, and saved there.
fn events_or_cache(
    window: (u64, u64),
    quick: bool,
    net: &[u8; 32],
    cache: Option<&str>,
) -> (WindowEvents, (u64, u64)) {
    if let Some(text) = cache.and_then(|p| fs::read_to_string(p).ok()) {
        let v: Value = serde_json::from_str(&text).expect("events cache: not JSON");
        let (ev, w) = WindowEvents::from_json(&v).expect("events cache: not events");
        eprintln!("events read from the cache: ledgers {} to {}", w.0, w.1);
        return (ev, w);
    }
    let ev = window_events(window, quick, net);
    if let Some(p) = cache {
        fs::write(p, ev.to_json(window).to_string()).expect("events cache: cannot write");
    }
    (ev, window)
}

/// The issuer-only events of `window`, each traced to the operation that emitted it, and the
/// SEP-41 `transfer` events of the window.
fn window_events(window: (u64, u64), quick: bool, net: &[u8; 32]) -> WindowEvents {
    let mut traced: BTreeMap<String, Value> = BTreeMap::new();
    let mut contracts: BTreeSet<String> = BTreeSet::new();
    let mut asset_addresses: BTreeSet<String> = BTreeSet::new();
    for name in TRACED_EVENTS {
        // A partial list would give wrong counts, so a failure stops the run (the cache keeps
        // the sample).
        let evs = events_named(name, window, net).unwrap_or_else(|e| {
            eprintln!("events {name}: {e}");
            std::process::exit(1)
        });
        eprintln!("{name}: {} events", evs.len());
        // (contract, origin, signer, transaction) for every event.
        let mut origins: Vec<(String, String, Option<String>, String)> = Vec::new();
        // An event whose contract is not the address of the asset it names was not emitted by
        // a Stellar Asset Contract: it is a Wasm contract's own event of the same name, counted
        // apart and not traced. The others are traced oldest first, so that the RPC still holds
        // a transaction when its turn comes.
        let mut by_tx: BTreeMap<(u64, String), Vec<(usize, String)>> = BTreeMap::new();
        for (l, h, op, c, asset) in &evs {
            contracts.insert(c.clone());
            if *asset {
                asset_addresses.insert(c.clone());
                by_tx
                    .entry((*l, h.clone()))
                    .or_default()
                    .push((*op, c.clone()));
            } else {
                origins.push((c.clone(), NOT_SAC.into(), None, h.clone()));
            }
        }
        for (i, ((_, hash), list)) in by_tx.iter().enumerate() {
            if quick && i >= 20 {
                break;
            }
            let env = rpc_retry("getTransaction", json!({ "hash": hash }))
                .ok()
                .and_then(|t| {
                    TransactionEnvelope::from_xdr_base64(t["envelopeXdr"].as_str()?, Limits::none())
                        .ok()
                });
            for (op, c) in list {
                let (o, signer) = match &env {
                    Some(env) => origin(env, *op, c, name),
                    None => ("transaction not found".into(), None),
                };
                origins.push((c.clone(), o, signer, hash.clone()));
            }
            if i % 500 == 0 {
                eprintln!("  {name}: {i}/{} transactions traced", by_tx.len());
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        // Per origin: events, transactions, contracts, signers, and up to three examples.
        type PerOrigin = (
            u64,
            BTreeSet<String>,
            BTreeSet<String>,
            BTreeSet<String>,
            Vec<(String, String)>,
        );
        let mut by_origin: BTreeMap<String, PerOrigin> = BTreeMap::new();
        for (c, o, signer, hash) in &origins {
            let e = by_origin.entry(o.clone()).or_default();
            e.0 += 1;
            e.1.insert(hash.clone());
            e.2.insert(c.clone());
            if let Some(s) = signer {
                e.3.insert(s.clone());
            }
            if e.4.len() < 3 && !e.4.iter().any(|(h, _)| h == hash) {
                e.4.push((hash.clone(), c.clone()));
            }
        }
        let transactions: BTreeSet<&String> = evs.iter().map(|e| &e.1).collect();
        traced.insert(
            name.to_owned(),
            json!({
                "events": evs.len(), "transactions": transactions.len(),
                "by_origin": by_origin.iter().map(|(o, (n, txs, cs, ss, ex))| json!({
                    "origin": o, "events": n, "transactions": txs.len(), "contracts": cs.len(),
                    "signers": ss.len(),
                    "examples": ex.iter().map(|(h, c)| json!({"transaction": h, "contract": c})).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            }),
        );
    }

    // Every Wasm token that moved in the window: SEP-41 `transfer` events have three topics
    // (name, from, to), those of a Stellar Asset Contract or a classic operation four. Few
    // events match, so the RPC must scan many to fill a page: 1,000 ledgers per request.
    let span = if quick {
        (window.1 - 3000, window.1)
    } else {
        window
    };
    let evs =
        events_in(&topic_filter("transfer", Some(2)), span.0, span.1, 1000).unwrap_or_else(|e| {
            eprintln!("transfer events: {e}");
            std::process::exit(1)
        });
    let sep41_contracts: BTreeSet<String> = evs
        .iter()
        .map(|e| e["contractId"].as_str().unwrap_or_default().to_owned())
        .collect();
    eprintln!(
        "SEP-41 transfer: {} events from {} contracts",
        evs.len(),
        sep41_contracts.len()
    );
    WindowEvents {
        traced,
        contracts,
        asset_addresses,
        sep41_transfers: evs.len() as u64,
        sep41_contracts,
    }
}

fn printable_ascii(b: &[u8]) -> bool {
    !b.is_empty() && b.iter().all(|c| (0x20..=0x7e).contains(c))
}

fn short(id: &str) -> String {
    if id.len() > 10 {
        format!("{}…{}", &id[..4], &id[id.len() - 4..])
    } else {
        id.to_owned()
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let n: u32 = args.first().and_then(|a| a.parse().ok()).unwrap_or(1200);
    // `todos <ledgers> quick` traces 20 transactions per event, reads the SEP-41 transfers of
    // 3,000 ledgers and checks 3 codes: a smoke test.
    let quick = args.iter().any(|a| a == "quick");
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let cache = flag("--cache");
    let events_cache = flag("--events-cache");
    let net = network_id(MAINNET);

    // The events are read from a margin after the oldest ledger the RPC keeps, so that the
    // transactions traced last are still kept when their turn comes (the window moves on by
    // about 700 ledgers an hour).
    let health = rpc_retry("getHealth", json!({})).unwrap();
    let window = (
        health["oldestLedger"].as_u64().unwrap() + 1500,
        health["latestLedger"].as_u64().unwrap(),
    );

    // 1a. The ledger sample, in its own thread, while 1b. reads the events of the window.
    let (s, (ev, window)) = std::thread::scope(|scope| {
        let sampler = scope.spawn(|| sample_or_cache(n, cache.as_deref()));
        let ev = events_or_cache(window, quick, &net, events_cache.as_deref());
        (sampler.join().expect("the sample thread failed"), ev)
    });
    run(s, ev, window, quick, &net);
}

/// The sample from the cache file when it exists; otherwise taken, and saved there.
fn sample_or_cache(n: u32, cache: Option<&str>) -> Sample {
    if let Some(text) = cache.and_then(|p| fs::read_to_string(p).ok()) {
        let v: Value = serde_json::from_str(&text).expect("cache: not JSON");
        let s = Sample::from_json(&v).expect("cache: not a sample");
        eprintln!(
            "sample read from the cache: {} ledgers, {} Soroban",
            s.ledgers.len(),
            s.soroban_txs
        );
        return s;
    }
    let s = sample(n, &network_id(MAINNET));
    if let Some(p) = cache {
        fs::write(p, s.to_json().to_string()).expect("cache: cannot write");
    }
    s
}

/// Every transaction of `n` ledgers spread evenly over the RPC window.
fn sample(n: u32, net: &[u8; 32]) -> Sample {
    let health = rpc_retry("getHealth", json!({})).unwrap();
    let (oldest, latest) = (
        health["oldestLedger"].as_u64().unwrap() as u32 + 50,
        health["latestLedger"].as_u64().unwrap() as u32 - 10,
    );
    let step = (latest - oldest) / n;
    let mut s = Sample::default();
    for i in 0..n {
        let ledger = oldest + i * step;
        match ledger_transactions(ledger) {
            Ok((total, txs)) => {
                s.ledgers.push(ledger);
                s.txs += total;
                for t in &txs {
                    s.record(&t.env, &t.hash);
                    s.record_events(&t.events, net);
                }
            }
            Err(e) => eprintln!("ledger {ledger}: {e}"),
        }
        if i % 50 == 0 {
            eprintln!("{i}/{n} ledgers, {} txs, {} Soroban", s.txs, s.soroban_txs);
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    s
}

/// Everything that needs both the sample and the events of the window.
fn run(s: Sample, ev: WindowEvents, window: (u64, u64), quick: bool, net: &[u8; 32]) {
    let net = *net;
    let WindowEvents {
        traced,
        contracts: event_contracts,
        asset_addresses: event_asset_addresses,
        sep41_transfers,
        sep41_contracts,
    } = ev;
    // Tokens seen moving: SEP-41 transfers over the window, transfers of any form in the sample.
    let mut token_contracts = sep41_contracts.clone();
    token_contracts.extend(s.transfer_contracts.iter().cloned());

    // Resolve every contract seen.
    let sample_contracts: BTreeSet<String> = s.places.keys().map(|k| k.0.clone()).collect();
    let mut contracts = sample_contracts.clone();
    contracts.extend(event_contracts.iter().cloned());
    contracts.extend(token_contracts.iter().cloned());
    let addrs: Vec<ScAddress> = contracts.iter().filter_map(|c| c.parse().ok()).collect();
    let mut kinds: BTreeMap<String, ContractRecord> = BTreeMap::new();
    // A chunk that still fails after its retries gets a second pass once the others are done.
    let mut failed: Vec<&[ScAddress]> = Vec::new();
    for (i, chunk) in addrs.chunks(50).enumerate() {
        match resolve(chunk, &net) {
            Ok(r) => kinds.extend(r.into_iter().map(|(id, rec, _)| (id, rec))),
            Err(e) => {
                eprintln!("resolve: {e}");
                failed.push(chunk);
            }
        }
        if i % 50 == 0 {
            eprintln!("resolve: {}/{} contracts", i * 50, addrs.len());
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    if !failed.is_empty() {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
    for chunk in failed {
        match resolve(chunk, &net) {
            Ok(r) => kinds.extend(r.into_iter().map(|(id, rec, _)| (id, rec))),
            Err(e) => eprintln!("resolve, second pass: {e}"),
        }
    }
    let unresolved = contracts.iter().filter(|c| !kinds.contains_key(*c)).count();
    let sample_unresolved = sample_contracts
        .iter()
        .filter(|c| !kinds.contains_key(*c))
        .count();
    let events_unresolved = event_contracts
        .iter()
        .filter(|c| !kinds.contains_key(*c))
        .count();
    eprintln!(
        "resolve: {unresolved} not resolved ({sample_unresolved} from the sample, {events_unresolved} from the traced events)"
    );
    // No instance on the ledger: an asset address whose Stellar Asset Contract was never
    // deployed, or a contract archived or removed since.
    let no_instance: Vec<&String> = kinds
        .iter()
        .filter(|(_, r)| matches!(r, ContractRecord::Missing))
        .map(|(c, _)| c)
        .collect();
    let no_instance_assets = no_instance
        .iter()
        .filter(|c| s.asset_addresses.contains(**c) || event_asset_addresses.contains(**c))
        .count();
    let sac_asset = |c: &str| match kinds.get(c) {
        Some(ContractRecord::StellarAsset { asset }) => Some(asset.clone()),
        _ => None,
    };

    // 1c. SAC functions signed in the sample.
    let mut sac_rows = Vec::new();
    for f in SAC_FUNCTIONS {
        let mut places: BTreeMap<String, u64> = BTreeMap::new();
        let mut signers: BTreeSet<String> = BTreeSet::new();
        let mut assets: BTreeSet<String> = BTreeSet::new();
        let mut examples: Vec<String> = Vec::new();
        for (k, p) in &s.places {
            if k.1 != f || sac_asset(&k.0).is_none() {
                continue;
            }
            for (place, n) in p {
                *places.entry(place.clone()).or_default() += n;
            }
            signers.extend(s.signers[k].iter().cloned());
            assets.insert(sac_asset(&k.0).unwrap());
            for h in &s.examples[k] {
                if examples.len() < 3 {
                    examples.push(h.clone());
                }
            }
        }
        let g = signers.iter().filter(|a| a.starts_with('G')).count();
        sac_rows.push(json!({
            "function": f, "distinct_signers": signers.len(), "account_signers": g,
            "contract_signers": signers.len() - g, "assets": assets.len(), "places": places, "examples": examples,
        }));
    }

    // 2. Symbols of Wasm contracts.
    let mut specs: BTreeMap<String, Option<Spec>> = BTreeMap::new();
    let mut spec_of = |wasm_hash: &str| -> Option<Spec> {
        specs
            .entry(wasm_hash.to_owned())
            .or_insert_with(|| {
                std::thread::sleep(std::time::Duration::from_millis(200));
                spec_section(wasm_hash)
                    .ok()
                    .and_then(|b| Spec::from_xdr(&b).ok())
            })
            .clone()
    };
    let wasm_of = |c: &str| match kinds.get(c) {
        Some(ContractRecord::Wasm { wasm_hash }) => Some(wasm_hash.clone()),
        Some(ContractRecord::ExternalRef {
            wasm_hash: Some(h), ..
        }) => Some(h.clone()),
        _ => None,
    };
    let (mut with_symbol, mut sym_ok, mut sym_long, mut sym_failed) = (0, 0, 0, 0);
    let mut sym_bad = Vec::new();
    let mut sym_long_list = Vec::new();
    let mut nft_list = Vec::new();
    let mut nft_with_symbol = 0;
    let wasm_contracts: Vec<String> = kinds
        .keys()
        .filter(|c| wasm_of(c).is_some())
        .cloned()
        .collect();
    let sac_count = kinds
        .values()
        .filter(|r| matches!(r, ContractRecord::StellarAsset { .. }))
        .count();
    // Contracts of a code without a readable spec, and how many of them answered `symbol()`
    // with a string: a wallet would ask them all the same.
    let (mut no_spec, mut no_spec_symbol) = (0, 0);
    for c in &wasm_contracts {
        let spec = spec_of(&wasm_of(c).unwrap());
        let nft = match &spec {
            None => {
                no_spec += 1;
                false
            }
            Some(spec) => {
                let exports = spec
                    .functions_named("symbol")
                    .iter()
                    .any(|f| f.inputs.is_empty());
                if !exports {
                    continue;
                }
                with_symbol += 1;
                let nft = !spec.functions_named("owner_of").is_empty()
                    || !spec.functions_named("token_uri").is_empty();
                if nft {
                    nft_with_symbol += 1;
                }
                nft
            }
        };
        let addr: ScAddress = c.parse().unwrap();
        let answer = simulate_call(&addr, "symbol");
        if spec.is_none() {
            if !matches!(answer, Ok(ScVal::String(_))) {
                continue;
            }
            no_spec_symbol += 1;
        }
        match answer {
            Ok(ScVal::String(st)) => {
                let b = st.0.as_slice();
                if printable_ascii(b) {
                    sym_ok += 1;
                    if nft {
                        nft_list.push(json!({ "contract": c, "symbol": text(b) }));
                    }
                    if b.len() > 32 {
                        sym_long += 1;
                        sym_long_list.push(json!({ "contract": c, "nft": nft, "bytes": b.len(), "symbol": text(b) }));
                    }
                } else {
                    sym_bad.push(json!({ "contract": c, "nft": nft, "hex": hex::encode(b), "text": text(b) }));
                }
            }
            Ok(other) => sym_bad.push(json!({ "contract": c, "nft": nft, "not_a_string": format!("{other:?}").chars().take(80).collect::<String>() })),
            Err(_) => sym_failed += 1,
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }

    // 3. Issued assets that reuse a code.
    let mut codes: BTreeSet<String> = WELL_KNOWN.iter().map(|c| c.to_string()).collect();
    // Codes of the SACs called or authorized in the sample (Soroban use, not classic payments).
    let mut used_sacs: BTreeSet<String> = BTreeSet::new();
    for c in &sample_contracts {
        if let Some(ContractRecord::StellarAsset { asset }) = kinds.get(c) {
            used_sacs.insert(c.clone());
            if let Some((code, _)) = asset.split_once(':') {
                codes.insert(code.to_owned());
            }
        }
    }
    let mut copy_rows = Vec::new();
    for code in codes.iter().take(if quick { 3 } else { usize::MAX }) {
        let mut url = format!("{HORIZON}/assets?asset_code={code}&limit=200");
        let mut assets: Vec<Value> = Vec::new();
        // Set when a page or a batch of entries could not be read even after retries.
        let mut incomplete = false;
        for _ in 0..25 {
            let page = match get_json_retry(&url) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("code {code}: {e}");
                    incomplete = true;
                    break;
                }
            };
            let recs = page["_embedded"]["records"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let full = recs.len() == 200;
            assets.extend(recs);
            if !full {
                break;
            }
            url = page["_links"]["next"]["href"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        // Each issued asset's SAC ID, then which of them are deployed.
        let ids: Vec<(String, Value)> = assets
            .iter()
            .filter_map(|a| {
                let s = format!(
                    "{}:{}",
                    a["asset_code"].as_str()?,
                    a["asset_issuer"].as_str()?
                );
                let id = asset_contract_id(&net, &parse_asset(&s).ok()?);
                Some((id, a.clone()))
            })
            .collect();
        let mut deployed: Vec<Value> = Vec::new();
        for chunk in ids.chunks(100) {
            let keys: Vec<_> = chunk
                .iter()
                .map(|(id, _)| instance_key(&id.parse().unwrap()))
                .collect();
            let found = match get_entries(&keys) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("code {code}: {e}");
                    incomplete = true;
                    Vec::new()
                }
            };
            for (id, a) in chunk {
                let k = instance_key(&id.parse().unwrap());
                if found.iter().any(|(fk, _)| *fk == k) {
                    let domain = a["_links"]["toml"]["href"]
                        .as_str()
                        .unwrap_or_default()
                        .trim_start_matches("https://")
                        .trim_start_matches("http://")
                        .split('/')
                        .next()
                        .unwrap_or_default()
                        .to_owned();
                    // Every trustline, whatever its authorization state (some issuers keep
                    // holders unauthorized between operations).
                    let acc = &a["accounts"];
                    let trustlines = [
                        "authorized",
                        "authorized_to_maintain_liabilities",
                        "unauthorized",
                    ]
                    .iter()
                    .map(|k| acc[*k].as_u64().unwrap_or(0))
                    .sum::<u64>();
                    deployed.push(json!({
                        "contract": id, "issuer": a["asset_issuer"], "home_domain": domain,
                        "trustlines": trustlines, "called_in_sample": used_sacs.contains(id),
                    }));
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        deployed.sort_by_key(|d| std::cmp::Reverse(d["trustlines"].as_u64().unwrap_or(0)));
        // For XLM the real one is the native asset, so every issued XLM is another asset.
        let others: Vec<&Value> = if code == "XLM" {
            deployed.iter().collect()
        } else {
            deployed.iter().skip(1).collect()
        };
        copy_rows.push(json!({
            "code": code, "issued_assets": assets.len(), "capped": assets.len() >= 5000,
            "incomplete": incomplete,
            "deployed_sacs": deployed.len(), "other_sacs": others.len(),
            "others_called_in_sample": others.iter().filter(|d| d["called_in_sample"] == true).count(),
            "sacs_called_in_sample": deployed.iter().filter(|d| d["called_in_sample"] == true).count(),
            "deployed": deployed,
        }));
        eprintln!(
            "code {code}: {} issued, {} deployed",
            assets.len(),
            copy_rows.last().unwrap()["deployed_sacs"]
        );
    }
    copy_rows.retain(|r| r["deployed_sacs"].as_u64().unwrap_or(0) > 1 || r["code"] == "XLM");
    copy_rows.sort_by_key(|r| std::cmp::Reverse(r["other_sacs"].as_u64().unwrap_or(0)));

    // 4. Parameter types of the Wasm functions called in the sample.
    let mut by_type: BTreeMap<String, (BTreeSet<Key>, BTreeSet<String>)> = BTreeMap::new();
    let mut by_input: BTreeMap<(String, String), (BTreeSet<Key>, BTreeSet<String>)> =
        BTreeMap::new();
    for (k, signers) in &s.signers {
        let Some(h) = wasm_of(&k.0) else { continue };
        let Some(spec) = spec_of(&h) else { continue };
        let Some(func) = spec.functions_named(&k.1).first().cloned() else {
            continue;
        };
        for (name, t) in Spec::inputs(func) {
            let tn = type_name(&t);
            let e = by_type.entry(tn.clone()).or_default();
            e.0.insert(k.clone());
            e.1.extend(signers.iter().cloned());
            let e = by_input.entry((tn, name)).or_default();
            e.0.insert(k.clone());
            e.1.extend(signers.iter().cloned());
        }
    }
    let mut type_rows: Vec<Value> = by_type
        .iter()
        .map(|(t, (fs, ss))| json!({ "type": t, "functions": fs.len(), "distinct_signers": ss.len() }))
        .collect();
    type_rows.sort_by_key(|r| std::cmp::Reverse(r["distinct_signers"].as_u64().unwrap()));
    let raw_kinds = |t: &str| {
        t == "bytes"
            || t.starts_with("bytes_n")
            || t == "string"
            || t == "symbol"
            || t == "u32"
            || t == "u64"
            || t == "i64"
    };
    let mut input_rows: Vec<Value> = by_input
        .iter()
        .filter(|((t, _), _)| raw_kinds(t))
        .map(|((t, nm), (fs, ss))| json!({ "type": t, "name": nm, "functions": fs.len(), "distinct_signers": ss.len() }))
        .collect();
    input_rows.sort_by_key(|r| std::cmp::Reverse(r["distinct_signers"].as_u64().unwrap()));
    input_rows.truncate(40);

    // No spec section, or a read that failed even after retries.
    let specs_not_read = specs.values().filter(|s| s.is_none()).count();
    // Close times of the sample's first and last ledgers and of the event window's bounds.
    let dates: Vec<String> = [
        u64::from(*s.ledgers.first().unwrap_or(&0)),
        u64::from(*s.ledgers.last().unwrap_or(&0)),
        window.0,
        window.1,
    ]
    .iter()
    .map(|l| {
        get_json_retry(&format!("{HORIZON}/ledgers/{l}"))
            .ok()
            .and_then(|v| v["closed_at"].as_str().map(|t| t.replace('T', " ")))
            .unwrap_or_else(|| "unknown".into())
    })
    .collect();
    let results = json!({
        "rpc": RPC, "horizon": HORIZON,
        "ledgers_sampled": s.ledgers.len(), "ledger_range": [s.ledgers.first(), s.ledgers.last()],
        "event_window": [window.0, window.1],
        "sample_dates": [dates[0], dates[1]], "event_window_dates": [dates[2], dates[3]],
        "transactions": s.txs, "soroban_invoke_transactions": s.soroban_txs,
        "sac_functions_in_sample": sac_rows,
        "issuer_events_whole_window": traced,
        "sep41_transfer_events_whole_window": sep41_transfers, "contracts_with_sep41_transfer_events": sep41_contracts.len(),
        "transfer_events_in_sample": s.transfer_events, "contracts_with_transfer_events_in_sample": s.transfer_contracts.len(),
        "token_contracts": token_contracts.len(),
        "contracts_not_resolved": unresolved,
        "contracts_without_instance": no_instance.len(),
        "without_instance_asset_addresses": no_instance_assets,
        "sample_contracts_not_resolved": sample_unresolved,
        "event_contracts_not_resolved": events_unresolved,
        "symbols": {
            "wasm_contracts": wasm_contracts.len(), "wasm_codes_without_readable_spec": specs_not_read,
            "sac_contracts": sac_count, "export_symbol": with_symbol,
            "contracts_without_readable_spec": no_spec, "without_spec_answered_symbol": no_spec_symbol,
            "nft_like": nft_with_symbol, "printable_ascii": sym_ok, "longer_than_32_bytes": sym_long,
            "longer_than_32_bytes_list": sym_long_list, "nft_like_list": nft_list,
            "not_printable_ascii": sym_bad, "simulation_failed": sym_failed,
        },
        "same_code_assets": copy_rows,
        "parameter_types": type_rows, "raw_parameter_names": input_rows,
    });
    fs::create_dir_all("survey").unwrap();
    fs::write(
        "survey/todos.json",
        serde_json::to_string_pretty(&results).unwrap() + "\n",
    )
    .unwrap();

    // The summary.
    let mut md = String::new();
    let _ = writeln!(md, "# Mainnet data for the draft's open items\n");
    let _ = writeln!(
        md,
        "Sample: {} ledgers spread evenly over the RPC window (ledgers {} to {}, {} to {}), every transaction in them: {} transactions, {} successful ones with a Soroban contract call. Events: every matching event of ledgers {} to {} ({} to {}), read in explicit ranges (the RPC scans a bounded number of ledgers per request). Times are ledger close times, UTC. Source: `{RPC}` and `{HORIZON}`.\n",
        s.ledgers.len(), s.ledgers.first().unwrap_or(&0), s.ledgers.last().unwrap_or(&0), dates[0], dates[1], s.txs, s.soroban_txs,
        window.0, window.1, dates[2], dates[3]
    );
    let _ = writeln!(md, "## §5.3: Stellar Asset Contract functions signed (sample)\n\nA root call is signed by the operation's source account; an authorization node by the entry's credentials. Contracts of the sample that could not be resolved: {sample_unresolved}.\n\n| Function | Distinct signers | Accounts | Contracts | Assets | Where |\n| --- | --- | --- | --- | --- | --- |");
    for r in &sac_rows {
        let places: Vec<String> = r["places"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(p, n)| format!("{p}: {n}"))
            .collect();
        let _ = writeln!(
            md,
            "| `{}` | {} | {} | {} | {} | {} |",
            r["function"].as_str().unwrap(),
            r["distinct_signers"],
            r["account_signers"],
            r["contract_signers"],
            r["assets"],
            if places.is_empty() {
                "none".into()
            } else {
                places.join("; ")
            }
        );
    }
    let _ = writeln!(md, "\n## §5.3: issuer-only functions over the whole window (events)\n\nEvery event of the event ledgers with one of these names. A Stellar Asset Contract's event names its asset, and the contract's address is the one derived from that asset; an event without that match is a Wasm contract's own event of the same name. Classic operations emit the same events as the contracts since CAP-67, so each Stellar Asset Contract event is traced to the operation that emitted it. \"Transaction not found\": the window moved on between listing the event and reading its transaction. Contracts behind these events that could not be resolved: {events_unresolved}. \"Signers\" counts the distinct addresses that authorized a contract call (– for a classic operation, which is not one). Examples are given for contract calls.\n\n| Event | Origin | Events | Transactions | Contracts | Signers | Example transactions |\n| --- | --- | --- | --- | --- | --- | --- |");
    for (name, v) in &traced {
        let _ = writeln!(
            md,
            "| `{name}` | all | {} | {} | | | |",
            v["events"], v["transactions"]
        );
        for o in v["by_origin"].as_array().unwrap() {
            let origin = o["origin"].as_str().unwrap();
            // A classic operation is not a contract call.
            let classic = origin.starts_with("classic");
            let examples: Vec<String> = o["examples"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    format!(
                        "`{}` ({})",
                        e["transaction"].as_str().unwrap(),
                        short(e["contract"].as_str().unwrap())
                    )
                })
                .collect();
            let _ = writeln!(
                md,
                "| `{name}` | {} | {} | {} | {} | {} | {} |",
                origin,
                o["events"],
                o["transactions"],
                o["contracts"],
                if classic || origin == NOT_SAC {
                    "–".to_owned()
                } else {
                    o["signers"].to_string()
                },
                if classic {
                    String::new()
                } else {
                    examples.join("<br>")
                }
            );
        }
    }
    let _ = writeln!(md, "\n## §3.1: token symbols\n\nContracts looked at: those called or authorized in the sample, those behind the events above, every contract that emitted a SEP-41 `transfer` event over the event ledgers, the three-topic form that Stellar Asset Contracts and classic operations do not use ({} events from {} contracts), and every contract that emitted a `transfer` event of any form in the sampled transactions ({} events from {} contracts). {} contracts in all, {} of which could not be resolved. {} have no contract instance on the ledger: {} of these are the address that CAP-67 gives a classic asset their events name, for an asset with no Stellar Asset Contract on the ledger{}. Of the {} Wasm contracts, {} export `symbol()` according to their spec, {} of them NFT-like (`owner_of` or `token_uri`). Another {} are under {} distinct codes without a readable spec: they were asked for `symbol()` all the same, and {} answered with a string. Simulated: {} printable ASCII ({} longer than 32 bytes), {} not printable ASCII, {} simulations failed. The {} deployed Stellar Asset Contracts take their symbol from the asset code, which the protocol limits to ASCII letters and digits.\n", sep41_transfers, sep41_contracts.len(), s.transfer_events, s.transfer_contracts.len(), contracts.len(), unresolved, no_instance.len(), no_instance_assets, match no_instance.len() - no_instance_assets { 0 => String::new(), k => format!(", and the reason for the other {k} was not looked into") }, wasm_contracts.len(), with_symbol, nft_with_symbol, no_spec, specs_not_read, no_spec_symbol, sym_ok, sym_long, sym_bad.len(), sym_failed, sac_count);
    if !sym_long_list.is_empty() {
        let _ = writeln!(md, "Symbols longer than 32 bytes:\n");
        for b in &sym_long_list {
            let _ = writeln!(
                md,
                "- {} \"{}\" ({} bytes{}{})",
                short(b["contract"].as_str().unwrap()),
                b["symbol"].as_str().unwrap(),
                b["bytes"],
                if b["symbol"] == b["contract"] {
                    ", the token's own contract ID"
                } else {
                    ""
                },
                if b["nft"] == true { ", NFT-like" } else { "" }
            );
        }
        let _ = writeln!(md);
    }
    for b in &sym_bad {
        let _ = writeln!(
            md,
            "- {} {}{}",
            short(b["contract"].as_str().unwrap()),
            b.get("text")
                .map(|t| format!(
                    "\"{}\" (hex {})",
                    t.as_str().unwrap(),
                    b["hex"].as_str().unwrap()
                ))
                .unwrap_or_else(|| b["not_a_string"].as_str().unwrap_or_default().to_owned()),
            if b["nft"] == true { ", NFT-like" } else { "" }
        );
    }
    let _ = writeln!(md, "\n## §5.3: issued assets that reuse a code\n\nCodes of the Stellar Asset Contracts called or authorized in the sample, plus {}. Trustlines count every authorization state. A contract counts as deployed when Soroban RPC returns its instance, live or archived (`SAC-STATE.md` tells the two apart). \"Others\" are the deployed Stellar Asset Contracts for the same code besides the most held one (for `XLM`, every issued asset, since the real XLM is native). They may be legitimate assets of other issuers; what matters here is that the code alone does not tell them apart. Home domains are as the issuers declare them, not verified. Only codes with at least one other are listed.\n\n| Code | Issued assets | Deployed SACs | Other SACs | SACs called in the sample | Most held (issuer, domain, trustlines) |\n| --- | --- | --- | --- | --- | --- |", WELL_KNOWN.join(", "));
    for r in &copy_rows {
        let top = r["deployed"]
            .as_array()
            .unwrap()
            .first()
            .map(|d| {
                format!(
                    "{} {} {}",
                    short(d["issuer"].as_str().unwrap_or_default()),
                    d["home_domain"].as_str().unwrap_or_default(),
                    d["trustlines"]
                )
            })
            .unwrap_or_default();
        let _ = writeln!(
            md,
            "| `{}`{} | {}{} | {} | {} | {} | {} |",
            r["code"].as_str().unwrap(),
            if r["incomplete"] == true {
                " (incomplete: a read failed)"
            } else {
                ""
            },
            r["issued_assets"],
            if r["capped"] == true { "+" } else { "" },
            r["deployed_sacs"],
            r["other_sacs"],
            r["sacs_called_in_sample"],
            top
        );
    }
    let _ = writeln!(md, "\n## §3: parameter types of the Wasm functions called (sample)\n\n| Type | Functions | Distinct signers |\n| --- | --- | --- |");
    for r in type_rows.iter().take(30) {
        let _ = writeln!(
            md,
            "| `{}` | {} | {} |",
            r["type"].as_str().unwrap(),
            r["functions"],
            r["distinct_signers"]
        );
    }
    let _ = writeln!(md, "\nInputs rendered raw today (bytes, strings, symbols, integers without a format), by name:\n\n| Type | Name | Functions | Distinct signers |\n| --- | --- | --- | --- |");
    for r in &input_rows {
        let _ = writeln!(
            md,
            "| `{}` | `{}` | {} | {} |",
            r["type"].as_str().unwrap(),
            r["name"].as_str().unwrap(),
            r["functions"],
            r["distinct_signers"]
        );
    }
    fs::write("survey/TODOS.md", md).unwrap();
    eprintln!("done: {} txs, {} Soroban", s.txs, s.soroban_txs);
}
