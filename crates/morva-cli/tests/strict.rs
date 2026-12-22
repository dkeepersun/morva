//! DKS-1187: strict mode must not let a critical declaration that Morva only
//! parses pass `check` or `simulate`, while compatible mode keeps the
//! historical warning-only behavior.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_FILE: AtomicUsize = AtomicUsize::new(0);

fn morva(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_morva"))
        .args(args)
        .output()
        .expect("run morva")
}

fn model(label: &str, source: &str) -> PathBuf {
    let unique = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "morva-strict-{label}-{}-{unique}.morva",
        std::process::id()
    ));
    fs::write(&path, source).expect("write fixture");
    path
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8 output")
}

const IDEMPOTENT: &str = "system Finance {
entity Batch {
x: Integer
}
action Apply(b: Batch) {
idempotent by b.x
effects b.x += 1
}
scenario Trial {
given b.x = 1
run Apply(b)
expect b.x == 2
}
}
";

const ADVISORY_ONLY: &str = "system Finance {
service Ledger {
entity Batch {
x: Integer
}
action Apply(b: Batch) {
requires b.x >= 0
effects b.x += 1
ensures b.x >= 1
implementation_hint {
storage: relational
}
}
scenario Trial {
given b.x = 1
run Apply(b)
expect b.x == 2
}
}
}
";

#[test]
fn compatible_check_keeps_the_warning_and_success_exit() {
    let path = model("compatible", IDEMPOTENT);
    let output = morva(&["check", path.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("warning[MORVA5002]"), "{stderr}");
    assert!(!stderr.contains("= strict:"), "{stderr}");
}

#[test]
fn strict_check_fails_with_location_and_reason() {
    let path = model("strict", IDEMPOTENT);
    let output = morva(&["check", "--strict", path.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("error[MORVA5002]: action 'Apply' soft behavior 'idempotent'"),
        "{stderr}"
    );
    assert!(stderr.contains(":6:1\n"), "{stderr}");
    assert!(
        stderr.contains(
            "= strict: critical declaration is parsed only (critical_declaration_not_executed)"
        ),
        "{stderr}"
    );
}

#[test]
fn strict_flag_position_does_not_matter() {
    let path = model("strict-position", IDEMPOTENT);
    let output = morva(&["check", path.to_str().unwrap(), "--strict"]);
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn strict_check_accepts_advisory_declarations_and_executable_constraints() {
    let path = model("advisory", ADVISORY_ONLY);
    let output = morva(&["check", "--strict", path.to_str().unwrap()]);
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains("warning[MORVA5001]"), "{stderr}");
    assert!(stderr.contains("warning[MORVA5002]"), "{stderr}");
    assert!(!stderr.contains("error["), "{stderr}");

    let simulated = morva(&["simulate", "--strict", path.to_str().unwrap(), "Trial"]);
    assert_eq!(simulated.status.code(), Some(0));
    assert!(text(&simulated.stdout).contains("result: PASS"));
}

#[test]
fn strict_check_still_fails_a_violated_real_constraint_in_simulation() {
    let source = ADVISORY_ONLY.replace("requires b.x >= 0", "requires b.x >= 5");
    let path = model("violated", &source);
    assert_eq!(
        morva(&["check", "--strict", path.to_str().unwrap()])
            .status
            .code(),
        Some(0)
    );
    let simulated = morva(&["simulate", "--strict", path.to_str().unwrap(), "Trial"]);
    assert_eq!(simulated.status.code(), Some(1));
    assert!(text(&simulated.stderr).contains("simulation[requires]"));
}

#[test]
fn strict_simulation_refuses_to_report_pass_for_unexecuted_idempotency() {
    let path = model("simulate", IDEMPOTENT);
    let compatible = morva(&["simulate", path.to_str().unwrap(), "Trial"]);
    assert_eq!(compatible.status.code(), Some(0));
    assert!(text(&compatible.stdout).contains("result: PASS"));

    let strict = morva(&["simulate", "--strict", path.to_str().unwrap(), "Trial"]);
    assert_eq!(strict.status.code(), Some(1));
    assert!(!text(&strict.stdout).contains("result: PASS"));
    let stderr = text(&strict.stderr);
    assert!(stderr.contains("error[MORVA4004]: strict mode: action 'Apply' declares critical soft behavior 'idempotent'"), "{stderr}");
    assert!(stderr.contains(":6:1\n"), "{stderr}");
}

#[test]
fn json_check_reports_support_criticality_and_reason() {
    let path = model("json", IDEMPOTENT);
    let compatible = morva(&["check", "--format", "json", path.to_str().unwrap()]);
    assert_eq!(compatible.status.code(), Some(0));
    let stdout = text(&compatible.stdout);
    assert!(stdout.contains("\"success\": true"));
    assert!(stdout.contains("\"severity\": \"warning\""));
    assert!(stdout.contains("\"support\": \"parsed\""));
    assert!(stdout.contains("\"criticality\": \"critical\""));
    assert!(stdout.contains("\"reason\": null"));

    let strict = morva(&[
        "check",
        "--strict",
        "--format",
        "json",
        path.to_str().unwrap(),
    ]);
    assert_eq!(strict.status.code(), Some(1));
    let stdout = text(&strict.stdout);
    assert!(stdout.contains("\"success\": false"));
    assert!(stdout.contains("\"severity\": \"error\""));
    assert!(stdout.contains("\"reason\": \"critical_declaration_not_executed\""));
    assert!(stdout.contains("\"line\": 6"));
}

#[test]
fn json_simulate_strict_reports_a_selection_diagnostic() {
    let path = model("json-simulate", IDEMPOTENT);
    let strict = morva(&[
        "simulate",
        "--strict",
        "--format",
        "json",
        path.to_str().unwrap(),
        "Trial",
    ]);
    assert_eq!(strict.status.code(), Some(1));
    let stdout = text(&strict.stdout);
    assert!(stdout.contains("\"code\": \"MORVA4004\""), "{stdout}");
    assert!(!stdout.contains("\"report\""), "{stdout}");
}

#[test]
fn strict_is_rejected_for_commands_it_does_not_apply_to() {
    let path = model("usage", IDEMPOTENT);
    assert_eq!(
        morva(&["parse", "--strict", path.to_str().unwrap()])
            .status
            .code(),
        Some(2)
    );
    let json = morva(&[
        "inspect",
        "--strict",
        "--format",
        "json",
        path.to_str().unwrap(),
    ]);
    assert_eq!(json.status.code(), Some(2));
    assert!(text(&json.stdout).contains("\"kind\": \"usage\""));
}

#[test]
fn capabilities_distinguish_parsed_checked_and_executable_constructs() {
    let output = morva(&["capabilities"]);
    let stdout = text(&output.stdout);
    assert!(stdout.contains("\nconstruct support:\n"));
    assert!(stdout.contains("  ensures clause: executable, critical\n"));
    assert!(stdout.contains(
        "  String and ID fields with string literals (== and != only): executable, critical\n"
    ));
    assert!(stdout.contains(
        "  opaque rule (always reported; scenarios running it fail as not simulatable): parsed, critical\n"
    ));
    assert!(stdout.contains("  soft behavior 'idempotent': parsed, critical\n"));
    assert!(stdout.contains("  soft behavior 'implementation_hint': parsed, advisory\n"));

    let json = text(&morva(&["capabilities", "--format", "json"]).stdout);
    assert!(json.contains(
        "\"support_levels\": [\n      \"parsed\",\n      \"checked\",\n      \"executable\"\n    ]"
    ));
    assert!(json.contains("\"construct\": \"soft behavior 'retry'\""));
}

const OPAQUE: &str = "system Shop {
entity Order {
total: Integer
tax: Integer
}
action ComputeTax(order: Order) {
requires order.total > 0
opaque \"tax table by jurisdiction\"
}
scenario Tax {
given order.total = 10
given order.tax = 0
run ComputeTax(order)
expect order.tax == 0
}
}
";

/// DKS-1309: an opaque rule warns in compatible `check`, fails `--strict`,
/// is listed by `inspect`, and fails `simulate` in every mode.
#[test]
fn opaque_rules_are_visible_and_never_simulate_as_pass() {
    let path = model("opaque", OPAQUE);
    let file = path.to_str().expect("UTF-8 path");

    let compatible = morva(&["check", file]);
    assert_eq!(compatible.status.code(), Some(0));
    assert!(text(&compatible.stderr).contains("warning[MORVA5003]"));

    let strict = morva(&["check", "--strict", file]);
    assert_eq!(strict.status.code(), Some(1));
    assert!(text(&strict.stderr).contains("error[MORVA5003]"));

    let inspect = morva(&["inspect", file]);
    assert_eq!(inspect.status.code(), Some(0));
    assert!(text(&inspect.stdout).contains("  opaque rules: 1\n    ComputeTax\n"));

    let json = morva(&["inspect", "--format", "json", file]);
    let stdout = text(&json.stdout);
    assert!(stdout.contains("\"opaque_rule_count\": 1"));
    assert!(stdout.contains("\"reason\": \"tax table by jurisdiction\""));

    for args in [
        vec!["simulate", file, "Tax"],
        vec!["simulate", "--strict", file, "Tax"],
    ] {
        let output = morva(&args);
        assert_ne!(output.status.code(), Some(0), "{args:?}");
        assert!(output.stdout.is_empty() || !text(&output.stdout).contains("PASS"));
        assert!(
            text(&output.stderr).contains("error[MORVA4005]"),
            "{args:?}"
        );
    }
    fs::remove_file(path).ok();
}
