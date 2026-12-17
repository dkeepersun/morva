//! DKS-1186: a simulation run is a trial. Only an accepted transition is
//! committed; a business failure keeps its attempted trace for diagnosis but
//! commits the unchanged pre-state, and a missed `expect` is reported apart
//! from business failures.

use std::collections::BTreeMap;

use morva_core::{SimulationOutcome, SimulationPhase, Value, check, parse, simulate};

fn run(source: &str) -> morva_core::SimulationReport {
    let document = parse(source).expect("valid syntax");
    assert!(check(&document).is_empty());
    simulate(&document, "Trial").expect("scenario selected")
}

/// Release batch: matures 7 days after `start`, inclusive.
fn release(day: u32, expect: &str) -> String {
    format!(
        "system Finance {{
entity Batch {{
day: Integer
start: Integer
held: Integer
paid: Integer
}}
action Apply(b: Batch) {{
effects b.start += 7
effects b.paid += b.held
effects b.held = 0
ensures b.day >= b.start
}}
scenario Trial {{
given b.day = {day}
given b.start = 0
given b.held = 70
given b.paid = 0
run Apply(b)
expect {expect}
}}
}}
"
    )
}

fn integer(report: &BTreeMap<String, Value>, path: &str) -> i64 {
    match report[path] {
        Value::Integer(value) => value,
        ref other => panic!("{path} is {other:?}"),
    }
}

#[test]
fn postcondition_failure_keeps_the_trace_but_commits_the_pre_state() {
    let report = run(&release(6, "b.paid == 70"));
    assert!(!report.succeeded());
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert!(!report.action_committed());
    assert_eq!(
        report.failure.as_ref().unwrap().phase,
        SimulationPhase::Ensures
    );
    // The diagnostic trace still shows the attempted release...
    assert_eq!(integer(&report.state, "b.paid"), 70);
    assert_eq!(report.changes.len(), 3);
    // ...but the only readable state is the untouched pre-state.
    let committed = report.committed_state().expect("pre-state exists");
    assert_eq!(committed, &report.initial);
    assert_eq!(integer(committed, "b.paid"), 0);
    assert_eq!(integer(committed, "b.held"), 70);
    assert_eq!(integer(committed, "b.start"), 0);
}

#[test]
fn matured_batch_on_day_seven_commits_the_release() {
    let report = run(&release(7, "b.paid == 70"));
    assert!(report.succeeded());
    assert_eq!(report.outcome, SimulationOutcome::Committed);
    let committed = report.committed_state().unwrap();
    assert_eq!(integer(committed, "b.paid"), 70);
    assert_eq!(integer(committed, "b.held"), 0);
    assert_eq!(integer(&report.initial, "b.held"), 70);
}

#[test]
fn missed_expectation_is_not_a_business_failure() {
    let report = run(&release(7, "b.paid == 71"));
    assert!(!report.succeeded());
    assert_eq!(report.outcome, SimulationOutcome::ExpectationFailed);
    assert_eq!(
        report.failure.as_ref().unwrap().phase,
        SimulationPhase::Expects
    );
    assert!(report.action_committed());
    assert_eq!(integer(report.committed_state().unwrap(), "b.paid"), 70);
}

#[test]
fn precondition_failure_commits_the_pre_state_without_effects() {
    let source = release(6, "b.paid == 70").replace(
        "effects b.start += 7",
        "requires b.day >= 7\neffects b.start += 7",
    );
    let report = run(&source);
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert_eq!(
        report.failure.as_ref().unwrap().phase,
        SimulationPhase::Requires
    );
    assert!(report.changes.is_empty());
    assert_eq!(report.committed_state().unwrap(), &report.initial);
}

#[test]
fn overflow_midway_through_effects_rolls_back_earlier_effects() {
    let source = "system Finance {
entity Batch {
a: Integer
b: Integer
}
action Apply(x: Batch) {
effects x.a += 1
effects x.b += 9223372036854775807
}
scenario Trial {
given x.a = 0
given x.b = 1
run Apply(x)
expect x.a == 1
}
}
";
    let report = run(source);
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert_eq!(
        report.failure.as_ref().unwrap().phase,
        SimulationPhase::Effects
    );
    // The first effect was attempted and is visible in the trace only.
    assert_eq!(integer(&report.state, "x.a"), 1);
    let committed = report.committed_state().unwrap();
    assert_eq!(integer(committed, "x.a"), 0);
    assert_eq!(integer(committed, "x.b"), 1);
}

#[test]
fn final_invariant_failure_rolls_back_every_effect() {
    let source = "system Finance {
entity Account {
balance: Integer
reserved: Integer
invariant balance >= reserved
}
action Reserve(a: Account) {
effects a.reserved += 50
effects a.balance -= 10
}
scenario Trial {
given a.balance = 40
given a.reserved = 0
run Reserve(a)
expect a.reserved == 50
}
}
";
    let report = run(source);
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert_eq!(
        report.failure.as_ref().unwrap().phase,
        SimulationPhase::FinalInvariants
    );
    let committed = report.committed_state().unwrap();
    assert_eq!(integer(committed, "a.balance"), 40);
    assert_eq!(integer(committed, "a.reserved"), 0);
    assert_eq!(integer(&report.state, "a.balance"), 30);
}

#[test]
fn invalid_givens_commit_nothing() {
    let source = release(7, "b.paid == 70")
        .replace("given b.paid = 0", "given b.paid = 0\ngiven b.paid = 1");
    let report = run(&source);
    assert_eq!(report.outcome, SimulationOutcome::InvalidScenario);
    assert!(report.committed_state().is_none());
    assert!(!report.action_committed());
}
