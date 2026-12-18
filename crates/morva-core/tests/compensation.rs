//! DKS-1199: an interrupted payout of 33 at three points, each with both
//! final verdicts; contradicting evidence goes to review and blocks a new
//! attempt; repeated events are replayed, never disposed twice.

use morva_core::{
    IdempotencyDecision, SimulationOutcome, SimulationReport, Value, check, parse, simulate,
};

const PAYOUT: &str = include_str!("../../../examples/payout-compensation.morva");

fn run(scenario: &str) -> SimulationReport {
    let document = parse(PAYOUT).expect("valid syntax");
    let diagnostics = check(&document);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    simulate(&document, scenario).expect("scenario selected")
}

/// held, paid, released, status of a committed state.
fn funds(state: &std::collections::BTreeMap<String, Value>) -> (i64, i64, i64, String) {
    let minor = |path: &str| match &state[path] {
        Value::Money { minor, .. } => *minor,
        other => panic!("{path} is {other:?}"),
    };
    (
        minor("p.held"),
        minor("p.paid"),
        minor("p.released"),
        state["p.status"].to_string(),
    )
}

#[test]
fn every_interruption_point_settles_once_for_both_verdicts() {
    for (scenario, expected) in [
        ("AfterIntentSuccess", (0, 33, 0, "Paid")),
        ("AfterIntentFailure", (0, 0, 33, "Released")),
        ("AfterChannelSuccess", (0, 33, 0, "Paid")),
        ("AfterChannelFailure", (0, 0, 33, "Released")),
        ("AfterConfirmSuccess", (0, 33, 0, "Paid")),
        ("AfterConfirmFailure", (0, 0, 33, "Released")),
    ] {
        let report = run(scenario);
        assert!(report.succeeded(), "{scenario}: {:?}", report.failure);
        let (held, paid, released, status) = funds(report.committed_state().unwrap());
        assert_eq!(
            (held, paid, released, status.as_str()),
            expected,
            "{scenario}"
        );
    }
}

#[test]
fn the_hold_survives_a_restart_and_a_failure_hint() {
    let report = run("AfterChannelSuccess");
    // Steps: Submit, Restart, Settle(hint), Settle(ok).
    let after_restart = funds(report.steps[1].committed_state());
    assert_eq!(after_restart, (33, 0, 0, "Unknown".to_owned()));
    let after_hint = funds(report.steps[2].committed_state());
    assert_eq!(after_hint, (33, 0, 0, "Unknown".to_owned()));
    assert_eq!(report.steps[2].action.as_deref(), Some("Hint"));
}

#[test]
fn a_repeated_callback_after_confirmation_is_replayed() {
    for scenario in ["AfterConfirmSuccess", "AfterConfirmFailure"] {
        let report = run(scenario);
        let last = report.steps.last().unwrap();
        assert_eq!(
            last.idempotency.as_ref().unwrap().decision,
            IdempotencyDecision::Replayed { first_step: 2 },
            "{scenario}"
        );
        assert!(last.changes.is_empty());
        assert_eq!(report.steps[2].action.as_deref(), Some("RestartSettled"));
    }
}

#[test]
fn contradicting_evidence_goes_to_review_and_blocks_a_new_attempt() {
    let report = run("ContradictionBlocksRetry");
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert_eq!(report.failed_step(), Some(3));
    let committed = funds(report.committed_state().unwrap());
    assert_eq!(committed, (0, 33, 0, "ReviewPaid".to_owned()));
    // Without review a released attempt may start again.
    let retry = run("RetryAfterRelease");
    assert!(retry.succeeded(), "{:?}", retry.failure);
    assert_eq!(funds(retry.committed_state().unwrap()).0, 33);
}

#[test]
fn the_same_event_id_with_another_verdict_is_a_conflict() {
    let report = run("ConflictingDuplicate");
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert_eq!(
        report.steps[1].idempotency.as_ref().unwrap().decision,
        IdempotencyDecision::Conflict { first_step: 1 }
    );
    assert_eq!(funds(report.committed_state().unwrap()).1, 33);
}

#[test]
fn removing_the_event_key_lets_a_late_duplicate_dispose_twice() {
    // Mutation check: without idempotency keys, a forged failure with the same
    // event id is accepted as new evidence and the payout goes to review.
    let source = PAYOUT.replace("    idempotency key e.id\n", "");
    let document = parse(&source).expect("syntax");
    assert!(check(&document).is_empty());
    let report = simulate(&document, "ConflictingDuplicate").expect("scenario");
    assert!(report.succeeded());
    assert_eq!(
        funds(report.committed_state().unwrap()).3,
        "ReviewPaid",
        "the guarantee really comes from the key"
    );
}
