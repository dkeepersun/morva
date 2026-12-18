//! DKS-1192: dates, business days with an explicit UTC offset and day
//! cutoff, and a rolling reserve released by batch. Expected values come from
//! finance/v1 FIN-RESERVE-01 (lots frozen on day 0 and day 2, a lot released
//! earlier, seven days inclusive).

use morva_core::{SimulationOutcome, SimulationReport, Value, check, parse, simulate};

const RESERVE: &str = include_str!("../../../examples/rolling-reserve.morva");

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

fn minor(state: &std::collections::BTreeMap<String, Value>, path: &str) -> i64 {
    match &state[path] {
        Value::Money { minor, .. } => *minor,
        other => panic!("{path} is {other:?}"),
    }
}

#[test]
fn independent_snapshots_release_0_70_100_on_days_6_7_9() {
    // Day 0 is 2026-01-01.
    for (date, expected) in [
        ("date(2026, 1, 7)", 0),
        ("date(2026, 1, 8)", 70),
        ("date(2026, 1, 10)", 100),
    ] {
        let source = RESERVE.replacen(
            "given t6.on = date(2026, 1, 7)",
            &format!("given t6.on = {date}"),
            1,
        );
        let report = run(&source, "Day6");
        assert!(report.action_committed(), "{:?}", report.failure);
        assert_eq!(minor(&report.state, "a.released_now"), expected, "{date}");
    }
}

#[test]
fn consecutive_runs_release_increments_0_70_30_then_nothing() {
    let report = run(RESERVE, "Sequence");
    assert!(report.succeeded(), "{:?}", report.failure);
    let increments = report
        .steps
        .iter()
        .map(|step| minor(step.committed_state(), "a.released_now"))
        .collect::<Vec<_>>();
    assert_eq!(increments, [0, 70, 30, 0]);
    assert_eq!(minor(&report.state, "a.released_total"), 100);
}

#[test]
fn the_seventh_day_is_inclusive_and_the_day_before_is_not() {
    let model = |hold: &str, on: &str| {
        RESERVE
            .replacen("given a.hold_days = 7\n    given a.released_total = 0\n    given t6.on = date(2026, 1, 7)", &format!("given a.hold_days = {hold}\n    given a.released_total = 0\n    given t6.on = {on}"), 1)
    };
    let before = run(&model("7", "date(2026, 1, 7)"), "Day6");
    assert_eq!(minor(&before.state, "a.released_now"), 0);
    let on_time = run(&model("7", "date(2026, 1, 8)"), "Day6");
    assert_eq!(minor(&on_time.state, "a.released_now"), 70);
}

const CLOCK: &str = "system S {
  entity Clock {
    at: Integer
    day: Date
  }
  action Stamp(c: Clock) {
    effects c.day = business_date(c.at, OFFSET, CUTOFF)
  }
  scenario Trial {
    given c.at = AT
    run Stamp(c)
    expect c.day == EXPECT
  }
}";

fn business_day(at: i64, offset: i64, cutoff: i64) -> String {
    let source = CLOCK
        .replace("OFFSET", &offset.to_string())
        .replace("CUTOFF", &cutoff.to_string())
        .replace("AT", &at.to_string())
        .replace("EXPECT", "date(2000, 1, 1)");
    let report = run(&source, "Trial");
    assert!(report.action_committed(), "{:?}", report.failure);
    report.state["c.day"].to_string()
}

#[test]
fn business_dates_respect_offset_and_cutoff_one_second_either_side() {
    // UTC+8, midnight cutoff: 2026-01-07T15:59:59Z is 23:59:59 local.
    assert_eq!(business_day(1_767_801_599, 480, 0), "2026-01-07");
    assert_eq!(business_day(1_767_801_600, 480, 0), "2026-01-08");
    // UTC+8, next day starts at 22:00 (cutoff -120): 13:59:59Z is 21:59:59
    // local on Jan 7, still Jan 7; one second later is business day Jan 8.
    assert_eq!(business_day(1_767_794_399, 480, -120), "2026-01-07");
    assert_eq!(business_day(1_767_794_400, 480, -120), "2026-01-08");
    // UTC+8, day starts at 04:00: 03:59:59 local on Jan 8 is still Jan 7.
    assert_eq!(business_day(1_767_815_999, 480, 240), "2026-01-07");
    assert_eq!(business_day(1_767_816_000, 480, 240), "2026-01-08");
    // UTC-5, midnight cutoff.
    assert_eq!(business_day(1_767_848_399, -300, 0), "2026-01-07");
    assert_eq!(business_day(1_767_848_400, -300, 0), "2026-01-08");
    // Before 1970 the day still floors.
    assert_eq!(business_day(-1, 0, 0), "1969-12-31");
}

#[test]
fn offsets_and_cutoffs_out_of_range_reject_the_action() {
    let source = CLOCK
        .replace("OFFSET", "1200")
        .replace("CUTOFF", "0")
        .replace("AT", "0")
        .replace("EXPECT", "date(1970, 1, 1)");
    let report = run(&source, "Trial");
    assert_eq!(report.outcome, SimulationOutcome::Rejected);
    assert!(
        report
            .failure
            .expect("failure")
            .message
            .contains("UTC offset")
    );
}

#[test]
fn dates_are_their_own_type() {
    let base = "system S {
  entity D {
    a: Date
    b: Date
    n: Integer
  }
  action A(d: D) {
    BODY
  }
}";
    let with = |body: &str| codes(&base.replace("BODY", body));
    assert!(with("requires d.a <= d.b").is_empty());
    assert!(with("effects d.n = days_between(d.a, d.b)").is_empty());
    assert!(with("effects d.b = add_days(d.a, 7)").is_empty());
    assert_eq!(with("effects d.b = d.a + 7"), vec!["MORVA2027"]);
    assert_eq!(with("requires d.a < d.n"), vec!["MORVA2015"]);
    assert_eq!(with("effects d.b = add_days(d.n, 7)"), vec!["MORVA2027"]);
    assert_eq!(with("effects d.b = date(2026, 2, 30)"), vec!["MORVA2034"]);
    assert!(with("effects d.b = date(2028, 2, 29)").is_empty());
}

#[test]
fn a_date_given_must_be_a_constant_calendar_date() {
    let source = "system S {
  entity D { a: Date }
  action A(d: D) {
    requires d.a >= date(2026, 1, 1)
  }
  scenario Trial {
    given d.a = GIVEN
    run A(d)
    expect d.a == date(2026, 1, 1)
  }
}";
    assert!(codes(&source.replace("GIVEN", "date(2026, 1, 1)")).is_empty());
    assert_eq!(
        codes(&source.replace("GIVEN", "20260101")),
        vec!["MORVA3012"]
    );
    assert_eq!(
        codes(&source.replace("GIVEN", "date(2026, 13, 1)")),
        vec!["MORVA2034"]
    );
    let report = run(&source.replace("GIVEN", "date(2026, 1, 1)"), "Trial");
    assert!(report.succeeded(), "{:?}", report.failure);
    assert_eq!(report.state["d.a"].to_string(), "2026-01-01");
}
