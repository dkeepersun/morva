//! DKS-1186: CLI and JSON output separate an attempted trace from the
//! committed state.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

fn morva(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_morva"))
        .args(args)
        .output()
        .expect("run morva")
}

fn model(label: &str, day: u32) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "morva-atomicity-{label}-{}.morva",
        std::process::id()
    ));
    let source = format!(
        "system Finance {{\nentity Batch {{\nday: Integer\nstart: Integer\nheld: Integer\npaid: Integer\n}}\naction Apply(b: Batch) {{\neffects b.start += 7\neffects b.paid += b.held\neffects b.held = 0\nensures b.day >= b.start\n}}\nscenario Trial {{\ngiven b.day = {day}\ngiven b.start = 0\ngiven b.held = 70\ngiven b.paid = 0\nrun Apply(b)\nexpect b.paid == 70\n}}\n}}\n"
    );
    fs::write(&path, source).expect("write fixture");
    path
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

#[test]
fn rejected_run_labels_the_trace_and_prints_the_rolled_back_state() {
    let path = model("day6", 6);
    let output = morva(&["simulate", path.to_str().unwrap(), "Trial"]);
    assert_eq!(output.status.code(), Some(1));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("changes (attempted, not committed):\n  b.start: 0 -> 7\n"));
    assert!(stdout.contains("state (attempted, not committed):\n"));
    assert!(stdout.contains(
        "committed state (rolled back to pre-state):\n  b.day: 6\n  b.held: 70\n  b.paid: 0\n  b.start: 0\n"
    ));
    assert!(stdout.contains("\noutcome: rejected\nresult: FAIL\n"));
    assert!(text(&output.stderr).contains("simulation[ensures]"));
}

#[test]
fn committed_run_keeps_the_existing_layout() {
    let path = model("day7", 7);
    let output = morva(&["simulate", path.to_str().unwrap(), "Trial"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("\nchanges:\n"));
    assert!(stdout.contains("\nstate:\n  b.day: 7\n  b.held: 0\n  b.paid: 70\n"));
    assert!(!stdout.contains("committed state"));
    assert!(stdout.ends_with("outcome: committed\nresult: PASS\n"));
}

#[test]
fn json_report_carries_outcome_initial_and_committed_state() {
    let path = model("json", 6);
    let output = morva(&[
        "simulate",
        "--format",
        "json",
        path.to_str().unwrap(),
        "Trial",
    ]);
    assert_eq!(output.status.code(), Some(1));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("\"outcome\": \"rejected\""));
    assert!(stdout.contains("\"action_committed\": false"));
    let committed = &stdout[stdout.find("\"committed_state\"").unwrap()..];
    let paid = &committed[committed.find("\"b.paid\"").unwrap()..];
    assert!(paid.contains("\"value\": \"0\""), "{paid}");

    let path = model("json-ok", 7);
    let output = morva(&[
        "simulate",
        "--format",
        "json",
        path.to_str().unwrap(),
        "Trial",
    ]);
    let stdout = text(&output.stdout);
    assert!(stdout.contains("\"outcome\": \"committed\""));
    assert!(stdout.contains("\"action_committed\": true"));
}

#[test]
fn settlement_example_computes_the_fee_split_in_money() {
    let example = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/settlement-fee.morva");
    let path = example.to_str().unwrap();
    let check = morva(&["check", "--strict", path]);
    assert_eq!(check.status.code(), Some(0), "{}", text(&check.stderr));
    let output = morva(&["simulate", path, "TierFee15000"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("  o.fee: <unset> -> 400 PHP\n"));
    assert!(stdout.contains("  o.platform: <unset> -> 200 PHP\n"));
    let json = text(&morva(&["simulate", "--format", "json", path, "TierFee15000"]).stdout);
    assert!(json.contains("\"type\": \"money\",\n"));
    assert!(json.contains("\"currency\": \"PHP\""));
    assert!(json.contains("\"minor\": \"400\""));
    let parsed = text(&morva(&["parse", path]).stdout);
    assert!(parsed.contains("field fee: Money<PHP>"));
    assert!(parsed.contains("effects o.platform = o.fee - o.first - o.second"));
}
