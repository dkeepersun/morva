//! DKS-1639: `forall` and `exists` over a `List<Entity>` field.

use morva_core::{SimulationOutcome, SimulationReport, Value, check, parse, simulate};

/// A batch whose rows are `(amount, paid)`; the action stores three answers.
fn model(rows: &[(i64, bool)]) -> String {
    let mut given = String::new();
    let mut names = Vec::new();
    for (position, (amount, paid)) in rows.iter().enumerate() {
        let state = if *paid { "Paid" } else { "Open" };
        given.push_str(&format!(
            "    given r{position}.amount = {amount}\n    given r{position}.state = {state}\n"
        ));
        names.push(format!("r{position}"));
    }
    format!(
        "system S {{
  enum State {{ Open
    Paid }}
  entity Row {{ amount: Integer
    state: State }}
  entity Batch {{ rows: List<Row>
    limit: Integer
    all: Boolean
    any: Boolean
    none: Boolean }}
  action Review(b: Batch) {{
    effects b.all = forall(r in b.rows where r.state == Paid, r.amount > b.limit)
    effects b.any = exists(r in b.rows where r.state == Paid where r.amount > b.limit)
    effects b.none = !exists(r in b.rows where r.state == Paid)
  }}
  scenario T {{
{given}    given b.rows = [{}]
    given b.limit = 2
    given b.all = false
    given b.any = false
    given b.none = false
    run Review(b)
    expect b.limit == 2
  }}
}}
",
        names.join(", ")
    )
}

fn run(source: &str) -> SimulationReport {
    let document = parse(source).expect("valid syntax");
    assert_eq!(check(&document), []);
    simulate(&document, "T").expect("scenario selected")
}

fn codes(source: &str) -> Vec<&'static str> {
    match parse(source) {
        Ok(document) => check(&document).into_iter().map(|item| item.code).collect(),
        Err(diagnostics) => diagnostics.into_iter().map(|item| item.code).collect(),
    }
}

#[test]
fn every_small_list_matches_the_mathematical_definition() {
    let choices = [(1, false), (1, true), (3, false), (3, true)];
    let mut lists: Vec<Vec<(i64, bool)>> = vec![vec![]];
    let mut layer = lists.clone();
    for _ in 0..3 {
        layer = layer
            .iter()
            .flat_map(|list| {
                choices.iter().map(move |row| {
                    let mut longer = list.clone();
                    longer.push(*row);
                    longer
                })
            })
            .collect();
        lists.extend(layer.clone());
    }
    assert_eq!(lists.len(), 85);
    for rows in lists {
        let report = run(&model(&rows));
        assert!(report.succeeded(), "{rows:?}: {:?}", report.failure);
        let mut paid = rows.iter().filter(|row| row.1);
        let expected = [
            ("b.all", paid.clone().all(|row| row.0 > 2)),
            ("b.any", paid.clone().any(|row| row.0 > 2)),
            ("b.none", paid.next().is_none()),
        ];
        for (path, value) in expected {
            assert_eq!(report.state[path], Value::Boolean(value), "{path} {rows:?}");
        }
    }
}

#[test]
fn forall_guards_an_action_and_reports_the_clause() {
    let source = model(&[(3, true), (1, true)]).replace(
        "    effects b.all",
        "    requires forall(r in b.rows, r.amount > b.limit || r.state == Open)\n    effects b.all",
    );
    let report = run(&source);
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    let span = report.failure.expect("failure").span;
    assert!(source[span.start..span.end].starts_with("forall("));
}

#[test]
fn evaluation_stops_at_the_deciding_row() {
    // The second row overflows, so reaching it would be a runtime error.
    let max = i64::MAX;
    let doubled = "r.amount + r.amount";
    let base = model(&[(1, true), (max, true)]);
    let decided = base.replace(
        "effects b.none = !exists(r in b.rows where r.state == Paid)",
        &format!("effects b.none = exists(r in b.rows where {doubled} == 2)"),
    );
    assert!(run(&decided).succeeded());
    let undecided = base.replace(
        "effects b.none = !exists(r in b.rows where r.state == Paid)",
        &format!("effects b.none = exists(r in b.rows where {doubled} == 3)"),
    );
    assert_ne!(undecided, base);
    assert!(!run(&undecided).succeeded());
}

#[test]
fn quantifiers_nest_and_see_outer_rows() {
    let source = model(&[(1, true), (3, true), (3, false)]).replace(
        "effects b.none = !exists(r in b.rows where r.state == Paid)",
        "effects b.none = forall(r in b.rows, exists(q in b.rows where q.amount == r.amount where q.state == Paid))",
    );
    assert_eq!(run(&source).state["b.none"], Value::Boolean(true));
}

#[test]
fn quantifiers_never_enter_static_contradictions() {
    // Contradictory on every non-empty list, but the checker must not guess:
    // both clauses hold when the list is empty.
    let source = model(&[]).replace(
        "    effects b.all",
        "    requires forall(r in b.rows, r.amount == 1)\n    requires forall(r in b.rows, r.amount == 2)\n    effects b.all",
    );
    assert!(run(&source).succeeded());
}

#[test]
fn misuse_is_diagnosed() {
    let with = |text: &str| model(&[]).replace("!exists(r in b.rows where r.state == Paid)", text);
    assert_eq!(codes(&with("forall(r in b.rows)")), ["MORVA1029"]);
    assert_eq!(codes(&with("forall(r in b.rows, r.amount)")), ["MORVA2013"]);
    assert_eq!(codes(&with("exists(r in b.limit)")), ["MORVA2033"]);
    assert_eq!(codes(&with("exists(b in b.rows)")), ["MORVA2033"]);
    assert_eq!(
        codes(&with("exists(r in b.rows) == true || r.amount == 1")),
        ["MORVA2009"],
        "the row name ends with the quantifier"
    );
    assert_eq!(
        codes(&model(&[]).replace("b.limit = 2", "b.limit = exists(r in b.rows)")).len(),
        1
    );
}

#[test]
fn the_names_stay_usable_as_identifiers() {
    let source = "system S {\n  entity E { exists: Boolean\n    forall: Integer }\n  action A(e: E) {\n    requires e.exists\n    effects e.forall += 1\n  }\n}\n";
    assert_eq!(codes(source), Vec::<&str>::new());
}
