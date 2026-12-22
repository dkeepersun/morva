//! Range and linear conflicts reported by `check` (DKS-1642).

use morva_core::{Diagnostic, check, parse};

fn check_action(clauses: &str) -> Vec<Diagnostic> {
    let source = format!(
        "system Test {{\n  enum State {{\n    Open\n    Closed\n  }}\n  entity Row {{ amount: Integer }}\n  entity Item {{\n    a: Integer\n    b: Integer\n    rate: Decimal\n    paid: Money<PHP>\n    flag: Boolean\n    state: State\n    on: Date\n    rows: List<Row>\n  }}\n  action Act(x: Item, amount: Money<PHP>) {{\n{clauses}\n  }}\n}}\n"
    );
    check(&parse(&source).unwrap_or_else(|error| panic!("{clauses}: {error:?}")))
}

#[test]
fn conflicting_ranges_are_reported() {
    for clauses in [
        "requires amount > 100\nrequires amount < 50",
        "requires x.a > 1\nrequires x.a < 2",
        "requires x.rate > 0.5\nrequires x.rate <= 0.5",
        "requires x.a > x.b\nrequires x.b > x.a",
        "requires x.a + x.b == 10\nrequires x.a > 6\nrequires x.b > 6",
        "requires x.a * 2 == x.b * 2 + 1",
        "requires x.a * 3 >= 10\nrequires x.a <= 3",
        "requires x.a > 5 || x.a < 0\nrequires x.a >= 0\nrequires x.a <= 5",
        "requires !x.a > 3\nrequires x.a >= 4",
        "requires min(x.a, x.b) > 5\nrequires x.a < 3",
        "requires max(x.a, 0) < 0",
        "requires div_floor(x.a, 10) == 2\nrequires x.a >= 30",
        "requires div_half_up(x.a, 2) == 1\nrequires x.a > 2",
        "requires x.state != Open\nrequires x.state != Closed",
        "requires x.on > date(2026, 1, 31)\nrequires add_days(x.on, 1) < date(2026, 2, 1)",
        "ensures x.a >= 10\nensures x.a <= 9",
        "invariant x.a >= 0\nensures x.a < 0",
    ] {
        let diagnostics = check_action(clauses);
        assert_eq!(diagnostics.len(), 1, "{clauses}: {diagnostics:?}");
        assert_eq!(diagnostics[0].code, "MORVA2018", "{clauses}");
    }
}

#[test]
fn satisfiable_groups_stay_silent() {
    for clauses in [
        "requires amount > 50\nrequires amount < 100",
        "requires x.rate > 0\nrequires x.rate < 1",
        "requires x.a >= 5\nrequires x.a <= 5",
        "requires x.a > x.b\nrequires x.b > 0",
        "requires x.a > 5 || x.a < 0\nrequires x.a >= 0",
        // Before and after are different states.
        "requires x.a > 10\neffects x.a = 0\nensures x.a < 5",
        "requires div_half_up(x.a, 2) == 1\nrequires x.a <= 2",
        "requires x.state != Open",
    ] {
        let diagnostics = check_action(clauses);
        assert!(diagnostics.is_empty(), "{clauses}: {diagnostics:?}");
    }
}

/// The permanent boundary of the evolution policy, section 4.2: no fact is
/// ever derived from non-linear arithmetic, and lists are simulated only.
#[test]
fn non_linear_arithmetic_and_lists_never_produce_a_conflict() {
    for clauses in [
        "requires x.a * x.b > 10\nrequires x.a * x.b < 5",
        "requires x.a * x.a < 0",
        "requires div_floor(x.a, x.b) > 10\nrequires div_floor(x.a, x.b) < 5",
        "requires count(r in x.rows) < 0",
        "requires forall(r in x.rows, r.amount > 1)\nrequires forall(r in x.rows, r.amount < 1)",
        "requires exists(r in x.rows)\nrequires !exists(r in x.rows)",
    ] {
        let diagnostics = check_action(clauses);
        assert!(diagnostics.is_empty(), "{clauses}: {diagnostics:?}");
    }
}

#[test]
fn the_message_names_only_the_paths_in_conflict() {
    let diagnostics = check_action("requires x.b > 0\nrequires amount > 100\nrequires amount < 50");
    assert_eq!(
        diagnostics[0].message,
        "predicate cannot hold together with the earlier constraints on 'amount'"
    );
    let diagnostics = check_action("requires x.a + 1 < x.a");
    assert_eq!(diagnostics[0].message, "predicate is always false");
}

#[test]
fn entity_invariants_that_exclude_every_instance_are_reported() {
    let source = "system Test {\n  entity Item {\n    a: Integer\n    invariant a > 100\n    invariant a < 50\n  }\n}\n";
    let diagnostics = check(&parse(source).unwrap());
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, "MORVA2018");
    assert_eq!(diagnostics[0].span.start, source.find("a < 50").unwrap());
}
