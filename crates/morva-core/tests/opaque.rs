//! DKS-1309: `opaque "reason"` admits a business rule the model does not
//! express. It is always reported, its contract is still checked, `--strict`
//! rejects it, and any scenario that runs it fails instead of passing.

use morva_core::{
    AnalysisReport, CheckMode, Criticality, Declaration, NoticeKind, SimulationOutcome, analyze,
    capabilities, check, parse, simulate, simulate_with_mode,
};

const TAX: &str = r#"system Shop {
  entity Order {
    total: Integer
    tax: Integer
  }
  action ComputeTax(order: Order) {
    requires order.total > 0
    ensures order.tax >= 0
    opaque "税率按属地规则表计算，不在模型内求解" {
      hint: tax_engine
    }
  }
  action Close(order: Order) {
    effects order.total = 0
  }
  scenario Tax {
    given order.total = 10
    given order.tax = 0
    run ComputeTax(order)
    expect order.tax >= 0
  }
  scenario Closing {
    given order.total = 10
    run Close(order)
    expect order.total == 0
  }
}
"#;

fn report(source: &str) -> AnalysisReport {
    analyze(&parse(source).expect("valid syntax"))
}

fn syntax_codes(source: &str) -> Vec<&'static str> {
    parse(source)
        .expect_err("syntax error")
        .into_iter()
        .map(|item| item.code)
        .collect()
}

#[test]
fn opaque_rule_keeps_the_reason_and_spans_keyword_through_reason() {
    let document = parse(TAX).expect("valid syntax");
    let Declaration::System(system) = &document.declarations[0] else {
        panic!("system")
    };
    let action = system
        .declarations
        .iter()
        .find_map(|item| match item {
            Declaration::Action(action) if action.name.text == "ComputeTax" => Some(action),
            _ => None,
        })
        .expect("action");
    assert_eq!(action.opaque_rules.len(), 1);
    let rule = &action.opaque_rules[0];
    assert_eq!(rule.reason, "税率按属地规则表计算，不在模型内求解");
    assert_eq!(
        &TAX[rule.span.start..rule.span.end],
        "opaque \"税率按属地规则表计算，不在模型内求解\""
    );
    assert!(action.soft_behaviors.is_empty());
}

#[test]
fn check_reports_every_opaque_rule_as_a_critical_notice() {
    let report = report(TAX);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.notices.len(), 1);
    let notice = &report.notices[0];
    assert_eq!(notice.code, "MORVA5003");
    assert_eq!(notice.criticality(), Criticality::Critical);
    assert!(notice.message.contains("ComputeTax"));
    assert_eq!(
        notice.kind,
        NoticeKind::OpaqueRule {
            action: "ComputeTax".to_owned(),
            reason: "税率按属地规则表计算，不在模型内求解".to_owned(),
        }
    );
    assert!(report.passes(CheckMode::Compatible));
    assert!(!report.passes(CheckMode::Strict));
}

#[test]
fn the_contract_around_an_opaque_rule_is_still_checked() {
    let source = TAX.replace("ensures order.tax >= 0", "ensures order.missing >= 0");
    let codes: Vec<_> = check(&parse(&source).expect("valid syntax"))
        .into_iter()
        .map(|item| item.code)
        .collect();
    assert!(!codes.is_empty(), "unknown field must still be reported");
}

#[test]
fn a_scenario_running_an_opaque_action_fails_in_every_mode() {
    let document = parse(TAX).expect("valid syntax");
    for mode in [CheckMode::Compatible, CheckMode::Strict] {
        let failure = simulate_with_mode(&document, "Tax", mode).expect_err("not simulatable");
        assert_eq!(failure.code, "MORVA4005", "{mode:?}");
        assert!(failure.message.contains("税率按属地规则表"));
        assert_eq!(&TAX[failure.span.start..failure.span.start + 6], "opaque");
    }
}

#[test]
fn scenarios_that_do_not_run_the_opaque_action_still_simulate() {
    let document = parse(TAX).expect("valid syntax");
    let report = simulate(&document, "Closing").expect("simulatable");
    assert_eq!(report.outcome, SimulationOutcome::Committed, "{report:?}");
}

#[test]
fn an_opaque_handler_makes_its_dispatch_unsimulatable() {
    let source = r#"system Payout {
  enum Status {
    Held
    Paid
  }
  entity Attempt { status: Status }
  action Settle(a: Attempt) {
    requires a.status == Held
    effects a.status = Paid
    opaque "bank-side reconciliation"
  }
  action Ignore(a: Attempt) {
    requires a.status == Paid
  }
  dispatch Success(a: Attempt) { Settle, Ignore }
  scenario Replay {
    given a.status = Paid
    run Success(a)
    expect a.status == Paid
  }
}
"#;
    let document = parse(source).expect("valid syntax");
    assert!(check(&document).is_empty());
    let failure = simulate(&document, "Replay").expect_err("handler is opaque");
    assert_eq!(failure.code, "MORVA4005");
}

#[test]
fn malformed_opaque_rules_are_syntax_errors() {
    let wrap = |item: &str| {
        format!(
            "system Shop {{\n  entity Order {{ total: Integer }}\n  action A(o: Order) {{\n    {item}\n  }}\n}}\n"
        )
    };
    assert_eq!(syntax_codes(&wrap("opaque")), ["MORVA1032"]);
    assert_eq!(syntax_codes(&wrap("opaque tax_engine")), ["MORVA1032"]);
    assert_eq!(syntax_codes(&wrap("opaque \"  \"")), ["MORVA1032"]);
    assert_eq!(syntax_codes(&wrap("opaque \"unterminated")), ["MORVA1030"]);
    assert_eq!(
        syntax_codes(&wrap("opaque \"bad \\q escape\"")),
        ["MORVA1031"]
    );
    assert_eq!(syntax_codes(&wrap("opaque \"a\" extra")), ["MORVA1018"]);
}

#[test]
fn string_escapes_are_unescaped_in_the_reason() {
    let source = "system Shop {\n  entity Order { total: Integer }\n  action A(o: Order) {\n    opaque \"say \\\"hi\\\" \\\\ tab\\tend\"\n  }\n}\n";
    let report = report(source);
    match &report.notices[0].kind {
        NoticeKind::OpaqueRule { reason, .. } => assert_eq!(reason, "say \"hi\" \\ tab\tend"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn capabilities_list_opaque_rules_as_critical_and_parsed_only() {
    let inventory = capabilities();
    let item = inventory
        .construct_support
        .iter()
        .find(|item| item.construct.starts_with("opaque rule"))
        .expect("listed");
    assert_eq!(item.criticality, Criticality::Critical);
    assert_eq!(item.level.as_str(), "parsed");
}
