//! DKS-1312: variable products and variable divisors stay executable, are
//! always reported with MORVA5004 (advisory, never blocking, also under
//! --strict), and never feed the static contradiction checker.

use morva_core::{CheckMode, Criticality, NoticeKind, analyze, capabilities, check, parse};

fn notices(body: &str) -> Vec<(&'static str, String)> {
    let source = format!(
        "system Fees {{\n  entity Order {{\n    amount: Integer\n    bp: Integer\n    fee: Integer\n  }}\n  action Charge(o: Order) {{\n{body}\n  }}\n}}\n"
    );
    let document = parse(&source).expect("valid syntax");
    let report = analyze(&document);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    report
        .notices
        .iter()
        .map(|notice| {
            (
                notice.code,
                source[notice.span.start..notice.span.end].to_owned(),
            )
        })
        .collect()
}

#[test]
fn variable_products_and_divisors_are_reported() {
    assert_eq!(
        notices("    effects o.fee = o.amount * o.bp"),
        [("MORVA5004", "o.amount * o.bp".to_owned())]
    );
    assert_eq!(
        notices("    effects o.fee = div_floor(o.amount, o.bp)"),
        [("MORVA5004", "div_floor(o.amount, o.bp)".to_owned())]
    );
    assert_eq!(
        notices("    effects o.fee = prorate_trunc(o.amount, o.bp, 100)"),
        [("MORVA5004", "prorate_trunc(o.amount, o.bp, 100)".to_owned())]
    );
    assert_eq!(
        notices("    requires div_floor(o.amount * o.bp, 10000) >= 0"),
        [("MORVA5004", "o.amount * o.bp".to_owned())]
    );
}

#[test]
fn constant_coefficients_and_divisors_stay_linear() {
    assert!(notices("    effects o.fee = o.amount * 3 + 2 * o.bp").is_empty());
    assert!(notices("    effects o.fee = div_half_up(o.amount * 25, 10000)").is_empty());
    assert!(notices("    effects o.fee = prorate_trunc(o.amount, 3, 7)").is_empty());
}

#[test]
fn the_notice_is_advisory_and_never_blocks_strict_mode() {
    let source = include_str!("../../../examples/settlement-fee.morva");
    let report = analyze(&parse(source).expect("valid syntax"));
    let non_linear = report
        .notices
        .iter()
        .filter(|notice| notice.code == "MORVA5004")
        .collect::<Vec<_>>();
    assert!(!non_linear.is_empty());
    for notice in non_linear {
        assert_eq!(notice.criticality(), Criticality::Advisory);
        assert!(!notice.kind.is_unmodeled());
        assert!(matches!(
            notice.kind,
            NoticeKind::NonLinearArithmetic { .. }
        ));
    }
    assert!(report.passes(CheckMode::Strict));
}

#[test]
fn non_linear_terms_never_produce_contradiction_facts() {
    let source = "system Fees {\n  entity Order {\n    amount: Integer\n    bp: Integer\n  }\n  action Charge(o: Order) {\n    requires o.amount * o.bp == 1\n    requires o.amount * o.bp == 2\n  }\n}\n";
    assert!(check(&parse(source).expect("valid syntax")).is_empty());
}

#[test]
fn capabilities_list_non_linear_arithmetic_as_executable_and_advisory() {
    let inventory = capabilities();
    let item = inventory
        .construct_support
        .iter()
        .find(|item| item.construct.starts_with("non-linear arithmetic"))
        .expect("listed");
    assert_eq!(item.level.as_str(), "executable");
    assert_eq!(item.criticality, Criticality::Advisory);
}
