# Soroban clear-sign cases

Test cases for the draft SEP *Contract Display Descriptors* ([draft](https://github.com/overcat/stellar-protocol/blob/sep-contract-display-descriptors/ecosystem/sep_contractdisplaydescriptors.md), discussed in [stellar-protocol #2026](https://github.com/orgs/stellar/discussions/2026)): real Mainnet invocations and crafted ones, run through a small Rust implementation of the draft's rules, so that a wallet, a hardware signer or an explorer can check that it shows the same thing. A survey of what is actually signed on Mainnet comes with them.

The implementation follows the draft as it read on 2026-12-11 (branch `sep-contract-display-descriptors` at 19e64bc). It is a reading of the draft, not a reference anyone has agreed on: where the text leaves a choice, the choice made here is listed below. Corrections are welcome. The tag `draft-0.0.1-2026-11-18` keeps the cases as they were for the first version of the draft.

## What a case holds

| Field | Content |
| --- | --- |
| `transaction` | A Mainnet transaction under `real/` (envelope as read from Horizon) |
| `invocation` | A crafted contract call, when there is no transaction |
| `auth` | Standalone authorization entries, as a wallet sees them through SEP-43 `signAuthEntry` |
| `contracts` | Contract resolutions that override `real/contracts.json` (crafted contracts, a host's false claim) |
| `tokens` | Token metadata that overrides `real/tokens.json`, with its source (`curated` or `contract`) |
| `descriptors` | The descriptor documents the wallet has |
| `expected` | What the wallet shows: the described view or the raw view with the reason, per invocation and per authorization node |
| `notes` | Why the case is there |

Each case also has a `.txt` file with the same outcome laid out like the draft's examples.

`real/contracts.json` records how each contract resolves (Wasm hash, or Stellar Asset Contract with its asset, checked to hash to the contract ID) and `real/specs/` holds the `contractspecv0` section of each Wasm, read from Mainnet. `specs/` holds specs written for crafted cases.

## Cases

| Case | What it checks |
| --- | --- |
| `aquarius-swap-chained` | The draft's authorization-tree example, on the real transaction |
| `aquarius-duplicate-key` | A descriptor with a duplicate key is ignored as a whole |
| `aquarius-unknown-key` | An unknown key inside a field invalidates that function descriptor |
| `share-token-approve` | The draft's SEP-41 example on the real share token's spec |
| `kale-batch-plant-transaction` | Legacy entries inside their transaction: described when the root node is |
| `kale-batch-plant-no-descriptor` | The same transaction with no descriptor for the root: everything below is raw |
| `kale-plant-legacy-credentials` | One of those entries signed alone: a legacy preimage, raw |
| `kale-plant-address-v2` | The same entry with `ADDRESS_V2` credentials |
| `blend-submit` | A lending `submit` with a vector of request structs: struct paths, `enum` |
| `enum-unlisted-value` | An `enum` value with no entry makes the whole call raw |
| `enum-key-not-canonical` | An `enum` key written `"05"` makes the descriptor invalid |
| `tuple-struct-by-index` | A real call taking tuple structs, reached by position |
| `tuple-struct-by-member-name` | The same call with a string step: refused |
| `tuple-struct-wrong-length` | A tuple struct value with one element too many |
| `option-member-absent` | A struct that leaves out an empty optional member (CAP-86) |
| `sac-approve-zero` | A SAC `approve` of 0 |
| `sac-trust` | A SAC `trust`, with the asset code next to the contract ID |
| `sac-impersonation` | A contract presented as the USDC SAC whose asset does not hash to it |
| `hostile-symbol` | A token symbol carrying a right-to-left override |
| `decimals-disagree` | Two sources that give different decimals for a token |
| `timestamp-in-milliseconds` | A `timestamp` field that holds milliseconds |
| `auth-args-differ` | [stellar/freighter#2196](https://github.com/stellar/freighter/issues/2196) reconstructed: the authorization carries other arguments |
| `sub-invocation-other-authorizer` | A sub-invocation that spends from another address |

## What the cases show

1. **The draft's own example comes out line for line.** `aquarius-swap-chained` gives every value of the "Authorization tree" example, the `+2 more parameters` line included, and both nodes are described because the address at their `auth` path is the inner transaction's source.
2. **Legacy entries are described inside a transaction, and raw when signed alone.** `kale-batch-plant-transaction` is a real transaction with 26 entries under `SOROBAN_CREDENTIALS_ADDRESS`. The 25 rooted at `plant` are described under the legacy rule, each with its SAC `burn` ("Burn tokens, 0.6408734 KALE" for the first). `kale-plant-legacy-credentials` is the first of them as a wallet gets it from `signAuthEntry`: the legacy preimage contains no address, so every node is raw. In the survey, 5,613 of the 5,621 address-credential entries signed by G accounts were legacy; the chain does not say how they were signed.
3. **With legacy credentials, a root without an `auth` path hides what is below it.** In `blend-submit` the entry's root is `submit`, whose descriptor sets no `auth` path, so the SAC transfer of 5,003.0001282 XLM out of the account is raw. With source-account credentials each node stands on its own: `aquarius-duplicate-key` shows a described transfer under a raw root.
4. **The `auth` path catches the two wrong shapes we could build.** In `auth-args-differ` (stellar/freighter#2196 reconstructed) the node carries a token contract where the declared `from` is, and it is raw: nothing is labelled "From". In `sub-invocation-other-authorizer` a transfer below the root spends from another account, and it is raw too. The check cannot see a wrong assertion when the first argument happens to be the authorizer.
5. **What cannot be shown as described is shown raw, whole.** A symbol with a right-to-left override (`hostile-symbol`), two decimals for one token (`decimals-disagree`), a timestamp in milliseconds (`timestamp-in-milliseconds`), an `enum` value the curator did not list (`enum-unlisted-value`), a tuple struct of the wrong length (`tuple-struct-wrong-length`): each fails §4.4, and no intent is displayed.
6. **Tuple structs are reached by position.** `tuple-struct-by-index` shows the first recipient and amount of a real `mint_batch(Vec<MintBatchOperation>)`; the same path with a string step is refused at validation (`tuple-struct-by-member-name`).
7. **An `enum` key must be the shortest decimal form of its integer.** Until 2026-12-01, §4.3 asked only for "decimal integer strings" while §3.6 looked a value up by "the decimal string form of an integer". With the key `"05"`, a wallet comparing strings found nothing for the value 5 and showed the call raw, while one parsing keys as integers showed the phrase and had to choose when both `"5"` and `"05"` were present. The draft now settles it ([overcat/stellar-protocol#1](https://github.com/overcat/stellar-protocol/pull/1)): `"05"`, `"+5"` and `"-0"` are not keys, and `enum-key-not-canonical` checks that such a descriptor is rejected.
8. **Built-in SAC functions against what is signed.** In every transaction of 1,200 ledgers spread over the week of 25 November to 2 December 2026 (`survey/TODOS.md`), Stellar Asset Contract functions by distinct signers: `burn` 2,802, `transfer` 525, `approve` 10, `trust` 1, `mint` 1 (an issuer minting two of its own assets); nobody signed `transfer_from`, `burn_from`, `clawback`, `set_admin` or `set_authorized`. Over the whole week, every Stellar Asset Contract `clawback` event came from a classic operation, and every `set_authorized` event but 10, which a contract made as the asset's admin; `set_admin` was called 4 times, each in a root call signed by the asset's issuer. One more `set_admin` event came from a Wasm contract's own function of that name and is not counted. `sac-trust` and `sac-approve-zero` cover two built-in renderings that the first, smaller survey did not meet. The draft has carried these figures since 2026-12-11 ([overcat/stellar-protocol#2](https://github.com/overcat/stellar-protocol/pull/2)).
9. **The most common swap shape cannot use `amount`.** Pool functions that take token indices, `swap(user, in_idx, out_idx, in_amount, out_min)`, were signed by 18, 7, 6, 3 and 2 distinct accounts on five pools, against 11 and 3 for `swap_chained` on its two contracts. Their tokens live in contract state, the case the draft lists under Limitations.
10. **A code alone does not name an asset.** On 2 December 2026 Mainnet had 558 issued assets with the code `USDC`, 7 of them with a deployed Stellar Asset Contract, 14 contracts for assets named `BTC` and 3 for assets named `XLM`, none of them the native asset (`survey/TODOS.md`). These counts take a contract whose instance is archived as deployed: read again on 11 December, 4 of the 7 `USDC` contracts were live, 2 of the 14 `BTC` ones and 1 of the 3 `XLM` ones, and the second `XRF` contract was archived. Horizon lists none of the archived ones, yet a simulated call to each of them succeeded with the instance listed for restoration, so a wallet can still be asked to sign one (`survey/SAC-STATE.md`). Since 2026-12-11 the draft requires the issuer wherever the code of an issued asset is displayed, in an `amount` too ([overcat/stellar-protocol#2](https://github.com/overcat/stellar-protocol/pull/2)). `aquarius-swap-chained` now reads "You pay 1 XLM" and "Min. received 2.7796236 XRF (GCHI…TXRF)", and the amounts of `blend-submit` and of the KALE cases carry their issuer in the same way. A Wasm token's symbol has no issuer to show (`share-token-approve`).
11. **Six formats, measured against a week of calls.** Every Wasm function called or authorized in the 1,200 ledgers of `survey/TODOS.md` was followed down to its values: 282 functions, signed by 9,545 addresses (`survey/FORMATS.md`). Besides addresses and the kinds the six formats serve, they take identifiers, counters and similar integers, 32-byte digests, signatures and other byte strings, where the raw value is all there is to show; prices in a protocol's own fixed-point form (45 functions, 320 signers); and a few kinds too rare to define a format from: times in milliseconds (6 functions, 8 signers), ledger sequence numbers (6 functions, 5 signers), 32-byte public keys (8 functions, 49 signers) and addresses on another network (5 functions, 13 signers). Two limits the draft already names weigh more than any missing format. A token quantity needs its token in the arguments: of the 126 functions that take one, 41 authorized a token function for a token that is not in their arguments, the most signed function of the sample among them, and 22 more had no token contract in the call at all. `kale-plant-address-v2` shows the first kind: `Amount 6408734`, above the burn of `0.6408734 KALE` that the authorization tree carries. And 112 of the 282 functions have a value in a vector, 32 of them a token quantity, though the vectors are short: 406 of the 470 seen had four elements or fewer. A value counts as a token quantity, a price or an identifier by its type and its name, so these counts are indicative.
12. **The intent phrase: a sentence, or an identifier?** The draft leaves both open, and `survey/INTENTS.md` counts what each would meet. Function names are the nearest thing the chain has to shared actions, and they are shared less than they look: the 282 functions have 141 names, 119 of them in a single Wasm, and 19 of the 22 names found in two or more Wasm come with different parameter lists (`swap`: seven Wasm, five lists). The four most signed functions are named `plant`, `work`, `harvest` and `batch_plant`, each found in one Wasm or two. For a sentence, a placeholder is a path, which names one position: 108 of the 126 functions that take a token quantity have one outside any vector, option or union, and the call names its token for 35 of them. ERC-7730 has a templated sentence already, and its registry shows what curators did with it: 1,117 of its 2,006 formats carry one, 916 of them with one to three placeholders, and the 2,006 intent phrases are 1,231 different texts.
13. **SEP-41 read from the spec, and revocations.** Two questions in [stellar/discussions/2026](https://github.com/orgs/stellar/discussions/2026): can a wallet apply SEP-41's meaning to a contract whose SEP-48 spec matches the interface, or should it require the SEP-47 `sep` meta entry; and does revoking an allowance need its own intent (`survey/SEP41.md`). In the week to 17 December 2026, 40 Wasm contracts emitted a SEP-41 `transfer` event. 21 of them declare the ten SEP-41 functions with SEP-41's types and carried 88% of the 83,875 events; 2 of the 21 list 41 in a `sep` entry, and no contract lists it without matching. 14 more have a SEP-41 `transfer` but not all ten functions, most of them no `approve`, and carried 12%. Parameter names cannot be the test: 1 of the 17 matching codes uses SEP-41's names in all ten functions, and 7 name the last argument of `approve` `expiration_ledger`. In the same week, 245 of the 35,583 `approve` events set an amount of 0. 4 of them, from 3 accounts, were `approve` calls a signer signed; the other 241 were set by contracts from their own address, none as an `approve` call in what was signed. Accounts signed 29,388 approvals of a non-zero amount that week.

## Survey

`survey/SUMMARY.md` and `survey/results.json`: 120 ledgers sampled evenly over the seven days the RPC keeps (2026-11-11 to 2026-11-18, ledgers 65,426,679 to 65,546,512), 36,918 transactions, 7,287 successful ones with a Soroban contract call. "Distinct signers" counts the accounts that sent or authorized a call, so a bot repeating one call counts once. The sample is small and recent; the numbers show orders of magnitude, not market shares. RPC history is short, so the transaction hashes are kept to look the calls up again.

`survey/TODOS.md` and `survey/todos.json`: Mainnet data for the draft's open items, gathered on 2 December 2026. They hold every transaction of 1,200 ledgers spread over the week the RPC keeps (25 November to 2 December 2026), every `clawback`, `set_authorized` and `set_admin` event of that week, told apart from a Wasm contract's own event of the same name and traced to the operation that emitted it, the symbols of the Wasm tokens seen, the issued assets that reuse a code, and the parameter types of the functions called. The RPC scans a bounded number of ledgers per `getEvents` request, so a short page does not mean the end: the tool reads events in explicit ranges and splits a range whose page comes back full. `cargo run --release --bin todos` takes over an hour; `--cache <file>` and `--events-cache <file>` keep the sample and the events for a later run.

`survey/SAC-STATE.md` and `survey/sac-state.json`: whether each Stellar Asset Contract counted in `TODOS.md` is live or archived, read on 11 December 2026 from three sides: the lifetime of its instance, Horizon's asset list, and a simulated call. `cargo run --bin sacstate` takes about a minute.

`survey/FORMATS.md` and `survey/formats.json`: what the functions of that sample take as parameters, value by value. They give the kind of each value (from its spec type and its name), where the token of each quantity is (read from the authorization trees of up to three transactions per function, and of the other sampled transactions the function appears in), what a path of §2.1 reaches, and the text and byte values seen. `cargo run --bin formats -- --cache <file>` needs the sample file that `todos --cache <file>` saved, and takes about five minutes.

`survey/INTENTS.md` and `survey/intents.json`: data for the draft's two open items on the intent phrase, a templated sentence and standard identifiers. From the same sample: how many contracts share a function name, whether a shared name is the same call, and which values a sentence could name. From the registry of ERC-7730 descriptors, at the commit the file names: how curators used its templated sentence, and which intent phrases they wrote. `cargo run --bin intents -- --cache <file> --erc7730 <registry clone>` needs `survey/formats.json`, the sample file and a local clone of the registry. It uses no network and takes a few seconds.

`survey/SEP41.md` and `survey/sep41.json`: for the Wasm contracts that emitted a SEP-41 `transfer` event in the week the RPC kept on 17 December 2026, and for the token contracts of the sample of `TODOS.md`, whether the spec matches SEP-41 function by function, with which parameter names, and whether the meta lists SEP-41 (SEP-47). For every `approve` event of the same week: its amount and its owner, and for an amount of 0, where the call is in what the transaction's signers signed. `cargo run --release --bin sep41 -- --cache <file>` needs the sample file and takes about an hour, most of it reading events; `--events-cache <file>` and `--transfers-cache <file>` keep them for a later run.

## How the draft is read here

- **An entry signed alone (§5.2).** The entries under a case's `auth` are read as what `signAuthEntry` hands a wallet: the preimage with the address for `ADDRESS_V2` credentials, the legacy preimage for `SOROBAN_CREDENTIALS_ADDRESS`. Entries inside a `transaction` are read with their credentials.
- **Omission count (§5.1).** A parameter counts as listed when some field's path starts at it; a token path alone does not list it. Each field omitted under §4.4 adds one.
- **Two sources (§3.1).** A token's metadata can carry `second_source_decimals`, the decimals a second source gave; when they differ the check fails.
- **Asset line (§5.3).** The asset's code and issuer are shown for every described SAC call, not only for `trust`, where the draft requires the code.
- **Issuer in an amount (§5.3).** It follows the code in parentheses, `2.7796236 XRF (GCHI…TXRF)`, as in the draft's example. §3.0 lets a wallet abbreviate or label it; the cases record every strkey in full, the issuer included.
- **Raw values (§3.0).** Values other than addresses, integers, booleans and symbols are shown in their XDR-JSON form.
- **Unverified metadata (§3.1).** Decimals and symbol read from the token's own metadata are marked `(unverified)`.

Not exercised yet: CAP-85 external executables (none among the most used contracts), muxed addresses, `ADDRESS_WITH_DELEGATES` and the "on behalf of" indication, credential types beyond those of the XDR library used here, `duration`, `percent` on non-zero values and `bool` on real contracts.

## Running

```
cargo run --bin gen              # write the case inputs, crafted specs and descriptors
cargo run --bin check -- --write # fill in the expected outcomes
cargo run --bin check            # check that every case still renders as recorded
cargo test
```

Network tools, not needed for the checks: `fetch <name> <tx hash>` saves a Mainnet transaction and its contracts under `real/`; `fetch --contract <C…>` saves contracts only; `survey [ledgers]` rebuilds the survey; `todos [ledgers]` gathers the data of `survey/TODOS.md`; `sacstate` reads again the contracts counted there and writes `survey/SAC-STATE.md`; `formats --cache <file>` follows the parameters of the sampled functions and writes `survey/FORMATS.md`; `sep41 --cache <file>` checks token specs against SEP-41, counts `approve` revocations and writes `survey/SEP41.md`; `findtx <function> <sub-invocation>` finds recent transactions with a given authorization shape; `specdump <wasm hash>` prints a stored spec. They use Horizon and the public Soroban RPC at mainnet.sorobanrpc.com. `intents --cache <file> --erc7730 <registry clone>` writes `survey/INTENTS.md` from files alone.

## License

MIT
