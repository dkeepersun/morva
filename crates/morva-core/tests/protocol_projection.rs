//! DKS-1638: the checked-semantics protocol covers every executable construct.

use morva_core::protocol::*;

const REPLAY: &str = include_str!("../../../examples/payout-replay.morva");

fn document(source: &str) -> CheckedSemanticsDocument {
    let document = checked_semantics_single_file("model.morva", source).expect("projects");
    document.validate().expect("validates");
    document
}

fn declarations(document: &CheckedSemanticsDocument) -> &[DeclarationNode] {
    let model = document.result.checked_model.as_ref().expect("model");
    &model.system.declarations
}

fn declarations_mut(document: &mut CheckedSemanticsDocument) -> &mut Vec<DeclarationNode> {
    let model = document.result.checked_model.as_mut().expect("model");
    &mut model.system.declarations
}

/// Every construct the examples do not combine in one place.
const EVERYTHING: &str = r#"system S {
  module Money {
    enum State { Open
      Paid }
    entity Row { amount: Money<PHP>
      rate: Decimal
      state: State
      label: String }
    lifecycle Flow for Row.state { initial Open
      final Paid
      Open -> Paid }
    entity Batch { key: ID
      rows: List<Row>
      total: Money<PHP>
      on: Date
      ok: Boolean }
    action Pay(b: Batch, limit: Money<PHP>, want: State) {
      idempotency key b.key
      requires forall(r in b.rows where r.state == Open, r.amount < limit || r.label == "x")
      effects b.total = sum(r in b.rows, r.amount) + prorate_half_up(limit, -1, 2)
      effects b.ok = exists(r in b.rows where r.rate > 0.25)
      effects b.on = add_days(b.on, 2 * 3)
    }
  }
  scenario T {
    given b.key = "k"
    given b.rows = [r1]
    given b.total = 0
    given b.on = date(2026, 1, 1)
    given b.ok = false
    given r1.amount = 5
    given r1.rate = 1
    given r1.state = Open
    given r1.label = "a"
    run Money.Pay(b, 100, Paid)
    expect b.ok
  }
}
"#;

#[test]
fn every_example_projects_validates_and_repeats_byte_identically() {
    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
    let mut seen = 0;
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path
            .extension()
            .is_none_or(|extension| extension != "morva")
        {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let document = document(&source);
        assert_eq!(document.result.status, ResultStatus::Valid, "{path:?}");
        assert_eq!(
            document.to_canonical_json().unwrap(),
            self::document(&source).to_canonical_json().unwrap()
        );
        seen += 1;
    }
    assert!(seen >= 10, "found {seen} examples");
}

#[test]
fn dispatches_lifecycles_and_every_run_are_projected() {
    let document = document(REPLAY);
    let mut dispatches = 0;
    let mut lifecycles = 0;
    for declaration in declarations(&document) {
        match declaration {
            DeclarationNode::Dispatch(node) => {
                dispatches += 1;
                assert!(!node.handlers.is_empty());
                assert!(node.handlers[0].action_semantic_key.starts_with("action:"));
            }
            DeclarationNode::Lifecycle(node) => {
                lifecycles += 1;
                assert_eq!(node.field_semantic_key, "field:Attempt.status");
                assert_eq!(node.transitions.len(), 7);
            }
            DeclarationNode::Scenario(node) => {
                let start = match &node.location {
                    ProtocolLocation::Source { byte_range, .. } => *byte_range,
                    ProtocolLocation::Subject => panic!("scenario has a source"),
                };
                let text = &REPLAY[start.start..start.end];
                let written = text
                    .lines()
                    .filter(|line| line.trim_start().starts_with("run "))
                    .count();
                let projected = node
                    .items
                    .iter()
                    .filter(|item| matches!(item, ScenarioItemNode::Run { .. }))
                    .count();
                assert_eq!(projected, written, "{}", node.name);
            }
            _ => {}
        }
    }
    assert!(dispatches > 0);
    assert_eq!(lifecycles, 1);
    let json = document.to_canonical_json().unwrap();
    assert!(json.contains("\"dispatch_semantic_key\": \"dispatch:"));
}

#[test]
fn values_carry_the_types_the_checker_gave_them() {
    let document = document(EVERYTHING);
    let DeclarationNode::Action(action) = &declarations(&document)[4] else {
        panic!("action");
    };
    assert_eq!(action.semantic_key, "action:Money.Pay");
    assert_eq!(action.container_path[0].container_kind, "module");
    assert_eq!(action.idempotency.as_ref().unwrap().keys.len(), 1);
    let money = TypeRef::Money {
        currency: "PHP".to_owned(),
    };
    let DeclarationNode::Scenario(scenario) = &declarations(&document)[5] else {
        panic!("scenario");
    };
    let run = scenario
        .items
        .iter()
        .find_map(|item| match item {
            ScenarioItemNode::Run { arguments, .. } => Some(arguments),
            _ => None,
        })
        .unwrap();
    assert_eq!(run[0].binding, RunArgumentBinding::Instance("b".to_owned()));
    let RunArgumentBinding::Value(limit) = &run[1].binding else {
        panic!("constant");
    };
    assert_eq!(limit.resolved_type(), &money, "context types the integer");
    assert!(matches!(
        &run[2].binding,
        RunArgumentBinding::Value(value) if matches!(**value, ExpressionNode::EnumMember { .. })
    ));
    let json = document.to_canonical_json().unwrap();
    for needle in [
        "\"function\": \"forall\"",
        "\"function\": \"exists\"",
        "\"function\": \"sum\"",
        "\"function\": \"prorate_half_up\"",
        "\"kind\": \"instance_list\"",
        "\"kind\": \"negate\"",
        "\"kind\": \"arithmetic\"",
        "\"kind\": \"row\"",
        "\"kind\": \"list\"",
        "\"value\": \"0.25\"",
        "\"name\": \"Date\"",
        "\"idempotency\": {",
    ] {
        assert!(json.contains(needle), "{needle}");
    }
}

#[test]
fn the_validator_rejects_broken_new_nodes() {
    let base = document(EVERYTHING);
    let rejects = |change: &dyn Fn(&mut Vec<DeclarationNode>)| {
        let mut broken = base.clone();
        change(declarations_mut(&mut broken));
        assert_ne!(broken, base, "the mutation changed something");
        broken.validate().expect_err("mutation is rejected")
    };
    rejects(&|nodes| {
        let DeclarationNode::Lifecycle(node) = &mut nodes[2] else {
            panic!("lifecycle");
        };
        node.transitions[0].1.member_semantic_key = "enum_member:Money.State.Gone".to_owned();
    });
    rejects(&|nodes| {
        let DeclarationNode::Action(node) = &mut nodes[4] else {
            panic!("action");
        };
        let ClauseExpressionNode::Predicate(ExpressionNode::Aggregate { row, .. }) =
            &mut node.clauses[0].expressions[0]
        else {
            panic!("forall");
        };
        *row = "other".to_owned();
    });
    rejects(&|nodes| {
        let DeclarationNode::Scenario(node) = &mut nodes[5] else {
            panic!("scenario");
        };
        for item in &mut node.items {
            if let ScenarioItemNode::Run { arguments, .. } = item {
                arguments.pop();
            }
        }
    });

    let replay = document(REPLAY);
    let position = declarations(&replay)
        .iter()
        .position(|node| matches!(node, DeclarationNode::Dispatch(_)))
        .unwrap();
    let mut dangling = replay.clone();
    if let DeclarationNode::Dispatch(node) = &mut declarations_mut(&mut dangling)[position] {
        node.handlers[0].action_semantic_key = "action:Missing".to_owned();
    }
    assert!(matches!(
        dangling.validate(),
        Err(ProtocolInvariantError::Reference(_))
    ));
    let mut dropped = replay;
    declarations_mut(&mut dropped).remove(position);
    assert!(dropped.validate().is_err());
}
