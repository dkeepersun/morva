//! Module scoping, qualified names, and import (DKS-1636).

use morva_core::{
    CheckMode, Declaration, NoticeKind, Project, analyze, check, parse, protocol, qualified,
    simulate,
};

const TWO_MODULES: &str = r#"system Pay {
  enum Currency { PHP
    USD }
  module Payin {
    enum Status { Pending
      Paid }
    entity Order { status: Status
      currency: Currency
      amount: Integer }
    action Confirm(o: Order) {
      requires o.status == Pending
      effects o.status = Paid
      ensures o.status == Paid
    }
    scenario Happy {
      given o.status = Pending
      run Confirm(o)
      expect o.status == Paid
    }
  }
  module Payout {
    import Payin.Order as PayinOrder
    import Payin.Confirm as ConfirmPayin
    enum Status { Held
      Released }
    entity Order { status: Status
      amount: Integer }
    action Confirm(o: Order, source: PayinOrder) {
      requires o.status == Held
      requires source.status == Paid
      requires o.amount <= source.amount
      effects o.status = Released
    }
    scenario Happy {
      given o.status = Held
      given o.amount = 5
      given p.status = Pending
      given p.amount = 9
      run ConfirmPayin(p)
      expect p.status == Paid
      run Confirm(o, p)
      expect o.status == Released
    }
  }
  scenario FromRoot {
    given o.status = Pending
    run Payin.Confirm(o)
    expect o.status == Paid
  }
}
"#;

fn findings(source: &str) -> Vec<(&'static str, String)> {
    check(&parse(source).expect("valid syntax"))
        .into_iter()
        .map(|item| (item.code, item.message))
        .collect()
}

fn codes(source: &str) -> Vec<&'static str> {
    findings(source).into_iter().map(|(code, _)| code).collect()
}

fn syntax(source: &str) -> &'static str {
    parse(source).expect_err("syntax error")[0].code
}

#[test]
fn modules_may_reuse_type_action_and_scenario_names() {
    let document = parse(TWO_MODULES).expect("parses");
    assert_eq!(check(&document), []);
    assert!(analyze(&document).passes(CheckMode::Strict));
    for scenario in ["Payin.Happy", "Payout.Happy", "FromRoot"] {
        let report = simulate(&document, scenario).expect("selected");
        assert!(report.succeeded(), "{scenario}: {:?}", report.failure);
        assert_eq!(report.scenario, scenario);
    }
    let report = simulate(&document, "Payout.Happy").unwrap();
    let actions = report
        .steps
        .iter()
        .map(|step| step.action.as_deref().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(actions, ["Payin.Confirm", "Payout.Confirm"]);
}

#[test]
fn a_short_scenario_name_selects_only_when_unique() {
    let document = parse(TWO_MODULES).unwrap();
    let ambiguous = simulate(&document, "Happy").unwrap_err();
    assert_eq!(ambiguous.code, "MORVA4001");
    assert!(ambiguous.message.contains("Payin.Happy, Payout.Happy"));

    let single =
        parse("system S { module M { action A {}\n scenario Only { run A()\n expect true } } }")
            .unwrap();
    assert_eq!(simulate(&single, "Only").unwrap().scenario, "M.Only");
    assert_eq!(simulate(&single, "Nope").unwrap_err().code, "MORVA4001");
}

#[test]
fn names_in_a_module_are_not_visible_unqualified_outside_it() {
    let found = findings(
        "system S {
  module A { entity Item { n: Integer }
    action Do(i: Item) {} }
  entity Holder { item: Item }
  dispatch Event(i: A.Item) { Do }
  scenario T { run Do(i)
    expect true }
}",
    );
    let of = |code: &str| {
        &found
            .iter()
            .find(|(found, _)| *found == code)
            .unwrap_or_else(|| panic!("{code} in {found:?}"))
            .1
    };
    assert!(of("MORVA2007").contains("A.Item"));
    assert!(of("MORVA3013").contains("A.Do"));
    assert!(of("MORVA3006").contains("A.Do"));
}

#[test]
fn lookup_goes_from_the_innermost_module_outwards() {
    let source = "system S {
  enum State { Root }
  module Outer {
    enum State { OuterOnly }
    module Inner {
      enum State { InnerOnly }
      entity E { state: State
        invariant state == InnerOnly }
    }
    entity E { state: State
      invariant state == OuterOnly }
    entity Uses { inner: Outer.Inner.E
      invariant inner.state == InnerOnly }
  }
  entity E { state: State
    invariant state == Root }
}";
    assert_eq!(findings(source), []);
    // A qualified name starts at the root, never at the current module.
    let relative = "system S { module Outer { module Inner { enum X { A } }
  entity E { x: Inner.X } } }";
    assert_eq!(codes(relative), ["MORVA2007"]);
}

#[test]
fn imports_are_visible_in_nested_modules_but_not_reexported() {
    let nested = "system S {
  module A { enum X { One } }
  module B { import A.X
    module C { entity E { x: X
      invariant x == One } } }
}";
    assert_eq!(findings(nested), []);
    let reexport = "system S {
  module A { enum X { One } }
  module B { import A.X }
  entity E { x: B.X }
}";
    assert_eq!(codes(reexport), ["MORVA2007"]);
}

#[test]
fn invalid_imports_are_reported_at_the_import() {
    assert_eq!(
        codes("system S { module A { import B.Missing } }"),
        ["MORVA2036"]
    );
    assert_eq!(
        codes(
            "system S { module A { enum X { One } }\n module B { import A.X\n enum X { Two } } }"
        ),
        ["MORVA2037"]
    );
    assert_eq!(
        codes(
            "system S { module A { enum X { One } }\n module C { enum X { One } }\n module B { import A.X\n import C.X } }"
        ),
        ["MORVA2037"]
    );
    assert_eq!(
        codes("system S { module A { enum X { One } }\n module B { import A.X as String } }"),
        ["MORVA2008"]
    );
    // Scenarios are never referenced, so there is nothing to import.
    assert_eq!(
        codes(
            "system S { module A { action Go {}\n scenario T { run Go()\n expect true } }\n module B { import A.T } }"
        ),
        ["MORVA2036"]
    );
}

#[test]
fn a_module_body_never_skips_unknown_text() {
    assert_eq!(syntax("system S { module A { some prose } }"), "MORVA1005");
    assert_eq!(syntax("system S { import A.X }"), "MORVA1033");
    assert_eq!(syntax("system S { module A { import } }"), "MORVA1020");
    assert_eq!(
        syntax("system S { module A { import B.X as } }"),
        "MORVA1020"
    );
    assert_eq!(
        syntax("system S { module A { import B.X Y } }"),
        "MORVA1018"
    );
}

#[test]
fn builtin_and_duplicate_rules_hold_inside_a_module() {
    assert_eq!(
        codes("system S { module M { entity String {} } }"),
        ["MORVA2008"]
    );
    let duplicate = findings("system S { module M { enum X { A }\n enum X { B } } }");
    assert!(duplicate.iter().any(|(code, _)| *code == "MORVA2003"));
    assert!(
        duplicate
            .iter()
            .any(|(code, message)| *code == "MORVA2008" && message.contains("'M.X'"))
    );
    // A compatibility container is not a scope.
    assert!(
        codes("system S { module M { service A { enum X { A } }\n service B { enum X { B } } } }")
            .contains(&"MORVA2008")
    );
    // Actions and dispatches still share one namespace inside a module.
    assert!(
        codes("system S { module M { service A { action Go {} }\n dispatch Go() { Go } } }")
            .contains(&"MORVA3001")
    );
}

#[test]
fn lists_and_dispatch_handlers_accept_qualified_names() {
    let source = "system S {
  module A {
    entity Row { n: Integer }
    entity Item { total: Integer }
    action Go(i: Item) { effects i.total = 1 }
  }
  entity Batch { rows: List<A.Row>
    total: Integer }
  action Total(b: Batch) { effects b.total = sum(r in b.rows, r.n) }
  dispatch Event(i: A.Item) { A.Go }
  scenario T {
    given b.rows = [x, y]
    given x.n = 2
    given y.n = 3
    run Total(b)
    expect b.total == 5
    run Event(i)
    expect i.total == 1
  }
}";
    assert_eq!(findings(source), []);
    let report = simulate(&parse(source).unwrap(), "T").unwrap();
    assert!(report.succeeded(), "{:?}", report.failure);
}

#[test]
fn notices_name_module_members_by_qualified_name() {
    let document =
        parse("system S { module M { service Api {}\n action A { retry 2 } } }").unwrap();
    let kinds = analyze(&document)
        .notices
        .into_iter()
        .map(|notice| notice.kind)
        .collect::<Vec<_>>();
    assert!(
        matches!(&kinds[0], NoticeKind::CompatibilityContainer { name, .. } if name == "M.Api")
    );
    assert!(matches!(&kinds[1], NoticeKind::ActionSoftBehavior { action, .. } if action == "M.A"));
}

#[test]
fn parse_keeps_source_names_and_qualified_rewrites_them() {
    let document = parse(TWO_MODULES).unwrap();
    let first_module = |document: &morva_core::Document| {
        document.declarations[0]
            .declarations()
            .iter()
            .find_map(|item| match item {
                Declaration::Module(module) => Some(module.declarations[1].name().text.clone()),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(first_module(&document), "Order");
    assert_eq!(first_module(&qualified(&document)), "Payin.Order");
}

#[test]
fn modules_split_over_project_files_import_each_other() {
    let project = Project::parse([
        ("a.morva", "system S {\n  module A { enum X { One } }\n}\n"),
        (
            "b.morva",
            "system S {\n  module B { import A.X\n    import A.Gone\n    entity E { x: X } }\n}\n",
        ),
    ])
    .unwrap();
    let diagnostics = project.check();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].diagnostic().code, "MORVA2036");
    assert_eq!(diagnostics[0].source_id().unwrap().0, 1);
}

#[test]
fn the_protocol_projects_modules_with_unique_semantic_keys() {
    let source = "system S {
  module A { entity Item { n: Integer } }
  module B { entity Item { n: Integer }
    action Set(i: Item, j: A.Item) { effects i.n = j.n } }
}";
    let document = protocol::checked_semantics_single_file("s.morva", source).unwrap();
    document.validate().expect("valid document");
    let json = document.to_canonical_json().unwrap();
    for key in ["entity:A.Item", "entity:B.Item", "action:B.Set"] {
        assert!(json.contains(key), "{key}");
    }
}
