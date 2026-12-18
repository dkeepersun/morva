//! DKS-1198: `idempotency key` executes. Same key and same request replays
//! the first committed result; same key and a different request is a
//! conflict; another tenant is another key.

use morva_core::{
    CheckMode, IdempotencyDecision, SimulationOutcome, SimulationReport, Value, check, parse,
    simulate, simulate_with_mode,
};

const PAYIN: &str = include_str!("../../../examples/idempotent-payin.morva");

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

fn decisions(report: &SimulationReport) -> Vec<IdempotencyDecision> {
    report
        .steps
        .iter()
        .map(|step| step.idempotency.as_ref().expect("keyed").decision)
        .collect()
}

fn minor(report: &SimulationReport, path: &str) -> i64 {
    match report.committed_state().expect("committed")[path] {
        Value::Money { minor, .. } => minor,
        ref other => panic!("{path} is {other:?}"),
    }
}

#[test]
fn same_key_same_request_replays_without_booking_again() {
    let report = run(PAYIN, "Replay");
    assert!(report.succeeded(), "{:?}", report.failure);
    assert_eq!(
        decisions(&report),
        [
            IdempotencyDecision::First,
            IdempotencyDecision::Replayed { first_step: 1 }
        ]
    );
    assert!(report.steps[1].changes.is_empty());
    assert_eq!(minor(&report, "w.balance"), 500);
    assert_eq!(
        report.steps[0].idempotency.as_ref().unwrap().key,
        ["T1", "1001"]
    );
}

#[test]
fn same_key_different_request_is_rejected_and_names_the_difference() {
    let report = run(PAYIN, "Conflict");
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert_eq!(report.failed_step(), Some(2));
    assert_eq!(
        decisions(&report),
        [
            IdempotencyDecision::First,
            IdempotencyDecision::Conflict { first_step: 1 }
        ]
    );
    let message = report.failure.as_ref().unwrap().message.clone();
    assert!(
        message.contains("r.amount was 500 PHP and is now 800 PHP"),
        "{message}"
    );
    assert_eq!(minor(&report, "w.balance"), 500, "the first booking stands");
}

#[test]
fn another_tenant_with_the_same_order_number_is_another_key() {
    let report = run(PAYIN, "OtherTenant");
    assert!(report.succeeded(), "{:?}", report.failure);
    assert_eq!(
        decisions(&report),
        [IdempotencyDecision::First, IdempotencyDecision::First]
    );
    assert_eq!(minor(&report, "w.balance"), 1000);
}

#[test]
fn a_rejected_attempt_does_not_take_the_key() {
    let report = run(PAYIN, "RejectedNotRecorded");
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert_eq!(decisions(&report), [IdempotencyDecision::NotRecorded]);
}

#[test]
fn fields_the_action_writes_are_not_part_of_the_request() {
    // `booked` is written by the action, so a retry that sees booked = true
    // still matches the first request.
    let source = "system S {
  entity Req {
    id: Integer
    amount: Integer
    booked: Boolean
  }
  action Book(r: Req) {
    idempotency key r.id
    requires r.booked == false
    effects r.booked = true
  }
  scenario Twice {
    given r.id = 1
    given r.amount = 5
    given r.booked = false
    run Book(r)
    run Book(r)
    expect r.booked == true
  }
}";
    let report = run(source, "Twice");
    assert!(report.succeeded(), "{:?}", report.failure);
    assert_eq!(
        decisions(&report),
        [
            IdempotencyDecision::First,
            IdempotencyDecision::Replayed { first_step: 1 }
        ]
    );
}

#[test]
fn strict_mode_accepts_the_executed_key_but_still_blocks_the_soft_form() {
    let executed = parse(PAYIN).expect("syntax");
    assert!(simulate_with_mode(&executed, "Replay", CheckMode::Strict).is_ok());
    let soft = PAYIN.replace(
        "idempotency key r.tenant, r.order_no",
        "idempotent by r.tenant",
    );
    let soft = parse(&soft).expect("syntax");
    let error = simulate_with_mode(&soft, "Replay", CheckMode::Strict).expect_err("blocked");
    assert_eq!(error.code, "MORVA4004");
    // Without the executable key the retry books twice: the guarantee the
    // soft form only claims.
    let report = simulate(&soft, "Replay").expect("scenario");
    assert_eq!(report.outcome, SimulationOutcome::ExpectationFailed);
}

#[test]
fn keys_must_be_scalar_parameter_fields_and_handlers_must_agree() {
    let base = "system S {
  entity Req {
    id: Integer
    other: Req2
  }
  entity Req2 { id: Integer }
  action A(r: Req) {
    KEY
  }
}";
    let with = |key: &str| codes(&base.replace("KEY", key));
    assert!(with("idempotency key r.id").is_empty());
    assert_eq!(with("idempotency key r"), vec!["MORVA2035"]);
    assert_eq!(with("idempotency key r.other"), vec!["MORVA2035"]);
    assert_eq!(with("idempotency key x.id"), vec!["MORVA2035"]);
    assert_eq!(
        with("idempotency key r.id\n    idempotency key r.id"),
        vec!["MORVA1028"]
    );

    let dispatch = "system S {
  entity E {
    id: Integer
    n: Integer
  }
  action One(e: E) {
    idempotency key e.id
    requires e.n == 0
  }
  action Two(e: E) {
    KEY
    requires e.n == 1
  }
  dispatch Event(e: E) { One, Two }
}";
    assert!(codes(&dispatch.replace("KEY", "idempotency key e.id")).is_empty());
    assert_eq!(codes(&dispatch.replace("KEY", "")), vec!["MORVA3017"]);
    assert_eq!(
        codes(&dispatch.replace("KEY", "idempotency key e.n")),
        vec!["MORVA3017"]
    );
}
