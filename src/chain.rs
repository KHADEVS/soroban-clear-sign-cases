//! Reading real Mainnet data: transactions from Horizon, contract instances and code from Soroban RPC.
//! Used by the `fetch`, `survey` and `todos` tools only; the cases themselves are checked offline.
use crate::net::{get_json, rpc, HORIZON};
use crate::render::asset_contract_id;
use crate::spec::{custom_section, text};
use serde::{Deserialize, Serialize};
use serde_json::json;
use stellar_xdr::{
    AccountId, AlphaNum12, AlphaNum4, Asset, AssetCode12, AssetCode4, ContractDataDurability,
    ContractExecutable, Hash, LedgerEntryData, LedgerKey, LedgerKeyContractCode,
    LedgerKeyContractData, Limits, OperationBody, ReadXdr, ScAddress, ScVal,
    SorobanAuthorizedInvocation, TransactionEnvelope, WriteXdr,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ContractRecord {
    Wasm {
        wasm_hash: String,
    },
    StellarAsset {
        asset: String,
    },
    /// CAP-85: the Wasm hash comes from the owner's entry for this tag.
    ExternalRef {
        owner: String,
        tag: String,
        wasm_hash: Option<String>,
    },
    Missing,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TokenRecord {
    pub decimals: Option<u32>,
    pub symbol: Option<String>,
    pub name: Option<String>,
}

pub fn horizon_envelope(hash: &str) -> Result<(TransactionEnvelope, u64, String), String> {
    let tx = get_json(&format!("{HORIZON}/transactions/{hash}"))?;
    let b64 = tx["envelope_xdr"]
        .as_str()
        .ok_or("no envelope_xdr")?
        .to_owned();
    let env =
        TransactionEnvelope::from_xdr_base64(&b64, Limits::none()).map_err(|e| e.to_string())?;
    Ok((env, tx["ledger"].as_u64().unwrap_or(0), b64))
}

/// Operations of an envelope (the inner transaction for a fee bump), with their own source if set.
pub fn operations(env: &TransactionEnvelope) -> Vec<stellar_xdr::Operation> {
    match env {
        TransactionEnvelope::TxV0(e) => e.tx.operations.to_vec(),
        TransactionEnvelope::Tx(e) => e.tx.operations.to_vec(),
        TransactionEnvelope::TxFeeBump(e) => match &e.tx.inner_tx {
            stellar_xdr::FeeBumpTransactionInnerTx::Tx(i) => i.tx.operations.to_vec(),
        },
    }
}

/// The account that authorizes an operation's `SOROBAN_CREDENTIALS_SOURCE_ACCOUNT` entries
/// (§5.2): the operation's source, or the transaction's when it sets none (the inner
/// transaction's for a fee bump). A muxed account counts as its underlying account.
pub fn source_account(env: &TransactionEnvelope, op: &stellar_xdr::Operation) -> String {
    use stellar_xdr::{MuxedAccount, PublicKey, Uint256};
    let account =
        |key: &Uint256| AccountId(PublicKey::PublicKeyTypeEd25519(key.clone())).to_string();
    let muxed = |m: &MuxedAccount| match m {
        MuxedAccount::Ed25519(key) => account(key),
        MuxedAccount::MuxedEd25519(m) => account(&m.ed25519),
    };
    if let Some(source) = &op.source_account {
        return muxed(source);
    }
    match env {
        TransactionEnvelope::TxV0(e) => account(&e.tx.source_account_ed25519),
        TransactionEnvelope::Tx(e) => muxed(&e.tx.source_account),
        TransactionEnvelope::TxFeeBump(e) => match &e.tx.inner_tx {
            stellar_xdr::FeeBumpTransactionInnerTx::Tx(i) => muxed(&i.tx.source_account),
        },
    }
}

/// Every contract address an envelope's Soroban operations touch: callees and authorization nodes.
pub fn contracts_in(env: &TransactionEnvelope) -> Vec<ScAddress> {
    fn walk(inv: &SorobanAuthorizedInvocation, out: &mut Vec<ScAddress>) {
        if let stellar_xdr::SorobanAuthorizedFunction::ContractFn(c) = &inv.function {
            out.push(c.contract_address.clone());
            collect_val_addresses(&c.args, out);
        }
        for s in inv.sub_invocations.iter() {
            walk(s, out);
        }
    }
    let mut out = Vec::new();
    for op in operations(env) {
        if let OperationBody::InvokeHostFunction(ihf) = &op.body {
            if let stellar_xdr::HostFunction::InvokeContract(c) = &ihf.host_function {
                out.push(c.contract_address.clone());
                collect_val_addresses(&c.args, &mut out);
            }
            for a in ihf.auth.iter() {
                walk(&a.root_invocation, &mut out);
            }
        }
    }
    out.retain(|a| matches!(a, ScAddress::Contract(_)));
    out.sort_by_key(|a| a.to_string());
    out.dedup();
    out
}

/// Contract addresses inside argument values (token references live there).
fn collect_val_addresses(vals: &[ScVal], out: &mut Vec<ScAddress>) {
    for v in vals {
        match v {
            ScVal::Address(a) => out.push(a.clone()),
            ScVal::Vec(Some(vec)) => collect_val_addresses(vec, out),
            ScVal::Map(Some(m)) => {
                for e in m.iter() {
                    collect_val_addresses(std::slice::from_ref(&e.key), out);
                    collect_val_addresses(std::slice::from_ref(&e.val), out);
                }
            }
            _ => {}
        }
    }
}

/// A successful transaction as Soroban RPC returns it.
pub struct LedgerTx {
    pub hash: String,
    pub env: TransactionEnvelope,
    /// Its contract events (`ContractEvent` XDR, base64), all operations together.
    pub events: Vec<String>,
}

/// Every transaction of one ledger from Soroban RPC: how many there were, and the successful ones.
pub fn ledger_transactions(ledger: u32) -> Result<(u64, Vec<LedgerTx>), String> {
    let mut params = json!({ "startLedger": ledger, "pagination": { "limit": 200 } });
    let (mut total, mut out) = (0u64, Vec::new());
    loop {
        let res = rpc_retry("getTransactions", params.clone())?;
        let txs = res["transactions"].as_array().cloned().unwrap_or_default();
        let mut done = txs.is_empty();
        for t in &txs {
            if t["ledger"].as_u64() != Some(u64::from(ledger)) {
                done = true;
                break;
            }
            total += 1;
            if t["status"] != "SUCCESS" {
                continue;
            }
            if let Ok(env) = TransactionEnvelope::from_xdr_base64(
                t["envelopeXdr"].as_str().unwrap_or_default(),
                Limits::none(),
            ) {
                let events = t["events"]["contractEventsXdr"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|op| op.as_array())
                    .flatten()
                    .filter_map(|e| e.as_str().map(str::to_owned))
                    .collect();
                out.push(LedgerTx {
                    hash: t["txHash"].as_str().unwrap_or_default().to_owned(),
                    env,
                    events,
                });
            }
        }
        if done || txs.len() < 200 {
            return Ok((total, out));
        }
        params = json!({ "pagination": { "cursor": res["cursor"], "limit": 200 } });
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// Pauses before each new try: public endpoints answer 429 under load, sometimes for minutes.
const RETRY_PAUSES: [u64; 7] = [2, 4, 8, 16, 32, 60, 60];

/// Runs `call` until it succeeds or every pause of `RETRY_PAUSES` is spent (about three minutes).
/// Errors that the same request would meet again are returned at once.
fn with_retries<T>(mut call: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut pauses = RETRY_PAUSES.iter();
    loop {
        match call() {
            Ok(r) => return Ok(r),
            Err(e)
                if e.contains("processing limit")
                    || e.contains("must be within the ledger range") =>
            {
                return Err(e)
            }
            Err(e) => match pauses.next() {
                Some(secs) => {
                    eprintln!("  retry in {secs}s: {e}");
                    std::thread::sleep(std::time::Duration::from_secs(*secs));
                }
                None => return Err(e),
            },
        }
    }
}

/// An RPC call retried with a growing pause.
pub fn rpc_retry(method: &str, params: serde_json::Value) -> Result<serde_json::Value, String> {
    with_retries(|| rpc(method, params.clone()))
}

/// A Horizon GET retried with a growing pause.
pub fn get_json_retry(url: &str) -> Result<serde_json::Value, String> {
    with_retries(|| get_json(url))
}

/// Simulates a read-only call with no arguments and returns its result value.
pub fn simulate_call(contract: &ScAddress, function: &str) -> Result<ScVal, String> {
    let res = simulate_raw(contract, function)?;
    let xdr = res["results"][0]["xdr"]
        .as_str()
        .ok_or("simulation returned no result")?;
    ScVal::from_xdr_base64(xdr, Limits::none()).map_err(|e| e.to_string())
}

/// Simulates a read-only call with no arguments and returns the whole answer of the RPC, which
/// also carries the transaction data it would give the call (footprint, entries to restore).
pub fn simulate_raw(contract: &ScAddress, function: &str) -> Result<serde_json::Value, String> {
    use stellar_xdr::{
        HostFunction, InvokeContractArgs, InvokeHostFunctionOp, Memo, MuxedAccount, Operation,
        Preconditions, PublicKey, ScSymbol, SequenceNumber, Transaction, TransactionExt,
        TransactionV1Envelope, VecM,
    };
    // Any existing account works as the source of a simulation; this is Circle's USDC issuer.
    let source: AccountId = "GA5ZSEJYB37JRC5AVCIA5MOP4RHTM335X2KGX3IHOJAPP5RE34K4KZVN"
        .parse()
        .map_err(|_| "bad source account")?;
    let PublicKey::PublicKeyTypeEd25519(key) = source.0;
    let op = Operation {
        source_account: None,
        body: OperationBody::InvokeHostFunction(InvokeHostFunctionOp {
            host_function: HostFunction::InvokeContract(InvokeContractArgs {
                contract_address: contract.clone(),
                function_name: ScSymbol(function.try_into().map_err(|_| "bad function name")?),
                args: VecM::default(),
            }),
            auth: VecM::default(),
        }),
    };
    let tx = Transaction {
        source_account: MuxedAccount::Ed25519(key),
        fee: 100,
        seq_num: SequenceNumber(1),
        cond: Preconditions::None,
        memo: Memo::None,
        operations: vec![op].try_into().map_err(|_| "operations")?,
        ext: TransactionExt::V0,
    };
    let env = TransactionEnvelope::Tx(TransactionV1Envelope {
        tx,
        signatures: VecM::default(),
    });
    let res = rpc_retry(
        "simulateTransaction",
        json!({ "transaction": env.to_xdr_base64(Limits::none()).unwrap() }),
    )?;
    if let Some(err) = res.get("error").and_then(|e| e.as_str()) {
        return Err(err.chars().take(200).collect());
    }
    Ok(res)
}

pub fn get_entries(keys: &[LedgerKey]) -> Result<Vec<(LedgerKey, LedgerEntryData)>, String> {
    let b64: Vec<String> = keys
        .iter()
        .map(|k| k.to_xdr_base64(Limits::none()).unwrap())
        .collect();
    let res = rpc_retry("getLedgerEntries", json!({ "keys": b64 }))?;
    let mut out = Vec::new();
    for e in res["entries"].as_array().cloned().unwrap_or_default() {
        let key = LedgerKey::from_xdr_base64(e["key"].as_str().unwrap_or_default(), Limits::none())
            .map_err(|e| e.to_string())?;
        let data =
            LedgerEntryData::from_xdr_base64(e["xdr"].as_str().unwrap_or_default(), Limits::none())
                .map_err(|e| e.to_string())?;
        out.push((key, data));
    }
    Ok(out)
}

pub fn instance_key(contract: &ScAddress) -> LedgerKey {
    LedgerKey::ContractData(LedgerKeyContractData {
        contract: contract.clone(),
        key: ScVal::LedgerKeyContractInstance,
        durability: ContractDataDurability::Persistent,
    })
}

fn metadata_of(storage: &Option<stellar_xdr::ScMap>) -> Option<TokenRecord> {
    let map = storage.as_ref()?;
    let meta = map
        .iter()
        .find(|e| matches!(&e.key, ScVal::Symbol(s) if text(s.0.as_slice()) == "METADATA"))?;
    let ScVal::Map(Some(m)) = &meta.val else {
        return None;
    };
    let get = |k: &str| {
        m.iter()
            .find(|e| matches!(&e.key, ScVal::Symbol(s) if text(s.0.as_slice()) == k))
            .map(|e| e.val.clone())
    };
    Some(TokenRecord {
        decimals: match get("decimal") {
            Some(ScVal::U32(d)) => Some(d),
            _ => None,
        },
        symbol: match get("symbol") {
            Some(ScVal::String(s)) => Some(text(s.0.as_slice())),
            _ => None,
        },
        name: match get("name") {
            Some(ScVal::String(s)) => Some(text(s.0.as_slice())),
            _ => None,
        },
    })
}

/// Parses "native" or "CODE:ISSUER" into an asset.
pub fn parse_asset(s: &str) -> Result<Asset, String> {
    if s == "native" {
        return Ok(Asset::Native);
    }
    let (code, issuer) = s.split_once(':').ok_or("asset is not CODE:ISSUER")?;
    let issuer: AccountId = issuer.parse().map_err(|_| "bad issuer")?;
    if code.len() <= 4 {
        let mut c = [0u8; 4];
        c[..code.len()].copy_from_slice(code.as_bytes());
        Ok(Asset::CreditAlphanum4(AlphaNum4 {
            asset_code: AssetCode4(c),
            issuer,
        }))
    } else {
        let mut c = [0u8; 12];
        c[..code.len()].copy_from_slice(code.as_bytes());
        Ok(Asset::CreditAlphanum12(AlphaNum12 {
            asset_code: AssetCode12(c),
            issuer,
        }))
    }
}

/// Resolves contracts to records (and token metadata read from their instance storage).
pub fn resolve(
    contracts: &[ScAddress],
    network_id: &[u8; 32],
) -> Result<Vec<(String, ContractRecord, Option<TokenRecord>)>, String> {
    let mut out = Vec::new();
    for chunk in contracts.chunks(50) {
        let keys: Vec<LedgerKey> = chunk.iter().map(instance_key).collect();
        let entries = get_entries(&keys)?;
        for c in chunk {
            let id = c.to_string();
            let found = entries.iter().find(|(k, _)| *k == instance_key(c));
            let Some((_, LedgerEntryData::ContractData(d))) = found else {
                out.push((id, ContractRecord::Missing, None));
                continue;
            };
            let ScVal::ContractInstance(inst) = &d.val else {
                out.push((id, ContractRecord::Missing, None));
                continue;
            };
            let meta = metadata_of(&inst.storage);
            let record = match &inst.executable {
                ContractExecutable::Wasm(h) => ContractRecord::Wasm {
                    wasm_hash: hex::encode(h.0),
                },
                ContractExecutable::StellarAsset => {
                    let name = meta
                        .as_ref()
                        .and_then(|m| m.name.clone())
                        .unwrap_or_default();
                    let ok = parse_asset(&name)
                        .map(|a| asset_contract_id(network_id, &a) == id)
                        .unwrap_or(false);
                    if !ok {
                        return Err(format!(
                            "{id}: SAC metadata name \"{name}\" does not hash to the contract ID"
                        ));
                    }
                    ContractRecord::StellarAsset { asset: name }
                }
                ContractExecutable::ExternalRef(r) => {
                    let tag = text(r.tag.0.as_slice());
                    let key = LedgerKey::ContractData(LedgerKeyContractData {
                        contract: r.executable_owner.clone(),
                        key: ScVal::ExecutableTag(r.tag.clone()),
                        durability: ContractDataDurability::Persistent,
                    });
                    let wasm_hash = get_entries(&[key])?.into_iter().find_map(|(_, d)| match d {
                        LedgerEntryData::ContractData(cd) => match cd.val {
                            ScVal::Bytes(b) if b.len() == 32 => Some(hex::encode(b.as_slice())),
                            _ => None,
                        },
                        _ => None,
                    });
                    ContractRecord::ExternalRef {
                        owner: r.executable_owner.to_string(),
                        tag,
                        wasm_hash,
                    }
                }
            };
            let token = match record {
                ContractRecord::StellarAsset { .. } => None,
                _ => meta,
            };
            out.push((id, record, token));
        }
    }
    Ok(out)
}

/// Downloads a Wasm and returns its contractspecv0 section bytes.
pub fn spec_section(wasm_hash: &str) -> Result<Vec<u8>, String> {
    let mut h = [0u8; 32];
    hex::decode_to_slice(wasm_hash, &mut h).map_err(|e| e.to_string())?;
    let key = LedgerKey::ContractCode(LedgerKeyContractCode { hash: Hash(h) });
    let entries = get_entries(&[key])?;
    let Some((_, LedgerEntryData::ContractCode(code))) = entries.into_iter().next() else {
        return Err(format!("code {wasm_hash} not found"));
    };
    let wasm = code.code.as_slice();
    Ok(custom_section(wasm, "contractspecv0")?
        .ok_or("no contractspecv0 section")?
        .to_vec())
}
