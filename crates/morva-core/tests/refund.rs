//! DKS-1191: partial refunds on the settled fee snapshot, cumulative
//! rounding, and the rejected paths (examples/payin-refund.morva).

use morva_core::{SimulationOutcome, Value, check, parse, simulate};

const EXAMPLE: &str = include_str!("../../../examples/payin-refund.morva");

fn document() -> morva_core::Document {
    let document = parse(EXAMPLE).expect("valid syntax");
    let diagnostics = check(&document);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    document
}

fn minor(report: &morva_core::SimulationReport, path: &str) -> i64 {
    match report.committed_state().and_then(|state| state.get(path)) {
        Some(Value::Money { minor, .. }) => *minor,
        other => panic!("{path} is {other:?}"),
    }
}

#[test]
fn cumulative_refunds_give_back_the_whole_fee() {
    let document = document();
    for scenario in [
        "PayHubThreeParts",
        "PayHubSmallThenRest",
        "V1HalfUpThirds",
        "V1HalfUpHalves",
        "TruncThirds",
        "TruncHalves",
    ] {
        let report = simulate(&document, scenario).unwrap();
        assert_eq!(report.outcome, SimulationOutcome::Committed, "{scenario}");
        assert_eq!(
            minor(&report, "o.fee_back"),
            minor(&report, "o.fee"),
            "{scenario}"
        );
        assert_eq!(
            minor(&report, "o.merchant_debit"),
            minor(&report, "o.paid") - minor(&report, "o.fee"),
            "{scenario}"
        );
    }
}

#[test]
fn the_rate_after_settlement_does_not_reach_the_order() {
    let report = simulate(&document(), "PayHubThreeParts").unwrap();
    assert_eq!(report.outcome, SimulationOutcome::Committed);
    assert_eq!(minor(&report, "o.fee"), 30000);
    assert_eq!(minor(&report, "r3.fee_back"), 10200);
}

#[test]
fn duplicate_and_excess_refunds_are_rejected_at_the_step() {
    let document = document();
    for (scenario, step) in [
        ("RejectDuplicate", 2),
        ("RejectOverPaid", 2),
        ("RejectFeeOverCharged", 1),
    ] {
        let report = simulate(&document, scenario).unwrap();
        assert_eq!(report.outcome, SimulationOutcome::Rejected, "{scenario}");
        assert_eq!(report.failed_step(), Some(step), "{scenario}");
    }
    let duplicate = simulate(&document, "RejectDuplicate").unwrap();
    assert_eq!(minor(&duplicate, "o.refunded"), 10);
}
