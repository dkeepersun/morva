//! DKS-1310: string literals for String and ID fields. Only `==` and `!=`
//! apply; a literal is an ID where the other side is an ID; simulation and the
//! contradiction checker treat strings as exact values.

use morva_core::{SimulationOutcome, Value, check, parse, simulate};

const ACCESS: &str = include_str!("../../../examples/merchant-authorize.morva");

fn codes(source: &str) -> Vec<&'static str> {
    match parse(source) {
        Ok(document) => check(&document).into_iter().map(|item| item.code).collect(),
        Err(diagnostics) => diagnostics.into_iter().map(|item| item.code).collect(),
    }
}

fn model(body: &str) -> String {
    format!(
        "system Access {{\n  entity Request {{\n    role: String\n    level: Integer\n    merchant: ID\n  }}\n  action A(r: Request) {{\n{body}\n  }}\n}}\n"
    )
}

#[test]
fn the_example_checks_and_every_scenario_behaves_as_written() {
    let document = parse(ACCESS).expect("valid syntax");
    assert!(check(&document).is_empty(), "{:?}", check(&document));
    for scenario in ["AdminOnAnyMerchant", "OwnerOnOwnMerchant"] {
        let report = simulate(&document, scenario).expect("scenario");
        assert_eq!(report.outcome, SimulationOutcome::Committed, "{scenario}");
    }
    let admin = simulate(&document, "AdminOnAnyMerchant").expect("scenario");
    assert_eq!(
        admin.committed_state().expect("committed").get("r.reason"),
        Some(&Value::String("granted".to_owned()))
    );
    assert_eq!(
        admin
            .committed_state()
            .expect("committed")
            .get("r.merchant"),
        Some(&Value::String("M-002".to_owned()))
    );
    let blocked = simulate(&document, "BlockedChannel").expect("scenario");
    assert_eq!(blocked.outcome, SimulationOutcome::Rejected);
}

#[test]
fn strings_compare_and_assign_only_with_strings_or_ids() {
    assert!(codes(&model("    requires r.role == \"admin\"\n    requires r.merchant != \"M-1\"\n    effects r.merchant = \"M-2\"\n    effects r.role = \"x\"")).is_empty());
    assert_eq!(
        codes(&model("    requires r.role > \"admin\"")),
        ["MORVA2015"]
    );
    assert_eq!(
        codes(&model("    requires r.level == \"1\"")),
        ["MORVA2014"]
    );
    assert_eq!(codes(&model("    effects r.level = \"x\"")), ["MORVA2016"]);
    assert_eq!(codes(&model("    effects r.role += \"x\"")), ["MORVA2017"]);
    assert_eq!(codes(&model("    requires r.role == 1")), ["MORVA2014"]);
}

#[test]
fn an_id_path_and_a_string_path_stay_distinct_types() {
    assert_eq!(
        codes(&model("    requires r.role == r.merchant")),
        ["MORVA2014"]
    );
}

#[test]
fn string_facts_take_part_in_contradiction_checks() {
    assert_eq!(
        codes(&model(
            "    requires r.role == \"a\"\n    requires r.role == \"b\""
        )),
        ["MORVA2018"]
    );
    assert_eq!(
        codes(&model(
            "    requires r.merchant == \"M1\"\n    requires r.merchant != \"M1\""
        )),
        ["MORVA2018"]
    );
    assert_eq!(
        codes(&model(
            "    effects r.role = \"x\"\n    ensures r.role == \"y\""
        )),
        ["MORVA2019"]
    );
    assert!(codes(&model("    requires r.role == \"a\" || r.role == \"b\"")).is_empty());
}

#[test]
fn scenarios_give_string_fields_string_literals_only() {
    let source = ACCESS.replace("given r.channel = \"web\"", "given r.channel = 3");
    assert_eq!(codes(&source), ["MORVA3012"]);
}

#[test]
fn string_literals_support_utf8_and_escapes() {
    let source = ACCESS.replace("\"granted\"", "\"已授权 \\\"ok\\\"\"");
    let document = parse(&source).expect("valid syntax");
    let report = simulate(&document, "AdminOnAnyMerchant").expect("scenario");
    assert_eq!(report.outcome, SimulationOutcome::Committed);
    assert_eq!(
        report.committed_state().expect("committed").get("r.reason"),
        Some(&Value::String("已授权 \"ok\"".to_owned()))
    );
}

#[test]
fn malformed_string_literals_are_lexical_errors() {
    assert_eq!(
        codes(&model("    requires r.role == \"open")),
        ["MORVA1030"]
    );
    assert_eq!(
        codes(&model("    requires r.role == \"a\\qb\"")),
        ["MORVA1031"]
    );
}
