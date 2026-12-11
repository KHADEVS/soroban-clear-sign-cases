# Mainnet data for the draft's open items

Sample: 1200 ledgers spread evenly over the RPC window (ledgers 65662049 to 65781949, 2026-11-25 08:45:02Z to 2026-12-02 07:17:38Z), every transaction in them: 343168 transactions, 123316 successful ones with a Soroban contract call. Events: every matching event of ledgers 65669308 to 65788767 (2026-11-25 18:50:01Z to 2026-12-02 16:45:51Z), read in explicit ranges (the RPC scans a bounded number of ledgers per request). Times are ledger close times, UTC. Source: `https://mainnet.sorobanrpc.com` and `https://horizon.stellar.org`.

## §5.3: Stellar Asset Contract functions signed (sample)

A root call is signed by the operation's source account; an authorization node by the entry's credentials. Contracts of the sample that could not be resolved: 0.

| Function | Distinct signers | Accounts | Contracts | Assets | Where |
| --- | --- | --- | --- | --- | --- |
| `transfer` | 525 | 523 | 2 | 27 | auth root address_v2(C): 2; auth root address_v2(G): 3; auth root source_account: 218; auth sub address(G): 143; auth sub address_v2(G): 41; auth sub source_account: 568; root call: 212 |
| `approve` | 10 | 10 | 0 | 8 | auth root source_account: 7; auth sub source_account: 558; root call: 7 |
| `burn` | 2802 | 2802 | 0 | 3 | auth sub address(G): 52951; auth sub address_v2(G): 1; auth sub source_account: 1 |
| `trust` | 1 | 1 | 0 | 1 | auth sub source_account: 1 |
| `transfer_from` | 0 | 0 | 0 | 0 | none |
| `burn_from` | 0 | 0 | 0 | 0 | none |
| `mint` | 1 | 1 | 0 | 2 | auth sub address_v2(G): 7 |
| `clawback` | 0 | 0 | 0 | 0 | none |
| `set_admin` | 0 | 0 | 0 | 0 | none |
| `set_authorized` | 0 | 0 | 0 | 0 | none |

## §5.3: issuer-only functions over the whole window (events)

Every event of the event ledgers with one of these names. A Stellar Asset Contract's event names its asset, and the contract's address is the one derived from that asset; an event without that match is a Wasm contract's own event of the same name. Classic operations emit the same events as the contracts since CAP-67, so each Stellar Asset Contract event is traced to the operation that emitted it. "Transaction not found": the window moved on between listing the event and reading its transaction. Contracts behind these events that could not be resolved: 0. "Signers" counts the distinct addresses that authorized a contract call (– for a classic operation, which is not one). Examples are given for contract calls.

| Event | Origin | Events | Transactions | Contracts | Signers | Example transactions |
| --- | --- | --- | --- | --- | --- | --- |
| `clawback` | all | 133762 | 3749 | | | |
| `clawback` | classic Clawback | 61477 | 3386 | 13 | – |  |
| `clawback` | classic ClawbackClaimableBalance | 72285 | 3706 | 4 | – |  |
| `set_admin` | all | 5 | 5 | | | |
| `set_admin` | contract call, root call, auth source_account | 4 | 4 | 4 | 4 | `afa71b2a5c761720a22a1e04ebcfae953246b8bae4c5c28eae327981bdcd64af` (CDYL…Q23P)<br>`c1fce65b19a06f7ebadc5cf84a5fa4e189f879fb77991b9a3b91cbe5eb1bfee6` (CA5Y…TEGI)<br>`b737dcbf7bbbc4ffbb9e76f9e9f72d63e1d4d8ac4a6669f6ad53a132f8491bac` (CBJO…G3RM) |
| `set_admin` | not a Stellar Asset Contract (a Wasm contract's own event) | 1 | 1 | 1 | – | `9491577f4c7f3403c576d234a0c7027a9b016946df10c6f07f0ce1d2f21e064c` (CAQU…55NZ) |
| `set_authorized` | all | 138817 | 8215 | | | |
| `set_authorized` | classic AllowTrust | 512 | 271 | 51 | – |  |
| `set_authorized` | classic SetTrustLineFlags | 138295 | 7934 | 1250 | – |  |
| `set_authorized` | contract call, made by a contract under CD7L…W562.onboard_user (not in the signed tree) | 10 | 10 | 1 | 0 | `75e61765e1d6f1a7b9b58a78f4c370bfe65f7e78cae455d5c0024402d747e414` (CDK2…WCJA)<br>`7feffec604c2485263e1059eec88f93e1afdc34fd526a82a875bb5be6728357f` (CDK2…WCJA)<br>`a9f391442a5532f80b6f286d38e56b8bfc2456a68a8e629891df0ea1e53fa500` (CDK2…WCJA) |

## §3.1: token symbols

Contracts looked at: those called or authorized in the sample, those behind the events above, every contract that emitted a SEP-41 `transfer` event over the event ledgers, the three-topic form that Stellar Asset Contracts and classic operations do not use (81367 events from 70 contracts), and every contract that emitted a `transfer` event of any form in the sampled transactions (373775 events from 1973 contracts). 3500 contracts in all, 0 of which could not be resolved. 2934 have no contract instance on the ledger: 2934 of these are the address that CAP-67 gives a classic asset their events name, for an asset with no Stellar Asset Contract on the ledger. Of the 272 Wasm contracts, 101 export `symbol()` according to their spec, 3 of them NFT-like (`owner_of` or `token_uri`). Another 7 are under 6 distinct codes without a readable spec: they were asked for `symbol()` all the same, and 0 answered with a string. Simulated: 101 printable ASCII (6 longer than 32 bytes), 0 not printable ASCII, 0 simulations failed. The 294 deployed Stellar Asset Contracts take their symbol from the asset code, which the protocol limits to ASCII letters and digits.

Symbols longer than 32 bytes:

- CBHM…4WMS "CBHMG4CNJO2CRGADUMIO3UJ45C5MTWGCBFECMR6QE2TDDCDBB3N24WMS" (56 bytes, the token's own contract ID)
- CBIO…AZP7 "CBIOHQFWKSYTRET3LJV4LTO3ZQWRQMQ7I2SJAZ62IZCQHDST4YO3AZP7" (56 bytes, the token's own contract ID)
- CBNV…MLMA "CBNVNCPEW2XXGBEGVMZQXBSODO5V2HMGPT5FFLVLT355SXJMYY53MLMA" (56 bytes, the token's own contract ID)
- CBRJ…ZECZ "CBRJTPI3327YPP57KGIZIU4Z6APBUN5F6LJ2Q3MPKCISUQJLAQFFZECZ" (56 bytes, the token's own contract ID)
- CDOP…3UZO "CDOPEENZEYPSIAXZ645L2X3XN2TVLMS3SHC6FIBVPFKMP45TBAHX3UZO" (56 bytes, the token's own contract ID)
- CDW3…HY3F "CDW3GDNKLUEPPJLEUVGLJSKGYLB3YYDQBUY7NBHJILGQWNN55AYFHY3F" (56 bytes, the token's own contract ID)


## §5.3: issued assets that reuse a code

Codes of the Stellar Asset Contracts called or authorized in the sample, plus XLM, USDC, EURC, USDT, BTC, ETH, AQUA, yXLM. Trustlines count every authorization state. A contract counts as deployed when Soroban RPC returns its instance, live or archived (`SAC-STATE.md` tells the two apart). "Others" are the deployed Stellar Asset Contracts for the same code besides the most held one (for `XLM`, every issued asset, since the real XLM is native). They may be legitimate assets of other issuers; what matters here is that the code alone does not tell them apart. Home domains are as the issuers declare them, not verified. Only codes with at least one other are listed.

| Code | Issued assets | Deployed SACs | Other SACs | SACs called in the sample | Most held (issuer, domain, trustlines) |
| --- | --- | --- | --- | --- | --- |
| `BTC` | 775 | 14 | 13 | 1 | GC33…UQZA stellar.wisdomtree.com 31424 |
| `XRP` | 1167 | 13 | 12 | 1 | GBXR…DTD5 fchain.io 57633 |
| `ETH` | 675 | 7 | 6 | 1 | GDJL…6P4Z stellar.wisdomtree.com 30792 |
| `USDC` | 558 | 7 | 6 | 1 | GA5Z…KZVN circle.com 2607687 |
| `PYUSD` | 106 | 4 | 3 | 1 | GDQE…U2V5 token-metadata.paxos.com 11696 |
| `XAU` | 134 | 4 | 3 | 1 | GBCB…LXAU xau.cl 924 |
| `XLM` | 822 | 3 | 3 | 0 | GDRS…PNNQ atmxrpxlm.org 177 |
| `1` | 35 | 3 | 2 | 1 | GB4P…2L2O  1 |
| `AQUA` | 103 | 3 | 2 | 1 | GBNZ…AQUA aqua.network 192312 |
| `EURC` | 92 | 3 | 2 | 1 | GDHU…NPP2 circle.com 57505 |
| `2` | 13 | 2 | 1 | 1 | GB4P…2L2O  1 |
| `BLNT` | 2 | 2 | 1 | 1 | GAP2…BTFB blnt.trade 218 |
| `PHO` | 13 | 2 | 1 | 1 | GAX5…SXJO app.phoenix-hub.io 915 |
| `USDE` | 15 | 2 | 1 | 1 | GDJ5…CH47  43 |
| `USDT` | 402 | 2 | 1 | 0 | GCQT…TG6V dead.apay.io 7611 |
| `USDT0` | 9 | 2 | 1 | 1 | GATI…HN6Q  42188 |
| `XRF` | 18 | 2 | 1 | 1 | GCHI…TXRF reflector.network 1625 |
| `yUSDC` | 89 | 2 | 1 | 1 | GDGT…TTFF ultracapital.xyz 34842 |

## §3: parameter types of the Wasm functions called (sample)

| Type | Functions | Distinct signers |
| --- | --- | --- |
| `address` | 209 | 9505 |
| `i128` | 69 | 8416 |
| `u64` | 32 | 3060 |
| `bytes_n<32>` | 22 | 3049 |
| `vec<u32>` | 3 | 1501 |
| `vec<i128>` | 13 | 1070 |
| `vec<address>` | 21 | 1034 |
| `u32` | 30 | 342 |
| `bool` | 18 | 320 |
| `udt:OracleHints` | 8 | 286 |
| `u256` | 3 | 283 |
| `udt:ExactInputSingleParams` | 2 | 272 |
| `u128` | 49 | 184 |
| `string` | 15 | 181 |
| `vec<u64>` | 5 | 141 |
| `vec<bytes>` | 1 | 140 |
| `bytes` | 19 | 48 |
| `vec<tuple<vec<address>,bytes_n<32>,address>>` | 4 | 46 |
| `vec<udt:Request>` | 4 | 43 |
| `bytes_n<64>` | 6 | 32 |
| `vec<udt:Ed25519Signature>` | 2 | 20 |
| `i32` | 15 | 17 |
| `vec<u128>` | 17 | 17 |
| `vec<tuple<symbol,address,vec<address>,address,address>>` | 2 | 10 |
| `vec<vec<tuple<vec<tuple<vec<address>,bytes_n<32>,address>>,u32>>>` | 1 | 9 |
| `vec<string>` | 9 | 8 |
| `vec<udt:Route>` | 3 | 8 |
| `symbol` | 5 | 6 |
| `vec<udt:Call>` | 3 | 6 |
| `vec<udt:ExecuteRedemptionOperation>` | 1 | 6 |

Inputs rendered raw today (bytes, strings, symbols, integers without a format), by name:

| Type | Name | Functions | Distinct signers |
| --- | --- | --- | --- |
| `u64` | `nonce` | 4 | 3008 |
| `bytes_n<32>` | `hash` | 2 | 3001 |
| `u32` | `index` | 1 | 188 |
| `string` | `idempotency_key` | 6 | 175 |
| `u32` | `in_idx` | 18 | 108 |
| `u32` | `out_idx` | 18 | 108 |
| `bytes_n<64>` | `signature` | 5 | 29 |
| `u32` | `fee_fraction` | 3 | 28 |
| `u64` | `expires_at` | 4 | 28 |
| `bytes_n<32>` | `salt` | 5 | 25 |
| `bytes_n<32>` | `public_key` | 3 | 24 |
| `bytes` | `raw_report` | 2 | 20 |
| `bytes` | `report_context` | 2 | 20 |
| `bytes` | `message` | 3 | 11 |
| `bytes` | `attestation` | 1 | 9 |
| `bytes_n<32>` | `destination_caller` | 1 | 9 |
| `bytes_n<32>` | `mint_recipient` | 1 | 9 |
| `u32` | `destination_domain` | 1 | 9 |
| `u32` | `min_finality_threshold` | 1 | 9 |
| `bytes` | `payload` | 6 | 8 |
| `u64` | `timestamp` | 7 | 7 |
| `u64` | `id` | 3 | 6 |
| `u64` | `deadline` | 2 | 5 |
| `bytes` | `swap_xdr` | 1 | 3 |
| `bytes_n<32>` | `new_wasm_hash` | 3 | 3 |
| `bytes_n<32>` | `pool_index` | 4 | 3 |
| `bytes_n<32>` | `pubkey` | 2 | 3 |
| `bytes_n<64>` | `sig` | 1 | 3 |
| `symbol` | `role` | 2 | 3 |
| `u32` | `token_id` | 2 | 3 |
| `u64` | `package_timestamp` | 1 | 3 |
| `bytes` | `order_id` | 2 | 2 |
| `bytes` | `price` | 2 | 2 |
| `bytes_n<65>` | `signature` | 1 | 2 |
| `u32` | `deadline_ledger` | 1 | 2 |
| `u32` | `id` | 2 | 2 |
| `u64` | `task_id` | 2 | 2 |
| `bytes` | `cross_identifier` | 1 | 1 |
| `bytes` | `destination_address` | 1 | 1 |
| `bytes` | `extra_data` | 1 | 1 |
