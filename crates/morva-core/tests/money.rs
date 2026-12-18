//! DKS-1189: exact money, currency, multiplication and explicitly rounded
//! division. Expected values come from the finance acceptance baseline
//! (FIN-SHARE-01, FIN-REFUND-01), never from the engine under test.

use morva_core::{
    SimulationOutcome, SimulationPhase, SimulationReport, Value, check, parse, simulate,
};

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

fn money(report: &SimulationReport, path: &str) -> i64 {
    match &report.state[path] {
        Value::Money { currency, minor } => {
            assert_eq!(currency, "PHP");
            *minor
        }
        other => panic!("{path} is {other:?}"),
    }
}

const SHARE: &str = "system Settlement {
  entity Order {
    amount: Money<PHP>
    threshold: Money<PHP>
    low_bp: Integer
    high_bp: Integer
    first_bp: Integer
    second_bp: Integer
    fee: Money<PHP>
    first: Money<PHP>
    second: Money<PHP>
    platform: Money<PHP>
  }
  action Settle(o: Order) {
    requires o.amount >= 0
    effects o.fee = div_half_up(min(o.amount, o.threshold) * o.low_bp + max(o.amount - o.threshold, 0) * o.high_bp, 10000)
    effects o.first = div_floor(o.fee * o.first_bp, 10000)
    effects o.second = div_floor(o.fee * o.second_bp, 10000)
    effects o.platform = o.fee - o.first - o.second
    ensures o.platform >= 0
  }
  scenario Trial {
    given o.amount = AMOUNT
    given o.threshold = 10000
    given o.low_bp = 300
    given o.high_bp = 200
    given o.first_bp = 2000
    given o.second_bp = 3000
    run Settle(o)
    expect EXPECT
  }
}
";

fn share(amount: i64, expect: &str) -> SimulationReport {
    run(
        &SHARE
            .replace("AMOUNT", &amount.to_string())
            .replace("EXPECT", expect),
        "Trial",
    )
}

#[test]
fn tiered_fee_and_two_level_split_are_computed_from_raw_amounts() {
    // FIN-SHARE-01 expected: [fee, first, second, platform].
    for (amount, expected) in [
        (10000, [300, 60, 90, 150]),
        (10025, [301, 60, 90, 151]),
        (15000, [400, 80, 120, 200]),
    ] {
        let report = share(amount, "o.platform >= 0");
        assert!(report.succeeded(), "{amount}: {:?}", report.failure);
        let actual =
            ["o.fee", "o.first", "o.second", "o.platform"].map(|path| money(&report, path));
        assert_eq!(actual, expected, "amount {amount}");
    }
}

#[test]
fn the_81_119_mutant_no_longer_survives() {
    let report = share(15000, "o.first == 81");
    assert_eq!(report.outcome, SimulationOutcome::ExpectationFailed);
    let report = share(15000, "o.second == 119");
    assert_eq!(report.outcome, SimulationOutcome::ExpectationFailed);
    assert!(share(15000, "o.first == 80").succeeded());
}

const REFUND: &str = "system Settlement {
  entity Refund {
    gross: Money<PHP>
    original_fee: Money<PHP>
    prior_parts: Money<PHP>
    part: Money<PHP>
    fee_refunded: Money<PHP>
    fee_refund: Money<PHP>
  }
  action RefundPart(r: Refund) {
    requires r.part > 0
    requires r.prior_parts + r.part <= r.gross
    effects r.fee_refund = prorate_half_up(r.original_fee, r.prior_parts + r.part, r.gross) - r.fee_refunded
    effects r.fee_refunded += r.fee_refund
    effects r.prior_parts += r.part
    ensures r.fee_refunded <= r.original_fee
  }
  scenario Trial {
    given r.gross = 100
    given r.original_fee = 3
    given r.prior_parts = PRIOR
    given r.part = PART
    given r.fee_refunded = REFUNDED
    run RefundPart(r)
    expect r.fee_refund >= 0
  }
}
";

/// Replays a refund sequence one native run at a time, feeding the committed
/// state of each step into the next.
fn refunds(parts: &[i64]) -> Vec<i64> {
    let (mut prior, mut refunded, mut out) = (0, 0, Vec::new());
    for part in parts {
        let source = REFUND
            .replace("PRIOR", &prior.to_string())
            .replace("PART", &part.to_string())
            .replace("REFUNDED", &refunded.to_string());
        let report = run(&source, "Trial");
        assert!(report.succeeded(), "{parts:?}: {:?}", report.failure);
        let committed = report.committed_state().unwrap();
        let read = |path: &str| match &committed[path] {
            Value::Money { minor, .. } => *minor,
            other => panic!("{other:?}"),
        };
        out.push(read("r.fee_refund"));
        prior = read("r.prior_parts");
        refunded = read("r.fee_refunded");
    }
    out
}

#[test]
fn cumulative_refund_fee_uses_the_original_snapshot() {
    // FIN-REFUND-01 expected: [[2, 1], [1, 1, 1]]; the mutant was [2, 2].
    assert_eq!(refunds(&[50, 50]), [2, 1]);
    assert_eq!(refunds(&[33, 33, 34]), [1, 1, 1]);
}

#[test]
fn over_refund_is_rejected_before_any_effect() {
    let source = REFUND
        .replace("PRIOR", "50")
        .replace("PART", "60")
        .replace("REFUNDED", "2");
    let report = run(&source, "Trial");
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert_eq!(report.failure.unwrap().phase, SimulationPhase::Requires);
}

fn calc(fields: &str, effect: &str, givens: &str) -> SimulationReport {
    let source = format!(
        "system S {{\n  entity A {{\n{fields}\n  }}\n  action Go(a: A) {{\n    effects {effect}\n  }}\n  scenario Trial {{\n{givens}\n    run Go(a)\n    expect true\n  }}\n}}\n"
    );
    run(&source, "Trial")
}

#[test]
fn rounding_modes_are_exact_at_half_boundaries_and_for_reversals() {
    let fields = "    x: Money<PHP>\n    y: Money<PHP>";
    for (function, value, expected) in [
        ("div_half_up", 5, 3),
        ("div_half_up", -5, -3),
        ("div_half_even", 5, 2),
        ("div_half_even", 7, 4),
        ("div_half_even", -5, -2),
        ("div_floor", -5, -3),
        ("div_ceil", -5, -2),
        ("div_trunc", -5, -2),
        ("div_floor", 4, 2),
    ] {
        let report = calc(
            fields,
            &format!("a.y = {function}(a.x, 2)"),
            &format!("    given a.x = {value}"),
        );
        assert!(
            report.succeeded(),
            "{function}({value}): {:?}",
            report.failure
        );
        assert_eq!(money(&report, "a.y"), expected, "{function}({value}, 2)");
    }
}

#[test]
fn negative_reversal_amounts_flow_through_prorate() {
    let report = calc(
        "    fee: Money<PHP>\n    part: Money<PHP>\n    gross: Money<PHP>\n    back: Money<PHP>",
        "a.back = prorate_half_up(a.fee, -a.part, a.gross)",
        "    given a.fee = 3\n    given a.part = 50\n    given a.gross = 100",
    );
    assert_eq!(money(&report, "a.back"), -2);
}

#[test]
fn overflow_and_runtime_division_by_zero_reject_the_action() {
    let overflow = calc(
        "    x: Money<PHP>\n    rate: Integer\n    y: Money<PHP>",
        "a.y = a.x * a.rate",
        "    given a.x = 9223372036854775807\n    given a.rate = 2",
    );
    assert_eq!(overflow.outcome, SimulationOutcome::Rejected);
    assert_eq!(overflow.failure.unwrap().message, "arithmetic overflow");

    let zero = calc(
        "    x: Money<PHP>\n    d: Integer\n    y: Money<PHP>",
        "a.y = div_half_up(a.x, a.d)",
        "    given a.x = 10\n    given a.d = 0",
    );
    assert_eq!(zero.outcome, SimulationOutcome::Rejected);
    assert_eq!(zero.failure.unwrap().message, "division by zero");
}

#[test]
fn extreme_values_survive_exact_intermediate_products() {
    // i64::MAX * 10000 overflows i64 but the rounded quotient fits.
    let report = calc(
        "    x: Money<PHP>\n    y: Money<PHP>",
        "a.y = prorate_floor(a.x, 10000, 10000)",
        "    given a.x = 9223372036854775807",
    );
    assert_eq!(money(&report, "a.y"), i64::MAX);
}

#[test]
fn decimals_are_exact_and_convert_only_through_rounding() {
    let report = calc(
        "    d: Decimal\n    e: Decimal\n    n: Integer",
        "a.n = div_half_up(a.d + a.e, 1)",
        "    given a.d = 0.1\n    given a.e = 2.4",
    );
    assert!(report.succeeded(), "{:?}", report.failure);
    assert_eq!(report.state["a.n"], Value::Integer(3));
    assert_eq!(report.state["a.d"].to_string(), "0.1");

    let source = "system S {
  entity A {
    d: Decimal
  }
  action Go(a: A) {
    requires a.d + 0.2 == 0.3
    requires a.d == 0.10
    effects a.d = a.d * 3
  }
  scenario Trial {
    given a.d = 0.1
    run Go(a)
    expect a.d == 0.3
  }
}
";
    assert!(run(source, "Trial").succeeded());
    // The probe that used to fail with MORVA3012.
    let probe = "system Finance {\nentity Batch {\nx: Decimal\n}\naction Apply(b: Batch) {\neffects b.x = b.x\n}\nscenario Trial {\ngiven b.x = 3\nrun Apply(b)\nexpect b.x == 3\n}\n}\n";
    assert!(run(probe, "Trial").succeeded());
}

#[test]
fn legacy_integer_scenarios_keep_their_results() {
    let source = "system S {
  entity A {
    n: Integer
  }
  action Go(a: A) {
    effects a.n += 2
    ensures a.n >= 3
  }
  scenario Trial {
    given a.n = 1
    run Go(a)
    expect a.n == 3
  }
}
";
    let report = run(source, "Trial");
    assert!(report.succeeded());
    assert_eq!(report.state["a.n"], Value::Integer(3));
}

fn model(fields: &str, body: &str) -> String {
    format!(
        "system S {{\n  entity A {{\n{fields}\n  }}\n  action Go(a: A) {{\n    {body}\n  }}\n}}\n"
    )
}

const TWO_CURRENCIES: &str = "    p: Money<PHP>\n    u: Money<USD>\n    n: Integer\n    d: Decimal";

#[test]
fn implicit_currency_mixing_is_rejected_statically() {
    for body in [
        "effects a.p = a.p + a.u",
        "requires a.p > a.u",
        "effects a.p = a.u",
        "effects a.p += a.u",
        "effects a.n = div_floor(a.p, a.u)",
        "effects a.p = min(a.p, a.u)",
    ] {
        assert_eq!(codes(&model(TWO_CURRENCIES, body)), ["MORVA2026"], "{body}");
    }
}

#[test]
fn numeric_types_never_convert_implicitly() {
    for body in [
        "effects a.p = a.n",
        "effects a.p = a.p + a.n",
        "effects a.d = a.n",
        "effects a.p = a.p * a.p",
        "effects a.p = a.p * a.d",
        "requires a.p > a.n",
    ] {
        let found = codes(&model(TWO_CURRENCIES, body));
        assert_eq!(found.len(), 1, "{body}: {found:?}");
        assert!(
            ["MORVA2014", "MORVA2015", "MORVA2016", "MORVA2027"].contains(&found[0]),
            "{body}: {found:?}"
        );
    }
    // Integer constants are amounts in the context of the other operand.
    for body in [
        "effects a.p = a.p + 5",
        "effects a.p = -300",
        "requires a.p >= 0",
        "effects a.p = a.p * a.n",
        "effects a.d = a.d - 1",
    ] {
        assert!(codes(&model(TWO_CURRENCIES, body)).is_empty(), "{body}");
    }
}

#[test]
fn division_needs_an_explicit_rounding_function_and_a_non_zero_divisor() {
    assert_eq!(
        codes(&model(TWO_CURRENCIES, "effects a.n = a.n / 2")),
        ["MORVA1027"]
    );
    assert_eq!(
        codes(&model(TWO_CURRENCIES, "effects a.n = div_floor(a.n, 0)")),
        ["MORVA2030"]
    );
    assert_eq!(
        codes(&model(TWO_CURRENCIES, "effects a.n = divide(a.n, 2)")),
        ["MORVA2028"]
    );
    assert_eq!(
        codes(&model(TWO_CURRENCIES, "effects a.n = div_floor(a.n)")),
        ["MORVA2029"]
    );
}

#[test]
fn money_types_require_a_valid_currency() {
    assert_eq!(
        codes(&model("    p: Money<php>", "requires a.p >= 0")),
        ["MORVA2025"]
    );
    assert_eq!(
        codes(&model("    p: Money", "requires a.p >= 0")).first(),
        Some(&"MORVA2025")
    );
}

#[test]
fn arithmetic_precedence_and_leading_groups_parse_as_expected() {
    let fields = "    x: Integer\n    y: Integer";
    let report = calc(fields, "a.y = a.x + 2 * 3", "    given a.x = 1");
    assert_eq!(report.state["a.y"], Value::Integer(7));
    let report = calc(fields, "a.y = (a.x + 2) * 3", "    given a.x = 1");
    assert_eq!(report.state["a.y"], Value::Integer(9));
    let report = calc(fields, "a.y = a.x - (2 - 3)", "    given a.x = 1");
    assert_eq!(report.state["a.y"], Value::Integer(2));
    assert!(codes(&model(fields, "requires (a.x + 1) * 2 > 0")).is_empty());
    assert!(codes(&model(fields, "requires (a.x > 0) || a.y > 0")).is_empty());
}

/// DKS-1193: an audit recomputes fee and shares from the raw amount. The
/// 81/119 split keeps conservation (81 + 119 + 200 = 400) but breaks the
/// floor rule for the 20% share, and the audit rejects it there.
#[test]
fn audit_rejects_a_conserving_split_that_breaks_the_ratio() {
    let source = include_str!("../../../examples/settlement-fee.morva");
    let document = parse(source).expect("valid syntax");
    assert!(check(&document).is_empty());
    let accepted = simulate(&document, "AuditAccepts400").expect("scenario");
    assert!(accepted.succeeded(), "{:?}", accepted.failure);
    let rejected = simulate(&document, "AuditRejects81And119").expect("scenario");
    assert_eq!(rejected.outcome, SimulationOutcome::Rejected);
    let failure = rejected.failure.expect("failure");
    assert_eq!(failure.phase, SimulationPhase::Requires);
    assert_eq!(
        &source[failure.span.start..failure.span.end],
        "o.first == div_floor(o.fee * o.first_bp, 10000)"
    );
    let low = simulate(&document, "TierFee10025").expect("scenario");
    assert!(low.succeeded(), "{:?}", low.failure);
}
