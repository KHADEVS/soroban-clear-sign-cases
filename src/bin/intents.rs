//! intents --cache <sample file> --erc7730 <registry clone> [--out-dir <dir>]
//! §2 of the draft: what the sample says about the two open items on `intent`, a templated
//! sentence and standard intent identifiers.
//!
//! No network. Reads the ledger sample that `todos --cache <file>` saved, for the signers of
//! each function, and `formats.json` as `formats` wrote it under `--out-dir`, for each
//! function's Wasm, parameters and values. Both come from the same transactions.
//!
//! Function names say how often contracts share an action, and whether a shared name is the
//! same call. The values say what a sentence could name: a path of §2.1 names one position, so
//! it always finds a value that sits outside any vector, option or union, and the token of a
//! quantity is known only where `formats` found it.
//!
//! ERC-7730 already has a templated sentence (`interpolatedIntent`) and leaves the intent
//! phrase to the curator. Its registry, read from a local clone of
//! <https://github.com/LedgerHQ/clear-signing-erc7730-registry>, shows what curators did with
//! both. Test folders are skipped, and a descriptor is read as written, without following
//! `includes`.
//!
//! Writes intents.json and INTENTS.md under `--out-dir` (default: survey).
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

type Key = (String, String);
type Signers = BTreeMap<Key, Vec<String>>;

/// How `formats` marks a value that sits at the same path in every call.
const FIXED: &str = "at a fixed position";

/// Rows of `formats` where the token of a quantity is named by the call itself.
const TOKEN_NAMED: [&str; 2] = [
    "the call is a token function",
    "every token moved below is in the arguments",
];

/// Rows of `formats` where the token is not in the call, or not all of them are.
const TOKEN_ELSEWHERE: [&str; 2] = [
    "a token moved below is not in the arguments",
    "nothing below; no token contract in the call",
];

/// A function `formats` followed, as far as this survey needs it.
struct Function {
    key: Key,
    wasm: String,
    /// The parameter types in order. Two functions with the same list take the same call.
    types: String,
    /// The kind of each value, and whether it sits at a fixed position.
    leaves: Vec<(String, bool)>,
    /// The row of `formats` for the token of its quantities, when it takes one.
    token_row: String,
}

impl Function {
    fn fixed(&self, kind: &str) -> usize {
        self.leaves.iter().filter(|l| l.1 && l.0 == kind).count()
    }
    fn any(&self, kind: &str) -> bool {
        self.leaves.iter().any(|l| l.0 == kind)
    }
}

/// The addresses that signed at least one of these functions.
fn union<'k>(signers: &Signers, keys: impl IntoIterator<Item = &'k Key>) -> usize {
    keys.into_iter()
        .filter_map(|k| signers.get(k))
        .flatten()
        .map(String::as_str)
        .collect::<BTreeSet<_>>()
        .len()
}

fn distinct<'a>(items: impl IntoIterator<Item = &'a str>) -> usize {
    items.into_iter().collect::<BTreeSet<_>>().len()
}

/// The value at `share` of the way through a sorted list.
fn at(sorted: &[usize], share: f64) -> usize {
    let i = ((sorted.len() as f64) * share).floor() as usize;
    sorted
        .get(i.min(sorted.len().saturating_sub(1)))
        .copied()
        .unwrap_or(0)
}

fn table(md: &mut String, head: &[&str], rows: &[Vec<String>]) {
    let _ = writeln!(md, "| {} |", head.join(" | "));
    let _ = writeln!(md, "|{}", " --- |".repeat(head.len()));
    for r in rows {
        let _ = writeln!(md, "| {} |", r.join(" | "));
    }
    md.push('\n');
}

/// The `{path}` placeholders of an `interpolatedIntent`. `{{` and `}}` are literal braces.
fn placeholders(template: &str) -> Vec<String> {
    let c: Vec<char> = template.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let twice = c.get(i + 1) == Some(&c[i]);
        if (c[i] == '{' || c[i] == '}') && twice {
            i += 2;
        } else if c[i] == '{' {
            match c[i + 1..].iter().position(|&x| x == '}') {
                Some(end) => {
                    out.push(c[i + 1..i + 1 + end].iter().collect());
                    i += end + 2;
                }
                None => i += 1,
            }
        } else {
            i += 1;
        }
    }
    out
}

/// A path as the fields and the placeholders can both write it.
fn clean(path: &str) -> String {
    path.trim_start_matches("#.").to_owned()
}

/// path -> format for the fields of one ERC-7730 format, nested fields and `$ref` included.
fn field_formats(fields: &Value, defs: &Value, prefix: &str, out: &mut BTreeMap<String, String>) {
    for f in fields.as_array().into_iter().flatten() {
        let path = f["path"].as_str().unwrap_or("");
        let full = match (prefix.is_empty(), path.is_empty()) {
            (true, _) => path.to_owned(),
            (false, true) => prefix.to_owned(),
            (false, false) => format!("{prefix}.{path}"),
        };
        let format = f["format"].as_str().or_else(|| {
            let name = f["$ref"].as_str()?.rsplit('.').next()?;
            defs[name]["format"].as_str()
        });
        if let (Some(format), false) = (format, full.is_empty()) {
            out.entry(clean(&full)).or_insert_with(|| format.to_owned());
        }
        field_formats(&f["fields"], defs, &full, out);
    }
}

/// Every .json file under `dir`, test folders left out, in a stable order.
fn json_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if !name.starts_with("tests") {
                json_files(&p, out);
            }
        } else if name.ends_with(".json") {
            out.push(p);
        }
    }
}

fn git(dir: &str, args: &[&str]) -> String {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|| "unknown".into())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
    };
    let cache = flag("--cache").expect("--cache <sample file saved by todos>");
    let registry = flag("--erc7730").expect("--erc7730 <clone of the ERC-7730 registry>");
    let out_dir = flag("--out-dir").unwrap_or_else(|| "survey".into());
    let read = |path: &str| -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap_or_else(|_| panic!("{path} is read")))
            .unwrap_or_else(|_| panic!("{path} is JSON"))
    };
    let sample = read(&cache);
    let formats = read(&format!("{out_dir}/formats.json"));

    // ---- The sample: who signed what, and which functions `formats` followed. ----
    let signers: Signers = sample["signers"]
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
        .collect();
    let assets: BTreeSet<&str> = sample["asset_addresses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let functions: Vec<Function> = formats["functions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| Function {
            key: (
                f["contract"].as_str().unwrap_or("").to_owned(),
                f["function"].as_str().unwrap_or("").to_owned(),
            ),
            wasm: f["wasm_hash"].as_str().unwrap_or("").to_owned(),
            types: f["inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|i| i[1].as_str())
                .collect::<Vec<_>>()
                .join(", "),
            leaves: f["leaves"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|l| {
                    (
                        l["kind"].as_str().unwrap_or("").to_owned(),
                        l["reach"].as_str() == Some(FIXED),
                    )
                })
                .collect(),
            token_row: f["token_of_its_quantities"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
        })
        .collect();
    let followed: BTreeSet<&Key> = functions.iter().map(|f| &f.key).collect();
    let asset_keys: Vec<&Key> = signers
        .keys()
        .filter(|k| assets.contains(k.0.as_str()))
        .collect();
    // The two files must describe the same sample.
    assert_eq!(
        Some(signers.len() as u64),
        formats["functions_in_sample"].as_u64()
    );
    assert_eq!(
        Some(asset_keys.len() as u64),
        formats["stellar_asset_contract_functions"].as_u64()
    );
    assert!(followed.iter().all(|k| signers.contains_key(*k)));
    let all_followed = union(&signers, followed.iter().copied());
    eprintln!(
        "{} functions in the sample, {} followed, {} signers",
        signers.len(),
        functions.len(),
        all_followed
    );
    let count = |sel: &[&Function]| (sel.len(), union(&signers, sel.iter().map(|f| &f.key)));

    // ---- Names: how often a name is shared, and whether it is then the same call. ----
    let mut by_name: BTreeMap<&str, Vec<&Function>> = BTreeMap::new();
    for f in &functions {
        by_name.entry(f.key.1.as_str()).or_default().push(f);
    }
    struct Name<'a> {
        name: &'a str,
        of: Vec<&'a Function>,
        wasm: usize,
        lists: usize,
        signers: usize,
    }
    let mut names: Vec<Name> = by_name
        .into_iter()
        .map(|(name, of)| Name {
            name,
            wasm: distinct(of.iter().map(|f| f.wasm.as_str())),
            lists: distinct(of.iter().map(|f| f.types.as_str())),
            signers: count(&of).1,
            of,
        })
        .collect();
    names.sort_by(|a, b| (b.wasm, b.signers, a.name).cmp(&(a.wasm, a.signers, b.name)));
    let wasm_of_name: BTreeMap<&str, usize> = names.iter().map(|n| (n.name, n.wasm)).collect();
    let single: Vec<&Function> = names
        .iter()
        .filter(|n| n.wasm == 1)
        .flat_map(|n| n.of.iter().copied())
        .collect();
    let shared: Vec<&Name> = names.iter().filter(|n| n.wasm >= 2).collect();
    let shared_fns: Vec<&Function> = shared.iter().flat_map(|n| n.of.iter().copied()).collect();
    let shared_two_lists = shared.iter().filter(|n| n.lists >= 2).count();

    // First word of the name: `swap_chained` and `swap_exact_in` both open with `swap`.
    let mut by_word: BTreeMap<&str, Vec<&Function>> = BTreeMap::new();
    for f in &functions {
        by_word
            .entry(f.key.1.split('_').next().unwrap_or(""))
            .or_default()
            .push(f);
    }
    let mut words: Vec<(&str, Vec<&Function>)> = by_word.into_iter().collect();
    // Most functions first; at equal counts, most signers first.
    words.sort_by(|a, b| (b.1.len(), count(&b.1).1, a.0).cmp(&(a.1.len(), count(&a.1).1, b.0)));
    let top_words: Vec<&Function> = words
        .iter()
        .take(10)
        .flat_map(|w| w.1.iter().copied())
        .collect();
    let top_ten: BTreeSet<&str> = words.iter().take(10).map(|w| w.0).collect();
    let first_word = |f: &Function| top_ten.contains(f.key.1.split('_').next().unwrap_or(""));

    let mut most: Vec<&Function> = functions.iter().collect();
    most.sort_by_key(|f| std::cmp::Reverse(signers[&f.key].len()));
    most.truncate(8);

    // The token functions of Stellar Asset Contracts, which §5.3 renders without a descriptor.
    let mut asset_names: BTreeMap<&str, Vec<&Key>> = BTreeMap::new();
    for k in &asset_keys {
        asset_names.entry(k.1.as_str()).or_default().push(k);
    }
    let mut asset_rows: Vec<(&str, usize, usize)> = asset_names
        .iter()
        .map(|(n, ks)| (*n, ks.len(), union(&signers, ks.iter().copied())))
        .collect();
    asset_rows.sort_by(|a, b| (b.2, a.0).cmp(&(a.2, b.0)));

    // ---- Values: what a sentence could name. ----
    let all: Vec<&Function> = functions.iter().collect();
    let pick = |test: &dyn Fn(&Function) -> bool| -> Vec<&Function> {
        all.iter().copied().filter(|f| test(f)).collect()
    };
    let fixed_values = |f: &Function| f.leaves.iter().filter(|l| l.1).count();
    let quantity = "token quantity";
    let value_rows: Vec<(&str, Vec<&Function>)> = vec![
        ("No value at all", pick(&|f| f.leaves.is_empty())),
        (
            "Values, none of them at a fixed position",
            pick(&|f| !f.leaves.is_empty() && fixed_values(f) == 0),
        ),
        (
            "1 value at a fixed position",
            pick(&|f| fixed_values(f) == 1),
        ),
        (
            "2 values at a fixed position",
            pick(&|f| fixed_values(f) == 2),
        ),
        (
            "3 values at a fixed position",
            pick(&|f| fixed_values(f) == 3),
        ),
        (
            "4 to 6 values at a fixed position",
            pick(&|f| (4..=6).contains(&fixed_values(f))),
        ),
        (
            "7 or more values at a fixed position",
            pick(&|f| fixed_values(f) >= 7),
        ),
    ];
    let reach_rows: Vec<(&str, Vec<&Function>)> = vec![
        (
            "Every value is at a fixed position",
            pick(&|f| !f.leaves.is_empty() && f.leaves.iter().all(|l| l.1)),
        ),
        (
            "At least one value is in a vector, behind an option or in a union case",
            pick(&|f| f.leaves.iter().any(|l| !l.1)),
        ),
        (
            "An address at a fixed position",
            pick(&|f| f.fixed("address") >= 1),
        ),
        (
            "Two or more addresses at fixed positions",
            pick(&|f| f.fixed("address") >= 2),
        ),
    ];
    let quantity_rows: Vec<(&str, Vec<&Function>)> = vec![
        ("Takes a token quantity", pick(&|f| f.any(quantity))),
        ("A quantity at a fixed position", pick(&|f| f.fixed(quantity) >= 1)),
        ("Quantities only in a vector, behind an option or in a union case", pick(&|f| f.any(quantity) && f.fixed(quantity) == 0)),
        ("A quantity at a fixed position, and the call names its token", pick(&|f| f.fixed(quantity) >= 1 && TOKEN_NAMED.contains(&f.token_row.as_str()))),
        ("A quantity at a fixed position, and a token is not in the arguments", pick(&|f| f.fixed(quantity) >= 1 && TOKEN_ELSEWHERE.contains(&f.token_row.as_str()))),
        ("A quantity at a fixed position, nothing authorized below, and a token contract called or among the arguments", pick(&|f| {
            f.fixed(quantity) >= 1
                && !TOKEN_NAMED.contains(&f.token_row.as_str())
                && !TOKEN_ELSEWHERE.contains(&f.token_row.as_str())
        })),
    ];

    // ---- The ERC-7730 registry. ----
    let mut files = Vec::new();
    json_files(&Path::new(&registry).join("registry"), &mut files);
    assert!(!files.is_empty(), "no descriptor under {registry}/registry");
    let commit = git(&registry, &["rev-parse", "HEAD"]);
    let commit_date = git(&registry, &["log", "-1", "--format=%cs"]);
    let (mut descriptors, mut entries, mut with_intent) = (0usize, 0usize, 0usize);
    let mut phrases: BTreeMap<String, usize> = BTreeMap::new();
    let mut holes: Vec<usize> = Vec::new();
    let mut lengths: Vec<usize> = Vec::new();
    let mut hole_formats: BTreeMap<String, usize> = BTreeMap::new();
    let (mut with_amount, mut with_address, mut in_array) = (0usize, 0usize, 0usize);
    for path in &files {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let Ok(doc) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(map) = doc["display"]["formats"].as_object() else {
            continue;
        };
        descriptors += 1;
        let defs = &doc["display"]["definitions"];
        for entry in map.values().filter(|v| v.is_object()) {
            entries += 1;
            if let Some(intent) = entry["intent"].as_str() {
                with_intent += 1;
                *phrases.entry(intent.trim().to_owned()).or_default() += 1;
            }
            let Some(template) = entry["interpolatedIntent"].as_str() else {
                continue;
            };
            let found = placeholders(template);
            let mut of_fields = BTreeMap::new();
            field_formats(&entry["fields"], defs, "", &mut of_fields);
            let kinds: Vec<&str> = found
                .iter()
                .map(|p| {
                    of_fields
                        .get(&clean(p))
                        .map_or("not among the fields", String::as_str)
                })
                .collect();
            for k in &kinds {
                *hole_formats.entry((*k).to_owned()).or_default() += 1;
            }
            with_amount += usize::from(kinds.iter().any(|k| ["tokenAmount", "amount"].contains(k)));
            with_address += usize::from(kinds.contains(&"addressName"));
            in_array += usize::from(found.iter().any(|p| p.contains('[')));
            holes.push(found.len());
            lengths.push(template.chars().count());
        }
    }
    let templates = holes.len();
    let hist =
        |range: std::ops::RangeInclusive<usize>| holes.iter().filter(|h| range.contains(h)).count();
    let mut holes_sorted = holes.clone();
    holes_sorted.sort_unstable();
    lengths.sort_unstable();
    let mut hole_rows: Vec<(&String, &usize)> = hole_formats.iter().collect();
    hole_rows.sort_by(|a, b| (b.1, a.0).cmp(&(a.1, b.0)));
    let once = phrases.values().filter(|n| **n == 1).count();
    let mut phrase_rows: Vec<(&String, &usize)> = phrases.iter().collect();
    phrase_rows.sort_by(|a, b| (b.1, a.0).cmp(&(a.1, b.0)));
    let mut first_words: BTreeMap<String, usize> = BTreeMap::new();
    for (p, n) in &phrases {
        let w = p.split_whitespace().next().unwrap_or("").to_lowercase();
        *first_words.entry(w).or_default() += n;
    }
    let mut word_rows: Vec<(&String, &usize)> = first_words.iter().collect();
    word_rows.sort_by(|a, b| (b.1, a.0).cmp(&(a.1, b.0)));
    let top_word_phrases: usize = word_rows.iter().take(10).map(|w| *w.1).sum();
    // Words that open both the phrases curators wrote there and the function names here.
    let both: Vec<String> = word_rows
        .iter()
        .take(10)
        .filter(|w| top_ten.contains(w.0.as_str()))
        .map(|w| format!("`{}`", w.0))
        .collect();
    eprintln!(
        "registry {commit}: {descriptors} descriptors, {entries} formats, {templates} templates"
    );

    // ---- intents.json ----
    let fn_rows = |rows: &[(&str, Vec<&Function>)]| -> Vec<Value> {
        rows.iter()
            .map(|(label, sel)| {
                let (n, s) = count(sel);
                json!({ "row": label, "functions": n, "distinct_signers": s })
            })
            .collect()
    };
    let out = json!({
        "sample": {
            "functions_in_sample": signers.len(),
            "stellar_asset_contract_functions": asset_keys.len(),
            "functions_followed": functions.len(),
            "distinct_signers_of_followed": all_followed,
        },
        "names": {
            "distinct_names": names.len(),
            "names_in_one_wasm": names.iter().filter(|n| n.wasm == 1).count(),
            "names_in_two_or_more_wasm": shared.len(),
            "names_in_three_or_more_wasm": names.iter().filter(|n| n.wasm >= 3).count(),
            "shared_names_with_two_or_more_parameter_lists": shared_two_lists,
            "functions_whose_name_is_in_one_wasm": { "functions": count(&single).0, "distinct_signers": count(&single).1 },
            "functions_whose_name_is_shared": { "functions": count(&shared_fns).0, "distinct_signers": count(&shared_fns).1 },
            "all": names.iter().map(|n| json!({
                "name": n.name, "contracts": n.of.len(), "wasm": n.wasm,
                "parameter_lists": n.lists, "distinct_signers": n.signers,
            })).collect::<Vec<_>>(),
            "first_words": words.iter().map(|(w, of)| json!({
                "word": w,
                "names": distinct(of.iter().map(|f| f.key.1.as_str())),
                "functions": of.len(),
                "wasm": distinct(of.iter().map(|f| f.wasm.as_str())),
                "distinct_signers": count(of).1,
            })).collect::<Vec<_>>(),
            "ten_most_common_first_words": { "functions": count(&top_words).0, "distinct_signers": count(&top_words).1 },
            "most_signed": most.iter().map(|f| json!({
                "contract": f.key.0, "function": f.key.1,
                "distinct_signers": signers[&f.key].len(),
                "wasm_with_that_name": wasm_of_name[f.key.1.as_str()],
            })).collect::<Vec<_>>(),
            "stellar_asset_contracts": asset_rows.iter().map(|(n, k, s)| json!({
                "name": n, "functions": k, "distinct_signers": s,
            })).collect::<Vec<_>>(),
        },
        "values": {
            "per_function": fn_rows(&value_rows),
            "reach": fn_rows(&reach_rows),
            "token_quantities": fn_rows(&quantity_rows),
        },
        "erc7730_registry": {
            "commit": commit,
            "commit_date": commit_date,
            "descriptors_with_formats": descriptors,
            "formats": entries,
            "formats_with_intent": with_intent,
            "formats_with_interpolated_intent": templates,
            "placeholders": {
                "none": hist(0..=0), "one": hist(1..=1), "two": hist(2..=2), "three": hist(3..=3),
                "four_or_more": hist(4..=usize::MAX),
                "median": at(&holes_sorted, 0.5), "ninth_decile": at(&holes_sorted, 0.9),
                "most": holes_sorted.last().copied().unwrap_or(0),
            },
            "template_characters": {
                "median": at(&lengths, 0.5), "ninth_decile": at(&lengths, 0.9),
                "longest": lengths.last().copied().unwrap_or(0),
            },
            "templates_with_a_token_amount": with_amount,
            "templates_with_an_address": with_address,
            "templates_reading_inside_an_array": in_array,
            "format_of_each_placeholder": hole_rows.iter().map(|(k, n)| json!({ "format": k, "placeholders": n })).collect::<Vec<_>>(),
            "distinct_intent_phrases": phrases.len(),
            "intent_phrases_used_once": once,
            "intent_phrases": phrase_rows.iter().map(|(p, n)| json!({ "phrase": p, "formats": n })).collect::<Vec<_>>(),
            "first_words": word_rows.iter().map(|(w, n)| json!({ "word": w, "formats": n })).collect::<Vec<_>>(),
            "ten_most_common_first_words": top_word_phrases,
            "of_them_among_the_ten_of_the_function_names": both.iter().map(|w| w.trim_matches('`')).collect::<Vec<_>>(),
        },
    });
    fs::write(
        format!("{out_dir}/intents.json"),
        serde_json::to_string_pretty(&out).unwrap() + "\n",
    )
    .unwrap();

    // ---- INTENTS.md ----
    let mut md = String::new();
    let _ = writeln!(md, "# What the sample says about the intent phrase\n\nData for the two open items of §2 of the draft: a templated sentence in place of the fixed `intent` phrase, and standard intent identifiers in place of a phrase written by the curator. Generated by `cargo run --release --bin intents -- --cache <sample> --erc7730 <registry clone>`, without the network, from the ledger sample of `TODOS.md` and from `formats.json`. Machine-readable copy, with every name and phrase listed: `intents.json`.\n\nThe sample holds {} distinct functions (a contract and a function name). {} belong to Stellar Asset Contracts, which §5.3 renders without a descriptor. `formats` followed {} others, signed by {} distinct addresses, and they are the ones counted here. \"Distinct signers\" counts the addresses that signed at least one function of the row.\n\nERC-7730 has an optional templated sentence, `interpolatedIntent`, next to an `intent` phrase that each curator writes freely. The last section reads its registry at commit `{}` ({}) to see what curators did with both.",
        signers.len(), asset_keys.len(), functions.len(), all_followed, &commit[..commit.len().min(7)], commit_date);

    let _ = writeln!(md, "\n## Function names\n\nAn identifier such as `token.transfer` stands for an action that several contracts share. Function names are the nearest thing the chain has to it. Copies of one Wasm are the same code, so a name counts as shared when two different Wasm carry it.\n\nThe {} functions have {} distinct names. {} names are in one Wasm only ({} functions, {} signers). {} names are in two or more ({} functions, {} signers), {} of them in three or more. A shared name is seldom the same call: {} of the {} shared names come with two or more different parameter lists.\n\nNames in three or more Wasm:\n",
        functions.len(), names.len(),
        names.iter().filter(|n| n.wasm == 1).count(), count(&single).0, count(&single).1,
        shared.len(), count(&shared_fns).0, count(&shared_fns).1,
        names.iter().filter(|n| n.wasm >= 3).count(),
        shared_two_lists, shared.len());
    table(
        &mut md,
        &[
            "Name",
            "Contracts",
            "Wasm",
            "Parameter lists",
            "Distinct signers",
        ],
        &names
            .iter()
            .filter(|n| n.wasm >= 3)
            .map(|n| {
                vec![
                    format!("`{}`", n.name),
                    n.of.len().to_string(),
                    n.wasm.to_string(),
                    n.lists.to_string(),
                    n.signers.to_string(),
                ]
            })
            .collect::<Vec<_>>(),
    );
    let _ = writeln!(md, "The first word of a name is a wider net: `swap_chained` and `swap_exact_in` both open with `swap`. The functions open with {} different words. The ten most common open {} of the {} functions, signed by {} of the {} addresses:\n",
        words.len(), count(&top_words).0, functions.len(), count(&top_words).1, all_followed);
    table(
        &mut md,
        &[
            "First word",
            "Names",
            "Functions",
            "Wasm",
            "Distinct signers",
        ],
        &words
            .iter()
            .take(10)
            .map(|(w, of)| {
                vec![
                    format!("`{w}`"),
                    distinct(of.iter().map(|f| f.key.1.as_str())).to_string(),
                    of.len().to_string(),
                    distinct(of.iter().map(|f| f.wasm.as_str())).to_string(),
                    count(of).1.to_string(),
                ]
            })
            .collect::<Vec<_>>(),
    );
    let _ = writeln!(md, "The eight most signed functions, with the number of Wasm that carry the name. {} of the eight open with one of those ten words:\n",
        most.iter().filter(|f| first_word(f)).count());
    table(
        &mut md,
        &[
            "Function",
            "Contract",
            "Distinct signers",
            "Wasm with that name",
            "First word among the ten",
        ],
        &most
            .iter()
            .map(|f| {
                vec![
                    format!("`{}`", f.key.1),
                    format!("`{}`", f.key.0),
                    signers[&f.key].len().to_string(),
                    wasm_of_name[f.key.1.as_str()].to_string(),
                    if first_word(f) { "yes" } else { "no" }.to_owned(),
                ]
            })
            .collect::<Vec<_>>(),
    );
    let _ = writeln!(md, "For comparison, the token functions of the Stellar Asset Contracts in the same sample, where one name is one call:\n");
    table(
        &mut md,
        &["Name", "Functions", "Distinct signers"],
        &asset_rows
            .iter()
            .map(|(n, k, s)| vec![format!("`{n}`"), k.to_string(), s.to_string()])
            .collect::<Vec<_>>(),
    );

    let _ = writeln!(md, "## Values a sentence could name\n\nA placeholder in a sentence would be a path of §2.1, which names one position. A value at a fixed position is always there for it. A path can also name one element of a vector, but not as many as the call happens to hold, and it cannot enter an option or a union. The kinds are those of `FORMATS.md`, with the same caution: a value counts as a token quantity by its type and its name.\n");
    let rows_md = |rows: &[(&str, Vec<&Function>)]| -> Vec<Vec<String>> {
        rows.iter()
            .map(|(label, sel)| {
                let (n, s) = count(sel);
                vec![(*label).to_owned(), n.to_string(), s.to_string()]
            })
            .collect()
    };
    table(
        &mut md,
        &["Per function", "Functions", "Distinct signers"],
        &rows_md(&value_rows),
    );
    table(
        &mut md,
        &["Reach", "Functions", "Distinct signers"],
        &rows_md(&reach_rows),
    );
    let _ = writeln!(md, "A Stellar address is 56 characters in the raw rendering of §3.0, before any word of the sentence.\n\nIn ERC-7730, {with_amount} of the {templates} templated sentences name a token amount (below). Here a sentence can print one only where the wallet knows the token:\n");
    table(
        &mut md,
        &["Token quantities", "Functions", "Distinct signers"],
        &rows_md(&quantity_rows),
    );

    let pct = |n: usize, of: usize| format!("{:.0} %", 100.0 * n as f64 / of.max(1) as f64);
    let _ = writeln!(md, "## What ERC-7730 curators did\n\nRegistry at commit `{}` ({}), test folders left out, each descriptor read as written. {} descriptor files define {} formats, {} of them with an `intent` phrase and {} ({}) with an `interpolatedIntent` as well.\n",
        commit, commit_date, descriptors, entries, with_intent, templates, pct(templates, entries));
    table(
        &mut md,
        &["Templated sentences", "Count"],
        &[
            vec!["With no placeholder".into(), hist(0..=0).to_string()],
            vec!["With 1 placeholder".into(), hist(1..=1).to_string()],
            vec!["With 2 placeholders".into(), hist(2..=2).to_string()],
            vec!["With 3 placeholders".into(), hist(3..=3).to_string()],
            vec!["With 4 or more".into(), hist(4..=usize::MAX).to_string()],
            vec![
                "Most placeholders in one sentence".into(),
                holes_sorted.last().copied().unwrap_or(0).to_string(),
            ],
            vec![
                "Naming a token amount (`tokenAmount`, `amount`)".into(),
                with_amount.to_string(),
            ],
            vec![
                "Naming an address (`addressName`)".into(),
                with_address.to_string(),
            ],
            vec!["Reading inside an array".into(), in_array.to_string()],
            vec![
                "Characters before filling: median".into(),
                at(&lengths, 0.5).to_string(),
            ],
            vec![
                "Characters before filling: nine in ten are at most".into(),
                at(&lengths, 0.9).to_string(),
            ],
            vec![
                "Characters before filling: longest".into(),
                lengths.last().copied().unwrap_or(0).to_string(),
            ],
        ],
    );
    let _ = writeln!(md, "Format of the field behind each placeholder:\n");
    table(
        &mut md,
        &["Format", "Placeholders"],
        &hole_rows
            .iter()
            .map(|(k, n)| vec![format!("`{k}`"), n.to_string()])
            .collect::<Vec<_>>(),
    );
    let _ = writeln!(md, "The `intent` phrases are free text. The {} formats use {} distinct phrases, and {} phrases appear once. The ten most common first words open {} of the {} phrases ({}):\n",
        with_intent, phrases.len(), once, top_word_phrases, with_intent, pct(top_word_phrases, with_intent));
    table(
        &mut md,
        &["First word", "Formats"],
        &word_rows
            .iter()
            .take(10)
            .map(|(w, n)| vec![format!("`{w}`"), n.to_string()])
            .collect::<Vec<_>>(),
    );
    let _ = writeln!(md, "{} of these ten words are also among the ten most common first words of the function names above: {}.\n\nThe ten most common phrases, as written:\n", both.len(), both.join(", "));
    table(
        &mut md,
        &["Phrase", "Formats"],
        &phrase_rows
            .iter()
            .take(10)
            .map(|(p, n)| vec![(*p).clone(), n.to_string()])
            .collect::<Vec<_>>(),
    );
    fs::write(
        format!("{out_dir}/INTENTS.md"),
        md.trim_end().to_owned() + "\n",
    )
    .unwrap();
    eprintln!("wrote {out_dir}/intents.json and {out_dir}/INTENTS.md");
}
