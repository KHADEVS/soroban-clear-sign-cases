//! sep41 --cache <sample file> [--out-dir <dir>] [--events-cache <file>] [--transfers-cache <file>]
//! Data for two questions of stellar/discussions/2026, read from Mainnet:
//!
//! 1. Can a wallet recognise a SEP-41 token from its SEP-48 spec, or does it need the SEP-47
//!    `sep` meta entry? For the Wasm contracts that emitted a SEP-41 `transfer` event in the RPC
//!    window, and for those the ledger sample of `todos` saw take signed token calls or emit a
//!    `transfer` event: whether the spec has the ten SEP-41 functions with SEP-41's types, with
//!    its parameter names, and whether the meta lists 41.
//! 2. Are revocations (`approve` with an amount of 0) common in what users sign? Every `approve`
//!    event of the RPC window, and each one with an amount of 0 traced to its transaction.
//!
//! Writes SEP41.md and sep41.json under `--out-dir` (default: survey). The two caches keep the
//! events read from the RPC, with their ledger window, for a later run.
use serde_json::{json, Value};
use soroban_clear_sign_cases::chain::{
    get_entries, get_json_retry, horizon_envelope, operations, parse_asset, resolve, rpc_retry,
    ContractRecord,
};
use soroban_clear_sign_cases::net::{HORIZON, RPC};
use soroban_clear_sign_cases::render::{asset_contract_id, network_id, MAINNET};
use soroban_clear_sign_cases::spec::{custom_section, text, type_name, Spec};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use stellar_xdr::{
    Hash, HostFunction, InvokeContractArgs, LedgerEntryData, LedgerKey, LedgerKeyContractCode,
    Limited, Limits, OperationBody, ReadXdr, ScAddress, ScMetaEntry, ScSymbol, ScVal,
    SorobanAuthorizedFunction, SorobanAuthorizedInvocation, TransactionEnvelope, WriteXdr,
};

/// The SEP-41 interface: name, input types in order (`a|b` for either), output types.
const SEP41: [(&str, &[&str], &[&str]); 10] = [
    ("allowance", &["address", "address"], &["i128"]),
    ("approve", &["address", "address", "i128", "u32"], &[]),
    ("balance", &["address"], &["i128"]),
    (
        "transfer",
        &["address", "address|muxed_address", "i128"],
        &[],
    ),
    (
        "transfer_from",
        &["address", "address", "address", "i128"],
        &[],
    ),
    ("burn", &["address", "i128"], &[]),
    ("burn_from", &["address", "address", "i128"], &[]),
    ("decimals", &[], &["u32"]),
    ("name", &[], &["string"]),
    ("symbol", &[], &["string"]),
];

/// The parameter names SEP-41 gives, in the same order.
const SEP41_NAMES: [&[&str]; 10] = [
    &["from", "spender"],
    &["from", "spender", "amount", "live_until_ledger"],
    &["id"],
    &["from", "to", "amount"],
    &["spender", "from", "to", "amount"],
    &["from", "amount"],
    &["spender", "from", "amount"],
    &[],
    &[],
    &[],
];

/// Token functions a signer authorizes.
const SIGNED: [&str; 5] = ["transfer", "transfer_from", "approve", "burn", "burn_from"];

/// The classes of a spec, in the order of the tables.
const FULL: &str = "all ten functions, SEP-41 types";
const CLASSES: [&str; 5] = [
    FULL,
    "a SEP-41 `transfer`, not all ten functions",
    "some of the ten names, `transfer` not SEP-41",
    "none of the ten names",
    "no readable spec",
];

#[derive(Default, Clone, Debug)]
struct Code {
    /// The spec did not decode, or is missing.
    no_spec: bool,
    /// SEP-41 functions not exported.
    missing: Vec<String>,
    /// SEP-41 functions exported with other input or output types (or more than once).
    other_types: Vec<String>,
    /// SEP-41 functions with SEP-41 types but other parameter names.
    other_names: Vec<String>,
    /// The joined values of the `sep` meta entries, if any.
    sep: Option<String>,
    /// The functions of `other_types`, as declared.
    types_declared: Vec<String>,
    /// The functions of `other_names`, as declared.
    names_declared: Vec<String>,
}

impl Code {
    fn class(&self) -> &'static str {
        let transfer_ok = !self
            .missing
            .iter()
            .chain(&self.other_types)
            .any(|f| f == "transfer");
        if self.no_spec {
            CLASSES[4]
        } else if self.missing.is_empty() && self.other_types.is_empty() {
            FULL
        } else if self.missing.len() == 10 {
            CLASSES[3]
        } else if transfer_ok {
            CLASSES[1]
        } else {
            CLASSES[2]
        }
    }

    fn declares_41(&self) -> bool {
        self.sep
            .as_deref()
            .is_some_and(|s| s.split(',').any(|x| x.trim() == "41"))
    }
}

fn wasm_of(hash: &str) -> Result<Vec<u8>, String> {
    let mut h = [0u8; 32];
    hex::decode_to_slice(hash, &mut h).map_err(|e| e.to_string())?;
    let key = LedgerKey::ContractCode(LedgerKeyContractCode { hash: Hash(h) });
    match get_entries(&[key])?.into_iter().next() {
        Some((_, LedgerEntryData::ContractCode(c))) => Ok(c.code.as_slice().to_vec()),
        _ => Err(format!("code {hash} not found")),
    }
}

fn read_code(wasm: &[u8]) -> Code {
    let mut code = Code::default();
    // SEP-47: every `sep` entry of contractmetav0, joined with commas.
    if let Ok(Some(meta)) = custom_section(wasm, "contractmetav0") {
        let mut reader = Limited::new(std::io::Cursor::new(meta), Limits::none());
        let seps: Vec<String> = ScMetaEntry::read_xdr_iter(&mut reader)
            .filter_map(|e| e.ok())
            .filter_map(|ScMetaEntry::ScMetaV0(m)| {
                (text(m.key.as_slice()) == "sep").then(|| text(m.val.as_slice()))
            })
            .collect();
        if !seps.is_empty() {
            code.sep = Some(seps.join(","));
        }
    }
    let Ok(spec) = Spec::from_wasm(wasm) else {
        code.no_spec = true;
        return code;
    };
    for ((name, inputs, outputs), names) in SEP41.iter().zip(SEP41_NAMES) {
        let fs = spec.functions_named(name);
        let Some(f) = fs.first() else {
            code.missing.push(name.to_string());
            continue;
        };
        let got = Spec::inputs(f);
        let outs: Vec<String> = f.outputs.iter().map(type_name).collect();
        let types_ok = fs.len() == 1
            && got.len() == inputs.len()
            && got
                .iter()
                .zip(inputs.iter())
                .all(|((_, t), want)| want.split('|').any(|w| w == type_name(t)))
            && outs.len() == outputs.len()
            && outs.iter().zip(outputs.iter()).all(|(o, w)| o == w);
        let declared = || {
            format!(
                "{name}({}){}{}",
                got.iter()
                    .map(|(n, t)| format!("{n}: {}", type_name(t)))
                    .collect::<Vec<_>>()
                    .join(", "),
                if outs.is_empty() {
                    String::new()
                } else {
                    format!(" -> {}", outs.join(", "))
                },
                if fs.len() > 1 {
                    format!(" (declared {} times)", fs.len())
                } else {
                    String::new()
                }
            )
        };
        if !types_ok {
            code.other_types.push(name.to_string());
            code.types_declared.push(declared());
        } else if !got.iter().zip(names.iter()).all(|((n, _), w)| n == w) {
            code.other_names.push(name.to_string());
            code.names_declared.push(declared());
        }
    }
    code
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

/// Every event of `[start, end)` matching `filters`, in explicit ranges of `step` ledgers; a
/// full page or a range over the processing limit is read again in two halves (as `todos`).
fn events_in(filters: &Value, start: u64, end: u64, step: u64) -> Result<Vec<Value>, String> {
    fn range(filters: &Value, start: u64, end: u64, out: &mut Vec<Value>) -> Result<(), String> {
        let params = json!({
            "startLedger": start, "endLedger": end,
            "filters": filters, "pagination": { "limit": 10000 }
        });
        match rpc_retry("getEvents", params) {
            Ok(res) => {
                let evs = res["events"].as_array().cloned().unwrap_or_default();
                if evs.len() < 10000 {
                    out.extend(evs);
                    return Ok(());
                }
            }
            Err(e) if e.contains("processing limit") => {}
            Err(e) => return Err(e),
        }
        if end - start < 2 {
            return Err(format!("ledger {start}: cannot split further"));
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
        if (s - start).is_multiple_of(step * 20) {
            eprintln!("  events: ledger {s} of {end}, {} so far", out.len());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(out)
}

fn names_its_asset(contract: &str, topics: &[ScVal], net: &[u8; 32]) -> bool {
    topics.iter().any(|t| match t {
        ScVal::String(s) => std::str::from_utf8(s.0.as_slice())
            .ok()
            .and_then(|a| parse_asset(a).ok())
            .is_some_and(|a| asset_contract_id(net, &a) == contract),
        _ => false,
    })
}

fn i128_of(v: &ScVal) -> Option<i128> {
    match v {
        ScVal::I128(p) => Some(((p.hi as i128) << 64) | p.lo as i128),
        _ => None,
    }
}

/// The amount of an `approve` event: data `[i128, u32]` (SEP-41) or `{amount, live_until_ledger}`.
fn approve_amount(v: &ScVal) -> Option<i128> {
    match v {
        ScVal::Vec(Some(items)) => i128_of(items.first()?),
        ScVal::Map(Some(m)) => m.iter().find_map(|e| match &e.key {
            ScVal::Symbol(s) if text(s.0.as_slice()) == "amount" => i128_of(&e.val),
            _ => None,
        }),
        _ => i128_of(v),
    }
}

fn topics_of(e: &Value) -> Vec<ScVal> {
    e["topic"]
        .as_array()
        .map(|ts| {
            ts.iter()
                .filter_map(|t| ScVal::from_xdr_base64(t.as_str()?, Limits::none()).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn address_at(topics: &[ScVal], i: usize) -> String {
    match topics.get(i) {
        Some(ScVal::Address(a)) => a.to_string(),
        _ => String::new(),
    }
}

fn has_symbol(v: &ScVal, s: &str) -> bool {
    match v {
        ScVal::Symbol(x) => text(x.0.as_slice()) == s,
        ScVal::Vec(Some(items)) => items.iter().any(|i| has_symbol(i, s)),
        ScVal::Map(Some(m)) => m
            .iter()
            .any(|e| has_symbol(&e.key, s) || has_symbol(&e.val, s)),
        _ => false,
    }
}

const ROOT_CALL: &str = "an `approve` call: the operation itself";
const AUTH_CALL: &str = "an `approve` call in an authorization entry";
const AS_DATA: &str = "`approve` only as a value in the arguments of a signed call";
const NOWHERE: &str = "no `approve` in what was signed";

/// Where an `approve(from, …, amount)` call on `contract` is in what the transaction's signers
/// signed: the operation, a node of an authorization tree, only a value in the arguments of a
/// signed call (a batch that lists the calls to make), or nowhere.
fn signed_place(
    env: &TransactionEnvelope,
    contract: &str,
    from: &str,
    amount: i128,
) -> &'static str {
    let is_it = |c: &InvokeContractArgs| {
        c.contract_address.to_string() == contract
            && text(c.function_name.0.as_slice()) == "approve"
            && c.args.first().is_some_and(|a| match a {
                ScVal::Address(a) => a.to_string() == from,
                _ => false,
            })
            && c.args.get(2).and_then(i128_of) == Some(amount)
    };
    let as_data = |c: &InvokeContractArgs| c.args.iter().any(|a| has_symbol(a, "approve"));
    fn walk(inv: &SorobanAuthorizedInvocation, f: &dyn Fn(&InvokeContractArgs) -> bool) -> bool {
        matches!(&inv.function, SorobanAuthorizedFunction::ContractFn(c) if f(c))
            || inv.sub_invocations.iter().any(|s| walk(s, f))
    }
    let mut place = NOWHERE;
    for op in operations(env) {
        let OperationBody::InvokeHostFunction(ihf) = &op.body else {
            continue;
        };
        if let HostFunction::InvokeContract(c) = &ihf.host_function {
            if is_it(c) {
                return ROOT_CALL;
            }
            if as_data(c) {
                place = AS_DATA;
            }
        }
        for a in ihf.auth.iter() {
            if walk(&a.root_invocation, &is_it) {
                return AUTH_CALL;
            }
            if walk(&a.root_invocation, &as_data) {
                place = AS_DATA;
            }
        }
    }
    place
}

/// The close time of a ledger, from Horizon.
fn closed_at(seq: u64) -> String {
    get_json_retry(&format!("{HORIZON}/ledgers/{seq}"))
        .ok()
        .and_then(|v| v["closed_at"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "?".into())
}

/// Events read from the RPC over `window`, or from a cache that holds them with their window.
fn cached_events(
    cache: Option<&str>,
    window: (u64, u64),
    filters: &Value,
    what: &str,
) -> ((u64, u64), Vec<Value>) {
    if let Some(s) = cache.and_then(|p| fs::read_to_string(p).ok()) {
        let v: Value = serde_json::from_str(&s).expect("events cache");
        let w = (
            v["window"][0].as_u64().unwrap(),
            v["window"][1].as_u64().unwrap(),
        );
        return (w, v["events"].as_array().cloned().unwrap_or_default());
    }
    eprintln!("{what} events of ledgers {} to {}", window.0, window.1);
    let evs = events_in(filters, window.0, window.1, 1000).expect("events");
    if let Some(p) = cache {
        let v = json!({ "window": [window.0, window.1], "events": evs });
        fs::write(p, serde_json::to_string(&v).unwrap()).expect("events cache write");
    }
    (window, evs)
}

fn n(x: usize) -> String {
    let s = x.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let cache = flag("--cache").expect("--cache <sample file>");
    let out_dir = flag("--out-dir").unwrap_or_else(|| "survey".into());
    let events_cache = flag("--events-cache");
    let transfers_cache = flag("--transfers-cache");
    let net = network_id(MAINNET);
    let sample: Value =
        serde_json::from_str(&fs::read_to_string(&cache).expect("sample")).expect("sample json");
    let health = rpc_retry("getHealth", json!({})).unwrap();
    let window = (
        health["oldestLedger"].as_u64().unwrap() + 50,
        health["latestLedger"].as_u64().unwrap() - 10,
    );

    // ---- 1. The interface of the contracts ---------------------------------------------------
    // Contracts the sample saw take a signed token call, with the signers seen per contract.
    let mut signed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for e in sample["signers"].as_array().unwrap() {
        let (c, f) = (e[0][0].as_str().unwrap(), e[0][1].as_str().unwrap());
        if SIGNED.contains(&f) {
            let set = signed.entry(c.to_owned()).or_default();
            for s in e[1].as_array().unwrap() {
                set.insert(s.as_str().unwrap().to_owned());
            }
        }
    }
    // Contracts that emitted a `transfer` event in the sampled ledgers.
    let emitted: BTreeSet<String> = sample["transfer_contracts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    // Contracts that emitted a SEP-41 `transfer` event in the RPC window: three topics, since a
    // Stellar Asset Contract adds a fourth (the asset). With their event counts.
    // The cache keeps the counts only: the events themselves run to tens of megabytes.
    let (transfer_window, window_transfers): ((u64, u64), BTreeMap<String, usize>) =
        match transfers_cache
            .as_deref()
            .and_then(|p| fs::read_to_string(p).ok())
        {
            Some(s) => {
                let v: Value = serde_json::from_str(&s).expect("transfers cache");
                let w = (
                    v["window"][0].as_u64().unwrap(),
                    v["window"][1].as_u64().unwrap(),
                );
                (w, serde_json::from_value(v["contracts"].clone()).unwrap())
            }
            None => {
                let (w, evs) = cached_events(
                    None,
                    window,
                    &topic_filter("transfer", Some(2)),
                    "SEP-41 transfer",
                );
                let mut m: BTreeMap<String, usize> = BTreeMap::new();
                for e in &evs {
                    let c = e["contractId"].as_str().unwrap_or_default().to_owned();
                    *m.entry(c).or_default() += 1;
                }
                if let Some(p) = &transfers_cache {
                    let v = json!({ "window": [w.0, w.1], "contracts": m });
                    fs::write(p, serde_json::to_string(&v).unwrap()).expect("cache write");
                }
                (w, m)
            }
        };
    let transfer_total: usize = window_transfers.values().sum();
    let all: Vec<ScAddress> = signed
        .keys()
        .chain(emitted.iter())
        .chain(window_transfers.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|c| c.parse().ok())
        .collect();
    eprintln!("{} contracts to resolve", all.len());
    let records: BTreeMap<String, ContractRecord> = resolve(&all, &net)
        .expect("contracts resolved")
        .into_iter()
        .map(|(id, r, _)| (id, r))
        .collect();
    let hash_of = |id: &str| match records.get(id) {
        Some(ContractRecord::Wasm { wasm_hash }) => Some(wasm_hash.clone()),
        Some(ContractRecord::ExternalRef {
            wasm_hash: Some(h), ..
        }) => Some(h.clone()),
        _ => None,
    };
    let hashes: BTreeSet<String> = records.keys().filter_map(|id| hash_of(id)).collect();
    eprintln!("{} distinct Wasm codes", hashes.len());
    let mut codes: BTreeMap<String, Code> = BTreeMap::new();
    for h in &hashes {
        let code = match wasm_of(h) {
            Ok(w) => read_code(&w),
            Err(e) => {
                eprintln!("  {h}: {e}");
                Code {
                    no_spec: true,
                    ..Code::default()
                }
            }
        };
        codes.insert(h.clone(), code);
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    let kind_of = |id: &str| match records.get(id) {
        Some(ContractRecord::StellarAsset { .. }) => "Stellar Asset Contract",
        Some(ContractRecord::Missing) | None => "no contract instance found",
        _ if hash_of(id).is_none() => "external executable, code not found",
        _ => "Wasm",
    };
    /// A row: contracts, codes, signers, transfer events.
    type Row = (usize, BTreeSet<String>, BTreeSet<String>, usize);
    let table = |ids: &mut dyn Iterator<Item = &String>| {
        let mut t: BTreeMap<(&'static str, bool), Row> = BTreeMap::new();
        let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for id in ids {
            *kinds.entry(kind_of(id)).or_default() += 1;
            let Some(h) = hash_of(id) else { continue };
            let c = &codes[&h];
            let row = t.entry((c.class(), c.declares_41())).or_default();
            row.0 += 1;
            row.1.insert(h);
            if let Some(s) = signed.get(id) {
                row.2.extend(s.iter().cloned());
            }
            row.3 += window_transfers.get(id).copied().unwrap_or(0);
        }
        (t, kinds)
    };

    // ---- 2. Revocations ------------------------------------------------------------------------
    let (approve_window, evs) = cached_events(
        events_cache.as_deref(),
        window,
        &topic_filter("approve", None),
        "approve",
    );
    #[derive(Default)]
    struct Tally {
        events: usize,
        zero: usize,
        contracts: BTreeSet<String>,
        owners: BTreeSet<String>,
        zero_owners: BTreeSet<String>,
    }
    let mut by_kind: BTreeMap<&str, Tally> = BTreeMap::new();
    let mut by_owner: BTreeMap<&str, Tally> = BTreeMap::new();
    let mut unread = 0;
    // (tx, contract, from, spender) -> amounts in event order, to find "0 then N" in one tx.
    let mut in_tx: BTreeMap<(String, String, String, String), Vec<i128>> = BTreeMap::new();
    let mut zeros: Vec<(String, String, String, &str)> = Vec::new();
    for e in &evs {
        let contract = e["contractId"].as_str().unwrap_or_default().to_owned();
        let topics = topics_of(e);
        let kind = if names_its_asset(&contract, &topics, &net) {
            "Stellar Asset Contract"
        } else {
            "Wasm"
        };
        let (from, spender) = (address_at(&topics, 1), address_at(&topics, 2));
        let owner = if from.starts_with('G') {
            "account (G…)"
        } else {
            "contract (C…)"
        };
        let amount = e["value"]
            .as_str()
            .and_then(|v| ScVal::from_xdr_base64(v, Limits::none()).ok())
            .as_ref()
            .and_then(approve_amount);
        let Some(amount) = amount else {
            unread += 1;
            continue;
        };
        let tx = e["txHash"].as_str().unwrap_or_default().to_owned();
        for t in [
            by_kind.entry(kind).or_default(),
            by_owner.entry(owner).or_default(),
        ] {
            t.events += 1;
            t.contracts.insert(contract.clone());
            t.owners.insert(from.clone());
            if amount == 0 {
                t.zero += 1;
                t.zero_owners.insert(from.clone());
            }
        }
        in_tx
            .entry((tx.clone(), contract.clone(), from.clone(), spender))
            .or_default()
            .push(amount);
        if amount == 0 {
            zeros.push((tx, contract, from, owner));
        }
    }
    // A 0 followed by a non-zero amount for the same pair in one transaction: a reset before a
    // new allowance, not a revocation.
    let zero_then_set: usize = in_tx
        .values()
        .map(|a| a.windows(2).filter(|w| w[0] == 0 && w[1] != 0).count())
        .sum();
    // Each revocation traced to its transaction: what did the signers sign?
    let mut traced: BTreeMap<(&str, &str), (usize, BTreeSet<String>)> = BTreeMap::new();
    let mut traced_rows: Vec<Value> = Vec::new();
    let mut envs: BTreeMap<String, Option<TransactionEnvelope>> = BTreeMap::new();
    for (tx, contract, from, owner) in &zeros {
        let env = envs.entry(tx.clone()).or_insert_with(|| {
            std::thread::sleep(std::time::Duration::from_millis(120));
            horizon_envelope(tx).ok().map(|(env, _, _)| env)
        });
        let place = match env {
            None => "transaction not read",
            Some(env) => signed_place(env, contract, from, 0),
        };
        let row = traced.entry((owner, place)).or_default();
        row.0 += 1;
        row.1.insert(from.clone());
        traced_rows.push(json!({"tx": tx, "contract": contract, "from": from, "place": place}));
    }

    // ---- Output --------------------------------------------------------------------------------
    let ledgers = sample["ledgers"].as_array().unwrap();
    let (s0, s1) = (
        ledgers[0].as_u64().unwrap(),
        ledgers.last().unwrap().as_u64().unwrap(),
    );
    let mut md = String::new();
    let _ = writeln!(md, "# The SEP-41 interface and `approve` revocations\n");
    let _ = writeln!(
        md,
        "Data for two questions of [stellar/discussions/2026](https://github.com/orgs/stellar/discussions/2026): can a wallet recognise a SEP-41 token from its SEP-48 spec, or does it need the SEP-47 `sep` meta entry; and are revocations (`approve` with an amount of 0) common in what users sign. Generated by `cargo run --release --bin sep41 -- --cache <sample>`. Machine-readable copy: `sep41.json`. Times are ledger close times, UTC. Source: `{RPC}` and `{HORIZON}`.\n"
    );
    let _ = writeln!(md, "## 1. SEP-41 in the specs\n");
    let _ = writeln!(
        md,
        "A spec matches when it declares the ten SEP-41 functions once each, with SEP-41's input types in order and its output type; `transfer`'s `to` may be `address` or `muxed_address`. Parameter names are compared apart. A contract lists 41 when a `sep` entry of its `contractmetav0` section does, entries joined (SEP-47). Each code is read once; the contracts that share it are counted apart.\n"
    );
    let populations: [(String, &mut dyn Iterator<Item = &String>, &str); 3] = [
        (
            format!(
                "Wasm contracts that emitted a SEP-41 `transfer` event, ledgers {} to {} ({} to {})",
                transfer_window.0,
                transfer_window.1,
                closed_at(transfer_window.0),
                closed_at(transfer_window.1)
            ),
            &mut window_transfers.keys(),
            "transfer events",
        ),
        (
            format!(
                "Contracts that took a signed `transfer`, `transfer_from`, `approve`, `burn` or `burn_from` in the sample of `TODOS.md` ({} ledgers, {} to {})",
                n(ledgers.len()),
                closed_at(s0),
                closed_at(s1)
            ),
            &mut signed.keys(),
            "signers",
        ),
        (
            "Contracts that emitted a `transfer` event in the same sample".to_owned(),
            &mut emitted.iter(),
            "",
        ),
    ];
    for (title, ids, weight) in populations {
        let (t, kinds) = table(ids);
        let _ = writeln!(md, "### {title}\n");
        let kinds: Vec<String> = kinds
            .iter()
            .map(|(k, v)| format!("{k}: {}", n(*v)))
            .collect();
        let _ = writeln!(md, "Contracts: {}.\n", kinds.join("; "));
        if weight == "transfer events" {
            let _ = writeln!(
                md,
                "{} events. A Stellar Asset Contract's `transfer` event has a fourth topic, the asset, so none is counted here.\n",
                n(transfer_total)
            );
        }
        let extra = if weight.is_empty() {
            String::new()
        } else {
            format!(" {weight} |")
        };
        let _ = writeln!(
            md,
            "| Wasm spec | `sep` lists 41 | contracts | codes |{extra}"
        );
        let _ = writeln!(
            md,
            "|---|---|---:|---:|{}",
            if weight.is_empty() { "" } else { "---:|" }
        );
        for class in CLASSES {
            for d in [false, true] {
                let Some((c, hs, ss, ev)) = t.get(&(class, d)) else {
                    continue;
                };
                let _ = write!(
                    md,
                    "| {class} | {} | {} | {} |",
                    if d { "yes" } else { "no" },
                    n(*c),
                    hs.len()
                );
                match weight {
                    "signers" => {
                        let _ = write!(md, " {} |", n(ss.len()));
                    }
                    "transfer events" => {
                        let _ = write!(md, " {} |", n(*ev));
                    }
                    _ => {}
                }
                let _ = writeln!(md);
            }
        }
        let _ = writeln!(md);
    }
    let full: Vec<&Code> = codes.values().filter(|c| c.class() == FULL).collect();
    let same_names = full.iter().filter(|c| c.other_names.is_empty()).count();
    let _ = writeln!(md, "### Parameter names\n");
    let _ = writeln!(
        md,
        "Over the three lists, {} codes match the ten functions. {} of them {} SEP-41's parameter names in all ten. The forms that differ, with the number of matching codes that declare each:\n",
        full.len(),
        same_names,
        if same_names == 1 { "uses" } else { "use" }
    );
    let mut decl: BTreeMap<&str, usize> = BTreeMap::new();
    for c in &full {
        for d in &c.names_declared {
            *decl.entry(d).or_default() += 1;
        }
    }
    let mut decl: Vec<(&str, usize)> = decl.into_iter().collect();
    decl.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    for (d, k) in &decl {
        let _ = writeln!(md, "- `{d}`: {k}");
    }
    let _ = writeln!(
        md,
        "\nIn the codes that do not match, the SEP-41 names declared with other types:\n"
    );
    let mut other: BTreeMap<&str, usize> = BTreeMap::new();
    for c in codes.values().filter(|c| c.class() != FULL) {
        for d in &c.types_declared {
            *other.entry(d).or_default() += 1;
        }
    }
    for (d, k) in &other {
        let _ = writeln!(md, "- `{d}`: {k}");
    }

    let _ = writeln!(
        md,
        "\n## 2. `approve` events, ledgers {} to {} ({} to {})\n",
        approve_window.0,
        approve_window.1,
        closed_at(approve_window.0),
        closed_at(approve_window.1)
    );
    let _ = writeln!(
        md,
        "Every `approve` event of the window, whatever its number of topics. The amount is read from the event's data (`[amount, live_until_ledger]`, or a map with an `amount` key); {unread} events had data of another shape.\n"
    );
    for (title, t) in [("contract", &by_kind), ("owner (`from`)", &by_owner)] {
        let _ = writeln!(
            md,
            "| {title} | `approve` events | contracts | owners | amount 0 | owners with an amount 0 |"
        );
        let _ = writeln!(md, "|---|---:|---:|---:|---:|---:|");
        for (k, t) in t {
            let _ = writeln!(
                md,
                "| {k} | {} | {} | {} | {} | {} |",
                n(t.events),
                n(t.contracts.len()),
                n(t.owners.len()),
                n(t.zero),
                n(t.zero_owners.len())
            );
        }
        let _ = writeln!(md);
    }
    let _ = writeln!(
        md,
        "A 0 followed by a non-zero amount for the same owner and spender in one transaction (a reset before a new allowance): {zero_then_set}.\n"
    );
    let _ = writeln!(
        md,
        "Each event with an amount of 0, traced to its transaction on Horizon: is the `approve` a call the signers signed, either the operation itself or a node of an authorization entry? A contract that approves from its own address needs no authorization, so its call is in no signed tree.\n"
    );
    let _ = writeln!(md, "| owner | what was signed | events | owners |");
    let _ = writeln!(md, "|---|---|---:|---:|");
    for ((o, p), (k, owners)) in &traced {
        let _ = writeln!(md, "| {o} | {p} | {} | {} |", n(*k), n(owners.len()));
    }
    fs::create_dir_all(&out_dir).unwrap();
    fs::write(format!("{out_dir}/SEP41.md"), &md).unwrap();
    let codes_json: Vec<Value> = codes
        .iter()
        .map(|(h, c)| {
            json!({
                "wasm_hash": h, "class": c.class(), "sep": c.sep, "missing": c.missing,
                "other_types": c.other_types, "other_names": c.other_names,
                "types_declared": c.types_declared, "names_declared": c.names_declared
            })
        })
        .collect();
    let contracts_json: Vec<Value> = records
        .keys()
        .map(|id| {
            json!({
                "contract": id, "kind": kind_of(id), "wasm_hash": hash_of(id),
                "sample_signers": signed.get(id).map(|s| s.len()),
                "sample_transfer": emitted.contains(id),
                "window_sep41_transfers": window_transfers.get(id)
            })
        })
        .collect();
    fs::write(
        format!("{out_dir}/sep41.json"),
        serde_json::to_string_pretty(&json!({
            "sample": [s0, s1],
            "transfer_window": [transfer_window.0, transfer_window.1],
            "approve_window": [approve_window.0, approve_window.1],
            "codes": codes_json, "contracts": contracts_json, "revocations": traced_rows
        }))
        .unwrap(),
    )
    .unwrap();
    print!("{md}");
}
