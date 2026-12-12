//! formats --cache <sample file> [--out-dir <dir>]
//! §3 of the draft: what the functions users sign take as parameters, value by value.
//!
//! Reads the ledger sample that `todos --cache <file>` saved, so the figures are those of the
//! same transactions. For every Wasm function called or authorized in it, the inputs are
//! followed down to their leaves through structs, tuples and vectors, as a path of §2.1 does,
//! and through options, maps and unions, which a path cannot enter. The sample kept up to
//! three transactions per function: the first gives each leaf a real value, and the
//! authorization trees show which token functions are authorized below the call. For that
//! last question a function is also read wherever else it appears in those transactions.
//!
//! Each leaf is given a kind from its spec type and its name, by the rules of `kind_of`. Names
//! are what the contract's author chose, so the kinds are a reading aid, not a measurement: the
//! full list of leaves is written out for anyone who wants to sort them differently.
//!
//! Writes formats.json and FORMATS.md under `--out-dir` (default: survey).
use serde_json::{json, Value};
use soroban_clear_sign_cases::chain::{
    get_json_retry, operations, resolve, spec_section, ContractRecord,
};
use soroban_clear_sign_cases::net::HORIZON;
use soroban_clear_sign_cases::render::{network_id, raw_value, MAINNET};
use soroban_clear_sign_cases::spec::{text, tuple_struct_arity, type_name, Spec};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use stellar_xdr::{
    HostFunction, Limits, OperationBody, ReadXdr, ScAddress, ScSpecEntry, ScSpecTypeDef,
    ScSpecUdtUnionCaseV0, ScVal, SorobanAuthorizedFunction, SorobanAuthorizedInvocation,
    TransactionEnvelope,
};

type Key = (String, String);

/// Token functions that move or commit a balance (SEP-41).
const TOKEN_MOVES: [&str; 5] = ["transfer", "transfer_from", "burn", "burn_from", "approve"];

/// The kinds, in the order of the table, each with what the draft does with it today.
const KINDS: [(&str, &str); 24] = [
    ("address", "raw: a strkey (§3.0)"),
    (
        "token quantity",
        "`amount`, when the token is the called contract or an address in the arguments",
    ),
    (
        "quantity in another unit (cents, USD, gas, pool liquidity)",
        "raw: an integer",
    ),
    ("wide integer its name does not explain", "raw: an integer"),
    ("time, Unix seconds", "`timestamp`"),
    ("time, Unix milliseconds", "none: `timestamp` reads seconds"),
    ("time, unit not seen", "`timestamp` if it is in seconds"),
    ("ledger sequence number", "none: a raw integer"),
    ("length of time", "`duration` if it is in seconds"),
    ("ratio", "`percent`"),
    ("flag", "`bool`"),
    (
        "position or code that selects",
        "`enum`, when the meaning is the same in every instance",
    ),
    ("value the spec names (enum)", "raw: the integer"),
    (
        "case the spec names (union)",
        "raw: the case name is in the value",
    ),
    ("price or price bound", "none: a raw integer"),
    ("identifier, counter or other integer", "raw: an integer"),
    ("digest or identifier, 32 bytes", "raw"),
    ("public key, 32 bytes", "raw"),
    ("party on another network, 32 bytes", "raw"),
    ("signature", "raw"),
    ("other bytes", "raw"),
    ("text", "raw"),
    ("untyped value", "raw"),
    ("other", "raw"),
];

/// Where the token of a quantity is, as the sampled calls show it: a key and the table's line.
const TOKEN_ROWS: [(&str, &str); 6] = [
    ("the call is a token function", "The call is itself a token function of a token contract"),
    ("every token moved below is in the arguments", "Token functions are authorized below the call, and every token is in the arguments"),
    ("a token moved below is not in the arguments", "Token functions are authorized below the call, and at least one token is not in the arguments"),
    ("nothing below; a token contract is among the arguments", "Nothing is authorized below the call, and another token contract is among the arguments"),
    ("nothing below; only the called contract is a token", "Nothing is authorized below the call, no other token contract is in the arguments, and the called contract is a token contract"),
    ("nothing below; no token contract in the call", "Nothing is authorized below the call, and no token contract is in the call at all"),
];

/// One value a function takes, at the end of a path through its inputs.
struct Leaf {
    path: String,
    /// The last named step of the path, in lower case; empty for a tuple member.
    name: String,
    ty: String,
    /// What stops a §2.1 path before this value: `option`, `map` or `union`.
    blocked: Option<&'static str>,
    in_vec: bool,
    example: Option<String>,
}

fn has(name: &str, parts: &[&str]) -> bool {
    parts.iter().any(|p| name.contains(p))
}

/// The kind of a leaf, from its spec type and its name. For a time, the sampled value tells
/// seconds from milliseconds.
fn kind_of(l: &Leaf) -> &'static str {
    let n = l.name.as_str();
    let t = l.ty.as_str();
    match t {
        "address" | "muxed_address" => return "address",
        "bool" => return "flag",
        "string" | "symbol" => return "text",
        "val" => return "untyped value",
        "bytes_n<64>" | "bytes_n<65>" if has(n, &["sig"]) => return "signature",
        "bytes_n<32>" => {
            return if has(n, &["key"]) {
                "public key, 32 bytes"
            } else if has(n, &["recipient", "caller", "sender", "receiver", "address"]) || n == "to"
            {
                "party on another network, 32 bytes"
            } else {
                "digest or identifier, 32 bytes"
            };
        }
        _ => {}
    }
    if t.starts_with("enum:") {
        return "value the spec names (enum)";
    }
    if t.starts_with("union:") {
        return "case the spec names (union)";
    }
    if t.starts_with("bytes") {
        return "other bytes";
    }
    let wide = matches!(t, "i128" | "u128" | "i256" | "u256");
    let small = matches!(t, "u32" | "i32" | "u64" | "i64" | "timepoint" | "duration");
    if !wide && !small {
        return "other";
    }
    if has(n, &["ledger"]) || n.starts_with("live_until") {
        return "ledger sequence number";
    }
    if t == "timepoint"
        || has(
            n,
            &[
                "deadline",
                "expir",
                "exp_time",
                "timestamp",
                "liquidatable_after",
            ],
        )
        || n.ends_with("_at")
    {
        return match l.example.as_deref().and_then(|e| e.parse::<u128>().ok()) {
            Some(v) if (1_000_000_000..100_000_000_000).contains(&v) => "time, Unix seconds",
            Some(v) if (1_000_000_000_000..100_000_000_000_000).contains(&v) => {
                "time, Unix milliseconds"
            }
            _ => "time, unit not seen",
        };
    }
    if t == "duration"
        || has(n, &["_secs", "window", "period", "duration", "max_age"])
        || n == "ttl"
        || n.ends_with("_ttl")
    {
        return "length of time";
    }
    if has(
        n,
        &["bps", "ppm", "percent", "fraction", "spread", "slippage"],
    ) || (small && (n == "fee" || n == "fees"))
    {
        return "ratio";
    }
    if has(n, &["price", "sqrt", "tick", "rate"]) {
        return "price or price bound";
    }
    if has(n, &["_idx", "request_type", "domain", "venue"])
        || n.ends_with("eid")
        || (small && matches!(n, "i" | "j" | "bi" | "si"))
    {
        return "position or code that selects";
    }
    if n.ends_with("_cents")
        || n.ends_with("_usd")
        || has(n, &["gas_limit", "gas_per", "liquidity"])
    {
        return "quantity in another unit (cents, USD, gas, pool liquidity)";
    }
    let id = has(n, &["nonce", "slot", "orders", "conn_sn", "seq", "round"])
        || n == "id"
        || n.ends_with("_id")
        || n.ends_with("_ids");
    if wide && !id {
        // A tuple member has no name, and a letter or a word like `value` says nothing: such an
        // integer may well be a quantity, but its name is no ground to count it as one.
        return if n.len() <= 1 || n == "value" || n == "updates" {
            "wide integer its name does not explain"
        } else {
            "token quantity"
        };
    }
    if matches!(t, "u64" | "i64") && has(n, &["amount"]) {
        return "token quantity";
    }
    "identifier, counter or other integer"
}

/// A value short enough for a table.
fn short_value(v: &ScVal) -> String {
    let cut = |s: String| -> String {
        if s.chars().count() > 60 {
            s.chars().take(60).collect::<String>() + "…"
        } else {
            s
        }
    };
    match v {
        ScVal::Bytes(b) => {
            let b = b.0.as_slice();
            format!(
                "{} bytes: {}{}",
                b.len(),
                hex::encode(&b[..b.len().min(8)]),
                if b.len() > 8 { "…" } else { "" }
            )
        }
        ScVal::String(s) => cut(format!("\"{}\"", text(s.0.as_slice()))),
        ScVal::U256(p) if p.hi_hi == 0 && p.hi_lo == 0 => {
            ((u128::from(p.lo_hi) << 64) | u128::from(p.lo_lo)).to_string()
        }
        ScVal::U256(_) => "2^128 or more".into(),
        ScVal::I256(p) if p.hi_hi == 0 && p.hi_lo == 0 => {
            ((u128::from(p.lo_hi) << 64) | u128::from(p.lo_lo)).to_string()
        }
        ScVal::I256(_) => "negative, or 2^128 or more".into(),
        other => cut(raw_value(other)),
    }
}

fn items(v: Option<&ScVal>) -> &[ScVal] {
    match v {
        Some(ScVal::Vec(Some(items))) => items.0.as_slice(),
        _ => &[],
    }
}

/// What is known while walking down to a leaf.
#[derive(Clone)]
struct Way {
    path: String,
    name: String,
    blocked: Option<&'static str>,
    in_vec: bool,
    /// The user-defined types entered on the way, so that one that contains itself is not
    /// followed again.
    udts: Vec<String>,
}

impl Way {
    fn step(&self, shown: String, name: Option<&str>) -> Way {
        Way {
            path: format!("{}{shown}", self.path),
            name: name.map_or_else(|| self.name.clone(), str::to_lowercase),
            blocked: self.blocked,
            in_vec: self.in_vec,
            udts: self.udts.clone(),
        }
    }
    fn block(mut self, why: &'static str) -> Way {
        self.blocked = self.blocked.or(Some(why));
        self
    }
}

/// What the walk collects: the leaves, the text and byte values in full, and the lengths of the
/// vectors met.
#[derive(Default)]
struct Found {
    leaves: Vec<Leaf>,
    /// (text is printable ASCII, its length in bytes) for each string or symbol value.
    texts: Vec<(bool, usize)>,
    /// Length of each `bytes` value.
    byte_lens: Vec<usize>,
    /// Length of each vector the sampled call carried.
    vec_lens: Vec<usize>,
}

fn walk(spec: &Spec, t: &ScSpecTypeDef, v: Option<&ScVal>, way: &Way, out: &mut Found) {
    let leaf = |ty: String, example: Option<String>, out: &mut Found| {
        out.leaves.push(Leaf {
            path: way.path.clone(),
            name: way.name.clone(),
            ty,
            blocked: way.blocked,
            in_vec: way.in_vec,
            example,
        })
    };
    match t {
        ScSpecTypeDef::Vec(inner) => {
            if let Some(ScVal::Vec(Some(all))) = v {
                out.vec_lens.push(all.len());
            }
            let mut next = way.step("[]".into(), None);
            next.in_vec = true;
            // Every element counts for the text and byte figures; the first one is the example.
            let list = items(v);
            if list.is_empty() {
                walk(spec, &inner.element_type, None, &next, out);
            }
            for (i, e) in list.iter().enumerate() {
                if i == 0 {
                    walk(spec, &inner.element_type, Some(e), &next, out);
                } else {
                    let mut rest = Found::default();
                    walk(spec, &inner.element_type, Some(e), &next, &mut rest);
                    out.texts.append(&mut rest.texts);
                    out.byte_lens.append(&mut rest.byte_lens);
                    out.vec_lens.append(&mut rest.vec_lens);
                }
            }
        }
        ScSpecTypeDef::Tuple(tt) => {
            for (i, et) in tt.value_types.iter().enumerate() {
                walk(
                    spec,
                    et,
                    items(v).get(i),
                    &way.step(format!(".{i}"), Some("")),
                    out,
                );
            }
        }
        ScSpecTypeDef::Option(o) => {
            let inner = match v {
                Some(ScVal::Void) | None => None,
                other => other,
            };
            let next = way.step("?".into(), None).block("option");
            walk(spec, &o.value_type, inner, &next, out);
        }
        ScSpecTypeDef::Map(m) => {
            let first = match v {
                Some(ScVal::Map(Some(entries))) => entries.0.first(),
                _ => None,
            };
            let key = way.step("{key}".into(), None).block("map");
            walk(spec, &m.key_type, first.map(|e| &e.key), &key, out);
            let val = way.step("{value}".into(), None).block("map");
            walk(spec, &m.value_type, first.map(|e| &e.val), &val, out);
        }
        ScSpecTypeDef::Udt(u) => {
            let name = text(u.name.as_slice());
            if way.udts.contains(&name) {
                // A type that contains itself: followed once.
                leaf(format!("udt:{name}"), None, out);
                return;
            }
            let mut inside = way.clone();
            inside.udts.push(name.clone());
            let way = &inside;
            let entry = spec.entries.iter().find(|e| match e {
                ScSpecEntry::UdtStructV0(s) => text(s.name.as_slice()) == name,
                ScSpecEntry::UdtUnionV0(s) => text(s.name.as_slice()) == name,
                ScSpecEntry::UdtEnumV0(s) => text(s.name.as_slice()) == name,
                _ => false,
            });
            match entry {
                Some(ScSpecEntry::UdtStructV0(st)) => {
                    let tuple = tuple_struct_arity(st).is_some();
                    for (i, f) in st.fields.iter().enumerate() {
                        let fname = text(f.name.as_slice());
                        let fv = if tuple {
                            items(v).get(i)
                        } else {
                            match v {
                                Some(ScVal::Map(Some(entries))) => entries
                                    .0
                                    .iter()
                                    .find(|e| {
                                        matches!(&e.key, ScVal::Symbol(s)
                                            if text(s.0.as_slice()) == fname)
                                    })
                                    .map(|e| &e.val),
                                _ => None,
                            }
                        };
                        let next = way.step(
                            format!(".{fname}"),
                            Some(if tuple { "" } else { fname.as_str() }),
                        );
                        walk(spec, &f.type_, fv, &next, out);
                    }
                }
                Some(ScSpecEntry::UdtUnionV0(un)) => {
                    // The value is a vector: the case name, then its payload.
                    let case = items(v).first().map(raw_value);
                    leaf(format!("union:{name}"), case.clone(), out);
                    for c in un.cases.iter() {
                        let ScSpecUdtUnionCaseV0::TupleV0(tc) = c else {
                            continue;
                        };
                        let cname = text(tc.name.as_slice());
                        let same = case.as_deref() == Some(cname.as_str());
                        for (i, ct) in tc.type_.iter().enumerate() {
                            let next = way.step(format!("<{cname}>.{i}"), Some("")).block("union");
                            let cv = if same { items(v).get(i + 1) } else { None };
                            walk(spec, ct, cv, &next, out);
                        }
                    }
                }
                Some(ScSpecEntry::UdtEnumV0(en)) => {
                    // An integer on the wire; the spec declares a name for each value.
                    let example = v.map(|v| {
                        let n = raw_value(v);
                        match en.cases.iter().find(|c| c.value.to_string() == n) {
                            Some(c) => format!("{n} ({})", text(c.name.as_slice())),
                            None => n,
                        }
                    });
                    leaf(format!("enum:{name}"), example, out);
                }
                _ => leaf(format!("udt:{name}"), v.map(short_value), out),
            }
        }
        _ => {
            match v {
                Some(ScVal::String(s)) => {
                    let b = s.0.as_slice();
                    out.texts
                        .push((b.iter().all(|c| (0x20..=0x7e).contains(c)), b.len()));
                }
                Some(ScVal::Symbol(s)) => {
                    let b = s.0.as_slice();
                    out.texts
                        .push((b.iter().all(|c| (0x20..=0x7e).contains(c)), b.len()));
                }
                Some(ScVal::Bytes(b)) if matches!(t, ScSpecTypeDef::Bytes) => {
                    out.byte_lens.push(b.0.len())
                }
                _ => {}
            }
            leaf(type_name(t), v.map(short_value), out);
        }
    }
}

/// Every address anywhere in a value.
fn addresses(v: &ScVal, out: &mut BTreeSet<String>) {
    match v {
        ScVal::Address(a) => {
            out.insert(a.to_string());
        }
        ScVal::Vec(Some(items)) => items.iter().for_each(|i| addresses(i, out)),
        ScVal::Map(Some(entries)) => entries.iter().for_each(|e| {
            addresses(&e.key, out);
            addresses(&e.val, out);
        }),
        _ => {}
    }
}

/// One call to a function, as the envelope carries it: the root call, or a node of an
/// authorization tree.
#[derive(Default)]
struct Call {
    args: Vec<ScVal>,
    /// Contracts of the token functions authorized below it in its tree.
    tokens_below: BTreeSet<String>,
}

impl Call {
    /// Every address anywhere in the arguments.
    fn addresses(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for a in &self.args {
            addresses(a, &mut out);
        }
        out
    }
}

/// A function that takes a token quantity, kept until the contracts in its arguments are known.
struct Quantity {
    key: Key,
    who: Vec<String>,
    row: usize,
    /// The called contract exports `decimals` and `symbol`.
    callee_is_token: bool,
    /// The transactions the sample kept for it.
    own: Vec<String>,
    calls: Vec<Call>,
}

/// Adds to `calls` every node of the tree that is the function `k`. `open` holds the nodes
/// of that function the walk is currently under: a token function met there is below them.
fn look(inv: &SorobanAuthorizedInvocation, k: &Key, open: &mut Vec<usize>, calls: &mut Vec<Call>) {
    let mut here = false;
    if let SorobanAuthorizedFunction::ContractFn(a) = &inv.function {
        let function = text(a.function_name.0.as_slice());
        let contract = a.contract_address.to_string();
        if TOKEN_MOVES.contains(&function.as_str()) {
            for i in open.iter() {
                calls[*i].tokens_below.insert(contract.clone());
            }
        }
        if contract == k.0 && function == k.1 {
            here = true;
            open.push(calls.len());
            calls.push(Call {
                args: a.args.to_vec(),
                tokens_below: BTreeSet::new(),
            });
        }
    }
    for s in inv.sub_invocations.iter() {
        look(s, k, open, calls);
    }
    if here {
        open.pop();
    }
}

/// Every call to this function in the envelope, each with its own arguments and the token
/// functions authorized below it: the root call first, then the nodes of the authorization
/// trees. A root call that is also the root of an authorization entry is one call, not two.
fn find_calls(env: &TransactionEnvelope, k: &Key) -> Vec<Call> {
    let mut calls = Vec::new();
    for op in operations(env) {
        let OperationBody::InvokeHostFunction(ihf) = &op.body else {
            continue;
        };
        let mut found = Vec::new();
        for entry in ihf.auth.iter() {
            look(&entry.root_invocation, k, &mut Vec::new(), &mut found);
        }
        if let HostFunction::InvokeContract(a) = &ihf.host_function {
            if a.contract_address.to_string() == k.0 && text(a.function_name.0.as_slice()) == k.1 {
                let args = a.args.to_vec();
                match found.iter().position(|c| c.args == args) {
                    Some(i) => {
                        let same = found.remove(i);
                        found.insert(0, same);
                    }
                    None => found.insert(
                        0,
                        Call {
                            args,
                            tokens_below: BTreeSet::new(),
                        },
                    ),
                }
            }
        }
        calls.append(&mut found);
    }
    calls
}

/// The ten most signed contracts and their distinct signers.
fn heavy_json(by_contract: &BTreeMap<String, BTreeSet<String>>) -> Value {
    let mut v: Vec<(&String, usize)> = by_contract.iter().map(|(c, s)| (c, s.len())).collect();
    v.sort_by_key(|(c, n)| (std::cmp::Reverse(*n), (*c).clone()));
    v.iter()
        .take(10)
        .map(|(c, n)| json!({ "contract": c, "distinct_signers": n }))
        .collect()
}

/// Functions and distinct signers of a group.
#[derive(Default, Clone)]
struct Tally {
    functions: BTreeSet<Key>,
    signers: BTreeSet<String>,
}

impl Tally {
    fn add(&mut self, k: &Key, who: &[String]) {
        self.functions.insert(k.clone());
        self.signers.extend(who.iter().cloned());
    }
    fn cells(&self) -> String {
        format!("{} | {}", self.functions.len(), self.signers.len())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
    };
    let cache = flag("--cache").expect("--cache <sample file saved by todos>");
    let out_dir = flag("--out-dir").unwrap_or_else(|| "survey".into());
    let sample: Value =
        serde_json::from_str(&fs::read_to_string(&cache).expect("the sample file is read"))
            .expect("the sample file is JSON");

    // (contract, function) -> signers, and -> example transactions.
    let pairs = |field: &str| -> BTreeMap<Key, Vec<String>> {
        sample[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let k = e[0].as_array()?;
                let list = e[1]
                    .as_array()?
                    .iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect();
                Some(((k[0].as_str()?.to_owned(), k[1].as_str()?.to_owned()), list))
            })
            .collect()
    };
    let signers = pairs("signers");
    let examples = pairs("examples");
    let ledgers: Vec<u64> = sample["ledgers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect();

    let net = network_id(MAINNET);
    let contracts: Vec<ScAddress> = signers
        .keys()
        .map(|k| k.0.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|c| c.parse().ok())
        .collect();
    eprintln!(
        "{} functions of {} contracts",
        signers.len(),
        contracts.len()
    );
    let mut kinds: BTreeMap<String, ContractRecord> = resolve(&contracts, &net)
        .expect("contracts resolved")
        .into_iter()
        .map(|(id, r, _)| (id, r))
        .collect();
    let mut specs: BTreeMap<String, Option<Spec>> = BTreeMap::new();
    let mut spec_of = |hash: &str| -> Option<Spec> {
        specs
            .entry(hash.to_owned())
            .or_insert_with(|| {
                std::thread::sleep(std::time::Duration::from_millis(200));
                spec_section(hash)
                    .ok()
                    .and_then(|b| Spec::from_xdr(&b).ok())
            })
            .clone()
    };
    let wasm_of = |r: Option<&ContractRecord>| match r {
        Some(ContractRecord::Wasm { wasm_hash }) => Some(wasm_hash.clone()),
        Some(ContractRecord::ExternalRef {
            wasm_hash: Some(h), ..
        }) => Some(h.clone()),
        _ => None,
    };
    let exports_token = |spec: &Spec| {
        !spec.functions_named("decimals").is_empty() && !spec.functions_named("symbol").is_empty()
    };

    let mut rows: Vec<Value> = Vec::new();
    // Every transaction read, by hash.
    let mut read: BTreeMap<String, TransactionEnvelope> = BTreeMap::new();
    let (mut sac, mut no_spec, mut not_in_spec, mut unresolved, mut no_example) = (0, 0, 0, 0, 0);
    let mut calls_read = 0usize;
    let mut all = Tally::default();
    let mut by_contract: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut by_kind: BTreeMap<&str, Tally> = BTreeMap::new();
    let mut names: BTreeMap<&str, BTreeMap<String, BTreeSet<String>>> = BTreeMap::new();
    let mut shown: BTreeMap<&str, String> = BTreeMap::new();
    let mut by_reach: BTreeMap<&str, Tally> = BTreeMap::new();
    // Kinds a format exists for, when the value sits in a vector or behind an option or a union.
    let mut formatted_in_vec: BTreeMap<&str, Tally> = BTreeMap::new();
    let mut formatted_blocked = Tally::default();
    let mut quantities: Vec<Quantity> = Vec::new();
    let mut vec_lens: Vec<usize> = Vec::new();
    let (mut texts, mut texts_bad, mut text_max) = (0usize, 0usize, 0usize);
    let mut byte_lens: Vec<usize> = Vec::new();
    for (k, who) in &signers {
        if matches!(kinds.get(&k.0), Some(ContractRecord::StellarAsset { .. })) {
            sac += 1;
            continue;
        }
        let Some(hash) = wasm_of(kinds.get(&k.0)) else {
            unresolved += 1;
            continue;
        };
        let Some(spec) = spec_of(&hash) else {
            no_spec += 1;
            continue;
        };
        let Some(func) = spec.functions_named(&k.1).first().cloned() else {
            not_in_spec += 1;
            continue;
        };
        // Calls from the sample (up to three were kept per function), for the values and the
        // authorization trees.
        let mut calls: Vec<(String, Call)> = Vec::new();
        let mut every: Vec<Call> = Vec::new();
        for h in examples.get(k).into_iter().flatten() {
            if !read.contains_key(h) {
                std::thread::sleep(std::time::Duration::from_millis(150));
                let Ok(tx) = get_json_retry(&format!("{HORIZON}/transactions/{h}")) else {
                    continue;
                };
                let Ok(env) = TransactionEnvelope::from_xdr_base64(
                    tx["envelope_xdr"].as_str().unwrap_or_default(),
                    Limits::none(),
                ) else {
                    continue;
                };
                read.insert(h.clone(), env);
            }
            // The first call of the transaction gives the values; all of them are kept for the
            // token question.
            let mut found = find_calls(&read[h], k);
            if found.is_empty() {
                continue;
            }
            calls.push((h.clone(), found.remove(0)));
            every.append(&mut found);
        }
        if calls.is_empty() {
            no_example += 1;
        }
        calls_read += calls.len();
        // The leaves and their values come from the first call; the others add to the figures
        // on text, bytes and vector lengths.
        let mut seen = Found::default();
        // With no call at all the types are still walked, without values.
        let no_call = (String::new(), Call::default());
        let walked: Vec<&(String, Call)> = if calls.is_empty() {
            vec![&no_call]
        } else {
            calls.iter().collect()
        };
        for (n, (_, call)) in walked.into_iter().enumerate() {
            let mut this = Found::default();
            for (i, (name, t)) in Spec::inputs(func).iter().enumerate() {
                let way = Way {
                    path: name.clone(),
                    name: name.to_lowercase(),
                    blocked: None,
                    in_vec: false,
                    udts: Vec::new(),
                };
                let v = call.args.get(i);
                walk(&spec, t, v, &way, &mut this);
            }
            seen.texts.append(&mut this.texts);
            seen.byte_lens.append(&mut this.byte_lens);
            seen.vec_lens.append(&mut this.vec_lens);
            if n == 0 {
                seen.leaves = this.leaves;
            }
        }

        all.add(k, who);
        by_contract
            .entry(k.0.clone())
            .or_default()
            .extend(who.iter().cloned());
        let mut quantity = false;
        let mut leaf_rows = Vec::new();
        for l in &seen.leaves {
            let kind = kind_of(l);
            quantity |= kind == "token quantity";
            by_kind.entry(kind).or_default().add(k, who);
            if !l.name.is_empty() {
                names
                    .entry(kind)
                    .or_default()
                    .entry(l.name.clone())
                    .or_default()
                    .extend(who.iter().cloned());
            }
            if let Some(e) = &l.example {
                shown.entry(kind).or_insert_with(|| e.clone());
            }
            let reach = match l.blocked {
                Some("option") => "behind an option",
                Some("map") => "in a map",
                Some(_) => "in a union case",
                None if l.in_vec => "in a vector",
                None => "at a fixed position",
            };
            by_reach.entry(reach).or_default().add(k, who);
            let has_format = matches!(
                kind,
                "token quantity"
                    | "time, Unix seconds"
                    | "length of time"
                    | "ratio"
                    | "flag"
                    | "position or code that selects"
            );
            if has_format && l.blocked.is_some() {
                formatted_blocked.add(k, who);
            } else if has_format && l.in_vec {
                formatted_in_vec.entry(kind).or_default().add(k, who);
            }
            leaf_rows.push(json!({
                "path": l.path, "type": l.ty, "kind": kind, "reach": reach,
                "example": l.example,
            }));
        }
        vec_lens.extend(&seen.vec_lens);
        texts += seen.texts.len();
        texts_bad += seen.texts.iter().filter(|t| !t.0).count();
        text_max = text_max.max(seen.texts.iter().map(|t| t.1).max().unwrap_or(0));
        byte_lens.extend(&seen.byte_lens);

        rows.push(json!({
            "contract": k.0, "function": k.1, "wasm_hash": hash,
            "distinct_signers": who.len(),
            "sampled_transactions": calls.iter().map(|c| c.0.clone()).collect::<Vec<_>>(),
            "inputs": Spec::inputs(func).iter().map(|(n, t)| json!([n, type_name(t)])).collect::<Vec<_>>(),
            "leaves": leaf_rows,
        }));
        if quantity {
            quantities.push(Quantity {
                key: k.clone(),
                who: who.clone(),
                row: rows.len() - 1,
                callee_is_token: exports_token(&spec),
                own: calls.iter().map(|c| c.0.clone()).collect(),
                calls: calls.into_iter().map(|c| c.1).chain(every).collect(),
            });
        }
        eprintln!("{} {}: {} leaves", &k.0[..6], k.1, seen.leaves.len());
    }

    // A function also appears in the transactions kept for other functions, as a node of their
    // trees: a pool under a router, `plant` beside `batch_plant`. Those appearances say more
    // about the tokens it moves, so they are read for this question too.
    let mut elsewhere: BTreeSet<&String> = BTreeSet::new();
    for q in &mut quantities {
        let mut also: Vec<&String> = Vec::new();
        for (h, env) in &read {
            if q.own.contains(h) {
                continue;
            }
            let mut found = find_calls(env, &q.key);
            if !found.is_empty() {
                also.push(h);
                q.calls.append(&mut found);
            }
        }
        elsewhere.extend(also.iter().copied());
        rows[q.row]["token_functions_below"] = json!(q
            .calls
            .iter()
            .flat_map(|c| c.tokens_below.iter().cloned())
            .collect::<BTreeSet<_>>());
        rows[q.row]["also_read_for_its_tokens"] = json!(also);
    }

    // Which contracts among the arguments are tokens: a Stellar Asset Contract, or a Wasm that
    // exports `decimals` and `symbol`.
    let arg_contracts: Vec<ScAddress> = quantities
        .iter()
        .flat_map(|q| q.calls.iter().flat_map(Call::addresses))
        .filter(|a| a.starts_with('C') && !kinds.contains_key(a))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|c| c.parse().ok())
        .collect();
    eprintln!("{} more contracts in the arguments", arg_contracts.len());
    for (id, r, _) in resolve(&arg_contracts, &net).expect("argument contracts resolved") {
        kinds.insert(id, r);
    }
    let mut is_token = |id: &str| match kinds.get(id) {
        Some(ContractRecord::StellarAsset { .. }) => true,
        r => wasm_of(r)
            .and_then(|h| spec_of(&h))
            .is_some_and(|s| exports_token(&s)),
    };
    let mut by_token: BTreeMap<&str, Tally> = BTreeMap::new();
    let mut token_rows: Vec<(usize, String)> = Vec::new();
    for q in &quantities {
        let below = q.calls.iter().any(|c| !c.tokens_below.is_empty());
        let outside = q.calls.iter().any(|c| {
            let a = c.addresses();
            c.tokens_below
                .iter()
                .any(|t| *t != q.key.0 && !a.contains(t))
        });
        let mut token_arg = false;
        for c in &q.calls {
            for a in c.addresses() {
                token_arg |= a.starts_with('C') && a != q.key.0 && is_token(&a);
            }
        }
        let t = if q.callee_is_token && TOKEN_MOVES.contains(&q.key.1.as_str()) {
            TOKEN_ROWS[0].0
        } else if below && !outside {
            TOKEN_ROWS[1].0
        } else if below {
            TOKEN_ROWS[2].0
        } else if token_arg {
            TOKEN_ROWS[3].0
        } else if q.callee_is_token {
            TOKEN_ROWS[4].0
        } else {
            TOKEN_ROWS[5].0
        };
        by_token.entry(t).or_default().add(&q.key, &q.who);
        rows[q.row]["token_of_its_quantities"] = json!(t);
        token_rows.push((
            q.who.len(),
            format!(
                "| `{}…{}` | `{}` | {} | {} |",
                &q.key.0[..4],
                &q.key.0[q.key.0.len() - 4..],
                q.key.1,
                q.who.len(),
                t
            ),
        ));
    }

    let tally =
        |t: &Tally| json!({ "functions": t.functions.len(), "distinct_signers": t.signers.len() });
    let tallies = |m: &BTreeMap<&str, Tally>| -> Value {
        m.iter()
            .map(|(k, t)| ((*k).to_owned(), tally(t)))
            .collect::<serde_json::Map<_, _>>()
            .into()
    };
    let lens =
        |v: &[usize], lo: usize, hi: usize| v.iter().filter(|n| (lo..=hi).contains(*n)).count();
    let zero = Tally::default();
    let in_vec = by_reach.get("in a vector").unwrap_or(&zero);
    let out = json!({
        "sample": { "ledgers": ledgers.len(), "first_ledger": ledgers.first(), "last_ledger": ledgers.last(),
            "transactions": sample["txs"], "soroban_transactions": sample["soroban_txs"] },
        "functions_in_sample": signers.len(),
        "stellar_asset_contract_functions": sac,
        "functions_of_unresolved_contracts": unresolved,
        "functions_without_readable_spec": no_spec,
        "functions_not_in_their_spec": not_in_spec,
        "functions_without_a_sampled_call": no_example,
        "sampled_calls_read": calls_read,
        "other_transactions_read_for_the_token_question": elsewhere.len(),
        "described": tally(&all),
        "most_signed_contracts": heavy_json(&by_contract),
        "kinds": tallies(&by_kind),
        "reach": tallies(&by_reach),
        "vector_lengths_in_sampled_calls": { "vectors": vec_lens.len(), "empty": lens(&vec_lens, 0, 0),
            "one": lens(&vec_lens, 1, 1), "two_to_four": lens(&vec_lens, 2, 4),
            "five_to_sixteen": lens(&vec_lens, 5, 16), "more": lens(&vec_lens, 17, usize::MAX),
            "longest": vec_lens.iter().max() },
        "formatted_kinds_in_a_vector": tallies(&formatted_in_vec),
        "formatted_kinds_behind_option_or_union": tally(&formatted_blocked),
        "token_of_quantities": tallies(&by_token),
        "text_values": { "seen": texts, "not_printable_ascii": texts_bad, "longest_bytes": text_max },
        "bytes_values": { "seen": byte_lens.len(), "of_32_bytes": lens(&byte_lens, 32, 32),
            "longest": byte_lens.iter().max() },
        "functions": rows,
    });
    fs::create_dir_all(&out_dir).unwrap();
    fs::write(
        format!("{out_dir}/formats.json"),
        serde_json::to_string_pretty(&out).unwrap() + "\n",
    )
    .unwrap();

    // The summary.
    let mut md = String::new();
    let _ = writeln!(md, "# What the functions users sign take as parameters\n\nData for the §3 item of the draft (which parameter kinds earn a format), generated by `cargo run --release --bin formats -- --cache <sample>` from the ledger sample of `TODOS.md`: {} ledgers, {} to {}, {} transactions, {} of them successful Soroban calls. Machine-readable copy, with every value listed: `formats.json`.\n\nThe sample holds {} distinct functions (a contract and a function name), called at the root or authorized in a tree. {} belong to Stellar Asset Contracts, which §5.3 covers, and {} to contracts without a readable spec. The other {} are followed here, signed by {} distinct addresses. Each input is followed down to its leaves, through structs, tuples and vectors as a path of §2.1 does, and through options, maps and unions, which a path cannot enter. The sample kept up to three transactions per function: {} calls were read again from them, and the first one gives each leaf a real value{}.\n\nA leaf's kind comes from its spec type and its name, by the rules of `kind_of` in `src/bin/formats.rs`. Names are the contract author's, so the kinds are a reading aid: `formats.json` lists every leaf for anyone who sorts them differently. \"Distinct signers\" counts the addresses that signed at least one function with such a leaf, over the whole sample.",
        ledgers.len(), ledgers.first().unwrap_or(&0), ledgers.last().unwrap_or(&0), sample["txs"], sample["soroban_txs"],
        signers.len(), sac, no_spec + unresolved + not_in_spec, all.functions.len(), all.signers.len(), calls_read,
        if no_example == 0 { String::new() } else { format!(" ({no_example} functions had no call that could be read again)") });

    let mut heavy: Vec<(&String, usize)> = by_contract.iter().map(|(c, s)| (c, s.len())).collect();
    heavy.sort_by_key(|(c, n)| (std::cmp::Reverse(*n), (*c).clone()));
    let _ = writeln!(
        md,
        "\nA few contracts weigh heavily on the signer counts. The three most signed: {}.",
        heavy
            .iter()
            .take(3)
            .map(|(c, n)| format!("`{c}` ({n} signers)"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(md, "\n## Kinds of values\n\n| Kind | Functions | Distinct signers | Most signed names | A value from the sample | In the draft today |\n| --- | --- | --- | --- | --- | --- |");
    for (kind, today) in KINDS {
        let Some(t) = by_kind.get(kind) else { continue };
        let mut top: Vec<(&String, usize)> = names
            .get(kind)
            .into_iter()
            .flatten()
            .map(|(n, s)| (n, s.len()))
            .collect();
        top.sort_by_key(|(n, s)| (std::cmp::Reverse(*s), (*n).clone()));
        let top: Vec<String> = top
            .iter()
            .take(4)
            .map(|(n, s)| format!("`{n}` {s}"))
            .collect();
        let _ = writeln!(
            md,
            "| {kind} | {} | {} | {} | {today} |",
            t.cells(),
            top.join(", "),
            shown.get(kind).map_or(String::new(), |e| format!(
                "`{}`",
                e.replace('|', "\\|").replace('`', "'")
            )),
        );
    }

    let _ = writeln!(md, "\n## Where the token of a quantity is\n\n{} functions take at least one token quantity. For each, the sampled calls and their authorization trees were read, and so was every other appearance of the function in the transactions kept for the other functions (found in {} of them), since a function is often authorized under another one. \"Token function\" means `transfer`, `transfer_from`, `burn`, `burn_from` or `approve`; a \"token contract\" is a Stellar Asset Contract or a Wasm that exports `decimals` and `symbol`. A token counts as in the arguments when its contract ID is the called contract or an address anywhere in the call's arguments, which is what the two `token` shapes of §3.1 can name. The first matching line applies.\n\n| In the calls read | Functions | Distinct signers |\n| --- | --- | --- |",
        quantities.len(), elsewhere.len());
    for (key, label) in TOKEN_ROWS {
        let _ = writeln!(
            md,
            "| {label} | {} |",
            by_token.get(key).unwrap_or(&zero).cells()
        );
    }
    token_rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    let _ = writeln!(md, "\nWhen nothing is authorized below the call, the tree does not say which token a quantity is in, so the last three lines only say whether a token contract is there to be named. The twenty most signed of these functions:\n\n| Contract | Function | Distinct signers | In the calls read |\n| --- | --- | --- | --- |");
    for (_, r) in token_rows.iter().take(20) {
        let _ = writeln!(md, "{r}");
    }

    let _ = writeln!(md, "\n## What a path reaches\n\n| Where the value sits | Functions | Distinct signers |\n| --- | --- | --- |");
    for reach in [
        "at a fixed position",
        "in a vector",
        "behind an option",
        "in a union case",
        "in a map",
    ] {
        let _ = writeln!(
            md,
            "| {reach} | {} |",
            by_reach.get(reach).unwrap_or(&zero).cells()
        );
    }
    let _ = writeln!(md, "\n{} of the {} functions have a value in a vector, and {} of the {} signers signed one. The sampled calls carried {} vectors: {} empty, {} of one element, {} of two to four, {} of five to sixteen, {} longer (the longest had {} elements).\n\nValues of a kind that has a format today, sitting in a vector, where a curator lists each position (§2.1):\n\n| Kind | Functions | Distinct signers |\n| --- | --- | --- |",
        in_vec.functions.len(), all.functions.len(), in_vec.signers.len(), all.signers.len(),
        vec_lens.len(), lens(&vec_lens, 0, 0), lens(&vec_lens, 1, 1), lens(&vec_lens, 2, 4), lens(&vec_lens, 5, 16), lens(&vec_lens, 17, usize::MAX), vec_lens.iter().max().unwrap_or(&0));
    for (kind, _) in KINDS {
        if let Some(t) = formatted_in_vec.get(kind) {
            let _ = writeln!(md, "| {kind} | {} |", t.cells());
        }
    }
    let _ = writeln!(md, "\nValues of such a kind behind an option or in a union case, which no path reaches: {} functions, {} distinct signers.",
        formatted_blocked.functions.len(), formatted_blocked.signers.len());

    let _ = writeln!(md, "\n## Text and bytes\n\nThe sampled calls carried {} `string` and `symbol` values: {} of them held a byte outside printable ASCII, and the longest was {} bytes. They carried {} `bytes` values, {} of them 32 bytes long, the longest {} bytes.",
        texts, texts_bad, text_max, byte_lens.len(), lens(&byte_lens, 32, 32), byte_lens.iter().max().unwrap_or(&0));
    fs::write(format!("{out_dir}/FORMATS.md"), md).unwrap();
    eprintln!(
        "done: {} functions described, {sac} SAC, {unresolved} unresolved, {no_spec} without spec, {not_in_spec} not in spec",
        all.functions.len()
    );
}
