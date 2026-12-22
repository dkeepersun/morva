//! DKS-1195: multi-run scenarios, per-step expects and committed snapshots,
//! the first failing step, and `dispatch` for event-sequence replay.

use std::collections::BTreeMap;

use morva_core::{
    CheckMode, SimulationOutcome, SimulationPhase, Value, check, parse, simulate,
    simulate_with_mode,
};

fn checked(source: &str) -> morva_core::Document {
    let document = parse(source).expect("valid syntax");
    let diagnostics = check(&document);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    document
}

fn codes(source: &str) -> Vec<&'static str> {
    check(&parse(source).expect("valid syntax"))
        .into_iter()
        .map(|item| item.code)
        .collect()
}

fn integer(state: &BTreeMap<String, Value>, path: &str) -> i64 {
    match state.get(path) {
        Some(Value::Integer(value)) => *value,
        other => panic!("{path} is {other:?}"),
    }
}

const COUNTER: &str = "system S {
  entity Box { n: Integer }
  action Inc(b: Box) {
    effects b.n += 1
  }
  action Dec(b: Box) {
    requires b.n > 0
    effects b.n -= 1
  }
  dispatch Step(b: Box) { Inc, Dec }
  scenario Trial {
    given x.n = 0
    run Inc(x)
    expect x.n == 1
    run Inc(x)
    expect x.n == 2
    run Dec(x)
    expect x.n == 1
  }
  scenario ExpectMiss {
    given x.n = 0
    run Inc(x)
    expect x.n == 1
    run Inc(x)
    expect x.n == 3
    run Inc(x)
    expect x.n == 3
  }
  scenario Rejected {
    given x.n = 1
    run Dec(x)
    expect x.n == 0
    run Dec(x)
    run Inc(x)
    expect x.n == 1
  }
  scenario Ambiguous {
    given x.n = 1
    run Step(x)
    expect x.n == 2
  }
  scenario Single {
    given x.n = 0
    run Inc(x)
    expect x.n == 1
  }
}
";

#[test]
fn every_step_starts_from_the_previous_committed_state() {
    let document = checked(COUNTER);
    let report = simulate(&document, "Trial").unwrap();
    assert_eq!(report.outcome, SimulationOutcome::Committed);
    assert_eq!(report.failed_step(), None);
    let snapshots: Vec<i64> = report
        .steps
        .iter()
        .map(|step| integer(step.committed_state(), "x.n"))
        .collect();
    assert_eq!(snapshots, [1, 2, 1]);
    assert_eq!(integer(&report.initial, "x.n"), 0);
    assert_eq!(report.action, "Dec");
    assert_eq!(report.changes.len(), 3);
}

#[test]
fn a_missed_expect_stops_at_its_step() {
    let document = checked(COUNTER);
    let report = simulate(&document, "ExpectMiss").unwrap();
    assert_eq!(report.outcome, SimulationOutcome::ExpectationFailed);
    assert_eq!(report.failed_step(), Some(2));
    assert_eq!(report.steps.len(), 2, "later runs do not execute");
    let failure = report.failure.as_ref().unwrap();
    assert_eq!(failure.phase, SimulationPhase::Expects);
    assert_eq!(integer(report.committed_state().unwrap(), "x.n"), 2);
}

#[test]
fn a_rejected_step_commits_its_own_pre_state_not_the_scenario_givens() {
    let document = checked(COUNTER);
    let report = simulate(&document, "Rejected").unwrap();
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert_eq!(report.failed_step(), Some(2));
    assert_eq!(integer(&report.initial, "x.n"), 1);
    assert_eq!(integer(report.committed_state().unwrap(), "x.n"), 0);
    assert_eq!(report.steps[1].outcome, SimulationOutcome::Rejected);
}

#[test]
fn a_single_run_scenario_is_one_step_with_unchanged_top_level_fields() {
    let document = checked(COUNTER);
    let report = simulate(&document, "Single").unwrap();
    assert_eq!(report.steps.len(), 1);
    assert_eq!(report.action, "Inc");
    let phases: Vec<_> = report.phases.iter().map(|item| item.phase).collect();
    assert_eq!(phases, SimulationPhase::ALL);
    assert_eq!(report.failed_step(), None);
}

#[test]
fn a_dispatch_with_several_enabled_handlers_rejects_the_step() {
    let document = checked(COUNTER);
    let report = simulate(&document, "Ambiguous").unwrap();
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    let failure = report.failure.unwrap();
    assert_eq!(failure.phase, SimulationPhase::Requires);
    assert!(failure.message.contains("Inc, Dec"), "{}", failure.message);
    assert_eq!(report.steps[0].action, None);
}

#[test]
fn a_dispatch_with_no_enabled_handler_rejects_the_step() {
    let source = "system S {
  entity Box { n: Integer }
  action Dec(b: Box) {
    requires b.n > 0
    effects b.n -= 1
  }
  dispatch Take(b: Box) { Dec }
  scenario Trial {
    given x.n = 0
    run Take(x)
    expect x.n == 0
  }
}
";
    let report = simulate(&checked(source), "Trial").unwrap();
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert!(report.failure.unwrap().message.contains("no handler"));
}

#[test]
fn a_handler_guard_that_cannot_be_evaluated_is_reported_not_skipped() {
    let source = "system S {
  entity Box {
    n: Integer
    m: Integer
  }
  action UsesM(b: Box) {
    requires b.m > 0
  }
  action Other(b: Box) {
    requires b.n > 0
  }
  dispatch Go(b: Box) { UsesM, Other }
  scenario Trial {
    given x.n = 1
    run Go(x)
    expect x.n == 1
  }
}
";
    let report = simulate(&checked(source), "Trial").unwrap();
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert!(report.failure.unwrap().message.contains("handler 'UsesM'"));
}

#[test]
fn dispatch_declarations_are_checked() {
    let source = "system S {
  entity A { n: Integer }
  entity B { n: Integer }
  action OnA(a: A) {}
  action OnB(b: B) {}
  dispatch Mixed(a: A) { OnA, OnB, Missing, OnA }
  dispatch Empty(a: A) {}
}
";
    let found = codes(source);
    assert!(found.contains(&"MORVA3014"), "{found:?}");
    assert!(found.contains(&"MORVA3013"), "{found:?}");
    assert!(found.contains(&"MORVA3015"), "{found:?}");
    assert_eq!(found.iter().filter(|code| **code == "MORVA3015").count(), 2);

    let collision = "system S {
  entity A { n: Integer }
  action Go(a: A) {}
  service M {
    dispatch Go(a: A) { Go }
  }
}
";
    assert!(codes(collision).contains(&"MORVA3001"));
}

#[test]
fn a_run_argument_keeps_one_entity_type_across_runs() {
    let source = "system S {
  entity A { n: Integer }
  entity B { n: Integer }
  action OnA(a: A) {}
  action OnB(b: B) {}
  scenario Trial {
    given x.n = 0
    run OnA(x)
    run OnB(x)
    expect x.n == 0
  }
}
";
    assert!(codes(source).contains(&"MORVA3016"));
}

#[test]
fn strict_mode_covers_every_dispatch_handler() {
    let source = "system S {
  entity A { n: Integer }
  action Plain(a: A) {
    requires a.n == 0
  }
  action Risky(a: A) {
    requires a.n > 0
    idempotent
  }
  dispatch Go(a: A) { Plain, Risky }
  scenario Trial {
    given x.n = 0
    run Go(x)
    expect x.n == 0
  }
}
";
    let document = parse(source).unwrap();
    assert!(simulate(&document, "Trial").unwrap().succeeded());
    let error = simulate_with_mode(&document, "Trial", CheckMode::Strict).unwrap_err();
    assert_eq!(error.code, "MORVA4004");
}

/// Independent oracle for the payout machine: a timeout settles nothing, the
/// first final signal settles the money, and a contradicting later final
/// signal raises a review. Returns held, paid, released, review.
fn oracle(events: &str, amount: i64) -> [i64; 4] {
    let finals: Vec<char> = events.chars().filter(|event| *event != 'T').collect();
    let first = finals.first().copied();
    [
        if first.is_none() { amount } else { 0 },
        if first == Some('S') { amount } else { 0 },
        if first == Some('F') { amount } else { 0 },
        i64::from(finals.iter().any(|event| Some(*event) != first)),
    ]
}

fn money(state: &BTreeMap<String, Value>, path: &str) -> i64 {
    match state.get(path) {
        Some(Value::Money { minor, .. }) => *minor,
        other => panic!("{path} is {other:?}"),
    }
}

fn review(state: &BTreeMap<String, Value>) -> i64 {
    match state.get("b.status") {
        Some(Value::Enum { member, .. }) => i64::from(member.starts_with("Review")),
        other => panic!("status is {other:?}"),
    }
}

#[test]
fn replays_all_1092_payout_event_sequences_natively() {
    let example = include_str!("../../../examples/payout-replay.morva");
    let body = example.trim_end().strip_suffix('}').expect("system block");
    let mut sequences = Vec::new();
    for length in 1..=6u32 {
        for code in 0..3usize.pow(length) {
            let mut value = code;
            let mut events = String::new();
            for _ in 0..length {
                events.push(['T', 'S', 'F'][value % 3]);
                value /= 3;
            }
            sequences.push(events);
        }
    }
    assert_eq!(sequences.len(), 1092);
    for events in &sequences {
        let runs: String = events
            .chars()
            .map(|event| {
                let name = match event {
                    'T' => "Timeout",
                    'S' => "Success",
                    _ => "Failure",
                };
                format!("    run {name}(b)\n    expect b.amount == 33\n")
            })
            .collect();
        let source = format!(
            "{body}  scenario Replay {{
    given b.status = Held
    given b.amount = 33
    given b.held = 33
    given b.paid = 0
    given b.released = 0
{runs}  }}
}}
"
        );
        let report = simulate(&checked(&source), "Replay").unwrap();
        assert_eq!(report.outcome, SimulationOutcome::Committed, "{events}");
        assert_eq!(report.steps.len(), events.len());
        for (index, step) in report.steps.iter().enumerate() {
            let state = step.committed_state();
            let actual = [
                money(state, "b.held"),
                money(state, "b.paid"),
                money(state, "b.released"),
                review(state),
            ];
            assert_eq!(
                actual,
                oracle(&events[..=index], 33),
                "{events} step {}",
                index + 1
            );
        }
    }
}
