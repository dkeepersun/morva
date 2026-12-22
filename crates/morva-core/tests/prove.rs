//! One-step proofs (DKS-1643).

use morva_core::{ObligationKind, ProofReport, Value, Verdict, parse, prove};

const WALLET: &str = include_str!("../../../examples/wallet-debit.morva");

fn report(source: &str) -> ProofReport {
    let document = parse(source).expect("parses");
    prove(&document, None).unwrap_or_else(|error| panic!("{error}"))
}

fn verdicts(source: &str) -> Vec<&'static str> {
    report(source)
        .actions
        .iter()
        .flat_map(|action| &action.obligations)
        .map(|item| item.verdict.as_str())
        .collect()
}

fn item(clauses: &str) -> String {
    format!(
        "system Test {{\n  entity Row {{ amount: Integer }}\n  entity Item {{\n    a: Integer\n    b: Integer\n    rate: Decimal\n    note: String\n    rows: List<Row>\n    invariant a >= 0\n  }}\n  action Act(x: Item, n: Integer) {{\n{clauses}\n  }}\n}}\n"
    )
}

#[test]
fn the_wallet_debit_is_proved() {
    assert_eq!(verdicts(WALLET), ["proved"; 3]);
    assert!(report(WALLET).succeeded());
}

#[test]
fn every_missing_wallet_guard_yields_a_counterexample() {
    for (guard, broken) in [
        ("requires a.available >= amount + fee", 0),
        ("requires amount > 0", 1),
        ("requires fee >= 0", 1),
        ("requires a.daily_used + amount <= a.daily_limit", 2),
    ] {
        assert!(WALLET.contains(guard), "{guard}");
        let report = report(&WALLET.replace(guard, ""));
        let obligation = &report.actions[0].obligations[broken];
        assert!(
            matches!(obligation.verdict, Verdict::Counterexample(_)),
            "{guard}: {report:?}"
        );
        assert!(!report.succeeded());
    }
}

#[test]
fn a_counterexample_shows_the_input_and_the_writes() {
    let report = report(&item("effects x.a -= n"));
    let obligation = &report.actions[0].obligations[0];
    assert_eq!(
        obligation.kind,
        ObligationKind::EntityInvariant {
            parameter: "x".to_owned(),
            entity: "Item".to_owned()
        }
    );
    let Verdict::Counterexample(found) = &obligation.verdict else {
        panic!("{report:?}");
    };
    let (Value::Integer(before), Value::Integer(n)) = (&found.state["x.a"], &found.state["n"])
    else {
        panic!("{found:?}");
    };
    assert!(*before >= 0 && before - n < 0);
    assert_eq!(found.changes[0].path, "x.a");
    assert_eq!(found.changes[0].after, Value::Integer(before - n));
    // Values the model never mentions are left out.
    assert!(!found.state.contains_key("x.note"));
}

#[test]
fn effects_are_followed_in_source_order() {
    assert_eq!(
        verdicts(&item(
            "effects x.b = x.a\neffects x.a = 5\neffects x.a += x.b\nensures x.a >= 5\nensures x.b == 5"
        )),
        ["proved", "proved", "counterexample"]
    );
}

#[test]
fn rounding_and_decimals_are_exact() {
    assert_eq!(
        verdicts(&item(
            "requires n >= 0\neffects x.a = div_half_up(n, 3)\nensures x.a * 3 <= n + 1\nensures x.a * 3 <= n"
        )),
        ["proved", "proved", "counterexample"]
    );
    assert_eq!(
        verdicts(&item(
            "requires x.rate > 0.1\nrequires x.rate < 0.2\nensures x.rate < 0.2\nensures x.rate == 0.15"
        )),
        ["proved", "proved", "counterexample"]
    );
}

#[test]
fn unmodeled_arithmetic_is_unknown_with_a_reason_unless_irrelevant() {
    let report = report(&item(
        "effects x.b = n * n\nensures x.b >= 0\nensures x.a >= 0",
    ));
    let obligations = &report.actions[0].obligations;
    assert_eq!(obligations[0].verdict, Verdict::Proved);
    let Verdict::Unknown { reasons } = &obligations[1].verdict else {
        panic!("{report:?}");
    };
    assert!(reasons[0].contains("non-linear"), "{reasons:?}");
    assert_eq!(obligations[2].verdict, Verdict::Proved);
}

#[test]
fn lists_and_opaque_rules_are_never_claimed_as_proved() {
    assert_eq!(
        verdicts(&item("ensures count(r in x.rows) >= 0")),
        ["proved", "unknown"]
    );
    assert_eq!(
        verdicts(&item("opaque \"external table\"\nensures x.a >= 0")),
        ["unknown", "unknown"]
    );
}

#[test]
fn an_action_that_can_never_run_is_not_reported_as_proved() {
    // The invariant and the guard exclude each other.
    let report = report(&item("requires x.a < 0\nensures x.b == 1"));
    assert_eq!(report.count("unreachable"), 2);
    assert!(!report.succeeded());
}

#[test]
fn lifecycle_moves_are_obligations() {
    let model = |guard: &str| {
        format!(
            "system Test {{\n  enum State {{\n    Draft\n    Sent\n    Paid\n  }}\n  entity Bill {{ state: State }}\n  lifecycle Flow for Bill.state {{\n    initial Draft\n    final Paid\n    Draft -> Sent\n    Sent -> Paid\n  }}\n  action Pay(b: Bill) {{\n    {guard}\n    effects b.state = Paid\n  }}\n}}\n"
        )
    };
    assert_eq!(verdicts(&model("requires b.state != Draft")), ["proved"]);
    let report = report(&model(""));
    let Verdict::Counterexample(found) = &report.actions[0].obligations[0].verdict else {
        panic!("{report:?}");
    };
    assert_eq!(found.state["b.state"].to_string(), "Draft");
}

#[test]
fn an_action_is_selected_by_qualified_or_unique_short_name() {
    let source = "system Test {\n  module A {\n    entity Item { a: Integer }\n    action Act(x: Item) { ensures x.a == x.a }\n    action Only(x: Item) { ensures x.a == x.a }\n  }\n  module B {\n    entity Item { a: Integer }\n    action Act(x: Item) { ensures x.a == x.a }\n  }\n}\n";
    let document = parse(source).unwrap();
    for (name, selected) in [("Only", "A.Only"), ("B.Act", "B.Act")] {
        let report = prove(&document, Some(name)).unwrap();
        assert_eq!(report.actions.len(), 1);
        assert_eq!(report.actions[0].action, selected);
    }
    for name in ["Act", "Missing"] {
        assert_eq!(prove(&document, Some(name)).unwrap_err().code, "MORVA4006");
    }
}
