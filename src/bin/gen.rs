//! gen: writes the case inputs (cases/*.json without their expected outcome), the crafted
//! specs (specs/) and the descriptors for crafted contracts (descriptors/crafted/). Same bytes
//! every time. Then `check --write` fills in what a wallet following the draft shows.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use soroban_clear_sign_cases::case::Case;
use soroban_clear_sign_cases::chain::{operations, parse_asset, ContractRecord};
use soroban_clear_sign_cases::render::{asset_contract_id, network_id, TokenMeta, MAINNET};
use std::collections::BTreeMap;
use std::fs;
use stellar_xdr::{
    AccountId, ContractId, Hash, Int128Parts, InvokeContractArgs, Limits, OperationBody, PublicKey,
    ReadXdr, ScAddress, ScMap, ScMapEntry, ScSpecEntry, ScSpecFunctionInputV0, ScSpecFunctionV0,
    ScSpecTypeDef, ScSpecTypeOption, ScSpecTypeUdt, ScSpecUdtStructFieldV0, ScSpecUdtStructV0,
    ScSymbol, ScVal, ScVec, SorobanAddressCredentials, SorobanAuthorizationEntry,
    SorobanAuthorizedFunction, SorobanAuthorizedInvocation, SorobanCredentials, StringM,
    TransactionEnvelope, Uint256, VecM,
};

const NATIVE_SAC: &str = "CAS3J7GYLGXMF6TDJBBYYSE3HQ6BBSMLNUQ34T6TZMYMW2EVH34XOWMA";
const USDC_ISSUER: &str = "GA5ZSEJYB37JRC5AVCIA5MOP4RHTM335X2KGX3IHOJAPP5RE34K4KZVN";

fn h(label: &str) -> [u8; 32] {
    Sha256::digest(label.as_bytes()).into()
}
fn contract(label: &str) -> ScAddress {
    ScAddress::Contract(ContractId(Hash(h(&format!("crafted contract: {label}")))))
}
fn account(label: &str) -> ScAddress {
    ScAddress::Account(AccountId(PublicKey::PublicKeyTypeEd25519(Uint256(h(
        &format!("crafted account: {label}"),
    )))))
}
fn crafted_hash(name: &str) -> String {
    hex::encode(h(&format!("crafted wasm: {name}")))
}
fn i128v(x: i128) -> ScVal {
    ScVal::I128(Int128Parts {
        hi: (x >> 64) as i64,
        lo: x as u64,
    })
}
fn a(x: &ScAddress) -> ScVal {
    ScVal::Address(x.clone())
}
fn sym(s: &str) -> ScSymbol {
    ScSymbol(s.try_into().unwrap())
}
fn call(c: &ScAddress, f: &str, args: Vec<ScVal>) -> InvokeContractArgs {
    InvokeContractArgs {
        contract_address: c.clone(),
        function_name: sym(f),
        args: args.try_into().unwrap(),
    }
}
fn function(name: &str, inputs: &[(&str, ScSpecTypeDef)]) -> ScSpecEntry {
    let inputs: Vec<ScSpecFunctionInputV0> = inputs
        .iter()
        .map(|(n, t)| ScSpecFunctionInputV0 {
            doc: StringM::default(),
            name: (*n).try_into().unwrap(),
            type_: t.clone(),
        })
        .collect();
    ScSpecEntry::FunctionV0(ScSpecFunctionV0 {
        doc: StringM::default(),
        name: sym(name),
        inputs: inputs.try_into().unwrap(),
        outputs: VecM::default(),
    })
}
fn strukt(name: &str, members: &[(&str, ScSpecTypeDef)]) -> ScSpecEntry {
    let fields: Vec<ScSpecUdtStructFieldV0> = members
        .iter()
        .map(|(n, t)| ScSpecUdtStructFieldV0 {
            doc: StringM::default(),
            name: (*n).try_into().unwrap(),
            type_: t.clone(),
        })
        .collect();
    ScSpecEntry::UdtStructV0(ScSpecUdtStructV0 {
        doc: StringM::default(),
        lib: StringM::default(),
        name: name.try_into().unwrap(),
        fields: fields.try_into().unwrap(),
    })
}
fn udt(name: &str) -> ScSpecTypeDef {
    ScSpecTypeDef::Udt(ScSpecTypeUdt {
        name: name.try_into().unwrap(),
    })
}
fn map(entries: Vec<(&str, ScVal)>) -> ScVal {
    let entries: Vec<ScMapEntry> = entries
        .into_iter()
        .map(|(k, val)| ScMapEntry {
            key: ScVal::Symbol(sym(k)),
            val,
        })
        .collect();
    ScVal::Map(Some(ScMap(entries.try_into().unwrap())))
}
fn vector(values: Vec<ScVal>) -> ScVal {
    ScVal::Vec(Some(ScVec(values.try_into().unwrap())))
}
fn address_v2(address: &ScAddress) -> SorobanCredentials {
    SorobanCredentials::AddressV2(SorobanAddressCredentials {
        address: address.clone(),
        nonce: 1,
        signature_expiration_ledger: 65_600_000,
        signature: ScVal::Void,
    })
}
fn sub_call(c: InvokeContractArgs) -> SorobanAuthorizedInvocation {
    SorobanAuthorizedInvocation {
        function: SorobanAuthorizedFunction::ContractFn(c),
        sub_invocations: VecM::default(),
    }
}
fn entry(
    cred: SorobanCredentials,
    root: InvokeContractArgs,
    subs: Vec<SorobanAuthorizedInvocation>,
) -> SorobanAuthorizationEntry {
    SorobanAuthorizationEntry {
        credentials: cred,
        root_invocation: SorobanAuthorizedInvocation {
            function: SorobanAuthorizedFunction::ContractFn(root),
            sub_invocations: subs.try_into().unwrap(),
        },
    }
}

fn write(path: &str, v: &impl serde::Serialize) {
    fs::write(path, serde_json::to_string_pretty(v).unwrap() + "\n").unwrap();
}

/// Writes a crafted spec and returns its (made-up) Wasm hash.
fn spec(name: &str, entries: Vec<ScSpecEntry>) -> String {
    let hash = crafted_hash(name);
    write(
        &format!("specs/{hash}.json"),
        &json!({ "wasm_hash": hash, "crafted": format!("spec written for these cases ({name}); no such Wasm exists"), "entries": entries }),
    );
    hash
}

fn descriptor(file: &str, hash: &str, functions: Value) -> String {
    let path = format!("descriptors/crafted/{file}");
    write(
        &path,
        &json!({ "version": 1, "wasm_hashes": [hash], "functions": functions }),
    );
    path
}

fn base(id: &str, title: &str, sections: &[&str]) -> Case {
    Case {
        id: id.into(),
        title: title.into(),
        draft_sections: sections.iter().map(|s| s.to_string()).collect(),
        transaction: None,
        invocation: None,
        auth: vec![],
        contracts: BTreeMap::new(),
        tokens: BTreeMap::new(),
        descriptors: vec![],
        notes: vec![],
        expected: None,
    }
}

fn save(c: &Case) {
    write(&format!("cases/{}.json", c.id), c);
}

/// The first authorization entry of a real transaction whose root calls `root_fn`, with its index.
fn real_auth(file: &str, root_fn: &str) -> (usize, SorobanAuthorizationEntry) {
    let v: Value = serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
    let env =
        TransactionEnvelope::from_xdr_base64(v["envelope_xdr"].as_str().unwrap(), Limits::none())
            .unwrap();
    for op in operations(&env) {
        if let OperationBody::InvokeHostFunction(ihf) = &op.body {
            for (i, e) in ihf.auth.iter().enumerate() {
                if let SorobanAuthorizedFunction::ContractFn(c) = &e.root_invocation.function {
                    if c.function_name.0.as_slice() == root_fn.as_bytes() {
                        return (i, e.clone());
                    }
                }
            }
        }
    }
    panic!("no entry rooted at {root_fn} in {file}");
}

fn notes(c: &mut Case, n: &[&str]) {
    c.notes = n.iter().map(|s| s.to_string()).collect();
}

fn main() {
    for d in ["cases", "specs", "descriptors/crafted"] {
        fs::create_dir_all(d).unwrap();
        for e in fs::read_dir(d).unwrap().flatten() {
            if e.path().is_file() {
                fs::remove_file(e.path()).unwrap();
            }
        }
    }
    let user = account("user");

    // 1. The draft's own example, on the real transaction.
    let mut c = base(
        "aquarius-swap-chained",
        "The draft's authorization-tree example, run on the real Mainnet transaction",
        &["2", "3.0", "3.1", "3.4", "5.1", "5.2", "5.3"],
    );
    c.transaction = Some("real/aquarius-swap-chained.json".into());
    c.descriptors = vec!["descriptors/draft/aquarius-front.json".into()];
    notes(&mut c, &[
        "Transaction 02c785c9…8a44 and the descriptor are the draft's own (Example Usage, \"Authorization tree\"); the descriptor is copied unchanged.",
        "Every value and the omission line (\"+2 more parameters\") match the draft's rendering.",
        "Both nodes are described because the address at their auth path, user for swap_chained and from for transfer, is the entry's authorizer: the inner transaction's source, not the fee bump's fee source.",
    ]);
    save(&c);

    // 2-3. The same transaction with broken descriptors.
    let mut c = base(
        "aquarius-duplicate-key",
        "A descriptor with a duplicate key is ignored as a whole",
        &["4.3", "6"],
    );
    c.transaction = Some("real/aquarius-swap-chained.json".into());
    c.descriptors = vec!["descriptors/cases/aquarius-front-duplicate-key.json".into()];
    notes(&mut c, &[
        "The draft's descriptor with \"label\" given twice in one field. §4.3 makes the whole document invalid, so swap_chained is shown raw with the §6 marker.",
        "The SAC transfer below it is still described: §5.3 needs no descriptor, and with source-account credentials every node is evaluated on its own.",
    ]);
    save(&c);

    let mut c = base(
        "aquarius-unknown-key",
        "An unknown key inside a field invalidates that function descriptor",
        &["1", "4.3", "6"],
    );
    c.transaction = Some("real/aquarius-swap-chained.json".into());
    c.descriptors = vec!["descriptors/cases/aquarius-front-unknown-key.json".into()];
    notes(&mut c, &["The draft's descriptor with \"visible\": true added to one field (an ERC-7730 key). §1: unknown keys inside a function descriptor invalidate it."]);
    save(&c);

    // 4. The draft's SEP-41 example, on the real share token's spec.
    let mut c = base(
        "share-token-approve",
        "The draft's SEP-41 example: approve on the Aquarius share token",
        &["3.1", "5.1"],
    );
    c.invocation = Some(call(
        &"CDXRIV6XHJWJXCFCP7CGPPQCLQSVMJ64UOOJY2XLCFAOMF6OUFEH2VDD"
            .parse()
            .unwrap(),
        "approve",
        vec![
            a(&account("owner")),
            a(&account("spender")),
            i128v(1_000_000_000),
            ScVal::U32(65_623_765),
        ],
    ));
    c.descriptors = vec!["descriptors/draft/sep41-share-token.json".into()];
    notes(&mut c, &[
        "Crafted call, real contract: the draft's descriptor checked against the spec of Wasm 72eb5d52…, read from Mainnet (the fourth input is expiration_ledger, as the draft says).",
        "The draft's example shows \"100 EXT\" for a made-up symbol. Here decimals and symbol come from the token's own metadata (POOL), so §3.1's SHOULD applies and the amount is marked unverified.",
    ]);
    save(&c);

    // 5-6. KALE: what one farmer signs, with legacy and with V2 credentials.
    let kale = descriptor(
        "kale-plant.json",
        "db2c14290d4964e3805f2527dd132939ba5fb3fccac56b30bfab8fd091011627",
        json!({ "plant": { "intent": "Stake tokens", "auth": ["farmer"], "fields": [ { "path": ["amount"], "label": "Amount" }, { "path": ["farmer"], "label": "Farmer" } ] } }),
    );
    let (farmer_index, farmer_entry) = real_auth("real/kale-batch-plant.json", "plant");
    let mut c = base(
        "kale-plant-legacy-credentials",
        "What a KALE farmer is asked to sign alone: a legacy preimage, shown raw",
        &["5.2", "5.3", "6"],
    );
    c.auth = vec![farmer_entry.clone()];
    c.descriptors = vec![kale.clone()];
    let first_note = format!(
        "Authorization entry {} of Mainnet transaction 64d07a4e…4034, the first one rooted at plant: one farmer authorizes plant and the KALE SAC burn below it. Another account submits the transaction, so the farmer's wallet sees only this entry.",
        farmer_index + 1
    );
    notes(&mut c, &[
        first_note.as_str(),
        "It uses SOROBAN_CREDENTIALS_ADDRESS. Signed alone (§5.2, \"Signing a single entry\"), what the wallet receives is the legacy preimage, which contains no address: every node is raw, even the SAC burn that §5.3 would otherwise describe. kale-batch-plant-transaction shows the same entry inside its transaction, where the legacy rule describes it.",
        "In the survey, 5,613 of the 5,621 address-credential entries signed by G accounts were of this kind, and 2,397 accounts signed a SAC burn this way. The chain does not say whether they were signed alone or inside a transaction.",
        "The plant descriptor is ours, written for the case; amount has no format because the token is not an argument (Limitations, \"Token must be in the arguments\").",
    ]);
    save(&c);

    let mut v2 = farmer_entry.clone();
    if let SorobanCredentials::Address(creds) = &farmer_entry.credentials {
        v2.credentials = SorobanCredentials::AddressV2(creds.clone());
    }
    let mut c = base(
        "kale-plant-address-v2",
        "The same entry with ADDRESS_V2 credentials is described",
        &["5.2", "5.3"],
    );
    c.auth = vec![v2];
    c.descriptors = vec![kale];
    notes(&mut c, &["The entry of kale-plant-legacy-credentials with its credentials switched to ADDRESS_V2 (CAP-71), everything else unchanged. Signed alone, its preimage carries the address, so plant is described through its descriptor (auth names farmer, who is that address) and the burn through §5.3."]);
    save(&c);

    // 7. Blend-style submit: struct paths and the enum format.
    let reasons = json!({ "0": "Supply", "1": "Withdraw", "2": "Supply collateral", "3": "Withdraw collateral", "4": "Borrow", "5": "Repay" });
    let blend = descriptor(
        "blend-submit.json",
        "0e4f8f45b94e6b0d017a496ac5620ad0e3f866533cf45acd2b070bedda1e7356",
        json!({ "submit": { "intent": "Update lending position", "fields": [
            { "path": ["requests", 0, "request_type"], "label": "Action 1", "format": "enum", "values": reasons },
            { "path": ["requests", 0, "amount"], "label": "Amount 1", "format": "amount", "token": { "path": ["requests", 0, "address"] } },
            { "path": ["requests", 1, "request_type"], "label": "Action 2", "format": "enum", "values": reasons },
            { "path": ["requests", 1, "amount"], "label": "Amount 2", "format": "amount", "token": { "path": ["requests", 1, "address"] } },
            { "path": ["requests", 2, "request_type"], "label": "Action 3", "format": "enum", "values": reasons },
            { "path": ["requests", 2, "amount"], "label": "Amount 3", "format": "amount", "token": { "path": ["requests", 2, "address"] } },
            { "path": ["from"], "label": "Account" },
            { "path": ["spender"], "label": "Pays from" },
            { "path": ["to"], "label": "Sends to" }
        ] } }),
    );
    let mut c = base(
        "blend-submit",
        "A lending submit with a vector of request structs",
        &["2.1", "3.1", "3.6", "4.4", "5.1", "5.2"],
    );
    c.transaction = Some("real/blend-submit.json".into());
    c.descriptors = vec![blend];
    notes(&mut c, &[
        "Mainnet transaction b8fe358b…27d3 on a pool with Blend's submit interface: repay 5003.0001282 XLM, withdraw 3035.9887324 USDC of collateral. Request is a named struct, so paths like [\"requests\", 0, \"amount\"] work.",
        "The enum values are Blend's RequestType (blend-contracts-v2, pool/src/pool/actions.rs: 0 Supply … 5 Repay).",
        "The descriptor lists three request positions; the call has two, so the third one is omitted under §4.4 and counted in the omission line. auth is not set: we did not review the source. The entry uses legacy credentials and its root node is therefore not described, so every node of it is raw.",
    ]);
    save(&c);

    // 8-9. A vector of tuple structs.
    let mint_hash = "83bf0a7fbe1502271f2e14d2a5a46c9cde1aa213be97616bd7c6b102b342692f";
    let by_name = descriptor(
        "mint-batch-by-name.json",
        mint_hash,
        json!({ "mint_batch": { "intent": "Mint tokens", "fields": [
            { "path": ["operations", 0, "0"], "label": "Recipient 1" },
            { "path": ["operations", 0, "1"], "label": "Amount 1", "format": "amount", "token": { "self": true } },
            { "path": ["caller"], "label": "Caller" }
        ] } }),
    );
    let by_index = descriptor(
        "mint-batch-by-index.json",
        mint_hash,
        json!({ "mint_batch": { "intent": "Mint tokens", "fields": [
            { "path": ["operations", 0, 0], "label": "Recipient 1" },
            { "path": ["operations", 0, 1], "label": "Amount 1", "format": "amount", "token": { "self": true } },
            { "path": ["caller"], "label": "Caller" }
        ] } }),
    );
    let mut c = base(
        "tuple-struct-by-member-name",
        "A string step into a tuple struct is refused by §4.3",
        &["2.1", "4.3"],
    );
    c.transaction = Some("real/mint-batch.json".into());
    c.descriptors = vec![by_name];
    notes(&mut c, &[
        "Mainnet transaction 423202b5…abbe: mint_batch(operations: Vec<MintBatchOperation>, …), where MintBatchOperation is a tuple struct (address, i128). soroban-sdk names its members \"0\" and \"1\" in the spec (soroban-sdk-macros, derive_struct_tuple.rs) but encodes the value as SCV_VEC.",
        "§2.1 now defines a tuple struct (members named exactly \"0\" to \"n-1\") and lets only an integer step into it, so this descriptor is invalid and the call is raw. Before, it passed §4.3 and failed §4.4 on every call.",
    ]);
    save(&c);

    let mut c = base(
        "tuple-struct-by-index",
        "Tuple-struct members reached by position",
        &["2.1", "4.3", "4.4"],
    );
    c.transaction = Some("real/mint-batch.json".into());
    c.descriptors = vec![by_index];
    notes(&mut c, &[
        "The same call, with integer steps into the tuple struct: the first recipient and amount are shown. The token is the contract itself, whose metadata the wallet could not resolve here, so the amount is left in raw units.",
        "The entry uses legacy credentials and the descriptor sets no auth path, so its nodes are raw.",
    ]);
    save(&c);

    // 10. SAC approve of zero (the draft's TODO).
    let mut c = base(
        "sac-approve-zero",
        "A SAC approve of 0 that revokes an allowance",
        &["5.3"],
    );
    c.invocation = Some(call(
        &NATIVE_SAC.parse().unwrap(),
        "approve",
        vec![a(&user), a(&contract("dex")), i128v(0), ScVal::U32(0)],
    ));
    notes(&mut c, &["The rendering the §5.3 TODO describes: accurate, but nothing says the allowance is being revoked."]);
    save(&c);

    // 11. A host claims a SAC that does not hash.
    let fake = contract("fake usdc");
    let mut c = base(
        "sac-impersonation",
        "A contract presented as the USDC SAC whose asset does not hash to it",
        &["5.3", "6"],
    );
    c.invocation = Some(call(
        &fake,
        "transfer",
        vec![a(&user), a(&account("attacker")), i128v(100_000_000)],
    ));
    c.contracts.insert(
        fake.to_string(),
        ContractRecord::StellarAsset {
            asset: format!("USDC:{USDC_ISSUER}"),
        },
    );
    notes(&mut c, &["The resolution says StellarAsset with the USDC asset, but that asset hashes to CCW67…MI75, not to this contract. §5.3 requires the hash check, so nothing is described and no symbol is shown."]);
    save(&c);

    // 12. Hostile symbol from the token itself.
    let token_spec = spec(
        "token",
        vec![function(
            "transfer",
            &[
                ("from", ScSpecTypeDef::Address),
                ("to", ScSpecTypeDef::Address),
                ("amount", ScSpecTypeDef::I128),
            ],
        )],
    );
    let token_desc = descriptor(
        "token.json",
        &token_spec,
        json!({ "transfer": { "intent": "Send tokens", "auth": ["from"], "fields": [
            { "path": ["amount"], "label": "Amount", "format": "amount", "token": { "self": true } },
            { "path": ["to"], "label": "Recipient" },
            { "path": ["from"], "label": "From" }
        ] } }),
    );
    let tok = contract("token with bidi symbol");
    let mut c = base(
        "hostile-symbol",
        "A token whose own symbol carries a right-to-left override: the whole call is raw",
        &["3.1", "4.4"],
    );
    c.invocation = Some(call(
        &tok,
        "transfer",
        vec![a(&user), a(&account("recipient")), i128v(250_000_000)],
    ));
    c.contracts.insert(
        tok.to_string(),
        ContractRecord::Wasm {
            wasm_hash: token_spec.clone(),
        },
    );
    c.tokens.insert(
        tok.to_string(),
        TokenMeta {
            decimals: Some(7),
            symbol: Some("USD\u{202e}CTEST".into()),
            source: "contract".into(),
            second_source_decimals: None,
        },
    );
    c.descriptors = vec![token_desc];
    notes(&mut c, &[
        "The symbol returned by the token contains U+202E. §3.1 requires printable ASCII and makes anything else a check failure, so the intent is not shown and the call is raw.",
    ]);
    save(&c);

    // 13. freighter#2196, reconstructed.
    let claim_spec = spec(
        "claim",
        vec![function(
            "claim",
            &[("from", ScSpecTypeDef::Address), ("id", ScSpecTypeDef::U64)],
        )],
    );
    let claim_desc = descriptor(
        "claim.json",
        &claim_spec,
        json!({ "claim": { "intent": "Claim", "auth": ["from"], "fields": [ { "path": ["from"], "label": "From" }, { "path": ["id"], "label": "ID" } ] } }),
    );
    let claim_contract = contract("claim");
    let token = contract("some token");
    let mut c = base(
        "auth-args-differ",
        "stellar/freighter#2196 reconstructed: the authorization carries other arguments",
        &["2", "4.4", "5.2"],
    );
    c.invocation = Some(call(
        &claim_contract,
        "claim",
        vec![a(&user), ScVal::U64(7)],
    ));
    c.auth = vec![entry(
        SorobanCredentials::AddressV2(SorobanAddressCredentials {
            address: user.clone(),
            nonce: 1,
            signature_expiration_ledger: 65_600_000,
            signature: ScVal::Void,
        }),
        call(&claim_contract, "claim", vec![a(&token), ScVal::U64(7)]),
        vec![],
    )];
    c.contracts.insert(
        claim_contract.to_string(),
        ContractRecord::Wasm {
            wasm_hash: claim_spec,
        },
    );
    c.descriptors = vec![claim_desc];
    notes(&mut c, &[
        "Reconstruction of the issue's shape: the call takes (from: Address, id: u64) and its authorization carries (token: Address, id: u64). The real transaction (eca9efdd…18af) is older than the public Horizon history (SDF's starts at ledger 59,240,161), so the function name and addresses here are made up.",
        "The descriptor sets auth to [\"from\"] although the function demands authorization over other arguments. The argument check passes (same arity, same types), but the address at the auth path is the token contract, not the entry's authorizer, so the node is raw and no contract is labelled \"From\".",
        "The check cannot see a wrong assertion when the first argument happens to be the authorizer too.",
    ]);
    save(&c);

    // 14-15. The KALE transaction as its submitter sees it: the legacy rule.
    let kale = "descriptors/crafted/kale-plant.json".to_string();
    let mut c = base(
        "kale-batch-plant-transaction",
        "Legacy entries inside their transaction: described when the root node is",
        &["5.2", "5.3"],
    );
    c.transaction = Some("real/kale-batch-plant.json".into());
    c.descriptors = vec![kale];
    notes(&mut c, &[
        "Mainnet transaction 64d07a4e…4034 whole, as a wallet that signs the transaction sees it. Each entry rooted at plant has SOROBAN_CREDENTIALS_ADDRESS credentials. Its root node is described, because the farmer argument at the auth path is the credentials' address, so its SAC burn is described too.",
        "kale-plant-legacy-credentials is the first of these entries signed alone: there every node is raw.",
    ]);
    save(&c);

    let mut c = base(
        "kale-batch-plant-no-descriptor",
        "Legacy entries whose root is not described: the SAC burn below is raw too",
        &["5.2", "5.3", "6"],
    );
    c.transaction = Some("real/kale-batch-plant.json".into());
    notes(&mut c, &["The same transaction with no descriptor for plant. Under the legacy rule nothing below an undescribed root is described, so the SAC burn that §5.3 describes on its own with other credentials stays raw."]);
    save(&c);

    // 16. Two sources that disagree on a token's decimals.
    let tok = contract("token with two decimals");
    let token_hash = crafted_hash("token");
    let mut c = base(
        "decimals-disagree",
        "Two sources give different decimals for a token: the whole call is raw",
        &["3.1", "4.4"],
    );
    c.invocation = Some(call(
        &tok,
        "transfer",
        vec![a(&user), a(&account("recipient")), i128v(250_000_000)],
    ));
    c.contracts.insert(
        tok.to_string(),
        ContractRecord::Wasm {
            wasm_hash: token_hash.clone(),
        },
    );
    c.tokens.insert(
        tok.to_string(),
        TokenMeta {
            decimals: Some(7),
            symbol: Some("TEST".into()),
            source: "curated".into(),
            second_source_decimals: Some(6),
        },
    );
    c.descriptors = vec!["descriptors/crafted/token.json".into()];
    notes(&mut c, &["A curated list says 7 decimals and the token's own decimals() says 6. §3.1 forbids a scaled amount from either and makes it a check failure: 25 TEST or 250 TEST is never shown."]);
    save(&c);

    // 17. An enum value the curator did not list.
    let partial =
        json!({ "0": "Supply", "1": "Withdraw", "2": "Supply collateral", "4": "Borrow" });
    let blend_partial = descriptor(
        "blend-submit-partial-enum.json",
        "0e4f8f45b94e6b0d017a496ac5620ad0e3f866533cf45acd2b070bedda1e7356",
        json!({ "submit": { "intent": "Update lending position", "fields": [
            { "path": ["requests", 0, "request_type"], "label": "Action 1", "format": "enum", "values": partial },
            { "path": ["requests", 0, "amount"], "label": "Amount 1", "format": "amount", "token": { "path": ["requests", 0, "address"] } },
            { "path": ["from"], "label": "Account" }
        ] } }),
    );
    let mut c = base(
        "enum-unlisted-value",
        "An enum value with no entry: the whole call is raw",
        &["3.6", "4.4"],
    );
    c.transaction = Some("real/blend-submit.json".into());
    c.descriptors = vec![blend_partial];
    notes(&mut c, &["The transaction of blend-submit with a descriptor that lists four of the six request types. Its first request is a repayment (5), which has no entry, so §3.6 makes the call raw instead of showing an amount under a missing action."]);
    save(&c);

    // 18. A timestamp field that holds milliseconds.
    let oracle_spec = spec(
        "oracle",
        vec![function(
            "submit_price",
            &[
                ("updater", ScSpecTypeDef::Address),
                ("price", ScSpecTypeDef::I128),
                ("package_timestamp", ScSpecTypeDef::U64),
            ],
        )],
    );
    let oracle_desc = descriptor(
        "oracle.json",
        &oracle_spec,
        json!({ "submit_price": { "intent": "Submit price", "fields": [
            { "path": ["price"], "label": "Price" },
            { "path": ["package_timestamp"], "label": "Time", "format": "timestamp" },
            { "path": ["updater"], "label": "Updater" }
        ] } }),
    );
    let oracle = contract("oracle");
    let mut c = base(
        "timestamp-in-milliseconds",
        "A timestamp field that holds milliseconds: the whole call is raw",
        &["3.2", "4.4"],
    );
    c.invocation = Some(call(
        &oracle,
        "submit_price",
        vec![a(&user), i128v(123_456_789), ScVal::U64(1_795_442_400_000)],
    ));
    c.contracts.insert(
        oracle.to_string(),
        ContractRecord::Wasm {
            wasm_hash: oracle_spec,
        },
    );
    c.descriptors = vec![oracle_desc];
    notes(&mut c, &["Crafted after the oracle input seen in the survey, whose package_timestamp is in milliseconds. Read as seconds it is past 9999-12-31T23:59:59Z, has no RFC 3339 form, and §3.2 makes it a check failure. A curator who mistakes the unit gets a raw call, not a wrong date."]);
    save(&c);

    // 19. SAC trust.
    let usdc = format!("USDC:{USDC_ISSUER}");
    let usdc_sac = asset_contract_id(&network_id(MAINNET), &parse_asset(&usdc).unwrap());
    let mut c = base(
        "sac-trust",
        "A SAC trust call: the asset code stands next to the contract ID",
        &["5.3"],
    );
    c.invocation = Some(call(&usdc_sac.parse().unwrap(), "trust", vec![a(&user)]));
    c.contracts.insert(
        usdc_sac.clone(),
        ContractRecord::StellarAsset { asset: usdc },
    );
    notes(&mut c, &["trust has no amount to carry the symbol, so §5.3 requires the asset code next to the contract ID; the issuer is shown with it. No trust call appeared in the survey's 120 ledgers."]);
    save(&c);

    // 20-21. A struct with an empty optional member, and a tuple struct of the wrong length.
    let orders_spec = spec(
        "orders",
        vec![
            strukt(
                "Order",
                &[
                    ("amount", ScSpecTypeDef::I128),
                    (
                        "expires",
                        ScSpecTypeDef::Option(Box::new(ScSpecTypeOption {
                            value_type: Box::new(ScSpecTypeDef::U64),
                        })),
                    ),
                ],
            ),
            strukt(
                "Pair",
                &[("0", ScSpecTypeDef::Address), ("1", ScSpecTypeDef::I128)],
            ),
            function(
                "place",
                &[("user", ScSpecTypeDef::Address), ("order", udt("Order"))],
            ),
            function(
                "pay",
                &[("user", ScSpecTypeDef::Address), ("pair", udt("Pair"))],
            ),
        ],
    );
    let orders_desc = descriptor(
        "orders.json",
        &orders_spec,
        json!({
            "place": { "intent": "Place order", "auth": ["user"], "fields": [
                { "path": ["order", "amount"], "label": "Amount" },
                { "path": ["order", "expires"], "label": "Expires" },
                { "path": ["user"], "label": "Account" }
            ] },
            "pay": { "intent": "Pay", "auth": ["user"], "fields": [
                { "path": ["pair", 0], "label": "Recipient" },
                { "path": ["pair", 1], "label": "Amount" },
                { "path": ["user"], "label": "Account" }
            ] }
        }),
    );
    let orders = contract("orders");
    let mut c = base(
        "option-member-absent",
        "A struct that leaves out an empty optional member",
        &["4.4"],
    );
    c.invocation = Some(call(
        &orders,
        "place",
        vec![a(&user), map(vec![("amount", i128v(5_000))])],
    ));
    c.contracts.insert(
        orders.to_string(),
        ContractRecord::Wasm {
            wasm_hash: orders_spec.clone(),
        },
    );
    c.descriptors = vec![orders_desc.clone()];
    notes(&mut c, &["Order has members amount: i128 and expires: option<u64>, and the map holds amount only. CAP-86 lets a struct omit an empty optional member, so §4.4 reads it as void and the call stays described. A missing member of another type would fail the check."]);
    save(&c);

    let mut c = base(
        "tuple-struct-wrong-length",
        "A tuple struct value with one element too many: the whole call is raw",
        &["4.4"],
    );
    c.invocation = Some(call(
        &orders,
        "pay",
        vec![
            a(&user),
            vector(vec![a(&account("recipient")), i128v(5_000), i128v(9_999)]),
        ],
    ));
    c.contracts.insert(
        orders.to_string(),
        ContractRecord::Wasm {
            wasm_hash: orders_spec,
        },
    );
    c.descriptors = vec![orders_desc];
    notes(&mut c, &["Pair is a tuple struct (address, i128); the value carries three elements. §4.4 requires exactly the declared number, so nothing is described even though positions 0 and 1 hold values of the right types."]);
    save(&c);

    // 22. A sub-invocation whose auth argument is not the entry's authorizer.
    let tok = contract("plain token");
    let mut c = base(
        "sub-invocation-other-authorizer",
        "A sub-invocation that spends from another address is raw",
        &["2", "5.2", "5.3"],
    );
    c.auth = vec![entry(
        address_v2(&user),
        call(
            &tok,
            "transfer",
            vec![a(&user), a(&account("recipient")), i128v(10_000_000)],
        ),
        vec![sub_call(call(
            &NATIVE_SAC.parse().unwrap(),
            "transfer",
            vec![
                a(&account("someone else")),
                a(&account("recipient")),
                i128v(10_000_000),
            ],
        ))],
    )];
    c.contracts.insert(
        tok.to_string(),
        ContractRecord::Wasm {
            wasm_hash: token_hash,
        },
    );
    c.tokens.insert(
        tok.to_string(),
        TokenMeta {
            decimals: Some(7),
            symbol: Some("TEST".into()),
            source: "curated".into(),
            second_source_decimals: None,
        },
    );
    c.descriptors = vec!["descriptors/crafted/token.json".into()];
    notes(&mut c, &["An ADDRESS_V2 entry for the user. Its root, a token transfer from the user, is described. The XLM transfer below it names another account as from: the address at the auth path is not the entry's authorizer, so that node is raw and is not shown as \"Send tokens\" from someone else."]);
    save(&c);

    // 23. An enum key that is not the shortest decimal form of its integer.
    let padded = json!({ "0": "Supply", "1": "Withdraw", "2": "Supply collateral", "3": "Withdraw collateral", "4": "Borrow", "05": "Repay" });
    let blend_padded = descriptor(
        "blend-submit-padded-key.json",
        "0e4f8f45b94e6b0d017a496ac5620ad0e3f866533cf45acd2b070bedda1e7356",
        json!({ "submit": { "intent": "Update lending position", "fields": [
            { "path": ["requests", 0, "request_type"], "label": "Action 1", "format": "enum", "values": padded },
            { "path": ["from"], "label": "Account" }
        ] } }),
    );
    let mut c = base(
        "enum-key-not-canonical",
        "An enum key written \"05\" makes the descriptor invalid",
        &["3.6", "4.3", "4.4"],
    );
    c.transaction = Some("real/blend-submit.json".into());
    c.descriptors = vec![blend_padded];
    notes(&mut c, &[
        "The first request of this transaction has type 5. The descriptor lists it under the key \"05\". §3.6 asks for the shortest decimal form of the integer, \"5\", and §4.3 makes that a condition of a valid descriptor, so this one is rejected and the call is shown raw.",
        "Until the draft of 2026-12-01 a key only had to be a decimal integer string. A wallet comparing strings then found nothing for 5 and showed the call raw, while one parsing the keys as integers showed \"Repay\" and had to pick one when both \"5\" and \"05\" were present.",
    ]);
    save(&c);
}
