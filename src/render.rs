//! Rendering (§3, §4.4, §5, §6): what a wallet following the draft shows for an invocation.
use crate::descriptor::{
    step_type, validate_function, Document, Field, Format, FunctionDescriptor, Step, StepKind,
    Token,
};
use crate::spec::{text, Spec};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use stellar_xdr::{
    Asset, ContractIdPreimage, Hash, HashIdPreimage, HashIdPreimageContractId, InvokeContractArgs,
    Limits, ScAddress, ScSpecTypeDef, ScVal, SorobanAuthorizationEntry, SorobanAuthorizedFunction,
    SorobanAuthorizedInvocation, SorobanCredentials, WriteXdr,
};

/// How the wallet resolved a contract (§4.1, §5.3).
#[derive(Clone, Debug)]
pub enum Resolution {
    Wasm {
        hash: String,
        spec: Result<Spec, String>,
    },
    /// A Stellar Asset Contract read from a trusted source, with the asset if known.
    StellarAsset { asset: Option<Asset> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TokenMeta {
    pub decimals: Option<u32>,
    pub symbol: Option<String>,
    /// "curated" (a list the wallet trusts) or "contract" (read from the token itself).
    pub source: String,
    /// Decimals of the same token from a second source the wallet also read. §3.1: when the
    /// two disagree, no scaled amount is shown and the argument check fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_source_decimals: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Context {
    pub network_id: [u8; 32],
    pub contracts: BTreeMap<String, Resolution>,
    pub tokens: BTreeMap<String, TokenMeta>,
    pub documents: Vec<Document>,
}

pub fn network_id(passphrase: &str) -> [u8; 32] {
    Sha256::digest(passphrase.as_bytes()).into()
}

pub const MAINNET: &str = "Public Global Stellar Network ; September 2015";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Line {
    pub label: String,
    pub value: String,
}

/// One rendered invocation or authorization node.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Display {
    pub described: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    pub contract: String,
    /// For a described Stellar Asset Contract call: the asset's code and issuer (§5.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    pub function: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Line>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub omitted: usize,
    pub raw: Vec<Line>,
    /// Why the call is not described (§6 marker), when it is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_described: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

pub fn addr(a: &ScAddress) -> String {
    a.to_string()
}

/// Raw rendering (§3.0).
pub fn raw_value(v: &ScVal) -> String {
    match v {
        ScVal::Address(a) => addr(a),
        ScVal::U32(n) => n.to_string(),
        ScVal::I32(n) => n.to_string(),
        ScVal::U64(n) => n.to_string(),
        ScVal::I64(n) => n.to_string(),
        ScVal::U128(p) => p.to_string(),
        ScVal::I128(p) => p.to_string(),
        ScVal::Timepoint(t) => t.0.to_string(),
        ScVal::Duration(d) => d.0.to_string(),
        ScVal::Bool(b) => b.to_string(),
        ScVal::Symbol(s) => text(s.0.as_slice()),
        other => serde_json::to_string(other).unwrap_or_else(|_| "?".into()),
    }
}

/// The integer value of a formatted argument, as sign and magnitude.
fn int_of(v: &ScVal) -> Option<(bool, u128)> {
    let signed = |x: i128| (x < 0, x.unsigned_abs());
    Some(match v {
        ScVal::U32(n) => (false, u128::from(*n)),
        ScVal::I32(n) => signed(i128::from(*n)),
        ScVal::U64(n) => (false, u128::from(*n)),
        ScVal::I64(n) => signed(i128::from(*n)),
        ScVal::U128(p) => (false, (u128::from(p.hi) << 64) | u128::from(p.lo)),
        ScVal::I128(p) => signed(((i128::from(p.hi)) << 64) | i128::from(p.lo)),
        ScVal::Timepoint(t) => (false, u128::from(t.0)),
        ScVal::Duration(d) => (false, u128::from(d.0)),
        _ => return None,
    })
}

/// `mag / 10^decimals` in base 10, exact, trailing fractional zeros dropped.
pub fn scaled(neg: bool, mag: u128, decimals: u32) -> String {
    let digits = mag.to_string();
    let d = decimals as usize;
    let (int, frac) = if d == 0 {
        (digits, String::new())
    } else if digits.len() > d {
        (
            digits[..digits.len() - d].to_string(),
            digits[digits.len() - d..].to_string(),
        )
    } else {
        (
            "0".to_string(),
            format!("{}{}", "0".repeat(d - digits.len()), digits),
        )
    };
    let frac = frac.trim_end_matches('0');
    let body = if frac.is_empty() {
        int
    } else {
        format!("{int}.{frac}")
    };
    if neg && mag != 0 {
        format!("-{body}")
    } else {
        body
    }
}

/// RFC 3339 in UTC, or None past 9999-12-31T23:59:59Z (§3.2).
pub fn rfc3339(secs: u64) -> Option<String> {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm).
    let z = days as i128 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i128::from(m <= 2);
    if y > 9999 {
        return None;
    }
    Some(format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    ))
}

/// §3.3: days, hours, minutes and seconds, every zero unit left out.
pub fn duration(secs: u128) -> String {
    let (d, h, m, s) = (
        secs / 86_400,
        (secs % 86_400) / 3600,
        (secs % 3600) / 60,
        secs % 60,
    );
    let parts: Vec<String> = [(d, "d"), (h, "h"), (m, "m"), (s, "s")]
        .iter()
        .filter(|(v, _)| *v > 0)
        .map(|(v, u)| format!("{v}{u}"))
        .collect();
    if parts.is_empty() {
        "0s".into()
    } else {
        parts.join(" ")
    }
}

/// §3.1: a symbol is displayed only when it is non-empty printable ASCII (`None` otherwise,
/// which is a check failure). Past 32 bytes it is cut, with an ellipsis.
pub fn shown_symbol(s: &str) -> Option<String> {
    if s.is_empty() || !s.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return None;
    }
    if s.len() <= 32 {
        Some(s.to_owned())
    } else {
        Some(format!("{}…", &s[..32]))
    }
}

/// The contract ID a Stellar asset hashes to on a network (§5.3).
pub fn asset_contract_id(network_id: &[u8; 32], asset: &Asset) -> String {
    let preimage = HashIdPreimage::ContractId(HashIdPreimageContractId {
        network_id: Hash(*network_id),
        contract_id_preimage: ContractIdPreimage::Asset(asset.clone()),
    });
    let id: [u8; 32] = Sha256::digest(preimage.to_xdr(Limits::none()).unwrap()).into();
    ScAddress::Contract(stellar_xdr::ContractId(Hash(id))).to_string()
}

fn asset_code(asset: &Asset) -> String {
    match asset {
        Asset::Native => "XLM".into(),
        Asset::CreditAlphanum4(a) => a.asset_code.to_string(),
        Asset::CreditAlphanum12(a) => a.asset_code.to_string(),
    }
}

/// The issuer of an asset, which §5.3 wants displayed wherever the code is. The native asset
/// has none.
fn asset_issuer(asset: &Asset) -> Option<String> {
    match asset {
        Asset::Native => None,
        Asset::CreditAlphanum4(a) => Some(a.issuer.to_string()),
        Asset::CreditAlphanum12(a) => Some(a.issuer.to_string()),
    }
}

/// Code and issuer of an asset, as §5.3 wants them viewable.
fn asset_label(asset: &Asset) -> String {
    match asset {
        Asset::Native => "XLM (native asset)".into(),
        Asset::CreditAlphanum4(a) => format!("{} (issuer {})", a.asset_code, a.issuer),
        Asset::CreditAlphanum12(a) => format!("{} (issuer {})", a.asset_code, a.issuer),
    }
}

/// Built-in descriptors for Stellar Asset Contracts (§5.3), with their positional inputs.
pub fn sac_builtin(function: &str) -> Option<(FunctionDescriptor, Vec<(String, ScSpecTypeDef)>)> {
    use ScSpecTypeDef as T;
    let (inputs, json) = match function {
        "transfer" => (
            vec![
                ("from", T::Address),
                ("to", T::MuxedAddress),
                ("amount", T::I128),
            ],
            r#"{"intent":"Send tokens","auth":["from"],"fields":[{"path":["amount"],"label":"Amount","format":"amount","token":{"self":true}},{"path":["to"],"label":"Recipient"},{"path":["from"],"label":"From"}]}"#,
        ),
        "approve" => (
            vec![
                ("from", T::Address),
                ("spender", T::Address),
                ("amount", T::I128),
                ("live_until_ledger", T::U32),
            ],
            r#"{"intent":"Approve token spending","auth":["from"],"fields":[{"path":["spender"],"label":"Spender"},{"path":["amount"],"label":"Allowance","format":"amount","token":{"self":true}},{"path":["live_until_ledger"],"label":"Expires (ledger)"},{"path":["from"],"label":"Owner"}]}"#,
        ),
        "burn" => (
            vec![("from", T::Address), ("amount", T::I128)],
            r#"{"intent":"Burn tokens","auth":["from"],"fields":[{"path":["amount"],"label":"Amount","format":"amount","token":{"self":true}},{"path":["from"],"label":"From"}]}"#,
        ),
        "trust" => (
            vec![("addr", T::Address)],
            r#"{"intent":"Add trustline","auth":["addr"],"fields":[{"path":["addr"],"label":"Account"}]}"#,
        ),
        _ => return None,
    };
    let inputs: Vec<(String, ScSpecTypeDef)> = inputs
        .into_iter()
        .map(|(n, t)| (n.to_string(), t))
        .collect();
    let fd = validate_function(
        function,
        &serde_json::from_str(json).unwrap(),
        None,
        &inputs,
    )
    .expect("built-in descriptor is valid");
    Some((fd, inputs))
}

enum Walk<'a> {
    Found(&'a ScVal),
    /// Stepped past the end of a vector: the field is omitted (§4.4).
    Beyond,
}

/// The value of an `option` member that a struct leaves out (§4.4, CAP-86).
static VOID: ScVal = ScVal::Void;

/// Follows a path through the argument values (§4.4, second and third rules).
fn follow<'a>(
    spec: Option<&Spec>,
    inputs: &[(String, ScSpecTypeDef)],
    args: &'a [ScVal],
    path: &[Step],
) -> Result<Walk<'a>, String> {
    let Some(Step::Name(first)) = path.first() else {
        return Err("bad path".into());
    };
    let pos = inputs
        .iter()
        .position(|(n, _)| n == first)
        .ok_or("no such input")?;
    let mut t = inputs[pos].1.clone();
    let mut v = &args[pos];
    for step in &path[1..] {
        let (next, how) = step_type(spec, &t, step)?;
        v = match how {
            StepKind::VecElement(i) => {
                let ScVal::Vec(Some(vec)) = v else {
                    return Err(format!("expected SCV_VEC, found {}", kind(v)));
                };
                let len = vec.len() as i64;
                let idx = if i < 0 { len + i } else { i };
                if idx >= len || idx < 0 {
                    // §4.4: an index outside the vector, past its end or, for a negative
                    // value, before its start.
                    return Ok(Walk::Beyond);
                }
                &vec[idx as usize]
            }
            StepKind::Positional { arity, position } => {
                let ScVal::Vec(Some(vec)) = v else {
                    return Err(format!("expected SCV_VEC, found {}", kind(v)));
                };
                if vec.len() != arity {
                    return Err(format!("a tuple of {arity} holds {} elements", vec.len()));
                }
                &vec[position]
            }
            StepKind::Member { name, optional } => {
                let ScVal::Map(Some(map)) = v else {
                    return Err(format!("expected SCV_MAP, found {}", kind(v)));
                };
                let entry = map
                    .iter()
                    .find(|e| matches!(&e.key, ScVal::Symbol(s) if text(s.0.as_slice()) == name));
                match entry {
                    Some(e) => &e.val,
                    None if optional => &VOID,
                    None => return Err(format!("no map entry \"{name}\"")),
                }
            }
        };
        t = next;
    }
    Ok(Walk::Found(v))
}

fn kind(v: &ScVal) -> &'static str {
    match v {
        ScVal::Vec(_) => "SCV_VEC",
        ScVal::Map(_) => "SCV_MAP",
        ScVal::Address(_) => "SCV_ADDRESS",
        ScVal::I128(_) => "SCV_I128",
        ScVal::U128(_) => "SCV_U128",
        ScVal::U64(_) => "SCV_U64",
        ScVal::I64(_) => "SCV_I64",
        ScVal::U32(_) => "SCV_U32",
        ScVal::I32(_) => "SCV_I32",
        ScVal::Bool(_) => "SCV_BOOL",
        ScVal::Timepoint(_) => "SCV_TIMEPOINT",
        ScVal::Duration(_) => "SCV_DURATION",
        ScVal::Void => "SCV_VOID",
        _ => "another SCVal",
    }
}

/// The table of §4.4: whether a value has the form its spec type requires. `None` for a spec
/// type the table does not list, which is not checked.
fn end_ok(t: &ScSpecTypeDef, v: &ScVal) -> Option<bool> {
    use ScSpecTypeDef as T;
    Some(match t {
        T::U32 => matches!(v, ScVal::U32(_)),
        T::I32 => matches!(v, ScVal::I32(_)),
        T::U64 => matches!(v, ScVal::U64(_)),
        T::I64 => matches!(v, ScVal::I64(_)),
        T::U128 => matches!(v, ScVal::U128(_)),
        T::I128 => matches!(v, ScVal::I128(_)),
        T::Timepoint => matches!(v, ScVal::Timepoint(_)),
        T::Duration => matches!(v, ScVal::Duration(_)),
        T::Bool => matches!(v, ScVal::Bool(_)),
        T::Address => matches!(
            v,
            ScVal::Address(ScAddress::Account(_) | ScAddress::Contract(_))
        ),
        T::MuxedAddress => matches!(
            v,
            ScVal::Address(
                ScAddress::Account(_)
                    | ScAddress::Contract(_)
                    | ScAddress::MuxedAccount(_)
                    | ScAddress::MuxedContract(_)
            )
        ),
        _ => return None,
    })
}

/// What §4.4 found in the arguments: per field, the value it shows (None when omitted), and the
/// address at the `auth` path when the descriptor has one.
struct Checked<'a> {
    values: Vec<Option<&'a ScVal>>,
    auth_address: Option<String>,
}

/// §4.4, rules 1 to 4.
fn argument_check<'a>(
    fd: &FunctionDescriptor,
    spec: Option<&Spec>,
    inputs: &[(String, ScSpecTypeDef)],
    args: &'a [ScVal],
) -> Result<Checked<'a>, String> {
    if args.len() != inputs.len() {
        return Err(format!(
            "{} arguments for {} inputs",
            args.len(),
            inputs.len()
        ));
    }
    let mut values = Vec::new();
    for f in &fd.fields {
        let v = match follow(spec, inputs, args, &f.path)? {
            Walk::Beyond => {
                values.push(None);
                continue;
            }
            Walk::Found(v) => v,
        };
        if end_ok(&f.end_type, v) == Some(false) {
            return Err(format!(
                "field \"{}\" holds {}, not the form its spec type requires",
                f.label,
                kind(v)
            ));
        }
        if let Format::Amount(Token::Path(p)) = &f.format {
            match follow(spec, inputs, args, p)? {
                Walk::Found(ScVal::Address(ScAddress::Contract(_))) => {}
                Walk::Found(other) => {
                    return Err(format!(
                        "token path of \"{}\" ends at {}, not a contract address",
                        f.label,
                        kind(other)
                    ))
                }
                Walk::Beyond => {
                    return Err(format!(
                        "token path of \"{}\" steps past the end of a vector",
                        f.label
                    ))
                }
            }
        }
        values.push(Some(v));
    }
    let auth_address = match &fd.auth {
        None => None,
        Some(path) => match follow(spec, inputs, args, path)? {
            Walk::Found(ScVal::Address(a @ (ScAddress::Account(_) | ScAddress::Contract(_)))) => {
                Some(addr(a))
            }
            Walk::Found(other) => {
                return Err(format!(
                    "the auth path ends at {}, not an account or contract address",
                    kind(other)
                ))
            }
            Walk::Beyond => return Err("the auth path steps past the end of a vector".into()),
        },
    };
    Ok(Checked {
        values,
        auth_address,
    })
}

/// Decimals and symbol of a token, as far as the wallet could resolve them, and the issuer
/// when the token is the Stellar Asset Contract of an issued asset.
struct Meta {
    decimals: Option<u32>,
    symbol: Option<String>,
    issuer: Option<String>,
    unverified: bool,
}

/// What applies to a call: its descriptor, its inputs, the spec behind them (none for a
/// Stellar Asset Contract) and, for such a contract, the asset to show.
struct Applies<'a> {
    fd: FunctionDescriptor,
    inputs: Vec<(String, ScSpecTypeDef)>,
    spec: Option<&'a Spec>,
    asset: Option<String>,
}

/// Where a call is rendered from.
#[derive(Clone, Copy)]
pub enum Role<'a> {
    /// The host function invocation (§5.1).
    Invocation,
    /// A node of an authorization entry (§5.2) whose authorizer is this address.
    AuthNode { authorizer: &'a str },
}

impl Context {
    /// §3.1 and §5.3. `Err` is one of the two metadata conditions that fail the argument check.
    fn token_meta(&self, token: &str) -> Result<Meta, String> {
        if let Some(Resolution::StellarAsset { asset: Some(a) }) = self.contracts.get(token) {
            if asset_contract_id(&self.network_id, a) == token {
                return Ok(Meta {
                    decimals: Some(7),
                    symbol: Some(asset_code(a)),
                    issuer: asset_issuer(a),
                    unverified: false,
                });
            }
        }
        let Some(m) = self.tokens.get(token) else {
            return Ok(Meta {
                decimals: None,
                symbol: None,
                issuer: None,
                unverified: false,
            });
        };
        if let (Some(first), Some(second)) = (m.decimals, m.second_source_decimals) {
            if first != second {
                return Err(format!(
                    "two sources give {first} and {second} decimals for {token}"
                ));
            }
        }
        let symbol = match m.symbol.as_deref() {
            None => None,
            Some(s) => Some(shown_symbol(s).ok_or(format!(
                "the symbol of {token} is empty or not printable ASCII"
            ))?),
        };
        Ok(Meta {
            decimals: m.decimals.filter(|d| *d <= 38),
            symbol,
            issuer: None,
            unverified: m.source == "contract",
        })
    }

    /// Formats one field. `Err` is a check failure defined in §3: metadata that cannot be
    /// shown, a timestamp with no RFC 3339 form, an `enum` value with no entry.
    fn format_field(
        &self,
        f: &Field,
        v: &ScVal,
        token_id: Option<String>,
        notes: &mut Vec<String>,
    ) -> Result<String, String> {
        Ok(match &f.format {
            Format::Raw => raw_value(v),
            Format::Amount(_) => {
                let token_id = token_id.expect("an amount field has a token");
                let (neg, mag) = int_of(v).expect("checked in §4.4");
                let meta = self.token_meta(&token_id)?;
                let Some(decimals) = meta.decimals else {
                    notes.push(format!("{}: decimals of {token_id} unresolved", f.label));
                    return Ok(format!("{}{} (raw units)", if neg { "-" } else { "" }, mag));
                };
                let unit = meta.symbol.unwrap_or_else(|| token_id.clone());
                let mut s = format!("{} {unit}", scaled(neg, mag, decimals));
                // §5.3: the code of an issued asset never stands without its issuer.
                if let Some(issuer) = meta.issuer {
                    s.push_str(&format!(" ({issuer})"));
                }
                if meta.unverified {
                    s.push_str(" (unverified)");
                }
                s
            }
            Format::Timestamp => {
                let (_, secs) = int_of(v).expect("checked in §4.4");
                u64::try_from(secs).ok().and_then(rfc3339).ok_or(format!(
                    "\"{}\": {secs} has no RFC 3339 form (past 9999-12-31T23:59:59Z)",
                    f.label
                ))?
            }
            Format::Duration => duration(int_of(v).expect("checked in §4.4").1),
            Format::Percent(d) => {
                let (neg, mag) = int_of(v).expect("checked in §4.4");
                // value / 10^d * 100 = value / 10^(d-2)
                if *d >= 2 {
                    format!("{}%", scaled(neg, mag, d - 2))
                } else {
                    format!("{}%", scaled(neg, mag * 10u128.pow(2 - d), 0))
                }
            }
            Format::Bool(t, fl) => match v {
                ScVal::Bool(true) => t.clone(),
                _ => fl.clone(),
            },
            Format::Enum(values) => {
                let (neg, mag) = int_of(v).expect("checked in §4.4");
                let n = if neg { -(mag as i128) } else { mag as i128 };
                values
                    .get(&n.to_string())
                    .cloned()
                    .ok_or(format!("\"{}\": the value {n} has no entry", f.label))?
            }
        })
    }

    /// Picks the descriptor and inputs that apply to a call, or says why none does.
    fn descriptor_for(&self, contract: &str, function: &str) -> Result<Applies<'_>, String> {
        match self.contracts.get(contract) {
            None => Err("contract not resolved".into()),
            Some(Resolution::StellarAsset { asset }) => {
                let asset = asset
                    .as_ref()
                    .filter(|a| asset_contract_id(&self.network_id, a) == contract)
                    .ok_or("no asset the wallet holds hashes to this contract ID")?;
                let (fd, inputs) = sac_builtin(function).ok_or(format!(
                    "Stellar Asset Contract function \"{function}\" has no built-in rendering"
                ))?;
                Ok(Applies {
                    fd,
                    inputs,
                    spec: None,
                    asset: Some(asset_label(asset)),
                })
            }
            Some(Resolution::Wasm { hash, spec }) => {
                let spec = spec.as_ref().map_err(|e| format!("spec unreadable: {e}"))?;
                let doc = self
                    .documents
                    .iter()
                    .find(|d| d.wasm_hashes.contains(hash))
                    .ok_or("no descriptor for this Wasm")?;
                let fd = doc
                    .functions
                    .get(function)
                    .ok_or(format!("no descriptor for function \"{function}\""))?;
                let f = spec.functions_named(function);
                let inputs = f.first().map(|f| Spec::inputs(f)).unwrap_or_default();
                let fd = validate_function(function, fd, Some(spec), &inputs)
                    .map_err(|e| format!("descriptor invalid: {e}"))?;
                Ok(Applies {
                    fd,
                    inputs,
                    spec: Some(spec),
                    asset: None,
                })
            }
        }
    }

    fn spec_names(&self, contract: &str, function: &str) -> Option<Vec<String>> {
        match self.contracts.get(contract) {
            Some(Resolution::Wasm { spec: Ok(spec), .. }) => spec
                .functions_named(function)
                .first()
                .map(|f| Spec::inputs(f).into_iter().map(|(n, _)| n).collect()),
            _ => None,
        }
    }

    fn raw_lines(&self, args: &[ScVal], names: Option<Vec<String>>) -> Vec<Line> {
        args.iter()
            .enumerate()
            .map(|(i, v)| Line {
                label: names
                    .as_ref()
                    .and_then(|n| n.get(i).cloned())
                    .unwrap_or_else(|| format!("arg {i}")),
                value: raw_value(v),
            })
            .collect()
    }

    /// The raw view of a call (§6). Spec names label the arguments of the host function
    /// invocation only, never those of an authorization node.
    fn raw_call(&self, call: &InvokeContractArgs, auth_node: bool, why: String) -> Display {
        let contract = addr(&call.contract_address);
        let function = text(call.function_name.0.as_slice());
        let names = if auth_node {
            None
        } else {
            self.spec_names(&contract, &function)
        };
        Display {
            described: false,
            intent: None,
            raw: self.raw_lines(&call.args, names),
            contract,
            asset: None,
            function,
            fields: vec![],
            omitted: 0,
            not_described: Some(why),
            notes: vec![],
        }
    }

    /// Renders one call under §5.1 or, for an authorization node, §5.2.
    pub fn render_call(&self, call: &InvokeContractArgs, role: Role) -> Display {
        let auth_node = matches!(role, Role::AuthNode { .. });
        match self.described(call, role) {
            Ok(d) => d,
            Err(why) => self.raw_call(call, auth_node, why),
        }
    }

    fn described(&self, call: &InvokeContractArgs, role: Role) -> Result<Display, String> {
        let contract = addr(&call.contract_address);
        let function = text(call.function_name.0.as_slice());
        let args: Vec<ScVal> = call.args.to_vec();
        let Applies {
            fd,
            inputs,
            spec,
            asset,
        } = self.descriptor_for(&contract, &function)?;
        if let Role::AuthNode { .. } = role {
            if fd.auth.is_none() {
                return Err("the descriptor sets no auth path".into());
            }
        }
        let checked = argument_check(&fd, spec, &inputs, &args)
            .map_err(|why| format!("argument check failed: {why}"))?;
        if let Role::AuthNode { authorizer } = role {
            if checked.auth_address.as_deref() != Some(authorizer) {
                return Err(format!(
                    "the address at the auth path ({}) is not the entry's authorizer",
                    checked.auth_address.as_deref().unwrap_or("none")
                ));
            }
        }
        let mut notes = Vec::new();
        let mut fields = Vec::new();
        for (f, v) in fd.fields.iter().zip(&checked.values) {
            let Some(v) = v else { continue };
            let token_id = match &f.format {
                Format::Amount(Token::SelfToken) => Some(contract.clone()),
                Format::Amount(Token::Path(p)) => match follow(spec, &inputs, &args, p) {
                    Ok(Walk::Found(ScVal::Address(a))) => Some(addr(a)),
                    _ => unreachable!("checked in §4.4"),
                },
                _ => None,
            };
            let value = self
                .format_field(f, v, token_id, &mut notes)
                .map_err(|why| format!("argument check failed: {why}"))?;
            fields.push(Line {
                label: f.label.clone(),
                value,
            });
        }
        // §5.1's omission count, as read here: a parameter is listed when some field's path
        // starts at it (a token path alone does not list it), and each field omitted under
        // §4.4 counts too.
        let listed_inputs: std::collections::BTreeSet<&str> = fd
            .fields
            .iter()
            .filter_map(|f| match f.path.first() {
                Some(Step::Name(n)) => Some(n.as_str()),
                _ => None,
            })
            .collect();
        let unlisted = inputs
            .iter()
            .filter(|(n, _)| !listed_inputs.contains(n.as_str()))
            .count();
        let names = match role {
            // A described node carries exactly the function's arguments (§2), so their names
            // are the spec's; a Stellar Asset Contract has the display names of §5.3.
            Role::AuthNode { .. } => Some(inputs.iter().map(|(n, _)| n.clone()).collect()),
            Role::Invocation => self
                .spec_names(&contract, &function)
                .or_else(|| Some(inputs.iter().map(|(n, _)| n.clone()).collect())),
        };
        Ok(Display {
            described: true,
            intent: Some(fd.intent),
            raw: self.raw_lines(&args, names),
            contract,
            asset,
            function,
            omitted: unlisted + (checked.values.len() - fields.len()),
            fields,
            not_described: None,
            notes,
        })
    }
}

/// How an authorization entry's credentials are shown (§5.2).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Credentials {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_expiration_ledger: Option<u32>,
    /// What the wallet adds about these credentials (for the legacy type: the signature does
    /// not cover the address).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Node {
    pub display: Display,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_invocations: Vec<Node>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AuthDisplay {
    pub credentials: Credentials,
    /// The entry may be left out under §5.2's omission rule.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub omittable: bool,
    pub tree: Node,
}

/// How the wallet comes to see an authorization entry (§5.2).
#[derive(Clone, Copy)]
pub enum Seen<'a> {
    /// Inside a transaction: the operation's call, whether the operation sets a source account
    /// of its own, and the account that authorizes `SOROBAN_CREDENTIALS_SOURCE_ACCOUNT` entries.
    InTransaction {
        op_call: &'a InvokeContractArgs,
        op_has_source: bool,
        source: &'a str,
    },
    /// Alone, as the preimage handed to SEP-43 `signAuthEntry`.
    Alone,
}

const LEGACY_NOTE: &str = "the signature does not cover this address";

impl Context {
    /// A tree in which no node is described, all for the same reason.
    fn raw_tree(&self, inv: &SorobanAuthorizedInvocation, why: &str) -> Node {
        self.node(inv, &mut |ctx, call| {
            ctx.raw_call(call, true, why.to_owned())
        })
    }

    fn node(
        &self,
        inv: &SorobanAuthorizedInvocation,
        call_display: &mut dyn FnMut(&Context, &InvokeContractArgs) -> Display,
    ) -> Node {
        let display = match &inv.function {
            SorobanAuthorizedFunction::ContractFn(call) => call_display(self, call),
            other => Display {
                described: false,
                intent: None,
                contract: String::new(),
                asset: None,
                function: "create contract".into(),
                fields: vec![],
                omitted: 0,
                raw: vec![Line {
                    label: "arg 0".into(),
                    value: serde_json::to_string(other).unwrap_or_default(),
                }],
                not_described: Some("contract creation".into()),
                notes: vec![],
            },
        };
        let mut sub_invocations = Vec::new();
        for s in inv.sub_invocations.iter() {
            sub_invocations.push(self.node(s, call_display));
        }
        Node {
            display,
            sub_invocations,
        }
    }

    /// §5.2 for one entry.
    pub fn render_auth(&self, entry: &SorobanAuthorizationEntry, seen: Seen) -> AuthDisplay {
        let address_credentials =
            |kind: &str, a: &ScAddress, expiration: u32, note: Option<&str>| Credentials {
                kind: kind.into(),
                address: Some(addr(a)),
                signature_expiration_ledger: Some(expiration),
                note: note.map(str::to_owned),
            };
        // The entry's authorizer, or why the entry has none here. `legacy` marks the entries
        // whose nodes are described only when the root node is.
        let (credentials, authorizer, legacy): (Credentials, Result<String, &str>, bool) = match (
            &entry.credentials,
            seen,
        ) {
            (SorobanCredentials::SourceAccount, Seen::InTransaction { source, .. }) => (
                Credentials {
                    kind: "source_account".into(),
                    address: Some(source.to_owned()),
                    signature_expiration_ledger: None,
                    note: None,
                },
                Ok(source.to_owned()),
                false,
            ),
            (SorobanCredentials::SourceAccount, Seen::Alone) => (
                Credentials {
                    kind: "source_account".into(),
                    address: None,
                    signature_expiration_ledger: None,
                    note: None,
                },
                Err("source-account credentials outside a transaction name no account"),
                false,
            ),
            (SorobanCredentials::Address(c), Seen::InTransaction { .. }) => (
                address_credentials(
                    "address (legacy)",
                    &c.address,
                    c.signature_expiration_ledger,
                    Some(LEGACY_NOTE),
                ),
                Ok(addr(&c.address)),
                true,
            ),
            (SorobanCredentials::Address(c), Seen::Alone) => (
                address_credentials(
                    "address (legacy)",
                    &c.address,
                    c.signature_expiration_ledger,
                    Some(LEGACY_NOTE),
                ),
                Err(
                    "legacy preimage (ENVELOPE_TYPE_SOROBAN_AUTHORIZATION): it contains no address",
                ),
                false,
            ),
            (SorobanCredentials::AddressV2(c), _) => (
                address_credentials(
                    "address_v2",
                    &c.address,
                    c.signature_expiration_ledger,
                    None,
                ),
                Ok(addr(&c.address)),
                false,
            ),
            (SorobanCredentials::AddressWithDelegates(c), _) => (
                address_credentials(
                    "address_with_delegates",
                    &c.address_credentials.address,
                    c.address_credentials.signature_expiration_ledger,
                    None,
                ),
                Ok(addr(&c.address_credentials.address)),
                false,
            ),
        };
        let omittable = match seen {
            Seen::InTransaction {
                op_call,
                op_has_source,
                ..
            } => {
                matches!(entry.credentials, SorobanCredentials::SourceAccount)
                    && !op_has_source
                    && entry.root_invocation.sub_invocations.is_empty()
                    && matches!(&entry.root_invocation.function, SorobanAuthorizedFunction::ContractFn(a) if a == op_call)
            }
            Seen::Alone => false,
        };
        let tree = match authorizer {
            Err(why) => self.raw_tree(&entry.root_invocation, why),
            Ok(authorizer) => {
                let tree = self.node(&entry.root_invocation, &mut |ctx, call| {
                    ctx.render_call(
                        call,
                        Role::AuthNode {
                            authorizer: &authorizer,
                        },
                    )
                });
                if legacy && !tree.display.described {
                    self.raw_tree(
                        &entry.root_invocation,
                        "legacy credentials and the entry's root node is not described",
                    )
                } else {
                    tree
                }
            }
        };
        AuthDisplay {
            credentials,
            omittable,
            tree,
        }
    }
}
