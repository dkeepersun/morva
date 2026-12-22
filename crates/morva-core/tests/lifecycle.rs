//! Lifecycle state machines over an enum field (DKS-1637).

use morva_core::{SimulationOutcome, SimulationPhase, analyze, check, parse, simulate};

/// A model with `flow` as the lifecycle body and `rest` after it.
fn model(flow: &str, rest: &str) -> String {
    format!(
        "system S {{
  enum State {{ New
    Open
    Done }}
  entity Item {{ state: State
    n: Integer }}
  lifecycle Flow for Item.state {{
{flow}
  }}
{rest}
}}
"
    )
}

const FLOW: &str = "initial New\nfinal Done\nNew -> Open\nOpen -> Done";

fn findings(source: &str) -> Vec<(&'static str, String)> {
    check(&parse(source).expect("valid syntax"))
        .into_iter()
        .map(|item| (item.code, item.message))
        .collect()
}

fn single(source: &str) -> (&'static str, String) {
    let mut found = findings(source);
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
}

fn run(rest: &str) -> morva_core::SimulationReport {
    let source = model(FLOW, rest);
    let document = parse(&source).unwrap();
    assert_eq!(check(&document), []);
    simulate(&document, "T").unwrap()
}

#[test]
fn a_complete_lifecycle_is_clean_and_fully_modeled() {
    let document = parse(&model(FLOW, "")).unwrap();
    let report = analyze(&document);
    assert_eq!(report.errors, []);
    assert_eq!(report.notices, []);
}

#[test]
fn graph_defects_are_reported() {
    let case = |flow: &str, code: &str, text: &str| {
        let (found, message) = single(&model(flow, ""));
        assert_eq!(found, code, "{message}");
        assert!(message.contains(text), "{message}");
    };
    case(
        "initial New\nfinal Open\nNew -> Open",
        "MORVA2040",
        "'Done' cannot be reached",
    );
    case(
        "initial New\nfinal Open, Done\nNew -> Open\nOpen -> Done",
        "MORVA2040",
        "final state 'Open' has an outgoing",
    );
    case(
        "initial New\nNew -> Open\nOpen -> Done",
        "MORVA2040",
        "'Done' has no outgoing",
    );
    case(
        "final Done\nNew -> Open\nOpen -> Done",
        "MORVA2040",
        "needs an initial",
    );
    case(
        "initial New\nfinal Done\nNew -> Open, Open\nOpen -> Done",
        "MORVA2039",
        "declared twice",
    );
    case(
        "initial New\nfinal Done\nNew -> Open\nOpen -> Open, Done",
        "MORVA2039",
        "redundant",
    );
    case(
        "initial New, New\nfinal Done\nNew -> Open\nOpen -> Done",
        "MORVA2039",
        "twice",
    );
    case(
        "initial New\nfinal Done\nNew -> Opne\nOpen -> Done",
        "MORVA2012",
        "Opne",
    );
    // The repeated left side of one line is reported once.
    case(
        "initial New\nfinal Done\nNwe -> Open, Done",
        "MORVA2012",
        "Nwe",
    );
}

#[test]
fn cycles_need_no_final_state() {
    assert_eq!(
        findings(&model(
            "initial New\nNew -> Open\nOpen -> Done\nDone -> New",
            ""
        )),
        []
    );
}

#[test]
fn a_lifecycle_governs_one_enum_field_once() {
    let twice = model(
        FLOW,
        "lifecycle Other for Item.state {\ninitial New\nfinal Done\nNew -> Open\nOpen -> Done\n}",
    );
    assert_eq!(single(&twice).0, "MORVA2039");
    for target in ["Item.n", "Item.missing", "State.New"] {
        let source = model(FLOW, "").replace("Item.state {", &format!("{target} {{"));
        assert_eq!(single(&source).0, "MORVA2038", "{target}");
    }
    let unknown = model(FLOW, "").replace("Item.state {", "Nope.state {");
    assert_eq!(single(&unknown).0, "MORVA2007");
}

#[test]
fn syntax_errors_are_precise() {
    let code = |source: &str| parse(source).expect_err("syntax error")[0].code;
    assert_eq!(code("system S { lifecycle F { initial A } }"), "MORVA1034");
    assert_eq!(
        code("system S { lifecycle F for Item { initial A } }"),
        "MORVA1034"
    );
    for body in ["A - > B", "A => B", "A B", "prose here"] {
        assert_eq!(
            code(&format!(
                "system S {{ lifecycle F for I.s {{\n{body}\n}} }}"
            )),
            "MORVA1035",
            "{body}"
        );
    }
}

#[test]
fn states_named_initial_and_final_still_work() {
    let source = "system S {
  enum E { initial
    final }
  entity I { s: E }
  lifecycle F for I.s {
    initial initial
    final final
    initial -> final
  }
}";
    assert_eq!(findings(source), []);
}

#[test]
fn an_effect_that_can_never_be_legal_is_a_check_error() {
    let action = |body: &str| findings(&model(FLOW, &format!("action A(i: Item) {{\n{body}\n}}")));
    let illegal = action("requires i.state == Done\neffects i.state = New");
    assert_eq!(illegal.len(), 1, "{illegal:?}");
    assert_eq!(illegal[0].0, "MORVA2041");
    assert!(illegal[0].1.contains("from Done"));
    let disjunction = action("requires i.state == New || i.state == Done\neffects i.state = Open");
    assert_eq!(disjunction, [], "one legal pre-state is enough");
    let both = action("requires i.state != Open\nrequires i.state != Done\neffects i.state = Done");
    assert_eq!(both[0].0, "MORVA2041");
    // Unknown pre-state, unchanged state, and overwritten effects are fine.
    assert_eq!(action("effects i.state = New"), []);
    assert_eq!(
        action("requires i.state == Done\neffects i.state = Done"),
        []
    );
    assert_eq!(
        action("requires i.state == New\neffects {\ni.state = Done\ni.state = Open\n}"),
        []
    );
}

#[test]
fn simulation_rejects_an_illegal_transition_and_rolls_back() {
    let report = run(
        "action Close(i: Item) { effects {\ni.n = 1\ni.state = Done\n} }
  scenario T {
    given i.state = New
    given i.n = 0
    run Close(i)
    expect i.state == Done
  }",
    );
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    let failure = report.failure.as_ref().unwrap();
    assert_eq!(failure.phase, SimulationPhase::FinalInvariants);
    assert!(
        failure.message.contains("from New to Done"),
        "{}",
        failure.message
    );
    assert_eq!(report.committed_state().unwrap()["i.n"].to_string(), "0");
}

#[test]
fn only_the_state_before_and_after_the_action_counts() {
    // New -> Open -> Done inside one action is New -> Done from outside.
    let report = run(
        "action Both(i: Item) { effects {\ni.state = Open\ni.state = Done\n} }
  scenario T { given i.state = New
    run Both(i)
    expect i.state == Done }",
    );
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    // Passing through an illegal value and ending on a legal one is accepted.
    let report = run(
        "action Detour(i: Item) { effects {\ni.state = Done\ni.state = Open\n} }
  scenario T { given i.state = New
    run Detour(i)
    expect i.state == Open }",
    );
    assert!(report.succeeded(), "{:?}", report.failure);
}

#[test]
fn a_field_without_a_value_may_only_start_in_an_initial_state() {
    let created = run("action Create(i: Item) { effects i.state = New }
  scenario T { run Create(i)
    expect i.state == New }");
    assert!(created.succeeded(), "{:?}", created.failure);
    let skipped = run("action Create(i: Item) { effects i.state = Open }
  scenario T { run Create(i)
    expect i.state == Open }");
    assert!(skipped.failure.unwrap().message.contains("start in Open"));
}

#[test]
fn a_lifecycle_may_govern_an_entity_of_another_module() {
    let source = "system S {
  module A { enum State { On
      Off }
    entity Item { state: State } }
  module B { import A.Item
    lifecycle Flow for Item.state { initial On\nfinal Off\nOn -> Off } }
  action Restart(i: A.Item) { requires i.state == Off
    effects i.state = On }
}";
    assert_eq!(single(source).0, "MORVA2041");
    let qualified = source
        .replace("import A.Item", "")
        .replace("for Item", "for A.Item");
    assert_eq!(single(&qualified).0, "MORVA2041");
}
