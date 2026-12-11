use soroban_clear_sign_cases::case::{to_text, Case};
use soroban_clear_sign_cases::descriptor::parse_strict;
use soroban_clear_sign_cases::render::{duration, rfc3339, scaled, shown_symbol};
use std::fs;
use std::path::Path;

#[test]
fn every_case_still_renders_as_recorded() {
    let mut n = 0;
    for entry in fs::read_dir("cases").unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let case: Case = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let outcome = case.run(Path::new(".")).unwrap();
        assert_eq!(case.expected.as_ref(), Some(&outcome), "{}", case.id);
        assert_eq!(
            fs::read_to_string(path.with_extension("txt")).unwrap(),
            to_text(&outcome),
            "{}",
            case.id
        );
        n += 1;
    }
    assert!(n >= 23);
}

#[test]
fn an_issued_asset_is_shown_with_its_issuer() {
    // §5.3: the issuer follows the code wherever the code is displayed, in an amount too.
    // The native asset has none.
    let json = fs::read_to_string("cases/aquarius-swap-chained.json").unwrap();
    let case: Case = serde_json::from_str(&json).unwrap();
    let text = to_text(&case.run(Path::new(".")).unwrap());
    let value = |label: &str| {
        let line = text.lines().find(|l| l.starts_with(label)).unwrap();
        line[label.len()..].trim().to_owned()
    };
    assert_eq!(value("You pay"), "1 XLM");
    assert_eq!(
        value("Min. received"),
        "2.7796236 XRF (GCHI6I3X62ND5XUMWINNNKXS2HPYZWKFQBZZYBSMHJ4MIP2XJXSZTXRF)"
    );
}

#[test]
fn amounts_scale_exactly() {
    assert_eq!(scaled(false, 1_000_000_000, 7), "100");
    assert_eq!(scaled(false, 27_796_236, 7), "2.7796236");
    assert_eq!(scaled(false, 5, 7), "0.0000005");
    assert_eq!(scaled(true, 1_250_000, 7), "-0.125");
    assert_eq!(scaled(false, 0, 7), "0");
    assert_eq!(
        scaled(false, u128::MAX, 38),
        "3.40282366920938463463374607431768211455"
    );
}

#[test]
fn percent_examples_of_the_draft() {
    // §3.4: decimals 4, value 30 -> 0.3%; decimals 7, value 1250000 -> 12.5%
    assert_eq!(format!("{}%", scaled(false, 30, 4 - 2)), "0.3%");
    assert_eq!(format!("{}%", scaled(false, 1_250_000, 7 - 2)), "12.5%");
}

#[test]
fn timestamps_and_durations() {
    assert_eq!(
        rfc3339(1_795_442_400).as_deref(),
        Some("2026-11-23T14:00:00Z")
    );
    assert_eq!(rfc3339(0).as_deref(), Some("1970-01-01T00:00:00Z"));
    assert_eq!(
        rfc3339(253_402_300_799).as_deref(),
        Some("9999-12-31T23:59:59Z")
    );
    assert_eq!(rfc3339(253_402_300_800), None);
    assert_eq!(rfc3339(u64::MAX), None);
    // §3.3's examples
    assert_eq!(duration(2_592_000), "30d");
    assert_eq!(duration(5_400), "1h 30m");
    assert_eq!(duration(3_601), "1h 1s");
    assert_eq!(duration(90_061), "1d 1h 1m 1s");
    assert_eq!(duration(0), "0s");
}

#[test]
fn duplicate_keys_are_refused_at_any_depth() {
    assert!(parse_strict(r#"{"a":1,"b":{"c":1,"c":2}}"#).is_err());
    assert!(parse_strict(r#"{"a":[{"x":1},{"x":2}]}"#).is_ok());
}

#[test]
fn symbols_are_sanitized() {
    assert_eq!(shown_symbol("USDC").as_deref(), Some("USDC"));
    assert_eq!(shown_symbol("USD\u{202e}C"), None);
    assert_eq!(shown_symbol("A\nB"), None);
    assert_eq!(shown_symbol(""), None);
    assert_eq!(shown_symbol("\u{c9}UR"), None);
    assert_eq!(
        shown_symbol(&"X".repeat(40)).as_deref(),
        Some(format!("{}…", "X".repeat(32)).as_str())
    );
}
