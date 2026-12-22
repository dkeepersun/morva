//! Shared machine-output payloads for Morva integrations.
//!
//! The CLI's `--format json` envelope and the MCP tools serve the same
//! versioned payload schema; this crate is the single implementation both
//! consume, so no transport maintains a second diagnostic, AST, summary, or
//! simulation table. It depends only on `morva-core` and stays std-only.

use morva_core::json::Json;
use morva_core::{
    AnalysisFinding, Assignment, CheckMode, ClauseExpression, Declaration, Diagnostic, Document,
    Expr, ExprKind, Notice, NoticeKind, Obligation, ObligationKind, Path, Project,
    ProjectDiagnostic, ProjectFinding, ProofScope, RunArgument, STRICT_BLOCKING_REASON,
    ScenarioItem, SimulationPhase, Span, SupportLevel, TraceArgument, TraceStep, Value, Verdict,
    analyze, simulate_with_mode,
};

pub const MACHINE_PROTOCOL: &str = "morva.cli";
pub const MACHINE_SCHEMA_VERSION: u64 = 1;

/// One caller-visible source: a display name (a file path for the CLI, a
/// logical name for MCP) plus its exact UTF-8 text.
pub struct NamedSource<'a> {
    pub name: &'a str,
    pub text: &'a str,
}

/// A checked model plus the source identities every location maps back to.
pub enum MachineModel<'a> {
    Single {
        source: NamedSource<'a>,
        document: &'a Document,
    },
    Project {
        sources: Vec<NamedSource<'a>>,
        project: &'a Project,
    },
}

impl MachineModel<'_> {
    pub fn document(&self) -> &Document {
        match self {
            Self::Single { document, .. } => document,
            Self::Project { project, .. } => project.document(),
        }
    }

    /// Maps a document span (virtual for projects) to its owning source name,
    /// text, and file-local span.
    fn try_locate(&self, span: Span) -> Option<(&str, &str, Span)> {
        match self {
            Self::Single { source, .. } => Some((source.name, source.text, span)),
            Self::Project { sources, project } => {
                let local = project.locate_virtual_span(span)?;
                let source = &sources[local.source_id.0];
                Some((source.name, source.text, local.local_span))
            }
        }
    }

    fn locate(&self, span: Span) -> Json {
        match self.try_locate(span) {
            Some((name, text, local)) => source_location(name, text, local),
            None => Json::Null,
        }
    }
}

/// 1-based line and column of a byte offset, honoring LF, CRLF, and CR.
pub fn line_and_column(source: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(source.len());
    let bytes = source.as_bytes();
    let mut cursor = 0;
    let mut line = 1;
    let mut line_start = 0;
    while cursor < offset {
        match bytes[cursor] {
            b'\r' if bytes.get(cursor + 1) == Some(&b'\n') => {
                if cursor + 1 >= offset {
                    break;
                }
                cursor += 2;
                line += 1;
                line_start = cursor;
            }
            b'\r' | b'\n' => {
                cursor += 1;
                line += 1;
                line_start = cursor;
            }
            _ => cursor += 1,
        }
    }
    let column = source[line_start..offset].chars().count() + 1;
    (line, column)
}

pub fn envelope(command: &str, success: bool, extra: Vec<(&'static str, Json)>) -> Json {
    let mut members = vec![
        ("protocol", Json::string(MACHINE_PROTOCOL)),
        ("schema_version", Json::UInt(MACHINE_SCHEMA_VERSION)),
        ("command", Json::string(command)),
        ("success", Json::Bool(success)),
    ];
    members.extend(extra);
    Json::Object(members)
}

pub fn render(envelope: &Json) -> String {
    let mut out = String::new();
    envelope.write(&mut out, 0);
    out.push('\n');
    out
}

pub fn error_envelope(command: &str, kind: &str, message: &str) -> Json {
    envelope(
        command,
        false,
        vec![(
            "error",
            Json::Object(vec![
                ("kind", Json::string(kind)),
                ("message", Json::string(message)),
            ]),
        )],
    )
}

pub fn source_location(name: &str, text: &str, span: Span) -> Json {
    let (line, column) = line_and_column(text, span.start);
    Json::Object(vec![
        ("source", Json::string(name)),
        ("line", Json::UInt(line as u64)),
        ("column", Json::UInt(column as u64)),
        (
            "span",
            Json::Object(vec![
                ("start", Json::UInt(span.start as u64)),
                ("end", Json::UInt(span.end as u64)),
            ]),
        ),
    ])
}

pub fn diagnostic(
    severity: &str,
    code: &str,
    message: &str,
    location: Option<(&str, &str, Span)>,
) -> Json {
    let location = match location {
        None => Json::Null,
        Some((name, text, span)) => source_location(name, text, span),
    };
    Json::Object(vec![
        ("severity", Json::string(severity)),
        ("code", Json::string(code)),
        ("message", Json::string(message)),
        ("location", location),
    ])
}

pub fn single_parse_diagnostics(source: &NamedSource<'_>, diagnostics: &[Diagnostic]) -> Vec<Json> {
    diagnostics
        .iter()
        .map(|item| {
            diagnostic(
                "error",
                item.code,
                &item.message,
                Some((source.name, source.text, item.span)),
            )
        })
        .collect()
}

pub fn project_diagnostic(sources: &[NamedSource<'_>], item: &ProjectDiagnostic) -> Json {
    match item {
        ProjectDiagnostic::Project { diagnostic: inner } => {
            diagnostic("error", inner.code, &inner.message, None)
        }
        ProjectDiagnostic::Source {
            source_id,
            local_diagnostic,
        } => {
            let source = &sources[source_id.0];
            diagnostic(
                "error",
                local_diagnostic.code,
                &local_diagnostic.message,
                Some((source.name, source.text, local_diagnostic.span)),
            )
        }
    }
}

pub fn project_parse_diagnostics(
    sources: &[NamedSource<'_>],
    diagnostics: &[ProjectDiagnostic],
) -> Vec<Json> {
    diagnostics
        .iter()
        .map(|item| project_diagnostic(sources, item))
        .collect()
}

/// A notice rendered as a machine diagnostic. Notices always carry their
/// support level and criticality; in strict mode a critical notice becomes an
/// `error` with a stable `reason`, otherwise `reason` is `null`.
pub fn notice_diagnostic(
    notice: &Notice,
    mode: CheckMode,
    location: Option<(&str, &str, Span)>,
) -> Json {
    let blocking = notice.blocks(mode);
    let Json::Object(mut members) = diagnostic(
        if blocking { "error" } else { "warning" },
        notice.code,
        &notice.message,
        location,
    ) else {
        unreachable!("diagnostics are objects");
    };
    members.push(("support", Json::string(notice.support().as_str())));
    members.push(("criticality", Json::string(notice.criticality().as_str())));
    members.push((
        "reason",
        if blocking {
            Json::string(STRICT_BLOCKING_REASON)
        } else {
            Json::Null
        },
    ));
    Json::Object(members)
}

/// The Story 4.1 check payload: success flag plus the merged findings in the
/// core analysis order.
pub fn check_result(model: &MachineModel<'_>) -> (bool, Vec<Json>) {
    check_result_with_mode(model, CheckMode::Compatible)
}

/// [`check_result`] in an explicit [`CheckMode`].
pub fn check_result_with_mode(model: &MachineModel<'_>, mode: CheckMode) -> (bool, Vec<Json>) {
    match model {
        MachineModel::Single { source, document } => {
            let report = analyze(document);
            let items = report
                .findings()
                .iter()
                .map(|finding| match finding {
                    AnalysisFinding::Error(error) => diagnostic(
                        "error",
                        error.code,
                        &error.message,
                        Some((source.name, source.text, error.span)),
                    ),
                    AnalysisFinding::Notice(notice) => notice_diagnostic(
                        notice,
                        mode,
                        Some((source.name, source.text, notice.span)),
                    ),
                })
                .collect();
            (report.passes(mode), items)
        }
        MachineModel::Project { sources, project } => {
            let report = project.analyze();
            let items = report
                .findings()
                .iter()
                .map(|finding| match finding {
                    ProjectFinding::Error(item) => project_diagnostic(sources, item),
                    ProjectFinding::Notice(notice) => {
                        let source = &sources[notice.source_id.0];
                        notice_diagnostic(
                            &notice.local_notice,
                            mode,
                            Some((source.name, source.text, notice.local_notice.span)),
                        )
                    }
                })
                .collect();
            (report.passes(mode), items)
        }
    }
}

/// The Story 4.2 structured AST payload. The merged multi-file system shell is
/// synthetic and reports `location: null`.
pub fn ast(model: &MachineModel<'_>) -> Json {
    let document = model.document();
    let system = document
        .declarations
        .iter()
        .find_map(|declaration| match declaration {
            Declaration::System(system) => Some(system),
            _ => None,
        })
        .expect("checked document has one system");
    let system_location = match model {
        MachineModel::Single { .. } => model.locate(system.span),
        MachineModel::Project { .. } => Json::Null,
    };
    Json::Object(vec![
        ("kind", Json::string("system")),
        ("name", Json::string(&system.name.text)),
        ("location", system_location),
        (
            "declarations",
            Json::Array(
                system
                    .declarations
                    .iter()
                    .map(|declaration| ast_declaration(declaration, model))
                    .collect(),
            ),
        ),
    ])
}

fn ast_declaration(declaration: &Declaration, model: &MachineModel<'_>) -> Json {
    match declaration {
        Declaration::System(system) => Json::Object(vec![
            ("kind", Json::string("system")),
            ("name", Json::string(&system.name.text)),
            ("location", model.locate(system.name.span)),
        ]),
        Declaration::Container(container) => Json::Object(vec![
            ("kind", Json::string("container")),
            ("container_kind", Json::string(&container.kind)),
            ("name", Json::string(&container.name.text)),
            ("location", model.locate(container.name.span)),
            (
                "declarations",
                Json::Array(
                    container
                        .declarations
                        .iter()
                        .map(|declaration| ast_declaration(declaration, model))
                        .collect(),
                ),
            ),
        ]),
        Declaration::Module(module) => Json::Object(vec![
            ("kind", Json::string("module")),
            ("name", Json::string(&module.name.text)),
            ("location", model.locate(module.name.span)),
            (
                "imports",
                Json::Array(
                    module
                        .imports
                        .iter()
                        .map(|import| {
                            Json::Object(vec![
                                ("target", Json::string(&import.target.text)),
                                ("name", Json::string(&import.local_name().text)),
                                ("location", model.locate(import.span)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "declarations",
                Json::Array(
                    module
                        .declarations
                        .iter()
                        .map(|declaration| ast_declaration(declaration, model))
                        .collect(),
                ),
            ),
        ]),
        Declaration::Lifecycle(lifecycle) => {
            let states = |states: &[morva_core::Name]| {
                Json::Array(
                    states
                        .iter()
                        .map(|state| Json::string(&state.text))
                        .collect(),
                )
            };
            Json::Object(vec![
                ("kind", Json::string("lifecycle")),
                ("name", Json::string(&lifecycle.name.text)),
                ("location", model.locate(lifecycle.name.span)),
                ("entity", Json::string(&lifecycle.entity.text)),
                ("field", Json::string(&lifecycle.field.text)),
                ("initial_states", states(&lifecycle.initial_states)),
                ("final_states", states(&lifecycle.final_states)),
                (
                    "transitions",
                    Json::Array(
                        lifecycle
                            .transitions
                            .iter()
                            .map(|transition| {
                                Json::Object(vec![
                                    ("from", Json::string(&transition.from.text)),
                                    ("to", Json::string(&transition.to.text)),
                                    ("location", model.locate(transition.to.span)),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ])
        }
        Declaration::Enum(enumeration) => Json::Object(vec![
            ("kind", Json::string("enum")),
            ("name", Json::string(&enumeration.name.text)),
            ("location", model.locate(enumeration.span)),
            (
                "members",
                Json::Array(
                    enumeration
                        .members
                        .iter()
                        .map(|member| {
                            Json::Object(vec![
                                ("name", Json::string(&member.text)),
                                ("location", model.locate(member.span)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]),
        Declaration::Entity(entity) => Json::Object(vec![
            ("kind", Json::string("entity")),
            ("name", Json::string(&entity.name.text)),
            ("location", model.locate(entity.span)),
            (
                "fields",
                Json::Array(
                    entity
                        .fields
                        .iter()
                        .map(|field| {
                            Json::Object(vec![
                                ("name", Json::string(&field.name.text)),
                                ("type", Json::string(&field.type_name.text)),
                                ("location", model.locate(field.span)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "invariants",
                Json::Array(
                    entity
                        .invariants
                        .iter()
                        .map(|invariant| ast_expression(invariant, model))
                        .collect(),
                ),
            ),
        ]),
        Declaration::Action(action) => Json::Object(vec![
            ("kind", Json::string("action")),
            ("name", Json::string(&action.name.text)),
            ("location", model.locate(action.span)),
            (
                "parameters",
                Json::Array(
                    action
                        .parameters
                        .iter()
                        .map(|parameter| {
                            Json::Object(vec![
                                ("name", Json::string(&parameter.name.text)),
                                ("type", Json::string(&parameter.type_name.text)),
                                ("location", model.locate(parameter.span)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "soft_behaviors",
                Json::Array(
                    action
                        .soft_behaviors
                        .iter()
                        .map(|behavior| {
                            Json::Object(vec![
                                ("behavior", Json::string(behavior.kind.as_str())),
                                ("location", model.locate(behavior.span)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "opaque_rules",
                Json::Array(
                    action
                        .opaque_rules
                        .iter()
                        .map(|rule| {
                            Json::Object(vec![
                                ("reason", Json::string(&rule.reason)),
                                ("location", model.locate(rule.span)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "clauses",
                Json::Array(
                    action
                        .clauses
                        .iter()
                        .map(|clause| {
                            Json::Object(vec![
                                ("kind", Json::string("clause")),
                                ("clause_kind", Json::string(clause.kind.as_str())),
                                (
                                    "expressions",
                                    Json::Array(
                                        clause
                                            .expressions
                                            .iter()
                                            .map(|expression| match expression {
                                                ClauseExpression::Predicate(predicate) => {
                                                    Json::Object(vec![
                                                        ("kind", Json::string("predicate")),
                                                        (
                                                            "expression",
                                                            ast_expression(predicate, model),
                                                        ),
                                                    ])
                                                }
                                                ClauseExpression::Assignment(assignment) => {
                                                    Json::Object(vec![
                                                        ("kind", Json::string("assignment")),
                                                        (
                                                            "assignment",
                                                            ast_assignment(assignment, model),
                                                        ),
                                                    ])
                                                }
                                            })
                                            .collect(),
                                    ),
                                ),
                                ("location", model.locate(clause.span)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]),
        Declaration::Dispatch(dispatch) => Json::Object(vec![
            ("kind", Json::string("dispatch")),
            ("name", Json::string(&dispatch.name.text)),
            ("location", model.locate(dispatch.span)),
            (
                "parameters",
                Json::Array(
                    dispatch
                        .parameters
                        .iter()
                        .map(|parameter| {
                            Json::Object(vec![
                                ("name", Json::string(&parameter.name.text)),
                                ("type", Json::string(&parameter.type_name.text)),
                                ("location", model.locate(parameter.span)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "handlers",
                Json::Array(
                    dispatch
                        .handlers
                        .iter()
                        .map(|handler| {
                            Json::Object(vec![
                                ("name", Json::string(&handler.text)),
                                ("location", model.locate(handler.span)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]),
        Declaration::Scenario(scenario) => Json::Object(vec![
            ("kind", Json::string("scenario")),
            ("name", Json::string(&scenario.name.text)),
            ("location", model.locate(scenario.span)),
            (
                "items",
                Json::Array(
                    scenario
                        .items
                        .iter()
                        .map(|item| match item {
                            ScenarioItem::Given(assignment) => Json::Object(vec![
                                ("kind", Json::string("given")),
                                ("assignment", ast_assignment(assignment, model)),
                                ("location", model.locate(assignment.span)),
                            ]),
                            ScenarioItem::Run(run) => Json::Object(vec![
                                ("kind", Json::string("run")),
                                ("action", Json::string(&run.action.text)),
                                (
                                    "arguments",
                                    Json::Array(
                                        run.arguments
                                            .iter()
                                            .map(|argument| match argument {
                                                RunArgument::Instance(name) => Json::Object(vec![
                                                    ("name", Json::string(&name.text)),
                                                    ("location", model.locate(name.span)),
                                                ]),
                                                RunArgument::Value(value) => Json::Object(vec![
                                                    ("value", ast_expression(value, model)),
                                                    ("location", model.locate(value.span)),
                                                ]),
                                            })
                                            .collect(),
                                    ),
                                ),
                                ("location", model.locate(run.span)),
                            ]),
                            ScenarioItem::Expect(expression) => Json::Object(vec![
                                ("kind", Json::string("expect")),
                                ("expression", ast_expression(expression, model)),
                                ("location", model.locate(expression.span)),
                            ]),
                        })
                        .collect(),
                ),
            ),
        ]),
    }
}

fn ast_assignment(assignment: &Assignment, model: &MachineModel<'_>) -> Json {
    Json::Object(vec![
        ("target", ast_path(&assignment.target, model)),
        ("operator", Json::string(assignment.operator.as_str())),
        ("value", ast_expression(&assignment.value, model)),
        ("location", model.locate(assignment.span)),
    ])
}

fn ast_path(path: &Path, model: &MachineModel<'_>) -> Json {
    Json::Object(vec![
        ("kind", Json::string("path")),
        (
            "segments",
            Json::Array(
                path.segments
                    .iter()
                    .map(|segment| {
                        Json::Object(vec![
                            ("name", Json::string(&segment.text)),
                            ("location", model.locate(segment.span)),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("location", model.locate(path.span)),
    ])
}

fn ast_expression(expression: &Expr, model: &MachineModel<'_>) -> Json {
    match &expression.kind {
        ExprKind::Integer(value) => Json::Object(vec![
            ("kind", Json::string("integer")),
            ("value", Json::string(&value.to_string())),
            ("location", model.locate(expression.span)),
        ]),
        ExprKind::Boolean(value) => Json::Object(vec![
            ("kind", Json::string("boolean")),
            ("value", Json::Bool(*value)),
            ("location", model.locate(expression.span)),
        ]),
        ExprKind::Path(path) => ast_path(path, model),
        ExprKind::Binary {
            left,
            operator,
            right,
        } => Json::Object(vec![
            ("kind", Json::string("binary")),
            ("operator", Json::string(operator.as_str())),
            ("left", ast_expression(left, model)),
            ("right", ast_expression(right, model)),
            ("location", model.locate(expression.span)),
        ]),
        ExprKind::Not(operand) => Json::Object(vec![
            ("kind", Json::string("not")),
            ("operand", ast_expression(operand, model)),
            ("location", model.locate(expression.span)),
        ]),
        ExprKind::Or { left, right } => Json::Object(vec![
            ("kind", Json::string("or")),
            ("left", ast_expression(left, model)),
            ("right", ast_expression(right, model)),
            ("location", model.locate(expression.span)),
        ]),
        ExprKind::String(text) => Json::Object(vec![
            ("kind", Json::string("string")),
            ("value", Json::string(text)),
            ("location", model.locate(expression.span)),
        ]),
        ExprKind::Decimal(literal) => Json::Object(vec![
            ("kind", Json::string("decimal")),
            ("value", Json::string(&literal.to_string())),
            ("location", model.locate(expression.span)),
        ]),
        ExprKind::Negate(operand) => Json::Object(vec![
            ("kind", Json::string("negate")),
            ("operand", ast_expression(operand, model)),
            ("location", model.locate(expression.span)),
        ]),
        ExprKind::Arithmetic {
            left,
            operator,
            right,
        } => Json::Object(vec![
            ("kind", Json::string("arithmetic")),
            ("operator", Json::string(operator.as_str())),
            ("left", ast_expression(left, model)),
            ("right", ast_expression(right, model)),
            ("location", model.locate(expression.span)),
        ]),
        ExprKind::Call {
            function,
            arguments,
        } => Json::Object(vec![
            ("kind", Json::string("call")),
            ("function", Json::string(&function.text)),
            (
                "arguments",
                Json::Array(
                    arguments
                        .iter()
                        .map(|argument| ast_expression(argument, model))
                        .collect(),
                ),
            ),
            ("location", model.locate(expression.span)),
        ]),
        ExprKind::Aggregate {
            function,
            binder,
            source,
            filters,
            value,
        } => {
            let mut fields = vec![
                ("kind", Json::string("aggregate")),
                ("function", Json::string(function.as_str())),
                ("row", Json::string(&binder.text)),
                ("source", ast_path(source, model)),
                (
                    "where",
                    Json::Array(
                        filters
                            .iter()
                            .map(|filter| ast_expression(filter, model))
                            .collect(),
                    ),
                ),
            ];
            if let Some(value) = value {
                fields.push(("value", ast_expression(value, model)));
            }
            fields.push(("location", model.locate(expression.span)));
            Json::Object(fields)
        }
        ExprKind::List(items) => Json::Object(vec![
            ("kind", Json::string("list")),
            (
                "items",
                Json::Array(items.iter().map(|item| Json::string(&item.text)).collect()),
            ),
            ("location", model.locate(expression.span)),
        ]),
    }
}

/// The Story 4.3 inspect payload: coverage-warning diagnostics plus the
/// modeled/unmodeled summary.
pub fn inspect(model: &MachineModel<'_>) -> (Vec<Json>, Json) {
    let mut unmodeled_containers = Vec::new();
    let mut unmodeled_behaviors = Vec::new();
    let mut unmodeled_opaque = Vec::new();
    let mut non_linear = Vec::new();
    let mut diagnostics = Vec::new();
    let mut push_notice = |kind: &NoticeKind, name: &str, text: &str, span: Span| {
        let entry_location = source_location(name, text, span);
        match kind {
            NoticeKind::CompatibilityContainer { kind, name } => {
                unmodeled_containers.push(Json::Object(vec![
                    ("container_kind", Json::string(kind)),
                    ("name", Json::string(name)),
                    ("location", entry_location),
                ]))
            }
            NoticeKind::ActionSoftBehavior { action, behavior } => {
                unmodeled_behaviors.push(Json::Object(vec![
                    ("action", Json::string(action)),
                    ("behavior", Json::string(behavior.as_str())),
                    ("location", entry_location),
                ]))
            }
            NoticeKind::OpaqueRule { action, reason } => unmodeled_opaque.push(Json::Object(vec![
                ("action", Json::string(action)),
                ("reason", Json::string(reason)),
                ("location", entry_location),
            ])),
            NoticeKind::NonLinearArithmetic { owner } => non_linear.push(Json::Object(vec![
                ("owner", Json::string(owner)),
                ("location", entry_location),
            ])),
        }
    };
    match model {
        MachineModel::Single { source, document } => {
            let report = analyze(document);
            for notice in &report.notices {
                diagnostics.push(diagnostic(
                    "warning",
                    notice.code,
                    &notice.message,
                    Some((source.name, source.text, notice.span)),
                ));
                push_notice(&notice.kind, source.name, source.text, notice.span);
            }
        }
        MachineModel::Project { sources, project } => {
            let report = project.analyze();
            for notice in &report.notices {
                let source = &sources[notice.source_id.0];
                diagnostics.push(diagnostic(
                    "warning",
                    notice.local_notice.code,
                    &notice.local_notice.message,
                    Some((source.name, source.text, notice.local_notice.span)),
                ));
                push_notice(
                    &notice.local_notice.kind,
                    source.name,
                    source.text,
                    notice.local_notice.span,
                );
            }
        }
    }

    let document = morva_core::qualified(model.document());
    let mut enumerations = Vec::new();
    let mut entities = Vec::new();
    let mut actions = Vec::new();
    let mut scenarios = Vec::new();
    let mut lifecycles = Vec::new();
    collect_lifecycles(&document.declarations, &mut lifecycles);
    collect_semantic_items(
        &document.declarations,
        &mut enumerations,
        &mut entities,
        &mut actions,
        &mut scenarios,
    );
    let system = document
        .declarations
        .iter()
        .find_map(|item| match item {
            Declaration::System(system) => Some(system.name.text.as_str()),
            _ => None,
        })
        .expect("checked document has one system");

    let modeled = Json::Object(vec![
        (
            "enums",
            Json::Array(
                enumerations
                    .iter()
                    .map(|enumeration| {
                        Json::Object(vec![
                            ("name", Json::string(&enumeration.name.text)),
                            ("member_count", Json::UInt(enumeration.members.len() as u64)),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "entities",
            Json::Array(
                entities
                    .iter()
                    .map(|entity| {
                        Json::Object(vec![
                            ("name", Json::string(&entity.name.text)),
                            ("field_count", Json::UInt(entity.fields.len() as u64)),
                            (
                                "invariant_count",
                                Json::UInt(entity.invariants.len() as u64),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "actions",
            Json::Array(
                actions
                    .iter()
                    .map(|action| {
                        let counts = |kind| {
                            action
                                .clauses
                                .iter()
                                .filter(|clause| clause.kind == kind)
                                .map(|clause| clause.expressions.len())
                                .sum::<usize>() as u64
                        };
                        Json::Object(vec![
                            ("name", Json::string(&action.name.text)),
                            (
                                "parameter_count",
                                Json::UInt(action.parameters.len() as u64),
                            ),
                            (
                                "requires",
                                Json::UInt(counts(morva_core::ClauseKind::Requires)),
                            ),
                            (
                                "effects",
                                Json::UInt(counts(morva_core::ClauseKind::Effects)),
                            ),
                            (
                                "ensures",
                                Json::UInt(counts(morva_core::ClauseKind::Ensures)),
                            ),
                            (
                                "invariants",
                                Json::UInt(counts(morva_core::ClauseKind::Invariant)),
                            ),
                            (
                                "soft_behavior_count",
                                Json::UInt(action.soft_behaviors.len() as u64),
                            ),
                            (
                                "opaque_rule_count",
                                Json::UInt(action.opaque_rules.len() as u64),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "lifecycles",
            Json::Array(
                lifecycles
                    .iter()
                    .map(|lifecycle| {
                        Json::Object(vec![
                            ("name", Json::string(&lifecycle.name.text)),
                            ("entity", Json::string(&lifecycle.entity.text)),
                            ("field", Json::string(&lifecycle.field.text)),
                            (
                                "transition_count",
                                Json::UInt(lifecycle.transitions.len() as u64),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "scenarios",
            Json::Array(
                scenarios
                    .iter()
                    .map(|scenario| {
                        let givens = scenario
                            .items
                            .iter()
                            .filter(|item| matches!(item, ScenarioItem::Given(_)))
                            .count() as u64;
                        let expects = scenario
                            .items
                            .iter()
                            .filter(|item| matches!(item, ScenarioItem::Expect(_)))
                            .count() as u64;
                        let runs = scenario
                            .items
                            .iter()
                            .filter(|item| matches!(item, ScenarioItem::Run(_)))
                            .count() as u64;
                        Json::Object(vec![
                            ("name", Json::string(&scenario.name.text)),
                            ("given_count", Json::UInt(givens)),
                            ("run_count", Json::UInt(runs)),
                            ("expect_count", Json::UInt(expects)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]);
    let container_count = unmodeled_containers.len() as u64;
    let behavior_count = unmodeled_behaviors.len() as u64;
    let opaque_count = unmodeled_opaque.len() as u64;
    let non_linear_count = non_linear.len() as u64;
    let summary = Json::Object(vec![
        ("system", Json::string(system)),
        ("modeled", modeled),
        (
            "non_linear_arithmetic",
            Json::Object(vec![
                ("count", Json::UInt(non_linear_count)),
                ("items", Json::Array(non_linear)),
            ]),
        ),
        (
            "unmodeled",
            Json::Object(vec![
                (
                    "item_count",
                    Json::UInt(container_count + behavior_count + opaque_count),
                ),
                ("compatibility_container_count", Json::UInt(container_count)),
                (
                    "compatibility_containers",
                    Json::Array(unmodeled_containers),
                ),
                ("action_soft_behavior_count", Json::UInt(behavior_count)),
                ("action_soft_behaviors", Json::Array(unmodeled_behaviors)),
                ("opaque_rule_count", Json::UInt(opaque_count)),
                ("opaque_rules", Json::Array(unmodeled_opaque)),
            ]),
        ),
    ]);
    (diagnostics, summary)
}

fn collect_semantic_items<'a>(
    declarations: &'a [Declaration],
    enumerations: &mut Vec<&'a morva_core::Enum>,
    entities: &mut Vec<&'a morva_core::Entity>,
    actions: &mut Vec<&'a morva_core::Action>,
    scenarios: &mut Vec<&'a morva_core::Scenario>,
) {
    for declaration in declarations {
        match declaration {
            Declaration::Enum(enumeration) => enumerations.push(enumeration),
            Declaration::Entity(entity) => entities.push(entity),
            Declaration::Action(action) => actions.push(action),
            Declaration::Scenario(scenario) => scenarios.push(scenario),
            _ => {}
        }
        collect_semantic_items(
            declaration.declarations(),
            enumerations,
            entities,
            actions,
            scenarios,
        );
    }
}

fn collect_lifecycles<'a>(
    declarations: &'a [Declaration],
    lifecycles: &mut Vec<&'a morva_core::Lifecycle>,
) {
    for declaration in declarations {
        if let Declaration::Lifecycle(lifecycle) = declaration {
            lifecycles.push(lifecycle);
        }
        collect_lifecycles(declaration.declarations(), lifecycles);
    }
}

/// The result of `simulate` or `prove`.
pub enum SimulateOutcome {
    /// The scenario or action could not be selected; carries one machine
    /// diagnostic.
    Selection(Json),
    /// The command ran; the report may still describe a failure.
    Report { success: bool, report: Json },
}

/// The Story 4.4 simulation payload.
pub fn simulate_report(model: &MachineModel<'_>, scenario: &str) -> SimulateOutcome {
    simulate_report_with_mode(model, scenario, CheckMode::Compatible)
}

/// [`simulate_report`] in an explicit [`CheckMode`].
pub fn simulate_report_with_mode(
    model: &MachineModel<'_>,
    scenario: &str,
    mode: CheckMode,
) -> SimulateOutcome {
    let report = match simulate_with_mode(model.document(), scenario, mode) {
        Ok(report) => report,
        Err(item) => {
            return SimulateOutcome::Selection(diagnostic(
                "error",
                item.code,
                &item.message,
                model.try_locate(item.span),
            ));
        }
    };
    let system = model
        .document()
        .declarations
        .iter()
        .find_map(|item| match item {
            Declaration::System(system) => Some(system.name.text.clone()),
            _ => None,
        })
        .expect("checked document has one system");
    let phases_json = |results: &[morva_core::PhaseResult], all: &[SimulationPhase]| {
        Json::Array(
            all.iter()
                .map(|phase| {
                    let status = results.iter().find(|result| result.phase == *phase).map_or(
                        "not_run",
                        |result| if result.passed { "passed" } else { "failed" },
                    );
                    Json::Object(vec![
                        ("phase", Json::string(phase.as_str())),
                        ("status", Json::string(status)),
                    ])
                })
                .collect(),
        )
    };
    let failure_json = |failure: &Option<morva_core::SimulationFailure>| match failure {
        None => Json::Null,
        Some(failure) => Json::Object(vec![
            ("phase", Json::string(failure.phase.as_str())),
            ("message", Json::string(&failure.message)),
            ("location", model.locate(failure.span)),
            (
                "step",
                failure
                    .step
                    .map_or(Json::Null, |step| Json::UInt(step as u64)),
            ),
        ]),
    };
    let phases = phases_json(&report.phases, &SimulationPhase::ALL);
    let changes = changes_json(&report.changes);
    let state = state_json(&report.state);
    let initial_state = state_json(&report.initial);
    let committed_state = report.committed_state().map_or(Json::Null, state_json);
    let failure = failure_json(&report.failure);
    let steps = Json::Array(
        report
            .steps
            .iter()
            .map(|step| {
                Json::Object(vec![
                    ("index", Json::UInt(step.index as u64)),
                    ("run", Json::string(&step.run)),
                    (
                        "action",
                        step.action.as_deref().map_or(Json::Null, Json::string),
                    ),
                    (
                        "phases",
                        phases_json(&step.phases, &SimulationPhase::ALL[1..]),
                    ),
                    ("changes", changes_json(&step.changes)),
                    ("outcome", Json::string(step.outcome.as_str())),
                    ("committed_state", state_json(step.committed_state())),
                    ("failure", failure_json(&step.failure)),
                    (
                        "idempotency",
                        step.idempotency.as_ref().map_or(Json::Null, |result| {
                            Json::Object(vec![
                                (
                                    "key",
                                    Json::Array(
                                        result.key.iter().map(|part| Json::string(part)).collect(),
                                    ),
                                ),
                                ("decision", Json::string(result.decision.as_str())),
                                (
                                    "first_step",
                                    result
                                        .decision
                                        .first_step()
                                        .map_or(Json::Null, |step| Json::UInt(step as u64)),
                                ),
                            ])
                        }),
                    ),
                ])
            })
            .collect(),
    );
    let success = report.succeeded();
    SimulateOutcome::Report {
        success,
        report: Json::Object(vec![
            ("system", Json::string(&system)),
            ("scenario", Json::string(&report.scenario)),
            ("action", Json::string(&report.action)),
            ("phases", phases),
            ("changes", changes),
            ("state", state),
            ("outcome", Json::string(report.outcome.as_str())),
            ("action_committed", Json::Bool(report.action_committed())),
            ("initial_state", initial_state),
            ("committed_state", committed_state),
            ("failure", failure),
            (
                "failed_step",
                report
                    .failed_step()
                    .map_or(Json::Null, |step| Json::UInt(step as u64)),
            ),
            ("steps", steps),
        ]),
    }
}

/// The `prove` payload (DKS-1643): the verdict of every obligation of every
/// action, or of the one named action, for the states of `scope` (DKS-1710).
pub fn prove_report(
    model: &MachineModel<'_>,
    action: Option<&str>,
    scope: ProofScope,
) -> SimulateOutcome {
    let result = match scope {
        ProofScope::OneStep => morva_core::prove(model.document(), action),
        ProofScope::AnySteps => morva_core::prove_any_steps(model.document(), action),
    };
    let report = match result {
        Ok(report) => report,
        Err(item) => {
            return SimulateOutcome::Selection(diagnostic(
                "error",
                item.code,
                &item.message,
                model.try_locate(item.span),
            ));
        }
    };
    let actions = report
        .actions
        .iter()
        .map(|action| {
            Json::Object(vec![
                ("action", Json::string(&action.action)),
                ("location", model.locate(action.span)),
                (
                    "obligations",
                    Json::Array(
                        action
                            .obligations
                            .iter()
                            .map(|item| obligation_json(item, model))
                            .collect(),
                    ),
                ),
            ])
        })
        .collect();
    let facts = report
        .facts
        .iter()
        .map(|fact| {
            Json::Object(vec![
                ("entity", Json::string(&fact.entity)),
                (
                    "when",
                    Json::Array(fact.when.iter().map(|item| Json::string(item)).collect()),
                ),
                ("holds", Json::string(&fact.holds)),
            ])
        })
        .collect();
    let count = |verdict| Json::UInt(report.count(verdict) as u64);
    SimulateOutcome::Report {
        success: report.succeeded(),
        report: Json::Object(vec![
            (
                "summary",
                Json::Object(vec![
                    ("proved", count("proved")),
                    ("counterexample", count("counterexample")),
                    ("unknown", count("unknown")),
                    ("unreachable", count("unreachable")),
                ]),
            ),
            ("scope", Json::string(report.scope.as_str())),
            ("facts", Json::Array(facts)),
            ("actions", Json::Array(actions)),
        ]),
    }
}

fn trace_step_json(step: &TraceStep) -> Json {
    let arguments = step
        .arguments
        .iter()
        .map(|(name, argument)| {
            Json::Object(vec![
                ("parameter", Json::string(name)),
                match argument {
                    TraceArgument::Instance(instance) => ("instance", Json::string(instance)),
                    TraceArgument::Value(value) => ("value", value_json(value)),
                },
            ])
        })
        .collect();
    Json::Object(vec![
        ("action", Json::string(&step.action)),
        ("arguments", Json::Array(arguments)),
        ("changes", changes_json(&step.changes)),
    ])
}

fn obligation_json(item: &Obligation, model: &MachineModel<'_>) -> Json {
    let subject = match &item.kind {
        ObligationKind::EntityInvariant { parameter, entity } => vec![
            ("parameter", Json::string(parameter)),
            ("entity", Json::string(entity)),
        ],
        ObligationKind::Lifecycle { name, path } => {
            vec![
                ("lifecycle", Json::string(name)),
                ("path", Json::string(path)),
            ]
        }
        ObligationKind::ActionInvariant | ObligationKind::Ensures => Vec::new(),
    };
    let reasons = match &item.verdict {
        Verdict::Unknown { reasons } => reasons.iter().map(|item| Json::string(item)).collect(),
        _ => Vec::new(),
    };
    let counterexample = match &item.verdict {
        Verdict::Counterexample(found) => Json::Object(vec![
            ("state", state_json(&found.state)),
            ("changes", changes_json(&found.changes)),
            (
                "steps",
                Json::Array(found.steps.iter().map(trace_step_json).collect()),
            ),
        ]),
        _ => Json::Null,
    };
    let mut members = vec![("kind", Json::string(item.kind.as_str()))];
    members.extend(subject);
    members.extend([
        ("location", model.locate(item.span)),
        ("verdict", Json::string(item.verdict.as_str())),
        ("reasons", Json::Array(reasons)),
        ("counterexample", counterexample),
    ]);
    Json::Object(members)
}

fn changes_json(changes: &[morva_core::StateChange]) -> Json {
    Json::Array(
        changes
            .iter()
            .map(|change| {
                Json::Object(vec![
                    ("path", Json::string(&change.path)),
                    (
                        "before",
                        change.before.as_ref().map_or(Json::Null, value_json),
                    ),
                    ("after", value_json(&change.after)),
                ])
            })
            .collect(),
    )
}

fn state_json(state: &std::collections::BTreeMap<String, Value>) -> Json {
    Json::Array(
        state
            .iter()
            .map(|(path, value)| {
                Json::Object(vec![
                    ("path", Json::string(path)),
                    ("value", value_json(value)),
                ])
            })
            .collect(),
    )
}

fn value_json(value: &Value) -> Json {
    match value {
        Value::Boolean(inner) => Json::Object(vec![
            ("type", Json::string("boolean")),
            ("value", Json::Bool(*inner)),
        ]),
        Value::Integer(inner) => Json::Object(vec![
            ("type", Json::string("integer")),
            ("value", Json::string(&inner.to_string())),
        ]),
        Value::Decimal { .. } => Json::Object(vec![
            ("type", Json::string("decimal")),
            ("value", Json::string(&value.to_string())),
        ]),
        Value::Money { currency, minor } => Json::Object(vec![
            ("type", Json::string("money")),
            ("currency", Json::string(currency)),
            ("minor", Json::string(&minor.to_string())),
        ]),
        Value::Enum { type_name, member } => Json::Object(vec![
            ("type", Json::string("enum")),
            ("enum", Json::string(type_name)),
            ("member", Json::string(member)),
        ]),
        Value::String(text) => Json::Object(vec![
            ("type", Json::string("string")),
            ("value", Json::string(text)),
        ]),
        Value::Date(_) => Json::Object(vec![
            ("type", Json::string("date")),
            ("value", Json::string(&value.to_string())),
        ]),
        Value::List { element, items } => Json::Object(vec![
            ("type", Json::string("list")),
            ("element", Json::string(element)),
            (
                "items",
                Json::Array(items.iter().map(|item| Json::string(item)).collect()),
            ),
        ]),
    }
}

/// The Story 4.3 capabilities payload, serialized from the same core
/// inventory as the human command.
pub fn capabilities() -> Json {
    let inventory = morva_core::capabilities();
    let strings =
        |items: &[&'static str]| Json::Array(items.iter().map(|item| Json::string(item)).collect());
    Json::Object(vec![
        ("version", Json::UInt(u64::from(inventory.version))),
        ("declarations", strings(&inventory.declarations)),
        ("clause_kinds", strings(&inventory.clause_kinds)),
        ("expression_forms", strings(&inventory.expression_forms)),
        (
            "comparison_operators",
            strings(&inventory.comparison_operators),
        ),
        (
            "assignment_operators",
            strings(&inventory.assignment_operators),
        ),
        (
            "arithmetic_operators",
            strings(&inventory.arithmetic_operators),
        ),
        ("functions", strings(&inventory.functions)),
        ("literals", strings(&inventory.literals)),
        ("builtin_types", strings(&inventory.builtin_types)),
        (
            "builtin_type_aliases",
            Json::Array(
                inventory
                    .builtin_type_aliases
                    .iter()
                    .map(|(alias, canonical)| {
                        Json::Object(vec![
                            ("alias", Json::string(alias)),
                            ("canonical", Json::string(canonical)),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "simulation_value_types",
            strings(&inventory.simulation_value_types),
        ),
        ("simulation_phases", strings(&inventory.simulation_phases)),
        (
            "compatibility_containers",
            strings(&inventory.compatibility_containers),
        ),
        ("soft_behaviors", strings(&inventory.soft_behaviors)),
        (
            "support_levels",
            Json::Array(
                SupportLevel::ALL
                    .iter()
                    .map(|level| Json::string(level.as_str()))
                    .collect(),
            ),
        ),
        (
            "construct_support",
            Json::Array(
                inventory
                    .construct_support
                    .iter()
                    .map(|item| {
                        Json::Object(vec![
                            ("construct", Json::string(item.construct)),
                            ("level", Json::string(item.level.as_str())),
                            ("criticality", Json::string(item.criticality.as_str())),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("unsupported", strings(&inventory.unsupported)),
    ])
}
