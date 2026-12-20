//! DKS-1493. first_step identifies the original command, not a snapshot
//! to restore. Response serialization belongs to the caller.
use morva_core::{
    CheckMode, IdempotencyDecision as Decision, SimulationOutcome as Outcome, Value, parse,
    simulate_with_mode,
};

fn exercise(amount: i64, expected: Decision, outcome: Outcome) {
    let src = r#"
system ReplayProgress {
  entity Record {
    total: Integer
    progress: Integer
  }
  entity Input {
    number: Integer
    amount: Integer
  }
  action Apply(o: Record, r: Input) {
    idempotency key r.number
    effects o.total += r.amount
  }
  action Advance(o: Record) {
    effects o.progress += 1
  }
  scenario Probe {
    given o.total = 0
    given o.progress = 0
    given r.number = 42
    given r.amount = 100
    given copy.number = 42
    given copy.amount = AMOUNT
    run Apply(o, r)
    run Advance(o)
    expect o.progress == 1
    run Apply(o, copy)
  }
}
"#
    .replace("AMOUNT", &amount.to_string());
    let doc = parse(&src).unwrap();
    let result = simulate_with_mode(&doc, "Probe", CheckMode::Strict).unwrap();
    assert_eq!(result.steps.len(), 3);
    let steps = &result.steps;
    assert_eq!(steps[0].outcome, Outcome::Committed);
    assert_eq!(steps[1].outcome, Outcome::Committed);
    assert_eq!(steps[0].committed_state()["o.progress"], Value::Integer(0));
    assert_eq!(steps[1].committed_state()["o.progress"], Value::Integer(1));
    assert_eq!(steps[1].committed_state()["o.total"], Value::Integer(100));
    assert_eq!(steps[2].idempotency.as_ref().unwrap().decision, expected);
    assert_eq!(steps[2].outcome, outcome);
    assert_eq!(steps[2].committed_state(), steps[1].committed_state());
}
#[test]
fn replay_keeps_intervening_progress() {
    exercise(
        100,
        Decision::Replayed { first_step: 1 },
        Outcome::Committed,
    );
}
#[test]
fn conflict_keeps_intervening_progress() {
    exercise(101, Decision::Conflict { first_step: 1 }, Outcome::Rejected);
}
