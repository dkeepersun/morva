use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_FILE: AtomicUsize = AtomicUsize::new(0);

fn morva(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_morva"))
        .args(args)
        .output()
        .expect("run morva")
}

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/order.morva")
}

fn temporary_model(label: &str, source: &[u8]) -> PathBuf {
    let unique = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "morva-{label}-{}-{unique}.morva",
        std::process::id()
    ));
    fs::write(&path, source).expect("write fixture");
    path
}

struct TemporaryProject(PathBuf);

impl Deref for TemporaryProject {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for TemporaryProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temporary_project(label: &str) -> TemporaryProject {
    let unique = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("morva-{label}-{}-{unique}", std::process::id()));
    fs::create_dir(&path).expect("create project fixture");
    TemporaryProject(path)
}

fn write_project_source(project: &Path, name: &str, source: &[u8]) {
    fs::write(project.join(name), source).expect("write project source");
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8 output")
}

fn diagnostic_content(stderr: &str, line_number: usize) -> (&str, &str) {
    let source_prefix = format!("{line_number:>3} | ");
    let mut lines = stderr.lines();
    let source_line = lines
        .by_ref()
        .find(|line| line.starts_with(&source_prefix))
        .expect("source excerpt");
    let marker_line = lines
        .find(|line| line.starts_with("   | ") && line.contains('^'))
        .expect("marker following source excerpt");
    (
        source_line
            .strip_prefix(&source_prefix)
            .expect("source prefix"),
        marker_line.strip_prefix("   | ").expect("marker prefix"),
    )
}

#[test]
fn check_parse_and_inspect_the_example() {
    let example = example();
    let path = example.to_str().expect("UTF-8 path");
    let checked = morva(&["check", path]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));
    assert_eq!(text(&checked.stdout), format!("ok: {path}\n"));
    // `module Orders` is a real scope, not an unmodeled container.
    assert!(!text(&checked.stderr).contains("MORVA5001"));
    assert_eq!(
        text(&checked.stderr).matches("warning[MORVA5002]").count(),
        2
    );

    let parsed = morva(&["parse", path]);
    assert!(parsed.status.success(), "{}", text(&parsed.stderr));
    let parsed = text(&parsed.stdout);
    assert!(parsed.contains("member Pending"));
    assert!(parsed.contains("field status: OrderStatus"));
    assert!(parsed.contains("action Confirm(order: Order)"));
    assert!(parsed.contains("effects order.status = Confirmed"));
    assert!(parsed.contains("scenario NormalConfirmation"));
    assert!(parsed.contains("run Confirm(order)"));

    let inspected = morva(&["inspect", path]);
    assert!(inspected.status.success(), "{}", text(&inspected.stderr));
    assert_eq!(
        text(&inspected.stdout),
        "system: Shop\nenums: 1\n  OrderStatus: 3 member(s)\nentities: 1\n  Orders.Order: 2 field(s), 0 invariant(s)\nactions: 1\n  Orders.Confirm: 1 parameter(s), 1 requires, 1 effects, 1 ensures, 0 invariants\nscenarios: 1\n  Orders.NormalConfirmation: 1 given(s), 1 run, 1 expect(s)\nunmodeled: 2 item(s)\n  compatibility containers: 0\n  action soft behaviors: 2\n    Orders.Confirm: idempotent\n    Orders.Confirm: implementation_hint\n"
    );
    assert!(text(&inspected.stderr).is_empty());
}

#[test]
fn inspect_lists_unmodeled_project_content_in_stable_file_and_source_order() {
    let project = temporary_project("inspect-unmodeled");
    write_project_source(
        &project,
        "10-first.morva",
        b"system Shop {\n  policy Refunds {}\n  action Save {\n    retry 2\n    atomic\n  }\n}\n",
    );
    write_project_source(
        &project,
        "20-second.morva",
        b"system Shop {\n  service Billing {}\n  action Load {\n    timeout 5\n  }\n}\n",
    );
    let path = project.to_str().unwrap();
    let first = morva(&["inspect", path]);
    assert!(first.status.success(), "{}", text(&first.stderr));
    let stdout = text(&first.stdout);
    let summary = stdout
        .split_once("unmodeled: 5 item(s)\n")
        .expect("unmodeled summary")
        .1;
    assert_eq!(
        summary,
        "  compatibility containers: 2\n    policy Refunds\n    service Billing\n  action soft behaviors: 3\n    Save: retry\n    Save: atomic\n    Load: timeout\n"
    );
    let second = morva(&["inspect", path]);
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(first.status.code(), second.status.code());
}

#[test]
fn syntax_and_semantic_errors_exit_one_with_stable_locations() {
    let syntax = temporary_model(
        "syntax",
        b"system Shop {\n  action Confirm(order Order) {}\n}\n",
    );
    let output = morva(&["check", syntax.to_str().expect("UTF-8 path")]);
    fs::remove_file(syntax).expect("remove fixture");
    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error[MORVA1008]"));
    assert!(stderr.contains(":2:24"));
    assert!(!stderr.contains("warning[MORVA5001]"));

    let semantic = temporary_model(
        "semantic",
        b"system Shop {\n  enum State { Open }\n  entity Item { state: State }\n  action Check(item: Item) { requires item.state == Closed }\n}\n",
    );
    let output = morva(&["check", semantic.to_str().expect("UTF-8 path")]);
    fs::remove_file(semantic).expect("remove fixture");
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("error[MORVA2012]"));
}

#[test]
fn tabs_are_expanded_without_changing_the_reported_column() {
    let path = temporary_model(
        "tab",
        b"system Shop {\n\taction Confirm(order Order) {}\n}\n",
    );
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr.contains(":2:23"));
    assert!(stderr.contains("2 |     action Confirm(order Order) {}"));
    assert!(!stderr.contains('\t'));
}

#[test]
fn control_characters_are_escaped_in_diagnostics() {
    let path = temporary_model("control", b"system Shop {\n  \x01\n}\n");
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr.contains("error[MORVA1001]"));
    assert!(stderr.contains("2 |   \\x01"));
    assert!(!stderr.as_bytes().contains(&1));
}

#[test]
fn long_line_diagnostic_at_start_has_a_bounded_right_window() {
    let mut source = vec![1];
    source.extend(std::iter::repeat_n(b' ', 100_000));
    source.extend_from_slice(b"\nSECOND_LINE_MUST_NOT_BE_SCANNED_INTO_THE_WINDOW\n");
    let path = temporary_model("long-start", &source);
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    let (excerpt, marker) = diagnostic_content(&stderr, 1);
    assert!(excerpt.len() <= 160, "excerpt width: {}", excerpt.len());
    assert!(marker.len() <= 160, "marker width: {}", marker.len());
    assert!(excerpt.starts_with("\\x01"));
    assert!(excerpt.ends_with("..."));
    assert!(!excerpt.contains("SECOND_LINE"));
    assert!(marker.starts_with("^^^^"));
}

#[test]
fn diagnostic_window_crops_only_above_the_160_width_threshold() {
    for (width, cropped) in [(159, false), (160, false), (161, true)] {
        let mut source = vec![1];
        source.extend(std::iter::repeat_n(b' ', width - 4));
        let path = temporary_model(&format!("threshold-{width}"), &source);
        let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
        fs::remove_file(path).expect("remove fixture");

        assert_eq!(output.status.code(), Some(1));
        let stderr = text(&output.stderr);
        let (excerpt, marker) = diagnostic_content(&stderr, 1);
        assert_eq!(excerpt.len(), width.min(160));
        assert_eq!(excerpt.ends_with("..."), cropped);
        assert_eq!(marker, "^^^^");
    }
}

#[test]
fn long_line_diagnostic_in_middle_keeps_the_marker_visible() {
    let mut source = b"system Shop {".to_vec();
    source.extend(std::iter::repeat_n(b' ', 50_000));
    source.push(1);
    source.extend(std::iter::repeat_n(b' ', 50_000));
    let path = temporary_model("long-middle", &source);
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains(":1:50014"));
    let (excerpt, marker) = diagnostic_content(&stderr, 1);
    assert!(excerpt.len() <= 160, "excerpt width: {}", excerpt.len());
    assert!(marker.len() <= 160, "marker width: {}", marker.len());
    assert!(excerpt.starts_with("..."));
    assert!(excerpt.ends_with("..."));
    assert!(excerpt.contains("\\x01"));
    assert_eq!(marker.find('^'), excerpt.find("\\x01"));
}

#[test]
fn long_line_diagnostic_at_end_has_a_bounded_left_window() {
    let mut source = vec![b' '; 100_000];
    source.push(1);
    let path = temporary_model("long-end", &source);
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains(":1:100001"));
    let (excerpt, marker) = diagnostic_content(&stderr, 1);
    assert!(excerpt.len() <= 160, "excerpt width: {}", excerpt.len());
    assert!(marker.len() <= 160, "marker width: {}", marker.len());
    assert!(excerpt.starts_with("..."));
    assert!(excerpt.ends_with("\\x01"));
    assert!(!excerpt.ends_with("..."));
    assert!(marker.ends_with("^^^^"));
}

#[test]
fn diagnostic_window_adds_a_left_ellipsis_only_beyond_72_width() {
    for (left_width, cropped) in [(72, false), (73, true)] {
        let mut source = vec![b' '; left_width];
        source.push(1);
        let path = temporary_model(&format!("left-threshold-{left_width}"), &source);
        let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
        fs::remove_file(path).expect("remove fixture");

        assert_eq!(output.status.code(), Some(1));
        let stderr = text(&output.stderr);
        let (excerpt, marker) = diagnostic_content(&stderr, 1);
        assert_eq!(excerpt.starts_with("..."), cropped);
        assert_eq!(marker.find('^'), excerpt.find("\\x01"));
        assert!(excerpt.ends_with("\\x01"));
    }
}

#[test]
fn long_line_eof_diagnostic_keeps_a_visible_bounded_caret() {
    let mut source = b"system Shop {".to_vec();
    source.extend(std::iter::repeat_n(b' ', 100_000));
    let path = temporary_model("long-eof", &source);
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error[MORVA1003]"));
    assert!(stderr.contains(":1:100014"));
    let (excerpt, marker) = diagnostic_content(&stderr, 1);
    assert!(excerpt.len() <= 160, "excerpt width: {}", excerpt.len());
    assert!(marker.len() <= 160, "marker width: {}", marker.len());
    assert!(excerpt.starts_with("..."));
    assert_eq!(
        marker.chars().filter(|character| *character == '^').count(),
        1
    );
}

#[test]
fn multiline_span_marks_only_its_bounded_start_line_window() {
    let mut source = b"system One {".to_vec();
    source.extend(std::iter::repeat_n(b' ', 100_000));
    source.extend_from_slice(b"}\nsystem Two {}\n");
    let path = temporary_model("multiline-span", &source);
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error[MORVA2001]"));
    assert!(stderr.contains(":1:1"));
    let (excerpt, marker) = diagnostic_content(&stderr, 1);
    assert!(excerpt.len() <= 160, "excerpt width: {}", excerpt.len());
    assert!(marker.len() <= 160, "marker width: {}", marker.len());
    assert!(excerpt.starts_with("system One {"));
    assert!(excerpt.ends_with("..."));
    assert!(marker.starts_with('^'));
    assert!(!excerpt.contains("system Two"));
}

#[test]
fn diagnostic_window_preserves_escaped_fragment_boundaries() {
    let mut source = vec![b'\t'; 30];
    source.push(1);
    source.extend(std::iter::repeat_n(b' ', 100));
    let path = temporary_model("fragment-boundary", &source);
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains(":1:31"));
    let (excerpt, marker) = diagnostic_content(&stderr, 1);
    assert_eq!(excerpt.len(), 160);
    assert_eq!(marker.len(), 79);
    assert!(excerpt.starts_with("..."));
    assert!(excerpt.ends_with("..."));
    assert!(excerpt.contains("\\x01"));
    assert!(!excerpt.contains('\t'));
    assert_eq!(marker.find('^'), Some(75));
    assert!(marker.ends_with("^^^^"));
}

#[test]
fn long_line_non_ascii_diagnostic_keeps_the_complete_codepoint_escape() {
    let mut source = vec![b' '; 100];
    source.extend_from_slice("é".as_bytes());
    source.extend(std::iter::repeat_n(b' ', 100));
    let path = temporary_model("long-non-ascii", &source);
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error[MORVA1002]"));
    assert!(stderr.contains(":1:101"));
    let (excerpt, marker) = diagnostic_content(&stderr, 1);
    assert!(excerpt.len() <= 160);
    assert!(marker.len() <= 160);
    assert!(excerpt.contains("\\xC3\\xA9"));
    assert!(!excerpt.contains('é'));
    assert!(marker.ends_with("^^^^^^^^"));
}

#[test]
fn crlf_diagnostic_excludes_the_carriage_return_from_its_excerpt() {
    let path = temporary_model(
        "crlf",
        b"system Shop {\r\n  action Confirm(order Order) {}\r\n}\r\n",
    );
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains(":2:24"));
    assert!(stderr.contains("2 |   action Confirm(order Order) {}"));
    assert!(!stderr.contains("\\x0D"));
    assert!(!stderr.contains('\r'));
}

#[test]
fn mixed_newlines_share_one_logical_line_and_excerpt_contract() {
    let path = temporary_model(
        "mixed-newlines",
        b"system Shop {\r  enum State { Open }\r\n  entity Item { state: State }\n  action Check(item: Item) { requires item.state == Missing }\r}\n",
    );
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error[MORVA2012]"));
    assert!(stderr.contains(":4:53"));
    assert!(stderr.contains("4 |   action Check(item: Item) { requires item.state == Missing }"));
    assert!(!stderr.contains("\\x0D"));
    assert!(!stderr.contains("Missing }\\x0D}"));
}

#[test]
fn eof_after_each_newline_sequence_has_the_same_location_and_caret() {
    for (label, newline) in [("lf", "\n"), ("crlf", "\r\n"), ("cr", "\r")] {
        let source = format!("system Shop {{{newline}");
        let path = temporary_model(&format!("newline-eof-{label}"), source.as_bytes());
        let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
        fs::remove_file(path).expect("remove fixture");

        assert_eq!(output.status.code(), Some(1));
        let stderr = text(&output.stderr);
        assert!(stderr.contains("error[MORVA1003]"));
        assert!(stderr.contains(":2:1"), "{label}: {stderr:?}");
        let (excerpt, marker) = diagnostic_content(&stderr, 2);
        assert_eq!(excerpt, "");
        assert_eq!(marker, "^");
    }
}

#[test]
fn carriage_return_at_eof_is_a_logical_line_terminator() {
    let path = temporary_model(
        "cr-at-eof",
        b"system Shop { action Confirm(order Order) {}\r",
    );
    let output = morva(&["check", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error[MORVA1008]"));
    assert!(stderr.contains(":1:36"));
    assert!(stderr.contains("1 | system Shop { action Confirm(order Order) {}"));
    assert!(!stderr.contains("\\x0D"));
    assert!(!stderr.contains('\r'));
}

#[test]
fn long_line_simulation_failure_uses_the_bounded_diagnostic_window() {
    let mut source = b"system Test {\n  entity Counter { count: Integer }\n  action Check(counter: Counter) {\n    requires".to_vec();
    source.extend(std::iter::repeat_n(b' ', 50_000));
    source.extend_from_slice(b"counter.count > 0");
    source.extend(std::iter::repeat_n(b' ', 50_000));
    source.extend_from_slice(
        b"\n  }\n  scenario Invalid {\n    given counter.count = 0\n    run Check(counter)\n    expect true\n  }\n}\n",
    );
    let path = temporary_model("long-simulation", &source);
    let output = morva(&["simulate", path.to_str().expect("UTF-8 path"), "Invalid"]);
    fs::remove_file(path).expect("remove fixture");

    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stdout).contains("result: FAIL"));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("simulation[requires]: predicate evaluated to false"));
    assert!(stderr.contains(":4:50013"));
    let (excerpt, marker) = diagnostic_content(&stderr, 4);
    assert!(excerpt.len() <= 160);
    assert!(marker.len() <= 160);
    assert!(excerpt.starts_with("..."));
    assert!(excerpt.ends_with("..."));
    assert!(excerpt.contains("counter.count > 0"));
    assert_eq!(marker.find('^'), excerpt.find("counter.count > 0"));
}

#[test]
fn control_characters_in_utf8_paths_are_escaped_for_every_cli_result() {
    let valid = temporary_model(
        "path-\n\t\r\u{1b}\u{7f}-success",
        b"system Shop { action Save { retry 2 } }\n",
    );
    let success = morva(&["check", valid.to_str().expect("UTF-8 path")]);
    fs::remove_file(valid).expect("remove fixture");
    assert!(success.status.success());
    assert!(text(&success.stderr).contains("warning[MORVA5002]"));

    let missing = std::env::temp_dir().join(format!(
        "morva-path-\n\t\r\u{1b}\u{7f}-missing-{}-{}-absent.morva",
        std::process::id(),
        NEXT_FILE.fetch_add(1, Ordering::Relaxed)
    ));
    let read_error = morva(&["check", missing.to_str().expect("UTF-8 path")]);
    assert_eq!(read_error.status.code(), Some(2));
    let simulation_read_error =
        morva(&["simulate", missing.to_str().expect("UTF-8 path"), "Missing"]);
    assert_eq!(simulation_read_error.status.code(), Some(2));

    let invalid = temporary_model("path-\n\t\r\u{1b}\u{7f}-model", b"\x01");
    let model_error = morva(&["check", invalid.to_str().expect("UTF-8 path")]);
    fs::remove_file(invalid).expect("remove fixture");
    assert_eq!(model_error.status.code(), Some(1));

    let runtime = temporary_model(
        "path-\n\t\r\u{1b}\u{7f}-runtime",
        br#"system Test {
  entity Counter { count: Integer }
  action Check(counter: Counter) { requires counter.count > 0 }
  scenario Invalid {
    given counter.count = 0
    run Check(counter)
    expect true
  }
}
"#,
    );
    let runtime_error = morva(&["simulate", runtime.to_str().expect("UTF-8 path"), "Invalid"]);
    fs::remove_file(runtime).expect("remove fixture");
    assert_eq!(runtime_error.status.code(), Some(1));

    for output in [
        text(&success.stdout),
        text(&success.stderr),
        text(&read_error.stderr),
        text(&simulation_read_error.stderr),
        text(&model_error.stderr),
        text(&runtime_error.stderr),
    ] {
        assert!(output.contains(r"path-\n\t\r\u{1b}\u{7f}-"), "{output:?}");
        assert!(!output.contains("path-\n"), "{output:?}");
        assert!(!output.contains('\t'), "{output:?}");
        assert!(!output.contains('\r'), "{output:?}");
        assert!(!output.contains('\u{1b}'), "{output:?}");
        assert!(!output.contains('\u{7f}'), "{output:?}");
    }
}

#[test]
fn usage_and_file_errors_exit_two() {
    assert_eq!(morva(&["unknown"]).status.code(), Some(2));
    assert_eq!(
        morva(&["check", "/definitely/missing/model.morva"])
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn simulate_reports_the_example_transition_and_passes() {
    let example = example();
    let output = morva(&[
        "simulate",
        example.to_str().expect("UTF-8 path"),
        "NormalConfirmation",
    ]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("action: Orders.Confirm"));
    assert!(stdout.contains("order.status: Pending -> Confirmed"));
    assert!(stdout.contains("requires: PASS"));
    assert!(stdout.contains("expects: PASS"));
    assert!(stdout.ends_with("result: PASS\n"));
}

#[test]
fn simulation_model_failure_exits_one_and_renders_its_span() {
    let path = temporary_model(
        "simulation-failure",
        br#"system Test {
  entity Counter { count: Integer }
  action Increment(counter: Counter) {
    requires counter.count > 0
    effects counter.count += 1
  }
  scenario Invalid {
    given counter.count = 0
    run Increment(counter)
    expect true
  }
}
"#,
    );
    let output = morva(&["simulate", path.to_str().expect("UTF-8 path"), "Invalid"]);
    fs::remove_file(path).expect("remove fixture");
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stdout).contains("result: FAIL"));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("simulation[requires]: predicate evaluated to false"));
    assert!(stderr.contains("requires counter.count > 0"));
}

#[test]
fn unknown_simulation_selection_exits_one_but_usage_stays_two() {
    let example = example();
    let output = morva(&["simulate", example.to_str().expect("UTF-8 path"), "Missing"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("error[MORVA4001]"));
    assert_eq!(morva(&["simulate", "only-a-file"]).status.code(), Some(2));
}

#[test]
fn all_commands_accept_a_sorted_multi_file_project() {
    let project = temporary_project("commands");
    write_project_source(
        &project,
        "20-behavior.morva",
        br#"/* behavior /* remains nested */ notes */
system Shop {
  action Confirm(order: Order) {
    requires order.status == Pending
    effects order.status = Confirmed
    ensures order.status == Confirmed
  }
  scenario Happy {
    given order.status = Pending
    run Confirm(order)
    expect order.status == Confirmed
  }
}
"#,
    );
    write_project_source(
        &project,
        "10-types.morva",
        br#"/* types
   /* nested */
*/
system Shop {
  enum State {
    Pending
    Confirmed
  }
  entity Order { status: State }
}
"#,
    );
    let path = project.to_str().unwrap();

    let checked = morva(&["check", path]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));
    assert!(text(&checked.stdout).contains("ok:"));

    let parsed = morva(&["parse", path]);
    assert!(parsed.status.success(), "{}", text(&parsed.stderr));
    let parsed = text(&parsed.stdout);
    assert!(parsed.find("enum State").unwrap() < parsed.find("action Confirm").unwrap());

    let inspected = morva(&["inspect", path]);
    assert!(inspected.status.success(), "{}", text(&inspected.stderr));
    assert!(text(&inspected.stdout).contains("actions: 1"));

    let simulated = morva(&["simulate", path, "Happy"]);
    assert!(simulated.status.success(), "{}", text(&simulated.stderr));
    assert!(text(&simulated.stdout).ends_with("result: PASS\n"));
}

#[test]
fn project_discovery_ignores_non_candidates_subdirectories_and_symlinks() {
    let project = temporary_project("filter");
    write_project_source(&project, "model.morva", b"system Shop {}\n");
    write_project_source(&project, "ignored.MORVA", b"system Wrong {}\n");
    write_project_source(&project, "notes.txt", b"system Wrong {}\n");
    let nested = project.join("nested");
    fs::create_dir(&nested).unwrap();
    write_project_source(&nested, "nested.morva", b"system Wrong {}\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink(project.join("model.morva"), project.join("linked.morva")).unwrap();
    #[cfg(unix)]
    {
        let outside = temporary_model("outside-project", b"system Wrong {}\n");
        std::os::unix::fs::symlink(&outside, project.join("outside.morva")).unwrap();
        let output = morva(&["inspect", project.to_str().unwrap()]);
        fs::remove_file(outside).unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
    }

    let output = morva(&["inspect", project.to_str().unwrap()]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        "system: Shop\nenums: 0\nentities: 0\nactions: 0\nscenarios: 0\n"
    );
}

#[test]
fn project_errors_use_the_responsible_file_and_local_location() {
    let syntax = temporary_project("project-syntax");
    write_project_source(&syntax, "10-ok.morva", b"system Shop {}\n");
    write_project_source(
        &syntax,
        "20-bad.morva",
        b"system Shop {\n  action Broken(item Item) {}\n}\n",
    );
    let output = morva(&["check", syntax.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert!(stderr.contains("20-bad.morva:2:22"), "{stderr}");
    assert!(!stderr.contains("10-ok.morva:"));
    let (excerpt, marker) = diagnostic_content(&stderr, 2);
    assert_eq!(excerpt, "  action Broken(item Item) {}");
    assert_eq!(marker, "                     ^^^^");

    let semantic = temporary_project("project-semantic");
    write_project_source(
        &semantic,
        "10-type.morva",
        b"system Shop { entity Item { active: Boolean } }\n",
    );
    write_project_source(
        &semantic,
        "20-action.morva",
        b"system Shop { action Check(item: Item) { requires item.missing } }\n",
    );
    let output = morva(&["check", semantic.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    let missing = "system Shop { action Check(item: Item) { requires item.missing } }"
        .find("missing")
        .unwrap();
    assert!(
        stderr.contains(&format!("20-action.morva:1:{}", missing + 1)),
        "{stderr}"
    );
    let (excerpt, marker) = diagnostic_content(&stderr, 1);
    assert_eq!(
        excerpt,
        "system Shop { action Check(item: Item) { requires item.missing } }"
    );
    assert_eq!(marker, format!("{}^^^^^^^", " ".repeat(missing)));
}

#[test]
fn project_runtime_failure_maps_to_its_local_source() {
    let project = temporary_project("project-runtime");
    write_project_source(
        &project,
        "10-type.morva",
        b"system Shop { entity Counter { count: Integer } }\n",
    );
    write_project_source(
        &project,
        "20-behavior.morva",
        br#"system Shop {
  action Read(counter: Counter) { requires counter.count > 0 }
  scenario Bad {
    given counter.count = 0
    run Read(counter)
    expect true
  }
}
"#,
    );
    let output = morva(&["simulate", project.to_str().unwrap(), "Bad"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stdout).contains("result: FAIL"));
    let stderr = text(&output.stderr);
    let predicate = "  action Read(counter: Counter) { requires counter.count > 0 }"
        .find("counter.count > 0")
        .unwrap();
    assert!(
        stderr.contains(&format!("20-behavior.morva:2:{}", predicate + 1)),
        "{stderr}"
    );
    let (excerpt, marker) = diagnostic_content(&stderr, 2);
    assert_eq!(
        excerpt,
        "  action Read(counter: Counter) { requires counter.count > 0 }"
    );
    assert_eq!(
        marker,
        format!("{}{}", " ".repeat(predicate), "^".repeat(17))
    );
}

#[test]
fn empty_or_non_utf8_projects_exit_two_without_stdout() {
    let empty = temporary_project("empty");
    let output = morva(&["check", empty.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());

    let invalid = temporary_project("invalid-utf8");
    write_project_source(&invalid, "model.morva", b"system Shop {}\n");
    write_project_source(&invalid, "other.morva", b"\xff");
    let output = morva(&["parse", invalid.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(text(&output.stderr).contains("other.morva"));
}

#[cfg(unix)]
#[test]
fn project_diagnostics_escape_control_characters_in_paths() {
    let project = temporary_project("project-path-\n\t\r\u{1b}\u{7f}");
    write_project_source(
        &project,
        "bad-\n\t\r\u{1b}\u{7f}.morva",
        b"system Shop { action Broken(item Item) {} }\n",
    );
    let output = morva(&["check", project.to_str().unwrap()]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains(r"project-path-\n\t\r\u{1b}\u{7f}"));
    assert!(stderr.contains(r"bad-\n\t\r\u{1b}\u{7f}.morva"));
    assert!(!stderr.contains("project-path-\n"));
    assert!(!stderr.contains("bad-\n"));
    assert!(!stderr.contains('\t'));
    assert!(!stderr.contains('\r'));
    assert!(!stderr.contains('\u{1b}'));
    assert!(!stderr.contains('\u{7f}'));
}

#[test]
fn project_shell_errors_have_precise_local_diagnostics() {
    for (label, source, message, column, carets) in [
        (
            "missing-system",
            "entity Loose {}\n",
            "must contain one top-level system",
            1,
            "^^^^^^^^^^^^^^^",
        ),
        (
            "multiple-systems",
            "system Shop {}\nsystem Shop {}\n",
            "multiple top-level systems",
            8,
            "^^^^",
        ),
        (
            "mismatched-system",
            "system Other {}\n",
            "does not match expected system 'Shop'",
            8,
            "^^^^^",
        ),
    ] {
        let project = temporary_project(label);
        write_project_source(&project, "10-good.morva", b"system Shop {}\n");
        write_project_source(&project, "20-bad.morva", source.as_bytes());
        let output = morva(&["check", project.to_str().unwrap()]);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let stderr = text(&output.stderr);
        assert!(stderr.contains(message), "{label}: {stderr}");
        let expected_line = if label == "multiple-systems" { 2 } else { 1 };
        assert!(
            stderr.contains(&format!("20-bad.morva:{expected_line}:{column}")),
            "{label}: {stderr}"
        );
        let (excerpt, marker) = diagnostic_content(&stderr, expected_line);
        assert_eq!(excerpt, source.lines().nth(expected_line - 1).unwrap());
        assert_eq!(marker, format!("{}{}", " ".repeat(column - 1), carets));
    }
}

#[test]
fn project_filenames_use_utf8_byte_order() {
    let project = temporary_project("utf8-order");
    write_project_source(
        &project,
        "z.morva",
        b"system Shop {\n  enum Zed {\n    Item\n  }\n}\n",
    );
    write_project_source(
        &project,
        "é.morva",
        b"system Shop {\n  enum Accent {\n    Item\n  }\n}\n",
    );
    let output = morva(&["parse", project.to_str().unwrap()]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.find("enum Zed").unwrap() < stdout.find("enum Accent").unwrap());
}

#[cfg(target_os = "linux")]
#[test]
fn non_utf8_candidate_filename_exits_two_without_stdout() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let project = temporary_project("non-utf8-name");
    let name = OsString::from_vec(b"bad-\xff.morva".to_vec());
    fs::write(project.join(name), b"system Shop {}\n").unwrap();
    let output = morva(&["check", project.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert!(stderr.contains("filename"));
    assert!(stderr.contains("not valid UTF-8"));
}

#[cfg(unix)]
#[test]
fn unreadable_project_source_exits_two_without_stdout() {
    use std::os::unix::fs::PermissionsExt;

    let project = temporary_project("unreadable");
    let source = project.join("model.morva");
    fs::write(&source, b"system Shop {}\n").unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o000)).unwrap();
    let output = morva(&["check", project.to_str().unwrap()]);
    fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(text(&output.stderr).contains("cannot read"));
}

#[cfg(unix)]
#[test]
fn unreadable_project_directory_exits_two_without_stdout() {
    use std::os::unix::fs::PermissionsExt;

    let project = temporary_project("unreadable-directory");
    fs::set_permissions(&*project, fs::Permissions::from_mode(0o000)).unwrap();
    let output = morva(&["check", project.to_str().unwrap()]);
    fs::set_permissions(&*project, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(text(&output.stderr).contains("cannot read project directory"));
}

#[test]
fn block_comments_preserve_the_single_file_four_command_loop() {
    let commented_source = br#"/* model rationale
   /* nested detail */
*/
system /* name */ Shop {
  entity Switch { enabled: Boolean }
  action Enable(switch: Switch) {
    effects switch.enabled = true /* state transition */
  }
  scenario Happy {
    given switch.enabled = false
    run Enable(switch)
    expect switch.enabled == true
  }
}
"#;
    let plain_source = br#"


system   Shop {
  entity Switch { enabled: Boolean }
  action Enable(switch: Switch) {
    effects switch.enabled = true
  }
  scenario Happy {
    given switch.enabled = false
    run Enable(switch)
    expect switch.enabled == true
  }
}
"#;
    let commented = temporary_model("block-comments", commented_source);
    let plain = temporary_model("plain-comments-equivalent", plain_source);
    let commented_path = commented.to_str().unwrap();
    let plain_path = plain.to_str().unwrap();

    let checked = morva(&["check", commented_path]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));

    for command in ["parse", "inspect"] {
        let commented_output = morva(&[command, commented_path]);
        let plain_output = morva(&[command, plain_path]);
        assert!(
            commented_output.status.success(),
            "{command}: {}",
            text(&commented_output.stderr)
        );
        assert_eq!(commented_output.stdout, plain_output.stdout);
        let stdout = text(&commented_output.stdout);
        assert!(!stdout.contains("model rationale"));
        assert!(!stdout.contains("state transition"));
    }

    let simulated = morva(&["simulate", commented_path, "Happy"]);
    let plain_simulated = morva(&["simulate", plain_path, "Happy"]);
    assert!(simulated.status.success(), "{}", text(&simulated.stderr));
    assert_eq!(simulated.stdout, plain_simulated.stdout);
    let stdout = text(&simulated.stdout);
    assert_eq!(
        stdout
            .lines()
            .filter(|line| line.starts_with("  ") && line.ends_with(": PASS"))
            .count(),
        7
    );
    assert!(stdout.contains("  switch.enabled: true"));
    assert!(stdout.ends_with("result: PASS\n"));

    fs::remove_file(commented).unwrap();
    fs::remove_file(plain).unwrap();
}

#[test]
fn unterminated_block_comment_cli_diagnostic_marks_the_outer_two_bytes() {
    let source = b"system Shop {\r\n  /* outer\n     /* inner still open";
    let path = temporary_model("unterminated-block-comment", source);
    let output = morva(&["check", path.to_str().unwrap()]);
    fs::remove_file(&path).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error[MORVA1024]: unterminated block comment"));
    assert!(stderr.contains(":2:3"), "{stderr}");
    let (excerpt, marker) = diagnostic_content(&stderr, 2);
    assert_eq!(excerpt, "  /* outer");
    assert_eq!(marker, "  ^^");
}

#[test]
fn later_project_source_unterminated_comment_uses_local_path_line_and_marker() {
    let project = temporary_project("later-comment-error");
    write_project_source(&project, "10-good.morva", b"system Shop {}\n");
    write_project_source(
        &project,
        "20-bad.morva",
        b"system Shop {\r\n  entity Item {}\r\n  /* outer\r\n     /* inner still open",
    );
    let output = morva(&["check", project.to_str().unwrap()]);

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error[MORVA1024]: unterminated block comment"));
    assert!(stderr.contains("20-bad.morva:3:3"), "{stderr}");
    assert!(!stderr.contains("10-good.morva:"));
    let (excerpt, marker) = diagnostic_content(&stderr, 3);
    assert_eq!(excerpt, "  /* outer");
    assert_eq!(marker, "  ^^");
}

#[test]
fn token_split_comment_cli_diagnostic_marks_the_triggering_opener() {
    let source = b"system Sh/**//**/op {}\n";
    let path = temporary_model("split-token-comment", source);
    let output = morva(&["check", path.to_str().unwrap()]);
    fs::remove_file(path).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error[MORVA1025]: comment cannot split a token"));
    assert!(stderr.contains(":1:10"), "{stderr}");
    let (excerpt, marker) = diagnostic_content(&stderr, 1);
    assert_eq!(excerpt, "system Sh/**//**/op {}");
    assert_eq!(marker, "         ^^");
}

#[test]
fn check_renders_compatibility_warning_without_failing() {
    let source = b"system Shop {\n  service Orders {}\n}\n";
    let path = temporary_model("compat-warning", source);
    let output = morva(&["check", path.to_str().unwrap()]);
    fs::remove_file(&path).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        text(&output.stdout),
        format!("ok: {}\n", path.to_string_lossy())
    );
    let stderr = text(&output.stderr);
    assert!(stderr.contains(
        "warning[MORVA5001]: compatibility service 'Orders' is parsed but not semantically validated"
    ));
    assert!(stderr.contains(":2:11"), "{stderr}");
    let (excerpt, marker) = diagnostic_content(&stderr, 2);
    assert_eq!(excerpt, "  service Orders {}");
    assert_eq!(marker, "          ^^^^^^");
}

#[test]
fn project_check_maps_compatibility_warning_to_the_responsible_file() {
    let project = temporary_project("compat-warning-project");
    write_project_source(&project, "10-empty.morva", b"system Shop {}\n");
    write_project_source(
        &project,
        "20-compat.morva",
        b"system Shop {\n  service Orders {}\n}\n",
    );

    let output = morva(&["check", project.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        text(&output.stdout),
        format!("ok: {}\n", project.to_string_lossy())
    );
    let stderr = text(&output.stderr);
    assert_eq!(stderr.matches("warning[MORVA5001]").count(), 1);
    assert!(stderr.contains("20-compat.morva:2:11"), "{stderr}");
    assert!(!stderr.contains("10-empty.morva:"), "{stderr}");
    let (excerpt, marker) = diagnostic_content(&stderr, 2);
    assert_eq!(excerpt, "  service Orders {}");
    assert_eq!(marker, "          ^^^^^^");
}

#[test]
fn compatibility_warning_and_semantic_error_are_both_rendered() {
    let source = b"system Shop {\n  service Orders {}\n  entity Item { value: Missing }\n}\n";
    let path = temporary_model("compat-warning-error", source);
    let output = morva(&["check", path.to_str().unwrap()]);
    fs::remove_file(path).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    let warning = stderr.find("warning[MORVA5001]").expect("warning");
    let error = stderr.find("error[MORVA2007]").expect("semantic error");
    assert!(warning < error, "{stderr}");
}

#[test]
fn check_renders_action_soft_behavior_warning_without_failing() {
    let source = b"system Shop {\n  action Save {\n    retry 2\n  }\n}\n";
    let path = temporary_model("soft-warning", source);
    let output = morva(&["check", path.to_str().unwrap()]);
    fs::remove_file(&path).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        text(&output.stdout),
        format!("ok: {}\n", path.to_string_lossy())
    );
    let stderr = text(&output.stderr);
    assert!(stderr.contains(
        "warning[MORVA5002]: action 'Save' soft behavior 'retry' is parsed but not semantically validated or executed by simulation"
    ));
    assert!(stderr.contains(":3:5"), "{stderr}");
    let (excerpt, marker) = diagnostic_content(&stderr, 3);
    assert_eq!(excerpt, "    retry 2");
    assert_eq!(marker, "    ^^^^^");
}

#[test]
fn project_check_maps_soft_warnings_and_keeps_merged_order() {
    let project = temporary_project("soft-warning-project");
    write_project_source(&project, "10-empty.morva", b"system Shop {}\n");
    write_project_source(
        &project,
        "20-soft.morva",
        b"system Shop {\n  action Save {\n    atomic\n    retry 2\n  }\n  entity Bad { value: Missing }\n}\n",
    );

    let output = morva(&["check", project.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert_eq!(stderr.matches("warning[MORVA5002]").count(), 2);
    assert!(stderr.contains("20-soft.morva:3:5"), "{stderr}");
    assert!(stderr.contains("20-soft.morva:4:5"), "{stderr}");
    assert!(!stderr.contains("10-empty.morva:"), "{stderr}");
    let atomic = stderr.find("soft behavior 'atomic'").unwrap();
    let retry = stderr.find("soft behavior 'retry'").unwrap();
    let error = stderr.find("error[MORVA2007]").unwrap();
    assert!(atomic < retry && retry < error, "{stderr}");
}

#[test]
fn malformed_soft_behavior_cli_input_reports_only_the_parser_error() {
    let source = b"system Shop {\n  action Save {\n    atomic { value }\n  }\n}\n";
    let path = temporary_model("soft-syntax", source);
    let output = morva(&["check", path.to_str().unwrap()]);
    fs::remove_file(path).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error[MORVA1014]"), "{stderr}");
    assert!(!stderr.contains("warning[MORVA5002]"), "{stderr}");
}

#[test]
fn cli_simulation_output_is_identical_with_or_without_soft_behaviors() {
    let plain = br#"system Test {
  entity Counter { count: Integer }
  action Increment(counter: Counter) { effects counter.count += 1 }
  scenario Happy {
    given counter.count = 1
    run Increment(counter)
    expect counter.count == 2
  }
}
"#;
    let soft = br#"system Test {
  entity Counter { count: Integer }
  action Increment(counter: Counter) {
    atomic
    idempotent
    timeout 30
    retry 2
    implementation_hint { adapter { ignored } }
    effects counter.count += 1
  }
  scenario Happy {
    given counter.count = 1
    run Increment(counter)
    expect counter.count == 2
  }
}
"#;
    let plain_path = temporary_model("plain-simulation", plain);
    let soft_path = temporary_model("soft-simulation", soft);
    let plain_output = morva(&["simulate", plain_path.to_str().unwrap(), "Happy"]);
    let soft_output = morva(&["simulate", soft_path.to_str().unwrap(), "Happy"]);
    fs::remove_file(plain_path).unwrap();
    fs::remove_file(soft_path).unwrap();

    assert!(
        plain_output.status.success(),
        "{}",
        text(&plain_output.stderr)
    );
    assert!(
        soft_output.status.success(),
        "{}",
        text(&soft_output.stderr)
    );
    assert_eq!(soft_output.stdout, plain_output.stdout);
    assert!(soft_output.stderr.is_empty());
    let stdout = text(&soft_output.stdout);
    assert!(!stdout.contains("atomic"));
    assert!(!stdout.contains("retry"));
    assert!(!stdout.contains("implementation_hint"));
}

#[test]
fn capabilities_prints_the_stable_inventory_without_reading_models() {
    let first = morva(&["capabilities"]);
    assert!(first.status.success(), "{}", text(&first.stderr));
    assert!(first.stderr.is_empty());
    let stdout = text(&first.stdout);
    assert!(stdout.starts_with("capabilities: v9\n"));
    assert!(stdout.contains(
        "\ndeclarations: system, module, entity, enum, lifecycle, action, dispatch, scenario\n"
    ));
    assert!(stdout.contains(
        "\nexpression forms: path reference, Integer literal, Boolean literal, string literal (one line; \\\" \\\\ \\n \\t escapes), binary comparison, Boolean negation, grouped predicate, Boolean disjunction (left-associative, short-circuit), arithmetic (+, -, * and unary -, checked for overflow), grouped arithmetic, built-in function call, aggregate over a list (sum, count, where), quantifier over a list (forall, exists, where; simulated, never statically solved), list of instances (scenario given only)\n"
    ));
    assert!(stdout.contains("\narithmetic operators: +, -, *\n"));
    assert!(stdout.contains(
        "\nfunctions: div_floor, div_ceil, div_trunc, div_half_up, div_half_even, prorate_floor, prorate_ceil, prorate_trunc, prorate_half_up, prorate_half_even, min, max, date, add_days, days_between, business_date\n"
    ));
    assert!(stdout.contains("\ncomparison operators: ==, !=, >, >=, <, <=\n"));
    assert!(stdout.contains("\nassignment operators: =, +=, -=\n"));
    assert!(stdout.contains(
        "\nsimulation phases: givens, initial invariants, requires, effects, final invariants, ensures, expects\n"
    ));
    assert!(stdout.contains(
        "\ncompatibility containers (parsed, not validated): service, event, flow, policy\n"
    ));
    assert!(stdout.contains(
        "\naction soft behaviors (parsed, not validated or executed): atomic, idempotent, timeout, retry, implementation_hint\n"
    ));
    assert!(stdout.contains("\nunsupported:\n"));

    let second = morva(&["capabilities"]);
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(first.status.code(), second.status.code());

    assert_eq!(morva(&["capabilities", "extra"]).status.code(), Some(2));
}

#[test]
fn parse_renders_negated_and_grouped_predicates() {
    let path = temporary_model(
        "negation",
        b"system Shop {\n  entity Order { paid: Boolean }\n  action Close(order: Order) {\n    requires !order.paid\n    ensures !(order.paid == true)\n  }\n}\n",
    );
    let output = morva(&["parse", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");
    assert!(output.status.success(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("requires !order.paid"));
    assert!(stdout.contains("ensures !(order.paid == true)"));
}

#[test]
fn parse_renders_disjunction_predicates() {
    let path = temporary_model(
        "disjunction",
        b"system Shop {\n  entity Order { vip: Boolean\n    paid: Boolean }\n  action Ship(order: Order) {\n    requires order.vip || order.paid\n    ensures !(order.vip || order.paid)\n  }\n}\n",
    );
    let output = morva(&["parse", path.to_str().expect("UTF-8 path")]);
    fs::remove_file(path).expect("remove fixture");
    assert!(output.status.success(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("requires order.vip || order.paid"));
    assert!(stdout.contains("ensures !(order.vip || order.paid)"));
}

#[test]
fn json_check_emits_one_versioned_envelope_for_a_clean_model() {
    let path = temporary_model("json-clean", b"system Shop {}\n");
    let output = morva(&[
        "check",
        "--format",
        "json",
        path.to_str().expect("UTF-8 path"),
    ]);
    fs::remove_file(&path).expect("remove fixture");
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(
        text(&output.stdout),
        "{\n  \"protocol\": \"morva.cli\",\n  \"schema_version\": 1,\n  \"command\": \"check\",\n  \"success\": true,\n  \"diagnostics\": []\n}\n"
    );
}

#[test]
fn json_check_reports_structured_diagnostics_with_locations() {
    let path = temporary_model("json-warn", b"system Shop {\n  service Compat {}\n}\n");
    let path_text = path.to_str().expect("UTF-8 path").to_owned();
    let first = morva(&["check", "--format", "json", &path_text]);
    let second = morva(&["check", "--format", "json", &path_text]);
    fs::remove_file(&path).expect("remove fixture");
    assert!(first.status.success());
    assert!(first.stderr.is_empty());
    assert_eq!(first.stdout, second.stdout, "byte-identical repeats");
    let stdout = text(&first.stdout);
    assert!(stdout.contains("\"success\": true"));
    assert!(stdout.contains("\"severity\": \"warning\""));
    assert!(stdout.contains("\"code\": \"MORVA5001\""));
    assert!(stdout.contains("\"line\": 2"));
    assert!(stdout.contains("\"column\": 11"));
    assert!(stdout.contains("\"start\": 24"));

    let broken = temporary_model(
        "json-error",
        b"system Shop {\n  entity Order { status: Missing }\n}\n",
    );
    let output = morva(&["check", "--format", "json", broken.to_str().unwrap()]);
    fs::remove_file(&broken).expect("remove fixture");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty(), "no human text mixes into stderr");
    let stdout = text(&output.stdout);
    assert!(stdout.contains("\"success\": false"));
    assert!(stdout.contains("\"severity\": \"error\""));
    assert!(stdout.contains("\"code\": \"MORVA2007\""));
}

#[test]
fn json_check_maps_project_diagnostics_to_real_files() {
    let project = temporary_project("json-project");
    write_project_source(
        &project,
        "10-ok.morva",
        b"system Shop {\n  policy Rules {}\n}\n",
    );
    write_project_source(
        &project,
        "20-bad.morva",
        b"system Shop {\n  entity Order { status: Missing }\n}\n",
    );
    let output = morva(&["check", "--format", "json", project.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let stdout = text(&output.stdout);
    assert!(stdout.contains("\"success\": false"));
    assert!(stdout.contains("20-bad.morva\""));
    assert!(stdout.contains("10-ok.morva\""));
    assert!(stdout.contains("\"code\": \"MORVA2007\""));
    assert!(stdout.contains("\"code\": \"MORVA5001\""));
    assert!(!stdout.contains("virtual"));
}

#[test]
fn json_check_uses_a_machine_error_envelope_for_input_and_usage_errors() {
    let output = morva(&[
        "check",
        "--format",
        "json",
        "/definitely/missing/model.morva",
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stderr.is_empty());
    let stdout = text(&output.stdout);
    assert!(stdout.starts_with("{\n  \"protocol\": \"morva.cli\",\n  \"schema_version\": 1,\n  \"command\": \"check\",\n  \"success\": false,\n  \"error\": {\n    \"kind\": \"input\","));

    let usage = morva(&["check", "--format", "json"]);
    assert_eq!(usage.status.code(), Some(2));
    assert!(usage.stderr.is_empty());
    assert!(text(&usage.stdout).contains("\"kind\": \"usage\""));

    let unknown_format = morva(&["check", "--format", "xml", "model.morva"]);
    assert_eq!(unknown_format.status.code(), Some(2));
    assert!(
        text(&unknown_format.stdout).contains("Usage:"),
        "unrecognized format stays human"
    );
}

#[test]
fn json_parse_emits_the_structured_ast_with_recursive_boolean_nodes() {
    let path = temporary_model(
        "json-ast",
        b"system Shop {\r\n  // comment\r\n  entity Order { vip: Boolean\r\n    paid: Boolean }\r\n  service Compat {}\r\n  action Ship(order: Order) {\r\n    requires !order.paid || order.vip\r\n    implementation_hint { secret body }\r\n  }\r\n}\r\n",
    );
    let path_text = path.to_str().expect("UTF-8 path").to_owned();
    let first = morva(&["parse", "--format", "json", &path_text]);
    let second = morva(&["parse", "--format", "json", &path_text]);
    fs::remove_file(&path).expect("remove fixture");
    assert!(first.status.success(), "{}", text(&first.stderr));
    assert!(first.stderr.is_empty());
    assert_eq!(first.stdout, second.stdout, "byte-identical repeats");
    let stdout = text(&first.stdout);
    assert!(stdout.contains("\"command\": \"parse\""));
    assert!(stdout.contains("\"kind\": \"or\""));
    assert!(stdout.contains("\"kind\": \"not\""));
    assert!(stdout.contains("\"kind\": \"container\""));
    assert!(stdout.contains("\"container_kind\": \"service\""));
    assert!(stdout.contains("\"behavior\": \"implementation_hint\""));
    assert!(
        !stdout.contains("secret body"),
        "skipped compatibility text is never echoed"
    );
    assert!(!stdout.contains("Debug"));
}

#[test]
fn json_parse_marks_the_merged_project_system_as_synthetic() {
    let project = temporary_project("json-ast-project");
    write_project_source(
        &project,
        "10-types.morva",
        b"system Shop {\n  entity Order { open: Boolean }\n}\n",
    );
    write_project_source(
        &project,
        "20-actions.morva",
        b"system Shop {\n  action Close(order: Order) {\n    requires order.open\n  }\n}\n",
    );
    let output = morva(&["parse", "--format", "json", project.to_str().unwrap()]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains("\"kind\": \"system\",\n    \"name\": \"Shop\",\n    \"location\": null")
    );
    assert!(stdout.contains("10-types.morva\""));
    assert!(stdout.contains("20-actions.morva\""));
    assert!(!stdout.contains("virtual"));

    let broken = temporary_project("json-ast-error");
    write_project_source(
        &broken,
        "10-bad.morva",
        b"system Shop {\n  action A(x Order) {}\n}\n",
    );
    let output = morva(&["parse", "--format", "json", broken.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    assert!(text(&output.stdout).contains("\"severity\": \"error\""));
}

#[test]
fn json_inspect_separates_modeled_and_unmodeled_classifications() {
    let project = temporary_project("json-inspect");
    write_project_source(
        &project,
        "10-first.morva",
        b"system Shop {\n  policy Refunds {}\n  entity Order { open: Boolean }\n}\n",
    );
    write_project_source(
        &project,
        "20-second.morva",
        b"system Shop {\n  action Close(order: Order) {\n    retry 2\n    requires order.open\n  }\n}\n",
    );
    let path = project.to_str().unwrap();
    let first = morva(&["inspect", "--format", "json", path]);
    let second = morva(&["inspect", "--format", "json", path]);
    assert!(first.status.success(), "{}", text(&first.stderr));
    assert!(first.stderr.is_empty());
    assert_eq!(first.stdout, second.stdout, "byte-identical repeats");
    let stdout = text(&first.stdout);
    assert!(stdout.contains("\"command\": \"inspect\""));
    assert!(stdout.contains("\"success\": true"));
    assert!(stdout.contains("\"item_count\": 2"));
    assert!(stdout.contains("\"container_kind\": \"policy\""));
    assert!(stdout.contains("\"behavior\": \"retry\""));
    assert!(stdout.contains("10-first.morva\""));
    assert!(stdout.contains("20-second.morva\""));
    assert!(stdout.contains("\"severity\": \"warning\""));
    assert!(stdout.contains("\"soft_behavior_count\": 1"));
    assert!(!stdout.contains("virtual"));

    let clean = temporary_model("json-inspect-clean", b"system Shop {}\n");
    let output = morva(&["inspect", "--format", "json", clean.to_str().unwrap()]);
    fs::remove_file(&clean).expect("remove fixture");
    assert!(output.status.success());
    let stdout = text(&output.stdout);
    assert!(stdout.contains("\"item_count\": 0"));
    assert!(stdout.contains("\"diagnostics\": []"));
}

#[test]
fn json_capabilities_serializes_the_same_core_inventory() {
    let first = morva(&["capabilities", "--format", "json"]);
    let second = morva(&["capabilities", "--format", "json"]);
    assert!(first.status.success());
    assert!(first.stderr.is_empty());
    assert_eq!(first.stdout, second.stdout, "byte-identical repeats");
    let stdout = text(&first.stdout);
    assert!(stdout.contains("\"command\": \"capabilities\""));
    assert!(stdout.contains("\"schema_version\": 1"));
    assert!(stdout.contains("\"version\": 9"));
    for fragment in [
        "\"declarations\": [\n      \"system\",",
        "\"comparison_operators\": [\n      \"==\",",
        "\"simulation_phases\": [\n      \"givens\",",
        "\"compatibility_containers\": [\n      \"service\",",
        "\"soft_behaviors\": [\n      \"atomic\",",
        "\"unsupported\": [",
        "\"alias\": \"Bool\"",
    ] {
        assert!(stdout.contains(fragment), "missing {fragment}");
    }
    // The JSON view consumes the same core inventory as the human view.
    let human = morva(&["capabilities"]);
    let human_text = text(&human.stdout);
    assert!(human_text.contains(
        "declarations: system, module, entity, enum, lifecycle, action, dispatch, scenario"
    ));
    assert!(stdout.contains("\"scenario\"\n    ],"));
}

#[test]
fn json_simulate_reports_the_seven_phases_and_typed_values() {
    let example = example();
    let path = example.to_str().expect("UTF-8 path");
    let first = morva(&["simulate", "--format", "json", path, "NormalConfirmation"]);
    let second = morva(&["simulate", "--format", "json", path, "NormalConfirmation"]);
    assert!(first.status.success(), "{}", text(&first.stderr));
    assert!(first.stderr.is_empty());
    assert_eq!(first.stdout, second.stdout, "byte-identical repeats");
    let stdout = text(&first.stdout);
    assert!(stdout.contains("\"command\": \"simulate\""));
    assert!(stdout.contains("\"success\": true"));
    assert!(stdout.contains("\"system\": \"Shop\""));
    assert!(stdout.contains("\"scenario\": \"Orders.NormalConfirmation\""));
    assert!(stdout.contains("\"action\": \"Orders.Confirm\""));
    for phase in [
        "givens",
        "initial invariants",
        "requires",
        "effects",
        "final invariants",
        "ensures",
        "expects",
    ] {
        assert!(
            stdout.contains(&format!(
                "\"phase\": \"{phase}\",\n        \"status\": \"passed\""
            )),
            "missing passed phase {phase}"
        );
    }
    assert!(stdout.contains("\"type\": \"enum\""));
    assert!(stdout.contains("\"member\": \"Confirmed\""));
    assert!(stdout.contains("\"failure\": null"));
    assert!(!stdout.contains("PASS"));
    assert!(!stdout.contains("FAIL"));
}

#[test]
fn json_simulate_marks_failed_and_not_run_phases_with_a_located_failure() {
    let project = temporary_project("json-simulate-fail");
    write_project_source(
        &project,
        "10-model.morva",
        b"system Shop {\n  entity Order { open: Boolean }\n  action Close(order: Order) {\n    requires order.open\n    effects order.open = false\n  }\n}\n",
    );
    write_project_source(
        &project,
        "20-scenarios.morva",
        b"system Shop {\n  scenario Closed {\n    given order.open = false\n    run Close(order)\n    expect true\n  }\n}\n",
    );
    let output = morva(&[
        "simulate",
        "--format",
        "json",
        project.to_str().unwrap(),
        "Closed",
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let stdout = text(&output.stdout);
    assert!(stdout.contains("\"success\": false"));
    assert!(stdout.contains("\"phase\": \"requires\",\n        \"status\": \"failed\""));
    assert!(stdout.contains("\"phase\": \"effects\",\n        \"status\": \"not_run\""));
    assert!(stdout.contains("\"phase\": \"expects\",\n        \"status\": \"not_run\""));
    assert!(stdout.contains("\"message\": \"predicate evaluated to false\""));
    assert!(
        stdout.contains("10-model.morva\""),
        "failure maps to the responsible model file"
    );
    assert!(!stdout.contains("virtual"));

    let unknown = morva(&[
        "simulate",
        "--format",
        "json",
        project.to_str().unwrap(),
        "Nope",
    ]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(unknown.stderr.is_empty());
    let stdout = text(&unknown.stdout);
    assert!(stdout.contains("\"code\": \"MORVA4001\""));
    assert!(stdout.contains("\"success\": false"));
}

#[test]
fn multi_run_scenarios_report_each_step_and_the_first_failed_step() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/payout-replay.morva");
    let path = path.to_str().unwrap();
    let human = morva(&["simulate", path, "TimeoutThenSuccessThenFailure"]);
    assert!(human.status.success(), "{}", text(&human.stderr));
    let stdout = text(&human.stdout);
    assert!(stdout.contains("\nsteps:\n  1. Timeout -> TimeoutWhileHeld: committed\n"));
    assert!(stdout.contains("\n  3. Failure -> FailAfterPayment: committed\n"));

    let json = morva(&[
        "simulate",
        "--format",
        "json",
        path,
        "TimeoutThenSuccessThenFailure",
    ]);
    let stdout = text(&json.stdout);
    assert!(stdout.contains("\"failed_step\": null"));
    assert!(stdout.contains("\"run\": \"Success\""));
    assert!(stdout.contains("\"action\": \"SucceedPending\""));

    let failing = temporary_model(
        "multi-run-failure",
        b"system S {
  entity Box { n: Integer }
  action Dec(b: Box) {
    requires b.n > 0
    effects b.n -= 1
  }
  scenario Trial {
    given x.n = 1
    run Dec(x)
    expect x.n == 0
    run Dec(x)
    expect x.n == 0
  }
}
",
    );
    let output = morva(&[
        "simulate",
        "--format",
        "json",
        failing.to_str().unwrap(),
        "Trial",
    ]);
    assert_eq!(output.status.code(), Some(1));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("\"failed_step\": 2"));
    assert!(stdout.contains("\"step\": 2"));
    assert!(stdout.contains("\"outcome\": \"rejected\""));
}

#[test]
fn export_prints_the_checked_semantics_document() {
    let example = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/payout-replay.morva"
    );
    let run = |arguments: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_morva"))
            .args(arguments)
            .output()
            .unwrap()
    };
    let valid = run(&["export", example]);
    assert_eq!(valid.status.code(), Some(0));
    let json = text(&valid.stdout);
    assert!(json.starts_with("{\n  \"protocol\": \"morva.checked-semantics\""));
    assert!(json.contains("\"name\": \"payout-replay.morva\""));
    assert!(!json.contains("examples/"), "the path stays private");
    assert_eq!(
        run(&["export", example, "--format", "json"]).stdout,
        valid.stdout
    );

    let broken = std::env::temp_dir().join(format!("morva-export-{}.morva", std::process::id()));
    std::fs::write(&broken, "system S { entity E { a: Missing } }\n").unwrap();
    let invalid = run(&["export", broken.to_str().unwrap()]);
    std::fs::remove_file(&broken).unwrap();
    assert_eq!(invalid.status.code(), Some(1));
    assert!(text(&invalid.stdout).contains("\"status\": \"invalid\""));

    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/order-project");
    let project = run(&["export", directory]);
    assert_eq!(project.status.code(), Some(2));
    assert!(text(&project.stdout).contains("export takes one .morva file"));
    assert_eq!(run(&["export", "/missing.morva"]).status.code(), Some(2));
}

#[test]
fn prove_reports_verdicts_and_exits_by_result() {
    let model = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/wallet-debit.morva"
    );
    let proved = morva(&["prove", model]);
    assert_eq!(proved.status.code(), Some(0));
    assert!(
        text(&proved.stdout)
            .ends_with("result: 3 proved, 0 counterexample, 0 unknown, 0 unreachable\n"),
        "{}",
        text(&proved.stdout)
    );

    let project = temporary_project("prove");
    let source = fs::read_to_string(model)
        .unwrap()
        .replace("requires amount > 0", "");
    fs::write(project.join("wallet.morva"), source).unwrap();
    let path = project.to_str().unwrap();
    let broken = morva(&["prove", path, "Freeze"]);
    assert_eq!(broken.status.code(), Some(1));
    let output = text(&broken.stdout);
    assert!(
        output.contains("COUNTEREXAMPLE: invariant of a: Account"),
        "{output}"
    );
    assert!(
        output.contains("before:") && output.contains("changes:"),
        "{output}"
    );

    let json = morva(&["prove", "--format", "json", path]);
    assert_eq!(json.status.code(), Some(1));
    let output = text(&json.stdout);
    assert!(
        output.contains("\"verdict\": \"counterexample\""),
        "{output}"
    );
    assert!(
        output.contains("\"kind\": \"entity_invariant\""),
        "{output}"
    );

    let unknown = morva(&["prove", path, "Missing"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(text(&unknown.stderr).contains("MORVA4006"));
}

#[test]
fn prove_any_steps_reports_facts_and_whole_runs() {
    let model = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/payout-steps.morva"
    );
    assert_eq!(morva(&["prove", model]).status.code(), Some(1));
    let proved = morva(&["prove", "--any-steps", model]);
    assert_eq!(proved.status.code(), Some(0));
    let output = text(&proved.stdout);
    assert!(
        output.contains(
            "  Payout: when state == Submitted or state == Paid or state == Failed: amount > 0\n"
        ),
        "{output}"
    );

    let project = temporary_project("prove-any-steps");
    let source = fs::read_to_string(model)
        .unwrap()
        .replace("requires amount > 0", "");
    fs::write(project.join("payout.morva"), source).unwrap();
    let path = project.to_str().unwrap();
    let broken = morva(&["prove", path, "Fail", "--any-steps"]);
    assert_eq!(broken.status.code(), Some(1));
    let output = text(&broken.stdout);
    assert!(
        output.contains("    step 1: Submit(p: payout1, a: account1, amount: "),
        "{output}"
    );
    assert!(output.contains("    step 2: Fail(p: payout1, "), "{output}");

    let json = morva(&["prove", "--any-steps", "--format", "json", path]);
    let output = text(&json.stdout);
    for part in [
        "\"scope\": \"any_steps\"",
        "\"facts\": [",
        "\"steps\": [",
        "\"instance\": \"payout1\"",
    ] {
        assert!(output.contains(part), "{part}: {output}");
    }
    let single = morva(&["prove", "--format", "json", path]);
    assert!(text(&single.stdout).contains("\"scope\": \"one_step\""));

    assert_eq!(
        morva(&["check", "--any-steps", path]).status.code(),
        Some(2)
    );
}
