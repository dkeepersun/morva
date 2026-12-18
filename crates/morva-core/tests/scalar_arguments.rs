//! DKS-1311: `run` passes constants to scalar parameters directly, so a
//! request that differs only in amount no longer needs its own entity.

use morva_core::{
    IdempotencyDecision, SimulationOutcome, SimulationReport, Value, check, parse, simulate,
};

const REFUNDS: &str = include_str!("../../../examples/refund-amounts.morva");

fn codes(source: &str) -> Vec<&'static str> {
    match parse(source) {
        Ok(document) => check(&document).into_iter().map(|item| item.code).collect(),
        Err(diagnostics) => diagnostics.into_iter().map(|item| item.code).collect(),
    }
}

fn run(source: &str, scenario: &str) -> SimulationReport {
    let document = parse(source).expect("valid syntax");
    let diagnostics = check(&document);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    simulate(&document, scenario).expect("scenario selected")
}

#[test]
fn each_run_carries_its_own_amount() {
    let report = run(REFUNDS, "ThreeRefunds");
    assert_eq!(report.outcome, SimulationOutcome::Committed, "{report:?}");
    assert_eq!(report.steps.len(), 4);
    let state = report.committed_state().expect("committed");
    assert_eq!(
        state.get("o.refunded"),
        Some(&Value::Money {
            currency: "PHP".to_owned(),
            minor: 1000
        })
    );
    assert!(!state.keys().any(|key| key.contains("amount")), "{state:?}");
}

#[test]
fn an_amount_over_the_remaining_balance_is_rejected() {
    let report = run(REFUNDS, "OverRefund");
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
}

#[test]
fn every_scalar_kind_can_be_passed() {
    let source = r#"system Kinds {
  enum Tier {
    Basic
    Gold
  }
  entity Box {
    n: Integer
    d: Decimal
    m: Money<USD>
    b: Boolean
    t: Tier
    on: Date
    s: String
    id: ID
  }
  action Set(x: Box, n: Integer, d: Decimal, m: Money<USD>, b: Boolean, t: Tier, on: Date, s: String, id: ID) {
    effects x.n = n
    effects x.d = d
    effects x.m = m
    effects x.b = b
    effects x.t = t
    effects x.on = on
    effects x.s = s
    effects x.id = id
  }
  scenario All {
    given x.n = 0
    run Set(x, -3, 0.25, 1500, true, Gold, date(2026, 12, 18), "hi", "B-7")
    expect x.n == -3
    expect x.d == 0.25
    expect x.m == 1500
    expect x.b == true
    expect x.t == Gold
    expect x.on == date(2026, 12, 18)
    expect x.s == "hi"
    expect x.id == "B-7"
  }
}
"#;
    let report = run(source, "All");
    assert_eq!(report.outcome, SimulationOutcome::Committed, "{report:?}");
}

#[test]
fn argument_kinds_must_match_parameter_kinds() {
    let with_run = |arguments: &str| {
        REFUNDS.replace(
            "run Refund(o, 300, \"damaged\")",
            &format!("run Refund({arguments})"),
        )
    };
    assert_eq!(codes(&with_run("300, 300, \"x\"")), ["MORVA3019"]);
    assert_eq!(codes(&with_run("o, refund, \"x\"")), ["MORVA3019"]);
    assert_eq!(codes(&with_run("o, 2.5, \"x\"")), ["MORVA3012"]);
    assert_eq!(codes(&with_run("o, 300, 7")), ["MORVA3012"]);
    assert_eq!(codes(&with_run("o, 300")), ["MORVA3007"]);
    let enum_member = REFUNDS.replace("run Close(o, Refunded)", "run Close(o, Missing)");
    assert_eq!(codes(&enum_member), ["MORVA2012"]);
}

#[test]
fn idempotency_compares_scalar_arguments_as_part_of_the_request() {
    let source = r#"system Payin {
  entity Order {
    no: Integer
    refunded: Integer
  }
  action Refund(o: Order, amount: Integer) {
    idempotency key o.no
    effects o.refunded += amount
  }
  scenario Same {
    given o.no = 1
    given o.refunded = 0
    run Refund(o, 300)
    run Refund(o, 300)
    expect o.refunded == 300
  }
  scenario Different {
    given o.no = 1
    given o.refunded = 0
    run Refund(o, 300)
    run Refund(o, 200)
    expect o.refunded == 300
  }
}
"#;
    let decision = |report: &SimulationReport, index: usize| {
        report.steps[index]
            .idempotency
            .as_ref()
            .expect("keyed")
            .decision
    };
    let same = run(source, "Same");
    assert_eq!(
        decision(&same, 1),
        IdempotencyDecision::Replayed { first_step: 1 }
    );
    let different = run(source, "Different");
    assert_eq!(
        decision(&different, 1),
        IdempotencyDecision::Conflict { first_step: 1 }
    );
    assert!(
        different
            .failure
            .as_ref()
            .expect("conflict")
            .message
            .contains("amount was 300 and is now 200")
    );
}
