//! DKS-1190: typed lists of entity rows, read through `sum` and `count` with
//! `where` filters. Expected values come from finance/v1 FIN-GROUP-01.

use morva_core::{SimulationOutcome, SimulationReport, Value, check, parse, simulate};

const GROUP: &str = include_str!("../../../examples/settlement-group.morva");

fn codes(source: &str) -> Vec<&'static str> {
    match parse(source) {
        Ok(document) => check(&document).into_iter().map(|item| item.code).collect(),
        Err(diagnostics) => diagnostics.into_iter().map(|item| item.code).collect(),
    }
}

fn run(source: &str) -> SimulationReport {
    let document = parse(source).expect("valid syntax");
    let diagnostics = check(&document);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    simulate(&document, "FiveRows").expect("scenario selected")
}

fn minor(report: &SimulationReport, path: &str) -> i64 {
    match &report.state[path] {
        Value::Money { minor, .. } => *minor,
        other => panic!("{path} is {other:?}"),
    }
}

fn groups(report: &SimulationReport) -> [i64; 4] {
    ["b.a_php_x", "b.b_php_x", "b.a_usd_x", "b.a_php_y"].map(|path| minor(report, path))
}

#[test]
fn five_rows_group_by_merchant_currency_and_account() {
    let report = run(GROUP);
    assert!(report.succeeded(), "{:?}", report.failure);
    assert_eq!(groups(&report), [100, 20, 7, 6]);
    assert_eq!(report.state["b.rows"], Value::Integer(5));
}

#[test]
fn row_order_does_not_change_any_group() {
    let reversed = GROUP.replace("[r1, r2, r3, r5]", "[r5, r3, r2, r1]");
    assert_ne!(reversed, GROUP);
    assert_eq!(groups(&run(&reversed)), [100, 20, 7, 6]);
}

#[test]
fn a_dropped_dimension_is_caught_at_the_completeness_check() {
    // Grouping A/PHP without the account dimension absorbs A/PHP/Y (6) into
    // A/PHP/X, so the rows are counted twice and the ensures fails.
    let source = GROUP.replacen(
        "b.a_php_x = sum(r in b.php where r.merchant == A where r.account == X, r.amount)",
        "b.a_php_x = sum(r in b.php where r.merchant == A, r.amount)",
        1,
    );
    let report = run(&source);
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    let failure = report.failure.clone().expect("failure");
    let line = &source[failure.span.start..failure.span.end];
    assert!(
        line.starts_with("b.a_php_x + b.b_php_x + b.a_php_y =="),
        "{line}"
    );
    assert_eq!(
        minor(&report, "b.a_php_x"),
        106,
        "attempted trace keeps the wrong total"
    );
}

#[test]
fn mixing_currencies_is_a_type_error_at_the_sum() {
    let source = GROUP.replacen(
        "b.a_php_y = sum(r in b.php where r.merchant == A where r.account == Y, r.amount)",
        "b.a_php_y = sum(r in b.usd where r.merchant == A where r.account == Y, r.amount)",
        1,
    );
    assert_eq!(codes(&source), vec!["MORVA2026"]);
}

#[test]
fn an_empty_list_sums_to_zero_of_the_field_currency() {
    let source = format!(
        "{}\n",
        "system S {
  entity Row { amount: Money<PHP> }
  entity Batch {
    rows: List<Row>
    total: Money<PHP>
    n: Integer
  }
  action Sum(b: Batch) {
    effects b.total = sum(r in b.rows, r.amount)
    effects b.n = count(r in b.rows)
  }
  scenario Empty {
    given b.rows = []
    run Sum(b)
    expect b.total == 0
    expect b.n == 0
  }
}"
    );
    let report = simulate(&parse(&source).expect("syntax"), "Empty").expect("scenario");
    assert!(report.succeeded(), "{:?}", report.failure);
    assert_eq!(
        report.state["b.total"],
        Value::Money {
            currency: "PHP".to_owned(),
            minor: 0
        }
    );
}

const ROWS: &str = "system S {
  entity Row { amount: Money<PHP> }
  entity Batch {
    rows: List<Row>
    total: Money<PHP>
  }
  action Sum(b: Batch) {
    effects b.total = sum(r in b.rows, r.amount)
  }
  scenario Trial {
    given b.rows = ROWS
GIVENS
    run Sum(b)
    expect b.total >= 0
  }
}";

fn rows(list: &str, givens: &str) -> String {
    ROWS.replace("ROWS", list).replace("GIVENS", givens)
}

#[test]
fn a_row_cannot_reuse_another_instance_name() {
    let source = rows("[b]", "");
    assert_eq!(codes(&source), vec!["MORVA3016"]);
}

#[test]
fn equal_rows_both_count_but_one_instance_cannot_be_listed_twice() {
    let source = rows("[x, y]", "    given x.amount = 5\n    given y.amount = 5");
    let report = simulate(&parse(&source).expect("syntax"), "Trial").expect("scenario");
    assert_eq!(
        report.state["b.total"],
        Value::Money {
            currency: "PHP".to_owned(),
            minor: 10
        }
    );
    let source = rows("[x, x]", "    given x.amount = 5");
    assert_eq!(codes(&source), vec!["MORVA3018"]);
}

#[test]
fn a_sum_that_overflows_rejects_the_action() {
    let source = rows(
        "[x, y]",
        &format!("    given x.amount = {}\n    given y.amount = 1", i64::MAX),
    );
    let report = simulate(&parse(&source).expect("syntax"), "Trial").expect("scenario");
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert!(
        report
            .failure
            .expect("failure")
            .message
            .contains("sum overflow"),
    );
}

#[test]
fn lists_are_typed_and_read_only() {
    let base = "system S {
  enum E { One }
  entity Row { amount: Money<PHP> }
  entity Batch {
    rows: List<Row>
    other: List<Row>
    total: Money<PHP>
    n: Integer
    e: E
  }
  action A(b: Batch) {
    BODY
  }
}";
    let with = |body: &str| codes(&base.replace("BODY", body));
    assert_eq!(with("effects b.rows = b.other"), vec!["MORVA2016"]);
    assert_eq!(
        with("effects b.total = sum(r in b.n, r.amount)"),
        vec!["MORVA2033"]
    );
    assert_eq!(
        with("effects b.total = sum(r in b.rows, r.amount * 2)"),
        vec!["MORVA2033"]
    );
    assert_eq!(
        with("effects b.n = count(r in b.rows where r.amount)"),
        vec!["MORVA2013"]
    );
    assert_eq!(with("effects b.n = count(b in b.rows)"), vec!["MORVA2033"]);
    assert!(with("effects b.n = count(r in b.rows where r.amount > 0)").is_empty());
    assert_eq!(
        codes("system S { enum E { One } entity Batch { rows: List<E> } }"),
        vec!["MORVA2031"]
    );
    assert_eq!(
        codes("system S { entity Batch { rows: List<Missing> } }"),
        vec!["MORVA2007"]
    );
}
