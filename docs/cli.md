# CLI design

The executable is `morva`. Commands should be scriptable, deterministic, and quiet on success unless useful output was requested.

## Implemented

```text
morva check [--strict] <file-or-directory>  Parse and run current semantic checks
morva parse <file-or-directory>  Print declarations, enum members, fields, parameters, and clauses
morva inspect <file-or-directory>  Print a stable text summary of the semantic model
morva simulate [--strict] <file-or-directory> <scenario>  Run one checked scenario in memory
morva prove <file-or-directory> [action]  Prove or refute each rule for one step of every action
morva prove --any-steps <file-or-directory> [action]  The same for every state that runs reach from an initial state
morva export <file>  Print the checked-semantics protocol document (always JSON)
morva capabilities  Print the authoritative capability inventory
morva help          Show concise usage
```

`capabilities` takes no model input, reads no files, and prints the core
`capabilities()` inventory as stable, deterministic text: version, semantic
declarations, clauses, expression forms, operators, literals, builtin types and
aliases, simulation value types and phases, compatibility containers, soft
behaviors, and explicitly unsupported categories. Repeat runs are
byte-identical and exit `0`. The listed container and soft behavior categories
are the same constants the parser and `check`/`inspect` warnings use, so the
inventory cannot drift from executable behavior without failing tests.

`export` prints the canonical `morva.checked-semantics` v1 document of one file:
the source with its SHA-256 revision, findings, coverage, and, when the model is
valid, the complete checked model with resolved names and types. An invalid model
still prints a document with its findings and exits `1`. A directory is a usage
error, because the protocol covers single files. `--format json` is accepted and
changes nothing. Only the file name enters the document, never its path.

`prove` prints one verdict per rule of each action (entity invariants, action
invariants, `ensures`, lifecycle writes): `PROVED`, `COUNTEREXAMPLE` with the
replayed input and writes, `UNKNOWN` with reasons, or `UNREACHABLE`. It exits `0`
only when every rule is proved. With `--format json` the `report` carries
`summary` counts and `actions[].obligations[]` (`kind`, `location`, `verdict`,
`reasons`, `counterexample`). An unknown or ambiguous action name is
`MORVA4006`. `--any-steps` starts from every state that any sequence of runs
reaches from an initial state. It also lists the facts it proved on the way, and a
counterexample is a whole run. In JSON, `scope` is `one_step` or `any_steps`,
`facts[]` carries `entity`, `when`, `holds`, and `counterexample.steps[]` carries
`action`, `arguments`, `changes`; both are empty for one step. See [proofs.md](proofs.md) for what each verdict claims.

`simulate` takes a qualified scenario name (`Payouts.Replay`) or a short name that
is unique in the whole system. `inspect` lists names in qualified form.

`check`, `parse`, and `inspect` all parse and run the current semantic checker before
producing success output. `parse` prints the typed AST surface that Morva currently
models; it does not reproduce ignored compatibility-only text.

`check` emits `warning[MORVA5001]` for each compatibility container and
`warning[MORVA5002]` for each parsed action soft behavior. Both use the same safe
path/excerpt renderer, remain on stderr, and do not change success exit `0`; only
errors suppress the `ok:` line and exit `1`. `parse`, `inspect`, and `simulate` do
not render these warnings.

### Strict mode

`--strict` (accepted anywhere after the command, for `check` and `simulate` only;
any other command exits `2`) classifies every notice by support level and
criticality. Support levels are `parsed` (accepted by the parser only),
`checked` (validated by `check`) and `executable` (evaluated by `simulate`).
The soft behaviors `atomic`, `idempotent`, `timeout`, and `retry` state business
guarantees that Morva only parses, so they are `critical`; `implementation_hint`
and compatibility containers (whose contents are still checked) are `advisory`.

- `check --strict` renders a critical notice as `error[MORVA5002]` with its source
  location and a `= strict: critical declaration is parsed only
  (critical_declaration_not_executed)` line, suppresses `ok:`, and exits `1`.
  Advisory notices stay warnings and do not change the exit code.
- `simulate --strict` rejects a scenario whose action declares a critical soft
  behavior with `error[MORVA4004]` at that declaration before any phase runs, so
  no `result: PASS` can be reported for an unexecuted guarantee.
- Without `--strict` both commands keep the compatible behavior above.

`capabilities` lists the same classification under `construct support:`, one
line per construct with its level and criticality.

`inspect` appends an `unmodeled:` summary derived from the same core analysis
notices whenever the model contains compatibility containers or action soft
behaviors: total item count, then container kind/name pairs and action/soft
behavior pairs in source order (project file order first for directories). It
shows only structured kinds and names — never skipped body text — and claims no
validation or execution of the listed items. Models without unmodeled content
print no summary, keeping the existing inspect text unchanged. The summary is on
stdout and repeat runs are byte-identical.

A directory is a flat Morva project. Discovery includes only direct-child regular
files whose extension is exactly lowercase `.morva`, ignores other files,
subdirectories, and symlinks, and sorts candidates by filename bytes. Every file
must contain exactly one top-level `system` with the same name. Morva merges only
their child declarations and keeps module scopes as written. It reads
all candidates before model output; an empty directory, invalid UTF-8, or discovery/
read failure exits `2` without partial stdout. Model errors exit `1` and identify the
responsible file with its local line, column, excerpt, and marker.

Candidate filenames must be valid UTF-8; an otherwise matching non-UTF-8 filename
is an input error (`2`) rather than a lossy source identity. Project reads reject
symlinks and paths resolving outside the selected directory, then bind validation
and UTF-8 decoding to the opened file handle. Portable standard-library APIs cannot
make `open` atomically `nofollow` on every platform; metadata identity is rechecked
before reading, with the residual concurrent same-file mutation limit documented in
the architecture.

Exit codes are `0` for success, `1` for invalid input, and `2` for command or file usage errors.
Invalid input diagnostics include a stable code, line and column, and a source marker. LF, CRLF, and CR each advance one logical line, including in mixed files; newline terminators are omitted from excerpts. Each displayed source excerpt and marker is limited to 160 rendered characters, keeps the error start visible, and uses `...` for cropped context. Tabs expand to four spaces while the reported logical column still counts each tab as one character; control and non-ASCII bytes are escaped without splitting an escape fragment. This is not a total stderr limit: diagnostic messages and safely escaped UTF-8 paths are not truncated. Every CLI result safely escapes control characters in displayed paths.

## Machine output

Notice diagnostics in `check --format json` always carry `support`,
`criticality`, and `reason`. `reason` is `null` unless strict mode blocks the
notice, in which case `severity` is `error`, `reason` is
`critical_declaration_not_executed`, and `success` is `false`. The
`capabilities` payload adds `support_levels` and `construct_support`
(`construct`, `level`, `criticality`); the inventory version is `8`.


All commands accept `--format json`. Machine output writes exactly one
versioned JSON envelope to stdout and nothing to stderr:

```json
{ "protocol": "morva.cli", "schema_version": 1, "command": "check", "success": true, "diagnostics": [] }
```

Each diagnostic carries `severity` (`error`/`warning`), the stable `code`, the
complete `message`, and a `location` with the real source path, 1-based
line/column, and the file-local byte span — project diagnostics never expose
virtual offsets, and rare source-less project diagnostics use `location: null`.
Model errors keep exit `1` with `success: false`; unreadable input, discovery
failures, and usage errors (once `--format json` is recognized) return a
machine error envelope `{ "error": { "kind": "input" | "usage", "message": … } }`
with exit `2`. Output is deterministic — no timestamps, absolute machine paths,
or environment noise — and JSON escaping keeps control characters out of the
terminal. `schema_version` only changes with a reviewed incompatible protocol
change. Without `--format json` every command keeps its existing human output
and exit codes.

`parse --format json` embeds the structured AST as an `ast` member: every node
uses an explicit stable `kind` with semantic fields (declarations, members,
fields with written type names, parameters, soft behavior kinds, clauses, and
recursive `binary`/`not`/`or` expression nodes), and every location carries the
real source path with its file-local span. The merged multi-file system shell
is synthetic and reports `location: null` instead of impersonating one file.
Skipped compatibility and implementation-hint bodies are never echoed. The AST
JSON is a read-only structured view; it is not a lossless serialization of the
original `.morva` source.

`inspect --format json` carries both `diagnostics` (the same coverage warnings
as `check`) and a separate `summary`: modeled declarations with per-kind counts,
and `unmodeled` compatibility containers and soft behaviors with structured
classification, names, real source identity, and file-local spans — never
skipped body text. Warning-only models keep `success: true` and exit `0`.

`capabilities --format json` serializes the same core capability inventory as
the human command, without reading any model file. The envelope carries two
versions with distinct meanings: `schema_version` is the morva.cli JSON
protocol version, and `capabilities.version` is the reviewed capability-model
version from `morva_core::capabilities()`; either changes only with its own
reviewed contract change.

`simulate --format json` embeds a `report` with the system, scenario, action,
all seven phases in fixed order (each `passed`, `failed`, or `not_run`),
deterministic state changes and final state with explicitly typed values
(`boolean`, `integer` as a decimal string, `enum` with type and member), and a
`failure` object carrying the phase, runtime message, and the responsible real
source location. It also carries `outcome`, `action_committed`, `initial_state`,
and `committed_state` (the accepted post-state, the pre-state after a rejection,
or `null` for an invalid scenario); `state` remains the attempted state.
Since DKS-1195 the report also carries `failed_step` (the 1-based index of the
first step that was not committed, or `null`), `failure.step`, and `steps`:
one object per attempted run with `index`, `run` (the run target as written),
`action` (the executed action; for a dispatch the one enabled handler, or
`null`), the six action phases, `changes`, `outcome`, `committed_state`, and
`failure`. A single-run scenario has one step and its other fields are
unchanged. Scenario-selection errors reuse the machine diagnostic shape
with exit `1`; no PASS/FAIL text or human phase table mixes into machine
output.

## Planned, not implemented

```text
morva grill <file>
morva review <file>
morva map <file>
```

Machine-readable diagnostics and configuration should be introduced only when editor or automation integration begins.

`simulate` prints its selected action, fixed execution phases, state changes, final in-memory state, an `outcome:` line, and PASS/FAIL result. A successful simulation exits `0`; a model or runtime failure exits `1`. It never executes implementation hints or accesses external state.

The outcome is `committed`, `expectation_failed` (the action committed but a
scenario `expect` missed), `rejected` (a requires, effect overflow, invariant, or
ensures failure; the whole transition is rolled back), or `invalid_scenario`
(the givens could not establish a pre-state). For `rejected` and
`invalid_scenario` the `changes` and `state` headers read `(attempted, not
committed)` and a `committed state (rolled back to pre-state):` block (or
`committed state: <none>`) follows, so a failed trace is never presented as an
accepted post-state.

A scenario with several runs prints `phases (givens, then the last attempted
step):`, then a `steps:` list with each step's run target, the action it
executed (`Success -> SucceedPending`), its outcome and its changes, and a
`failed step: N` line when a step was not committed. Simulation stops at the
first such step.
