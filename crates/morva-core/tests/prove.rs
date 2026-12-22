//! One-step proofs (DKS-1643) and proofs over any number of steps (DKS-1710).

use morva_core::{
    ObligationKind, ProofReport, TraceArgument, Value, Verdict, parse, prove, prove_any_steps,
};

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

const PAYOUT: &str = include_str!("../../../examples/payout-steps.morva");

fn any_steps(source: &str) -> ProofReport {
    let document = parse(source).expect("parses");
    prove_any_steps(&document, None).unwrap_or_else(|error| panic!("{error}"))
}

/// One entity with a lifecycle A -> B -> C and the given actions.
fn staged(entity: &str, actions: &str) -> String {
    format!(
        "system Test {{\n  enum S {{\n    A\n    B\n    C\n  }}\n  entity Item {{\n    s: S\n    x: Integer\n    key: String\n{entity}\n  }}\n  lifecycle L for Item.s {{\n    initial A\n    final C\n    A -> B\n    B -> C\n  }}\n{actions}\n}}\n"
    )
}

#[test]
fn a_check_made_in_an_earlier_step_proves_later_ones() {
    assert_eq!(report(PAYOUT).count("counterexample"), 2);
    let report = any_steps(PAYOUT);
    assert!(report.succeeded(), "{report:?}");
    assert_eq!(report.facts.len(), 1);
    assert_eq!(report.facts[0].entity, "Payout");
    assert_eq!(report.facts[0].holds, "amount > 0");
    assert_eq!(
        report.facts[0].when,
        ["state == Submitted", "state == Paid", "state == Failed"]
    );
}

#[test]
fn a_missing_check_yields_a_whole_run_from_an_initial_state() {
    let report = any_steps(&PAYOUT.replace("requires amount > 0", ""));
    let fail = report.actions.iter().find(|item| item.action == "Fail");
    let Verdict::Counterexample(found) = &fail.unwrap().obligations[1].verdict else {
        panic!("{report:?}");
    };
    let actions: Vec<_> = found
        .steps
        .iter()
        .map(|step| step.action.as_str())
        .collect();
    assert_eq!(actions, ["Submit", "Fail"]);
    assert_eq!(found.state["payout1.state"].to_string(), "Draft");
    let TraceArgument::Value(Value::Money { minor, .. }) = &found.steps[0].arguments[2].1 else {
        panic!("{found:?}");
    };
    assert!(*minor <= 0);
    assert_eq!(found.changes, found.steps[1].changes);
}

#[test]
fn an_action_no_run_can_reach_is_unreachable() {
    let report = any_steps(&staged(
        "",
        "action Finish(i: Item) {\n requires i.s == B\n effects i.s = C\n }",
    ));
    assert_eq!(report.count("unreachable"), 1);
    assert!(!report.succeeded());
}

#[test]
fn an_opaque_action_leaves_nothing_known_about_its_entities() {
    let actions = |rule: &str| {
        staged(
            "",
            &format!(
                "action Start(i: Item) {{\n requires i.s == A\n requires i.x > 0\n effects i.s = B\n }}\n action Finish(i: Item) {{\n requires i.s == B\n effects i.s = C\n ensures i.x > 0\n }}\n action Adjust(i: Item) {{\n requires i.s == A\n {rule}\n }}"
            ),
        )
    };
    assert!(any_steps(&actions("effects i.x = 0")).succeeded());
    let report = any_steps(&actions("opaque \"external adjustment\""));
    assert!(report.facts.is_empty());
    let Verdict::Unknown { reasons } = &report.actions[1].obligations[1].verdict else {
        panic!("{report:?}");
    };
    assert!(reasons[0].contains("opaque"), "{reasons:?}");
}

#[test]
fn a_run_that_an_idempotency_key_blocks_is_not_a_counterexample() {
    // The second run on one instance would break the rule, but it replays.
    let actions = |key: &str| {
        staged(
            "invariant x <= 1",
            &format!(
                "action Open(i: Item) {{\n requires i.s == A\n effects i.s = B\n effects i.x = 0\n }}\n action Count(i: Item) {{\n {key}\n requires i.s == B\n effects i.x += 1\n }}"
            ),
        )
    };
    let count = |source: &str| any_steps(source).actions[1].obligations[0].verdict.as_str();
    assert_eq!(count(&actions("")), "counterexample");
    assert_eq!(count(&actions("idempotency key i.key")), "unknown");
}

#[test]
fn non_linear_values_stay_unknown_over_any_number_of_steps() {
    let report = any_steps(&staged(
        "",
        "action Start(i: Item, n: Integer) {\n requires i.s == A\n effects i.x = n * n\n effects i.s = B\n }\n action Finish(i: Item) {\n requires i.s == B\n effects i.s = C\n ensures i.x >= 0\n }",
    ));
    assert_eq!(report.actions[1].obligations[1].verdict.as_str(), "unknown");
    // Finish checks it, so it is known in C, but never in B.
    assert!(report.facts.iter().all(|fact| {
        !fact.holds.contains('x') || !fact.when.iter().any(|when| when == "s == B")
    }));
}

#[test]
fn any_steps_selects_an_action_but_considers_all_of_them() {
    let document = parse(PAYOUT).unwrap();
    let report = prove_any_steps(&document, Some("Settle")).unwrap();
    assert_eq!(report.actions.len(), 1);
    assert!(report.succeeded());
    let error = prove_any_steps(&document, Some("Missing")).unwrap_err();
    assert_eq!(error.code, "MORVA4006");
}
