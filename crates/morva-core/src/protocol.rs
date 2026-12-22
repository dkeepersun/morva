//! Checked-semantics protocol v1: the read-only machine boundary that exposes
//! checker-owned facts (single-file production slice).
//!
//! The projection derives every semantic fact from the existing parser,
//! checker, and analyzer; it never re-implements language rules. Documents are
//! validated against the v1 envelope invariants before serialization, and
//! canonical JSON emission is deterministic byte-for-byte.

use std::collections::HashMap;

use crate::analysis::{self, NoticeKind};
use crate::ast::*;
use crate::json::Json;
use crate::resolve::short_name;
use crate::semantic::{self, ResolvedType, TypeIndex};
use crate::sha256;

pub const PROTOCOL_NAME: &str = "morva.checked-semantics";
pub const PROTOCOL_VERSION: u64 = 1;
pub const PROTOCOL_CAPABILITIES: [&str; 10] = [
    "morva.sources.inline",
    "morva.locations.byte-range",
    "morva.findings.v1",
    "morva.coverage.v1",
    "morva.checked-model.v1",
    "morva.modules.v1",
    "morva.lifecycle.v1",
    "morva.dispatch.v1",
    "morva.multi-run.v1",
    "morva.values.v1",
];
pub const PROTOCOL_LANGUAGE: &str = "morva";
pub const PROTOCOL_LANGUAGE_VERSION: &str = "0.1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedSemanticsDocument {
    pub producer_version: String,
    pub subject: Subject,
    pub sources: Vec<SourceRecord>,
    pub result: ProtocolResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectKind {
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digest {
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    pub kind: SubjectKind,
    pub name: String,
    pub revision: Digest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRecord {
    pub source_id: String,
    pub name: String,
    pub content: String,
    pub revision: Digest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolLocation {
    Source {
        source_id: String,
        byte_range: ByteRange,
    },
    Subject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingCategory {
    Lexical,
    Syntax,
    Project,
    Semantic,
    Coverage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverageDetails {
    CompatibilityContainer {
        container_kind: String,
        name: String,
    },
    ActionSoftBehavior {
        action: String,
        behavior: &'static str,
    },
    OpaqueRule {
        action: String,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub finding_id: String,
    pub severity: Severity,
    pub category: FindingCategory,
    pub code: String,
    pub message: String,
    pub primary_location: ProtocolLocation,
    pub details: Option<CoverageDetails>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverageAssessment {
    Complete,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmodeledItem {
    pub details: CoverageDetails,
    pub location: ProtocolLocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    pub assessment: CoverageAssessment,
    pub fully_modeled: Option<bool>,
    pub unmodeled: Vec<UnmodeledItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultStatus {
    Valid,
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolResult {
    pub status: ResultStatus,
    pub findings: Vec<Finding>,
    pub coverage: Coverage,
    pub checked_model: Option<CheckedModel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeRef {
    Builtin {
        name: &'static str,
    },
    Enum {
        semantic_key: String,
    },
    Entity {
        semantic_key: String,
    },
    /// An amount in minor units of one currency.
    Money {
        currency: String,
    },
    /// A list of entity rows, by the entity's semantic key.
    List {
        element_semantic_key: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerRef {
    pub container_kind: String,
    pub name: String,
    pub location: ProtocolLocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedModel {
    pub system: SystemNode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemNode {
    pub node_id: String,
    pub semantic_key: String,
    pub name: String,
    pub shell_locations: Vec<ProtocolLocation>,
    pub declarations: Vec<DeclarationNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclarationNode {
    Enum(EnumNode),
    Entity(EntityNode),
    Lifecycle(LifecycleNode),
    Action(ActionNode),
    Dispatch(DispatchNode),
    Scenario(ScenarioNode),
}

/// One enum member named by a lifecycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRefNode {
    pub member_semantic_key: String,
    pub location: ProtocolLocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleNode {
    pub node_id: String,
    pub semantic_key: String,
    pub name: String,
    pub location: ProtocolLocation,
    pub container_path: Vec<ContainerRef>,
    pub entity_semantic_key: String,
    pub field_semantic_key: String,
    pub enum_semantic_key: String,
    pub initial_states: Vec<StateRefNode>,
    pub final_states: Vec<StateRefNode>,
    pub transitions: Vec<(StateRefNode, StateRefNode)>,
}

/// A dispatch runs the one handler whose `requires` all hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchNode {
    pub node_id: String,
    pub semantic_key: String,
    pub name: String,
    pub location: ProtocolLocation,
    pub container_path: Vec<ContainerRef>,
    pub parameters: Vec<ParameterNode>,
    pub handlers: Vec<HandlerNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerNode {
    pub action_semantic_key: String,
    pub location: ProtocolLocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumNode {
    pub node_id: String,
    pub semantic_key: String,
    pub name: String,
    pub location: ProtocolLocation,
    pub container_path: Vec<ContainerRef>,
    pub members: Vec<EnumMemberNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumMemberNode {
    pub node_id: String,
    pub semantic_key: String,
    pub name: String,
    pub location: ProtocolLocation,
    pub enum_semantic_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityNode {
    pub node_id: String,
    pub semantic_key: String,
    pub name: String,
    pub location: ProtocolLocation,
    pub container_path: Vec<ContainerRef>,
    pub fields: Vec<FieldNode>,
    pub invariants: Vec<ExpressionNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldNode {
    pub node_id: String,
    pub semantic_key: String,
    pub name: String,
    pub location: ProtocolLocation,
    pub field_type: TypeRef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionNode {
    pub node_id: String,
    pub semantic_key: String,
    pub name: String,
    pub location: ProtocolLocation,
    pub container_path: Vec<ContainerRef>,
    pub parameters: Vec<ParameterNode>,
    pub clauses: Vec<ClauseNode>,
    pub idempotency: Option<IdempotencyNode>,
}

/// `idempotency key p.a, p.b`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyNode {
    pub keys: Vec<PathExpressionNode>,
    pub location: ProtocolLocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterNode {
    pub node_id: String,
    pub semantic_key: String,
    pub name: String,
    pub location: ProtocolLocation,
    /// The action or dispatch that declares the parameter.
    pub owner_semantic_key: String,
    pub parameter_type: TypeRef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClauseNode {
    pub clause_kind: &'static str,
    pub state_phase: &'static str,
    pub expressions: Vec<ClauseExpressionNode>,
    pub location: ProtocolLocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClauseExpressionNode {
    Predicate(ExpressionNode),
    Assignment(Box<AssignmentNode>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignmentNode {
    pub target: PathExpressionNode,
    pub operator: &'static str,
    pub value: ExpressionNode,
    pub target_type: TypeRef,
    pub location: ProtocolLocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathRootNode {
    ActionParameter {
        semantic_key: String,
    },
    EntitySelf {
        semantic_key: String,
    },
    ScenarioInstance {
        name: String,
        instance_type: TypeRef,
    },
    /// The row name bound by an enclosing aggregate or quantifier.
    Row {
        name: String,
        row_type: TypeRef,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathSegmentNode {
    pub name: String,
    pub resolved_type: TypeRef,
    pub location: ProtocolLocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathExpressionNode {
    pub root: PathRootNode,
    pub segments: Vec<PathSegmentNode>,
    pub resolved_type: TypeRef,
    pub location: ProtocolLocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpressionNode {
    Integer {
        value: String,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    Boolean {
        value: bool,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    EnumMember {
        enum_semantic_key: String,
        member_semantic_key: String,
        member: String,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    /// The exact decimal text, for example `-0.25`.
    Decimal {
        value: String,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    /// The unescaped text.
    String {
        value: String,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    /// The entity instances given to a list field.
    InstanceList {
        items: Vec<InstanceRefNode>,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    Path(PathExpressionNode),
    Negate {
        operand: Box<ExpressionNode>,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    Arithmetic {
        operator: &'static str,
        left: Box<ExpressionNode>,
        right: Box<ExpressionNode>,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    Call {
        function: String,
        arguments: Vec<ExpressionNode>,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    /// `sum`, `count`, `forall` or `exists` over the rows of a list.
    Aggregate {
        function: &'static str,
        row: String,
        row_type: TypeRef,
        source: Box<PathExpressionNode>,
        filters: Vec<ExpressionNode>,
        /// The summed field of `sum`, the predicate of `forall`.
        value: Option<Box<ExpressionNode>>,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    Binary {
        operator: &'static str,
        left: Box<ExpressionNode>,
        right: Box<ExpressionNode>,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    Not {
        operand: Box<ExpressionNode>,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
    Or {
        left: Box<ExpressionNode>,
        right: Box<ExpressionNode>,
        resolved_type: TypeRef,
        location: ProtocolLocation,
    },
}

impl ExpressionNode {
    pub fn resolved_type(&self) -> &TypeRef {
        match self {
            Self::Path(path) => &path.resolved_type,
            Self::Integer { resolved_type, .. }
            | Self::Boolean { resolved_type, .. }
            | Self::EnumMember { resolved_type, .. }
            | Self::Decimal { resolved_type, .. }
            | Self::String { resolved_type, .. }
            | Self::InstanceList { resolved_type, .. }
            | Self::Negate { resolved_type, .. }
            | Self::Arithmetic { resolved_type, .. }
            | Self::Call { resolved_type, .. }
            | Self::Aggregate { resolved_type, .. }
            | Self::Binary { resolved_type, .. }
            | Self::Not { resolved_type, .. }
            | Self::Or { resolved_type, .. } => resolved_type,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceRefNode {
    pub name: String,
    pub location: ProtocolLocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunArgumentBinding {
    /// An entity instance of the scenario.
    Instance(String),
    /// A constant for a scalar or enum parameter.
    Value(Box<ExpressionNode>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunTargetNode {
    Action { semantic_key: String },
    Dispatch { semantic_key: String },
}

impl RunTargetNode {
    fn semantic_key(&self) -> &str {
        match self {
            Self::Action { semantic_key } | Self::Dispatch { semantic_key } => semantic_key,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunArgumentNode {
    pub binding: RunArgumentBinding,
    pub parameter_semantic_key: String,
    pub argument_type: TypeRef,
    pub location: ProtocolLocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScenarioItemNode {
    Given {
        assignment: Box<AssignmentNode>,
        location: ProtocolLocation,
    },
    Run {
        target: RunTargetNode,
        arguments: Vec<RunArgumentNode>,
        location: ProtocolLocation,
    },
    Expect {
        expression: ExpressionNode,
        location: ProtocolLocation,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioNode {
    pub node_id: String,
    pub semantic_key: String,
    pub name: String,
    pub location: ProtocolLocation,
    pub container_path: Vec<ContainerRef>,
    pub items: Vec<ScenarioItemNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolBuildError {
    InvalidLogicalName(String),
    Projection(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolInvariantError {
    Envelope(String),
    Source(String),
    Location(String),
    Status(String),
    Coverage(String),
    Identity(String),
    Reference(String),
    Model(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolSerializationError(pub ProtocolInvariantError);

pub fn checked_semantics_single_file(
    logical_name: &str,
    source: &str,
) -> Result<CheckedSemanticsDocument, ProtocolBuildError> {
    if logical_name.is_empty() || logical_name.contains('/') || logical_name.contains('\\') {
        return Err(ProtocolBuildError::InvalidLogicalName(format!(
            "logical source name must be a non-empty final path component without separators, got {logical_name:?}"
        )));
    }
    let revision = Digest {
        value: sha256::hex_digest(source.as_bytes()),
    };
    let subject = Subject {
        kind: SubjectKind::File,
        name: logical_name.to_owned(),
        revision: revision.clone(),
    };
    let sources = vec![SourceRecord {
        source_id: "source:0".to_owned(),
        name: logical_name.to_owned(),
        content: source.to_owned(),
        revision,
    }];

    let result = match crate::lexer::lex(source) {
        Err(diagnostics) => failed_result(&diagnostics, FindingCategory::Lexical),
        Ok(_) => match crate::parser::parse(source) {
            Err(diagnostics) => failed_result(&diagnostics, FindingCategory::Syntax),
            Ok(document) => analyzed_result(&document)?,
        },
    };

    Ok(CheckedSemanticsDocument {
        producer_version: env!("CARGO_PKG_VERSION").to_owned(),
        subject,
        sources,
        result,
    })
}

fn source_location(span: Span) -> ProtocolLocation {
    ProtocolLocation::Source {
        source_id: "source:0".to_owned(),
        byte_range: ByteRange {
            start: span.start,
            end: span.end,
        },
    }
}

fn failed_result(diagnostics: &[crate::Diagnostic], category: FindingCategory) -> ProtocolResult {
    let findings = diagnostics
        .iter()
        .enumerate()
        .map(|(index, diagnostic)| Finding {
            finding_id: format!("finding:{index}"),
            severity: Severity::Error,
            category,
            code: diagnostic.code.to_owned(),
            message: diagnostic.message.clone(),
            primary_location: source_location(diagnostic.span),
            details: None,
        })
        .collect();
    ProtocolResult {
        status: ResultStatus::Invalid,
        findings,
        coverage: Coverage {
            assessment: CoverageAssessment::Unavailable,
            fully_modeled: None,
            unmodeled: Vec::new(),
        },
        checked_model: None,
    }
}

fn coverage_details(kind: &NoticeKind) -> CoverageDetails {
    match kind {
        NoticeKind::CompatibilityContainer { kind, name } => {
            CoverageDetails::CompatibilityContainer {
                container_kind: kind.clone(),
                name: name.clone(),
            }
        }
        NoticeKind::ActionSoftBehavior { action, behavior } => {
            CoverageDetails::ActionSoftBehavior {
                action: action.clone(),
                behavior: behavior.as_str(),
            }
        }
        NoticeKind::OpaqueRule { action, reason } => CoverageDetails::OpaqueRule {
            action: action.clone(),
            reason: reason.clone(),
        },
        NoticeKind::NonLinearArithmetic { .. } => {
            unreachable!("only unmodeled notices are coverage details")
        }
    }
}

fn analyzed_result(document: &Document) -> Result<ProtocolResult, ProtocolBuildError> {
    let report = analysis::analyze(document);
    let mut findings = Vec::new();
    // Non-linear arithmetic is modeled and projected like any expression, so
    // only unmodeled notices are coverage findings.
    let report_findings = report
        .findings()
        .into_iter()
        .filter(|finding| match finding {
            analysis::AnalysisFinding::Notice(notice) => notice.kind.is_unmodeled(),
            analysis::AnalysisFinding::Error(_) => true,
        })
        .collect::<Vec<_>>();
    for (index, finding) in report_findings.iter().enumerate() {
        findings.push(match finding {
            analysis::AnalysisFinding::Error(error) => Finding {
                finding_id: format!("finding:{index}"),
                severity: Severity::Error,
                category: FindingCategory::Semantic,
                code: error.code.to_owned(),
                message: error.message.clone(),
                primary_location: source_location(error.span),
                details: None,
            },
            analysis::AnalysisFinding::Notice(notice) => Finding {
                finding_id: format!("finding:{index}"),
                severity: Severity::Warning,
                category: FindingCategory::Coverage,
                code: notice.code.to_owned(),
                message: notice.message.clone(),
                primary_location: source_location(notice.span),
                details: Some(coverage_details(&notice.kind)),
            },
        });
    }
    let unmodeled = report
        .notices
        .iter()
        .filter(|notice| notice.kind.is_unmodeled())
        .map(|notice| UnmodeledItem {
            details: coverage_details(&notice.kind),
            location: source_location(notice.span),
        })
        .collect::<Vec<_>>();
    let coverage = Coverage {
        assessment: CoverageAssessment::Complete,
        fully_modeled: Some(unmodeled.is_empty()),
        unmodeled,
    };
    if report.has_errors() {
        return Ok(ProtocolResult {
            status: ResultStatus::Invalid,
            findings,
            coverage,
            checked_model: None,
        });
    }
    let model = project_model(document)?;
    Ok(ProtocolResult {
        status: ResultStatus::Valid,
        findings,
        coverage,
        checked_model: Some(model),
    })
}

struct Projector<'a> {
    index: &'a TypeIndex<'a>,
    targets: HashMap<&'a str, RunTarget<'a>>,
    next_node: usize,
}

/// What a scenario `run` can name.
#[derive(Clone, Copy)]
struct RunTarget<'a> {
    dispatch: bool,
    name: &'a str,
    parameters: &'a [Parameter],
}

impl RunTarget<'_> {
    fn node(self) -> RunTargetNode {
        if self.dispatch {
            RunTargetNode::Dispatch {
                semantic_key: format!("dispatch:{}", self.name),
            }
        } else {
            RunTargetNode::Action {
                semantic_key: format!("action:{}", self.name),
            }
        }
    }
}

fn projection_error(message: impl Into<String>) -> ProtocolBuildError {
    ProtocolBuildError::Projection(message.into())
}

impl<'a> Projector<'a> {
    fn node_id(&mut self) -> String {
        let id = format!("node:{}", self.next_node);
        self.next_node += 1;
        id
    }

    fn type_ref(&self, resolved: ResolvedType<'a>) -> TypeRef {
        match resolved {
            ResolvedType::Builtin(builtin) => TypeRef::Builtin {
                name: match builtin.display() {
                    "ID" => "Id",
                    canonical => canonical,
                },
            },
            ResolvedType::Enum(enumeration) => TypeRef::Enum {
                semantic_key: format!("enum:{}", enumeration.name.text),
            },
            ResolvedType::Entity(entity) => TypeRef::Entity {
                semantic_key: format!("entity:{}", entity.name.text),
            },
            ResolvedType::Money(currency) => TypeRef::Money {
                currency: currency.as_str().to_owned(),
            },
            ResolvedType::List(entity) => TypeRef::List {
                element_semantic_key: format!("entity:{}", entity.name.text),
            },
        }
    }

    fn named_type(&self, name: &Name) -> Result<ResolvedType<'a>, ProtocolBuildError> {
        semantic::resolve_type(name, self.index)
            .ok_or_else(|| projection_error(format!("unresolved type '{}'", name.text)))
    }
}

#[derive(Clone, Copy)]
enum ScopeOwner<'s> {
    /// An action or dispatch, by qualified name.
    Parameters(&'s str),
    Entity(&'s str),
    Scenario,
}

/// The names an expression can see, in the checker's own representation, so
/// that types come from the checker instead of being derived again here.
#[derive(Clone)]
struct Scope<'s> {
    owner: ScopeOwner<'s>,
    fields: HashMap<&'s str, &'s Field>,
    parameters: HashMap<&'s str, &'s Parameter>,
    /// Row names bound by enclosing aggregates; also in `parameters`.
    rows: Vec<&'s str>,
}

impl<'s> Scope<'s> {
    fn new(owner: ScopeOwner<'s>, fields: &'s [Field], parameters: &'s [Parameter]) -> Self {
        Self {
            owner,
            fields: fields
                .iter()
                .map(|field| (field.name.text.as_str(), field))
                .collect(),
            parameters: parameters
                .iter()
                .map(|parameter| (parameter.name.text.as_str(), parameter))
                .collect(),
            rows: Vec::new(),
        }
    }
}

fn project_model(document: &Document) -> Result<CheckedModel, ProtocolBuildError> {
    let qualified = crate::qualified(document);
    let document = qualified.as_ref();
    let system = document
        .declarations
        .iter()
        .find_map(|declaration| match declaration {
            Declaration::System(system) => Some(system),
            _ => None,
        })
        .ok_or_else(|| projection_error("checked document has no top-level system"))?;
    let mut targets = HashMap::new();
    collect_targets(&document.declarations, &mut targets);
    let index = semantic::build_type_index(document);
    let mut projector = Projector {
        index: &index,
        targets,
        next_node: 0,
    };
    let node_id = projector.node_id();
    let mut declarations = Vec::new();
    let mut container_path = Vec::new();
    projector.declarations(&system.declarations, &mut container_path, &mut declarations)?;
    Ok(CheckedModel {
        system: SystemNode {
            node_id,
            semantic_key: format!("system:{}", system.name.text),
            name: system.name.text.clone(),
            shell_locations: vec![source_location(system.span)],
            declarations,
        },
    })
}

fn collect_targets<'a>(
    declarations: &'a [Declaration],
    targets: &mut HashMap<&'a str, RunTarget<'a>>,
) {
    for declaration in declarations {
        let target = match declaration {
            Declaration::Action(action) => Some((false, &action.name, &action.parameters)),
            Declaration::Dispatch(dispatch) => Some((true, &dispatch.name, &dispatch.parameters)),
            _ => None,
        };
        if let Some((dispatch, name, parameters)) = target {
            targets.insert(
                name.text.as_str(),
                RunTarget {
                    dispatch,
                    name: &name.text,
                    parameters,
                },
            );
        }
        collect_targets(declaration.declarations(), targets);
    }
}

impl<'a> Projector<'a> {
    fn declarations(
        &mut self,
        declarations: &'a [Declaration],
        container_path: &mut Vec<ContainerRef>,
        output: &mut Vec<DeclarationNode>,
    ) -> Result<(), ProtocolBuildError> {
        for declaration in declarations {
            match declaration {
                Declaration::Container(container) => {
                    container_path.push(ContainerRef {
                        container_kind: container.kind.clone(),
                        name: short_name(&container.name.text).to_owned(),
                        location: source_location(container.name.span),
                    });
                    self.declarations(&container.declarations, container_path, output)?;
                    container_path.pop();
                }
                Declaration::Module(module) => {
                    container_path.push(ContainerRef {
                        container_kind: "module".to_owned(),
                        name: short_name(&module.name.text).to_owned(),
                        location: source_location(module.name.span),
                    });
                    self.declarations(&module.declarations, container_path, output)?;
                    container_path.pop();
                }
                Declaration::Enum(enumeration) => {
                    output.push(DeclarationNode::Enum(
                        self.enum_node(enumeration, container_path)?,
                    ));
                }
                Declaration::Entity(entity) => {
                    output.push(DeclarationNode::Entity(
                        self.entity_node(entity, container_path)?,
                    ));
                }
                Declaration::Action(action) => {
                    output.push(DeclarationNode::Action(
                        self.action_node(action, container_path)?,
                    ));
                }
                Declaration::Scenario(scenario) => {
                    output.push(DeclarationNode::Scenario(
                        self.scenario_node(scenario, container_path)?,
                    ));
                }
                Declaration::Lifecycle(lifecycle) => {
                    output.push(DeclarationNode::Lifecycle(
                        self.lifecycle_node(lifecycle, container_path)?,
                    ));
                }
                Declaration::Dispatch(dispatch) => {
                    output.push(DeclarationNode::Dispatch(
                        self.dispatch_node(dispatch, container_path)?,
                    ));
                }
                Declaration::System(_) => {
                    return Err(projection_error("nested system in a checked document"));
                }
            }
        }
        Ok(())
    }

    fn enum_node(
        &mut self,
        enumeration: &'a Enum,
        container_path: &[ContainerRef],
    ) -> Result<EnumNode, ProtocolBuildError> {
        let semantic_key = format!("enum:{}", enumeration.name.text);
        let node_id = self.node_id();
        let members = enumeration
            .members
            .iter()
            .map(|member| EnumMemberNode {
                node_id: self.node_id(),
                semantic_key: format!("enum_member:{}.{}", enumeration.name.text, member.text),
                name: member.text.clone(),
                location: source_location(member.span),
                enum_semantic_key: semantic_key.clone(),
            })
            .collect();
        Ok(EnumNode {
            node_id,
            semantic_key,
            name: short_name(&enumeration.name.text).to_owned(),
            location: source_location(enumeration.span),
            container_path: container_path.to_vec(),
            members,
        })
    }

    fn lifecycle_node(
        &mut self,
        lifecycle: &'a Lifecycle,
        container_path: &[ContainerRef],
    ) -> Result<LifecycleNode, ProtocolBuildError> {
        let governed = match semantic::resolve_type(&lifecycle.entity, self.index) {
            Some(ResolvedType::Entity(entity)) => entity
                .fields
                .iter()
                .find(|field| field.name.text == lifecycle.field.text)
                .and_then(|field| semantic::resolve_type(&field.type_name, self.index)),
            _ => None,
        };
        let Some(ResolvedType::Enum(enumeration)) = governed else {
            return Err(projection_error(format!(
                "lifecycle '{}' does not govern an enum field",
                lifecycle.name.text
            )));
        };
        let state = |name: &Name| StateRefNode {
            member_semantic_key: format!("enum_member:{}.{}", enumeration.name.text, name.text),
            location: source_location(name.span),
        };
        Ok(LifecycleNode {
            node_id: self.node_id(),
            semantic_key: format!("lifecycle:{}", lifecycle.name.text),
            name: short_name(&lifecycle.name.text).to_owned(),
            location: source_location(lifecycle.span),
            container_path: container_path.to_vec(),
            entity_semantic_key: format!("entity:{}", lifecycle.entity.text),
            field_semantic_key: format!("field:{}.{}", lifecycle.entity.text, lifecycle.field.text),
            enum_semantic_key: format!("enum:{}", enumeration.name.text),
            initial_states: lifecycle.initial_states.iter().map(state).collect(),
            final_states: lifecycle.final_states.iter().map(state).collect(),
            transitions: lifecycle
                .transitions
                .iter()
                .map(|transition| (state(&transition.from), state(&transition.to)))
                .collect(),
        })
    }

    fn dispatch_node(
        &mut self,
        dispatch: &'a Dispatch,
        container_path: &[ContainerRef],
    ) -> Result<DispatchNode, ProtocolBuildError> {
        let semantic_key = format!("dispatch:{}", dispatch.name.text);
        let node_id = self.node_id();
        let parameters =
            self.parameter_nodes(&dispatch.name.text, &semantic_key, &dispatch.parameters)?;
        Ok(DispatchNode {
            node_id,
            semantic_key,
            name: short_name(&dispatch.name.text).to_owned(),
            location: source_location(dispatch.span),
            container_path: container_path.to_vec(),
            parameters,
            handlers: dispatch
                .handlers
                .iter()
                .map(|handler| HandlerNode {
                    action_semantic_key: format!("action:{}", handler.text),
                    location: source_location(handler.span),
                })
                .collect(),
        })
    }

    fn parameter_nodes(
        &mut self,
        owner: &str,
        owner_semantic_key: &str,
        parameters: &'a [Parameter],
    ) -> Result<Vec<ParameterNode>, ProtocolBuildError> {
        parameters
            .iter()
            .map(|parameter| {
                let resolved = self.named_type(&parameter.type_name)?;
                Ok(ParameterNode {
                    node_id: self.node_id(),
                    semantic_key: format!("parameter:{owner}.{}", parameter.name.text),
                    name: parameter.name.text.clone(),
                    location: source_location(parameter.span),
                    owner_semantic_key: owner_semantic_key.to_owned(),
                    parameter_type: self.type_ref(resolved),
                })
            })
            .collect()
    }

    fn entity_node(
        &mut self,
        entity: &'a Entity,
        container_path: &[ContainerRef],
    ) -> Result<EntityNode, ProtocolBuildError> {
        let semantic_key = format!("entity:{}", entity.name.text);
        let node_id = self.node_id();
        let mut fields = Vec::new();
        for field in &entity.fields {
            let resolved = self.named_type(&field.type_name)?;
            fields.push(FieldNode {
                node_id: self.node_id(),
                semantic_key: format!("field:{}.{}", entity.name.text, field.name.text),
                name: field.name.text.clone(),
                location: source_location(field.span),
                field_type: self.type_ref(resolved),
            });
        }
        let scope = Scope::new(ScopeOwner::Entity(&semantic_key), &entity.fields, &[]);
        let mut invariants = Vec::new();
        for invariant in &entity.invariants {
            invariants.push(self.expression(invariant, None, &scope)?);
        }
        Ok(EntityNode {
            node_id,
            semantic_key,
            name: short_name(&entity.name.text).to_owned(),
            location: source_location(entity.span),
            container_path: container_path.to_vec(),
            fields,
            invariants,
        })
    }

    fn action_node(
        &mut self,
        action: &'a Action,
        container_path: &[ContainerRef],
    ) -> Result<ActionNode, ProtocolBuildError> {
        let semantic_key = format!("action:{}", action.name.text);
        let node_id = self.node_id();
        let parameters =
            self.parameter_nodes(&action.name.text, &semantic_key, &action.parameters)?;
        let scope = Scope::new(
            ScopeOwner::Parameters(&action.name.text),
            &[],
            &action.parameters,
        );
        let mut clauses = Vec::new();
        for clause in &action.clauses {
            let (clause_kind, state_phase) = match clause.kind {
                ClauseKind::Requires => ("requires", "pre"),
                ClauseKind::Effects => ("effects", "effect"),
                ClauseKind::Ensures => ("ensures", "post"),
                ClauseKind::Invariant => ("invariant", "both"),
            };
            let mut expressions = Vec::new();
            for expression in &clause.expressions {
                expressions.push(match expression {
                    ClauseExpression::Predicate(expression) => {
                        ClauseExpressionNode::Predicate(self.expression(expression, None, &scope)?)
                    }
                    ClauseExpression::Assignment(assignment) => ClauseExpressionNode::Assignment(
                        Box::new(self.assignment(assignment, &scope)?),
                    ),
                });
            }
            clauses.push(ClauseNode {
                clause_kind,
                state_phase,
                expressions,
                location: source_location(clause.span),
            });
        }
        let idempotency = match &action.idempotency {
            None => None,
            Some(idempotency) => Some(IdempotencyNode {
                keys: idempotency
                    .keys
                    .iter()
                    .map(|key| Ok(self.path_expression(key, key.span, &scope)?.0))
                    .collect::<Result<_, ProtocolBuildError>>()?,
                location: source_location(idempotency.span),
            }),
        };
        Ok(ActionNode {
            node_id,
            semantic_key,
            name: short_name(&action.name.text).to_owned(),
            location: source_location(action.span),
            container_path: container_path.to_vec(),
            parameters,
            clauses,
            idempotency,
        })
    }

    fn scenario_node(
        &mut self,
        scenario: &'a Scenario,
        container_path: &[ContainerRef],
    ) -> Result<ScenarioNode, ProtocolBuildError> {
        let instances = self.scenario_instances(scenario)?;
        let scope = Scope::new(ScopeOwner::Scenario, &[], &instances);
        let mut items = Vec::new();
        for item in &scenario.items {
            items.push(match item {
                ScenarioItem::Given(assignment) => ScenarioItemNode::Given {
                    assignment: Box::new(self.assignment(assignment, &scope)?),
                    location: source_location(assignment.span),
                },
                ScenarioItem::Run(run) => {
                    let target = self.run_target(run)?;
                    let mut arguments = Vec::new();
                    for (argument, parameter) in run.arguments.iter().zip(target.parameters) {
                        arguments.push(self.run_argument(argument, parameter, target, &scope)?);
                    }
                    ScenarioItemNode::Run {
                        target: target.node(),
                        arguments,
                        location: source_location(run.span),
                    }
                }
                ScenarioItem::Expect(expression) => ScenarioItemNode::Expect {
                    expression: self.expression(expression, None, &scope)?,
                    location: source_location(expression.span),
                },
            });
        }
        Ok(ScenarioNode {
            node_id: self.node_id(),
            semantic_key: format!("scenario:{}", scenario.name.text),
            name: short_name(&scenario.name.text).to_owned(),
            location: source_location(scenario.span),
            container_path: container_path.to_vec(),
            items,
        })
    }

    fn run_target(&self, run: &Run) -> Result<RunTarget<'a>, ProtocolBuildError> {
        self.targets
            .get(run.action.text.as_str())
            .copied()
            .ok_or_else(|| projection_error(format!("unresolved run target '{}'", run.action.text)))
    }

    /// Every entity instance of a scenario, whether a run names it or only a
    /// given list does, as the typed names its expressions can use.
    fn scenario_instances(
        &self,
        scenario: &'a Scenario,
    ) -> Result<Vec<Parameter>, ProtocolBuildError> {
        let mut entities: HashMap<&str, &Entity> = HashMap::new();
        for item in &scenario.items {
            let ScenarioItem::Run(run) = item else {
                continue;
            };
            for (argument, parameter) in run.arguments.iter().zip(self.run_target(run)?.parameters)
            {
                if let (RunArgument::Instance(name), ResolvedType::Entity(entity)) =
                    (argument, self.named_type(&parameter.type_name)?)
                {
                    entities.insert(name.text.as_str(), entity);
                }
            }
        }
        semantic::bind_list_rows(scenario, &mut entities, self.index, &mut Vec::new());
        Ok(entities
            .into_iter()
            .map(|(name, entity)| typed_name(name, entity))
            .collect())
    }

    fn run_argument(
        &self,
        argument: &RunArgument,
        parameter: &Parameter,
        target: RunTarget<'_>,
        scope: &Scope<'_>,
    ) -> Result<RunArgumentNode, ProtocolBuildError> {
        let resolved = self.named_type(&parameter.type_name)?;
        let (binding, span) = match (argument, resolved) {
            (RunArgument::Instance(name), ResolvedType::Entity(_)) => {
                (RunArgumentBinding::Instance(name.text.clone()), name.span)
            }
            (RunArgument::Instance(name), ResolvedType::Enum(enumeration)) => (
                RunArgumentBinding::Value(Box::new(enum_member_expression(
                    name,
                    enumeration,
                    name.span,
                ))),
                name.span,
            ),
            (RunArgument::Instance(name), _) => {
                return Err(projection_error(format!(
                    "run argument '{}' does not bind an entity parameter",
                    name.text
                )));
            }
            (RunArgument::Value(value), _) => (
                RunArgumentBinding::Value(Box::new(self.expression(
                    value,
                    Some(resolved),
                    scope,
                )?)),
                value.span,
            ),
        };
        Ok(RunArgumentNode {
            binding,
            parameter_semantic_key: format!("parameter:{}.{}", target.name, parameter.name.text),
            argument_type: self.type_ref(resolved),
            location: source_location(span),
        })
    }

    fn assignment(
        &self,
        assignment: &Assignment,
        scope: &Scope<'_>,
    ) -> Result<AssignmentNode, ProtocolBuildError> {
        let (target, resolved) =
            self.path_expression(&assignment.target, assignment.target.span, scope)?;
        let target_type = target.resolved_type.clone();
        let operator = match assignment.operator {
            AssignmentOperator::Set => "set",
            AssignmentOperator::Add => "add",
            AssignmentOperator::Subtract => "subtract",
        };
        let value = self.expression(&assignment.value, Some(resolved), scope)?;
        Ok(AssignmentNode {
            target,
            operator,
            value,
            target_type,
            location: source_location(assignment.span),
        })
    }

    /// The checker's type of an operand; None for a bare enum member and for
    /// comparisons and other predicates.
    fn operand_type(&self, expression: &Expr, scope: &Scope<'_>) -> Option<ResolvedType<'a>> {
        semantic::operand_type(expression, &scope.fields, &scope.parameters, self.index)
    }

    /// The type of an arithmetic, call or aggregate node.
    fn computed_type(
        &self,
        expression: &Expr,
        scope: &Scope<'_>,
    ) -> Result<TypeRef, ProtocolBuildError> {
        self.operand_type(expression, scope)
            .map(|resolved| self.type_ref(resolved))
            .ok_or_else(|| projection_error("a checked expression has no resolved type"))
    }

    /// `expected` types a literal or bare enum member from its context: the
    /// assignment target, the parameter, or the other side of a comparison.
    fn expression(
        &self,
        expression: &Expr,
        expected: Option<ResolvedType<'a>>,
        scope: &Scope<'_>,
    ) -> Result<ExpressionNode, ProtocolBuildError> {
        let location = source_location(expression.span);
        let boolean = TypeRef::Builtin { name: "Boolean" };
        Ok(match &expression.kind {
            ExprKind::Integer(value) => ExpressionNode::Integer {
                value: value.to_string(),
                resolved_type: match expected {
                    Some(
                        resolved @ (ResolvedType::Money(_)
                        | ResolvedType::Builtin(semantic::BuiltinType::Decimal)),
                    ) => self.type_ref(resolved),
                    _ => TypeRef::Builtin { name: "Integer" },
                },
                location,
            },
            ExprKind::Decimal(literal) => ExpressionNode::Decimal {
                value: literal.to_string(),
                resolved_type: TypeRef::Builtin { name: "Decimal" },
                location,
            },
            ExprKind::String(value) => ExpressionNode::String {
                value: value.clone(),
                resolved_type: match expected {
                    Some(resolved @ ResolvedType::Builtin(semantic::BuiltinType::Id)) => {
                        self.type_ref(resolved)
                    }
                    _ => TypeRef::Builtin { name: "String" },
                },
                location,
            },
            ExprKind::Boolean(value) => ExpressionNode::Boolean {
                value: *value,
                resolved_type: boolean,
                location,
            },
            ExprKind::Path(path) => {
                if let Some(ResolvedType::Enum(enumeration)) = expected
                    && is_unbound_member(path, enumeration, scope)
                {
                    enum_member_expression(&path.segments[0], enumeration, expression.span)
                } else {
                    ExpressionNode::Path(self.path_expression(path, expression.span, scope)?.0)
                }
            }
            ExprKind::List(items) => {
                let Some(resolved @ ResolvedType::List(_)) = expected else {
                    return Err(projection_error("an instance list needs a List target"));
                };
                ExpressionNode::InstanceList {
                    items: items
                        .iter()
                        .map(|item| InstanceRefNode {
                            name: item.text.clone(),
                            location: source_location(item.span),
                        })
                        .collect(),
                    resolved_type: self.type_ref(resolved),
                    location,
                }
            }
            ExprKind::Negate(operand) => {
                let operand = self.expression(operand, expected, scope)?;
                ExpressionNode::Negate {
                    resolved_type: operand.resolved_type().clone(),
                    operand: Box::new(operand),
                    location,
                }
            }
            ExprKind::Arithmetic {
                left,
                operator,
                right,
            } => ExpressionNode::Arithmetic {
                operator: match operator {
                    ArithmeticOperator::Add => "add",
                    ArithmeticOperator::Subtract => "subtract",
                    ArithmeticOperator::Multiply => "multiply",
                },
                left: Box::new(self.expression(left, None, scope)?),
                right: Box::new(self.expression(right, None, scope)?),
                resolved_type: self.computed_type(expression, scope)?,
                location,
            },
            ExprKind::Call {
                function,
                arguments,
            } => ExpressionNode::Call {
                function: function.text.clone(),
                arguments: arguments
                    .iter()
                    .map(|argument| self.expression(argument, None, scope))
                    .collect::<Result<_, _>>()?,
                resolved_type: self.computed_type(expression, scope)?,
                location,
            },
            ExprKind::Aggregate {
                function,
                binder,
                source,
                filters,
                value,
            } => {
                let (source, resolved) = self.path_expression(source, source.span, scope)?;
                let ResolvedType::List(element) = resolved else {
                    return Err(projection_error("an aggregate needs a List source"));
                };
                let row = typed_name(&binder.text, element);
                let mut inner = scope.clone();
                inner.parameters.insert(&binder.text, &row);
                inner.rows.push(&binder.text);
                ExpressionNode::Aggregate {
                    function: function.as_str(),
                    row: binder.text.clone(),
                    row_type: self.type_ref(ResolvedType::Entity(element)),
                    source: Box::new(source),
                    filters: filters
                        .iter()
                        .map(|filter| self.expression(filter, None, &inner))
                        .collect::<Result<_, _>>()?,
                    value: match value {
                        Some(value) => Some(Box::new(self.expression(value, None, &inner)?)),
                        None => None,
                    },
                    resolved_type: self.computed_type(expression, scope)?,
                    location,
                }
            }
            ExprKind::Binary {
                left,
                operator,
                right,
            } => ExpressionNode::Binary {
                operator: match operator {
                    BinaryOperator::Equal => "equal",
                    BinaryOperator::NotEqual => "not_equal",
                    BinaryOperator::Greater => "greater",
                    BinaryOperator::GreaterEqual => "greater_equal",
                    BinaryOperator::Less => "less",
                    BinaryOperator::LessEqual => "less_equal",
                },
                left: Box::new(self.expression(left, self.operand_type(right, scope), scope)?),
                right: Box::new(self.expression(right, self.operand_type(left, scope), scope)?),
                resolved_type: boolean,
                location,
            },
            ExprKind::Not(operand) => ExpressionNode::Not {
                operand: Box::new(self.expression(operand, None, scope)?),
                resolved_type: boolean,
                location,
            },
            ExprKind::Or { left, right } => ExpressionNode::Or {
                left: Box::new(self.expression(left, None, scope)?),
                right: Box::new(self.expression(right, None, scope)?),
                resolved_type: boolean,
                location,
            },
        })
    }

    /// The projected path and the checker's type of its last segment.
    fn path_expression(
        &self,
        path: &Path,
        span: Span,
        scope: &Scope<'_>,
    ) -> Result<(PathExpressionNode, ResolvedType<'a>), ProtocolBuildError> {
        let unresolved = || projection_error(format!("unresolved path '{}'", path.display()));
        let root_name = path.segments[0].text.as_str();
        let type_name = match (scope.parameters.get(root_name), scope.fields.get(root_name)) {
            (Some(parameter), _) => &parameter.type_name,
            (None, Some(field)) => &field.type_name,
            (None, None) => return Err(unresolved()),
        };
        let mut current = self.named_type(type_name)?;
        let root = if scope.rows.contains(&root_name) {
            PathRootNode::Row {
                name: root_name.to_owned(),
                row_type: self.type_ref(current),
            }
        } else {
            match scope.owner {
                ScopeOwner::Parameters(owner) => PathRootNode::ActionParameter {
                    semantic_key: format!("parameter:{owner}.{root_name}"),
                },
                ScopeOwner::Entity(semantic_key) => PathRootNode::EntitySelf {
                    semantic_key: semantic_key.to_owned(),
                },
                ScopeOwner::Scenario => PathRootNode::ScenarioInstance {
                    name: root_name.to_owned(),
                    instance_type: self.type_ref(current),
                },
            }
        };
        let mut segments = Vec::new();
        for (position, segment) in path.segments.iter().enumerate() {
            if position > 0 {
                let ResolvedType::Entity(entity) = current else {
                    return Err(unresolved());
                };
                let field = entity
                    .fields
                    .iter()
                    .find(|field| field.name.text == segment.text)
                    .ok_or_else(unresolved)?;
                current = self.named_type(&field.type_name)?;
            }
            segments.push(PathSegmentNode {
                name: segment.text.clone(),
                resolved_type: self.type_ref(current),
                location: source_location(segment.span),
            });
        }
        Ok((
            PathExpressionNode {
                root,
                segments,
                resolved_type: self.type_ref(current),
                location: source_location(span),
            },
            current,
        ))
    }
}

/// A name bound to an entity, in the form the checker resolves.
fn typed_name(name: &str, entity: &Entity) -> Parameter {
    let name_of = |text: &str| Name {
        text: text.to_owned(),
        span: Span::default(),
    };
    Parameter {
        name: name_of(name),
        type_name: name_of(&entity.name.text),
        span: Span::default(),
    }
}

fn is_unbound_member(path: &Path, enumeration: &Enum, scope: &Scope<'_>) -> bool {
    let name = path.segments[0].text.as_str();
    path.segments.len() == 1
        && !scope.parameters.contains_key(name)
        && !scope.fields.contains_key(name)
        && enumeration.members.iter().any(|member| member.text == name)
}

fn enum_member_expression(member: &Name, enumeration: &Enum, span: Span) -> ExpressionNode {
    let enum_semantic_key = format!("enum:{}", enumeration.name.text);
    ExpressionNode::EnumMember {
        member_semantic_key: format!("enum_member:{}.{}", enumeration.name.text, member.text),
        member: member.text.clone(),
        resolved_type: TypeRef::Enum {
            semantic_key: enum_semantic_key.clone(),
        },
        enum_semantic_key,
        location: source_location(span),
    }
}

// ---------------------------------------------------------------------------
// Invariant validation
// ---------------------------------------------------------------------------

impl CheckedSemanticsDocument {
    pub fn validate(&self) -> Result<(), ProtocolInvariantError> {
        self.validate_envelope()?;
        self.validate_locations()?;
        self.validate_status()?;
        self.validate_coverage()?;
        if let Some(model) = &self.result.checked_model {
            self.validate_model(model)?;
        }
        Ok(())
    }

    fn validate_envelope(&self) -> Result<(), ProtocolInvariantError> {
        if self.producer_version.is_empty() {
            return Err(ProtocolInvariantError::Envelope(
                "producer version must not be empty".to_owned(),
            ));
        }
        if self.sources.len() != 1 {
            return Err(ProtocolInvariantError::Source(format!(
                "a file subject requires exactly one source, found {}",
                self.sources.len()
            )));
        }
        let source = &self.sources[0];
        if source.source_id != "source:0" {
            return Err(ProtocolInvariantError::Source(format!(
                "single-file source id must be 'source:0', found '{}'",
                source.source_id
            )));
        }
        for name in [&self.subject.name, &source.name] {
            if name.is_empty() || name.contains('/') || name.contains('\\') {
                return Err(ProtocolInvariantError::Source(format!(
                    "invalid logical source name {name:?}"
                )));
            }
        }
        if self.subject.name != source.name {
            return Err(ProtocolInvariantError::Source(
                "file subject name must equal its source name".to_owned(),
            ));
        }
        let recomputed = sha256::hex_digest(source.content.as_bytes());
        if source.revision.value != recomputed {
            return Err(ProtocolInvariantError::Source(format!(
                "source revision digest mismatch: recorded {}, recomputed {recomputed}",
                source.revision.value
            )));
        }
        if self.subject.revision != source.revision {
            return Err(ProtocolInvariantError::Source(
                "file subject revision must equal its source revision".to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_locations(&self) -> Result<(), ProtocolInvariantError> {
        let mut locations = Vec::new();
        for finding in &self.result.findings {
            locations.push(&finding.primary_location);
        }
        for item in &self.result.coverage.unmodeled {
            locations.push(&item.location);
        }
        if let Some(model) = &self.result.checked_model {
            collect_model_locations(model, &mut locations);
        }
        let content = &self.sources[0].content;
        for location in locations {
            match location {
                ProtocolLocation::Subject => {
                    return Err(ProtocolInvariantError::Location(
                        "subject locations are reserved for source-less project findings"
                            .to_owned(),
                    ));
                }
                ProtocolLocation::Source {
                    source_id,
                    byte_range,
                } => {
                    if source_id != "source:0" {
                        return Err(ProtocolInvariantError::Location(format!(
                            "location references unknown source '{source_id}'"
                        )));
                    }
                    if byte_range.start > byte_range.end
                        || byte_range.end > content.len()
                        || !content.is_char_boundary(byte_range.start)
                        || !content.is_char_boundary(byte_range.end)
                    {
                        return Err(ProtocolInvariantError::Location(format!(
                            "byte range {}..{} is not a valid UTF-8 range of the source",
                            byte_range.start, byte_range.end
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_status(&self) -> Result<(), ProtocolInvariantError> {
        for (index, finding) in self.result.findings.iter().enumerate() {
            let expected = format!("finding:{index}");
            if finding.finding_id != expected {
                return Err(ProtocolInvariantError::Identity(format!(
                    "finding ids must be consecutive ordinals; expected '{expected}', found '{}'",
                    finding.finding_id
                )));
            }
            let is_coverage = finding.category == FindingCategory::Coverage;
            if is_coverage != finding.details.is_some() {
                return Err(ProtocolInvariantError::Coverage(format!(
                    "typed details are required exactly for coverage findings ('{}')",
                    finding.finding_id
                )));
            }
            if is_coverage && finding.severity != Severity::Warning {
                return Err(ProtocolInvariantError::Coverage(format!(
                    "coverage findings must be warnings ('{}')",
                    finding.finding_id
                )));
            }
        }
        let has_error = self
            .result
            .findings
            .iter()
            .any(|finding| finding.severity == Severity::Error);
        match self.result.status {
            ResultStatus::Invalid => {
                if !has_error {
                    return Err(ProtocolInvariantError::Status(
                        "an invalid result requires at least one error finding".to_owned(),
                    ));
                }
                if self.result.checked_model.is_some() {
                    return Err(ProtocolInvariantError::Status(
                        "an invalid result must not carry a checked model".to_owned(),
                    ));
                }
            }
            ResultStatus::Valid => {
                if has_error {
                    return Err(ProtocolInvariantError::Status(
                        "a valid result must not contain error findings".to_owned(),
                    ));
                }
                if self.result.checked_model.is_none() {
                    return Err(ProtocolInvariantError::Status(
                        "a valid result requires a checked model".to_owned(),
                    ));
                }
                if self.result.coverage.assessment != CoverageAssessment::Complete {
                    return Err(ProtocolInvariantError::Status(
                        "a valid result requires a complete coverage assessment".to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn validate_coverage(&self) -> Result<(), ProtocolInvariantError> {
        let coverage = &self.result.coverage;
        match coverage.assessment {
            CoverageAssessment::Unavailable => {
                if coverage.fully_modeled.is_some() || !coverage.unmodeled.is_empty() {
                    return Err(ProtocolInvariantError::Coverage(
                        "an unavailable assessment requires null fully_modeled and no unmodeled entries"
                            .to_owned(),
                    ));
                }
            }
            CoverageAssessment::Complete => {
                let Some(fully_modeled) = coverage.fully_modeled else {
                    return Err(ProtocolInvariantError::Coverage(
                        "a complete assessment requires a boolean fully_modeled".to_owned(),
                    ));
                };
                if fully_modeled != coverage.unmodeled.is_empty() {
                    return Err(ProtocolInvariantError::Coverage(
                        "fully_modeled must be true exactly when no unmodeled entries exist"
                            .to_owned(),
                    ));
                }
            }
        }
        let coverage_findings: Vec<&Finding> = self
            .result
            .findings
            .iter()
            .filter(|finding| finding.category == FindingCategory::Coverage)
            .collect();
        if coverage_findings.len() != coverage.unmodeled.len() {
            return Err(ProtocolInvariantError::Coverage(format!(
                "{} unmodeled entries but {} coverage warnings",
                coverage.unmodeled.len(),
                coverage_findings.len()
            )));
        }
        for item in &coverage.unmodeled {
            let matches = coverage_findings
                .iter()
                .filter(|finding| {
                    finding.details.as_ref() == Some(&item.details)
                        && finding.primary_location == item.location
                })
                .count();
            if matches != 1 {
                return Err(ProtocolInvariantError::Coverage(
                    "every unmodeled entry requires exactly one matching coverage warning"
                        .to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn validate_model(&self, model: &CheckedModel) -> Result<(), ProtocolInvariantError> {
        let mut keys = ModelKeys::default();
        collect_model_keys(model, &mut keys)?;
        check_model_references(model, &keys)?;
        self.validate_model_completeness(model)
    }

    fn validate_model_completeness(
        &self,
        model: &CheckedModel,
    ) -> Result<(), ProtocolInvariantError> {
        let source = &self.sources[0].content;
        let document = crate::parser::parse(source).map_err(|_| {
            ProtocolInvariantError::Model(
                "checked model present but the recorded source no longer parses".to_owned(),
            )
        })?;
        let system = document
            .declarations
            .iter()
            .find_map(|declaration| match declaration {
                Declaration::System(system) => Some(system),
                _ => None,
            })
            .ok_or_else(|| {
                ProtocolInvariantError::Model("recorded source has no top-level system".to_owned())
            })?;
        if system.name.text != model.system.name {
            return Err(ProtocolInvariantError::Model(format!(
                "model system '{}' does not match source system '{}'",
                model.system.name, system.name.text
            )));
        }
        if model.system.shell_locations != vec![source_location(system.span)] {
            return Err(ProtocolInvariantError::Model(
                "system shell locations do not match the source system span".to_owned(),
            ));
        }
        let mut expected = Vec::new();
        collect_source_declarations(&system.declarations, &mut expected);
        let actual: Vec<(&'static str, String)> = model
            .system
            .declarations
            .iter()
            .map(|declaration| match declaration {
                DeclarationNode::Enum(node) => ("enum", node.name.clone()),
                DeclarationNode::Entity(node) => ("entity", node.name.clone()),
                DeclarationNode::Lifecycle(node) => ("lifecycle", node.name.clone()),
                DeclarationNode::Action(node) => ("action", node.name.clone()),
                DeclarationNode::Dispatch(node) => ("dispatch", node.name.clone()),
                DeclarationNode::Scenario(node) => ("scenario", node.name.clone()),
            })
            .collect();
        if expected != actual {
            return Err(ProtocolInvariantError::Model(format!(
                "model declarations {actual:?} do not cover the source declarations {expected:?}"
            )));
        }
        Ok(())
    }
}

fn collect_source_declarations(
    declarations: &[Declaration],
    output: &mut Vec<(&'static str, String)>,
) {
    for declaration in declarations {
        match declaration {
            Declaration::Container(container) => {
                collect_source_declarations(&container.declarations, output)
            }
            Declaration::Module(module) => {
                collect_source_declarations(&module.declarations, output)
            }
            Declaration::Enum(item) => output.push(("enum", item.name.text.clone())),
            Declaration::Entity(item) => output.push(("entity", item.name.text.clone())),
            Declaration::Action(item) => output.push(("action", item.name.text.clone())),
            Declaration::Scenario(item) => output.push(("scenario", item.name.text.clone())),
            Declaration::Lifecycle(item) => output.push(("lifecycle", item.name.text.clone())),
            Declaration::Dispatch(item) => output.push(("dispatch", item.name.text.clone())),
            Declaration::System(_) => {}
        }
    }
}

#[derive(Default)]
struct ModelKeys {
    node_ids: std::collections::HashSet<String>,
    semantic_keys: std::collections::HashSet<String>,
    enums: std::collections::HashSet<String>,
    entities: std::collections::HashSet<String>,
    actions: std::collections::HashSet<String>,
    /// Parameter keys in order, by the action or dispatch that declares them.
    signatures: HashMap<String, Vec<String>>,
    parameters: std::collections::HashSet<String>,
    fields: std::collections::HashSet<String>,
    members: std::collections::HashSet<String>,
}

impl ModelKeys {
    fn node(&mut self, node_id: &str) -> Result<(), ProtocolInvariantError> {
        if !node_id.starts_with("node:") || !self.node_ids.insert(node_id.to_owned()) {
            return Err(ProtocolInvariantError::Identity(format!(
                "node id '{node_id}' is malformed or duplicated"
            )));
        }
        Ok(())
    }

    fn key(&mut self, semantic_key: &str) -> Result<(), ProtocolInvariantError> {
        if semantic_key.is_empty() || !self.semantic_keys.insert(semantic_key.to_owned()) {
            return Err(ProtocolInvariantError::Identity(format!(
                "semantic key '{semantic_key}' is empty or duplicated"
            )));
        }
        Ok(())
    }

    fn signature(
        &mut self,
        owner: &str,
        parameters: &[ParameterNode],
    ) -> Result<(), ProtocolInvariantError> {
        for parameter in parameters {
            self.node(&parameter.node_id)?;
            self.key(&parameter.semantic_key)?;
            self.parameters.insert(parameter.semantic_key.clone());
        }
        self.signatures.insert(
            owner.to_owned(),
            parameters
                .iter()
                .map(|parameter| parameter.semantic_key.clone())
                .collect(),
        );
        Ok(())
    }
}

fn collect_model_keys(
    model: &CheckedModel,
    keys: &mut ModelKeys,
) -> Result<(), ProtocolInvariantError> {
    keys.node(&model.system.node_id)?;
    keys.key(&model.system.semantic_key)?;
    for declaration in &model.system.declarations {
        match declaration {
            DeclarationNode::Enum(node) => {
                keys.node(&node.node_id)?;
                keys.key(&node.semantic_key)?;
                keys.enums.insert(node.semantic_key.clone());
                for member in &node.members {
                    keys.node(&member.node_id)?;
                    keys.key(&member.semantic_key)?;
                    keys.members.insert(member.semantic_key.clone());
                }
            }
            DeclarationNode::Entity(node) => {
                keys.node(&node.node_id)?;
                keys.key(&node.semantic_key)?;
                keys.entities.insert(node.semantic_key.clone());
                for field in &node.fields {
                    keys.node(&field.node_id)?;
                    keys.key(&field.semantic_key)?;
                    keys.fields.insert(field.semantic_key.clone());
                }
            }
            DeclarationNode::Action(node) => {
                keys.node(&node.node_id)?;
                keys.key(&node.semantic_key)?;
                keys.actions.insert(node.semantic_key.clone());
                keys.signature(&node.semantic_key, &node.parameters)?;
            }
            DeclarationNode::Lifecycle(node) => {
                keys.node(&node.node_id)?;
                keys.key(&node.semantic_key)?;
            }
            DeclarationNode::Dispatch(node) => {
                keys.node(&node.node_id)?;
                keys.key(&node.semantic_key)?;
                keys.signature(&node.semantic_key, &node.parameters)?;
            }
            DeclarationNode::Scenario(node) => {
                keys.node(&node.node_id)?;
                keys.key(&node.semantic_key)?;
            }
        }
    }
    Ok(())
}

fn reference_error(message: String) -> ProtocolInvariantError {
    ProtocolInvariantError::Reference(message)
}

fn check_type_ref(type_ref: &TypeRef, keys: &ModelKeys) -> Result<(), ProtocolInvariantError> {
    match type_ref {
        TypeRef::Builtin { name } => {
            if !["Boolean", "Integer", "Decimal", "String", "Id", "Date"].contains(name) {
                return Err(reference_error(format!("unknown builtin type '{name}'")));
            }
        }
        TypeRef::Enum { semantic_key } => {
            if !keys.enums.contains(semantic_key) {
                return Err(reference_error(format!(
                    "dangling enum reference '{semantic_key}'"
                )));
            }
        }
        TypeRef::Money { currency } => {
            if currency.len() != 3 || !currency.bytes().all(|byte| byte.is_ascii_uppercase()) {
                return Err(reference_error(format!("invalid currency '{currency}'")));
            }
        }
        TypeRef::Entity { semantic_key }
        | TypeRef::List {
            element_semantic_key: semantic_key,
        } => {
            if !keys.entities.contains(semantic_key) {
                return Err(reference_error(format!(
                    "dangling entity reference '{semantic_key}'"
                )));
            }
        }
    }
    Ok(())
}

fn require_boolean(type_ref: &TypeRef, context: &str) -> Result<(), ProtocolInvariantError> {
    if !matches!(type_ref, TypeRef::Builtin { name: "Boolean" }) {
        return Err(ProtocolInvariantError::Model(format!(
            "{context} must resolve to Boolean"
        )));
    }
    Ok(())
}

fn check_expression(
    expression: &ExpressionNode,
    keys: &ModelKeys,
    rows: &[(&str, &TypeRef)],
) -> Result<(), ProtocolInvariantError> {
    match expression {
        ExpressionNode::Integer {
            value,
            resolved_type,
            ..
        } => {
            if value.parse::<i64>().is_err() {
                return Err(ProtocolInvariantError::Model(format!(
                    "integer literal '{value}' is outside the signed 64-bit range"
                )));
            }
            if !matches!(
                resolved_type,
                TypeRef::Builtin {
                    name: "Integer" | "Decimal"
                } | TypeRef::Money { .. }
            ) {
                return Err(ProtocolInvariantError::Model(
                    "integer literals must resolve to Integer, Decimal or Money".to_owned(),
                ));
            }
        }
        ExpressionNode::Boolean { resolved_type, .. } => {
            require_boolean(resolved_type, "a Boolean literal")?;
        }
        ExpressionNode::EnumMember {
            enum_semantic_key,
            member_semantic_key,
            resolved_type,
            ..
        } => {
            if !keys.enums.contains(enum_semantic_key) {
                return Err(reference_error(format!(
                    "dangling enum reference '{enum_semantic_key}'"
                )));
            }
            if !keys.members.contains(member_semantic_key) {
                return Err(reference_error(format!(
                    "dangling enum member reference '{member_semantic_key}'"
                )));
            }
            check_type_ref(resolved_type, keys)?;
        }
        ExpressionNode::Path(path) => check_path(path, keys, rows)?,
        ExpressionNode::Decimal {
            value,
            resolved_type,
            ..
        } => {
            let digits = value.strip_prefix('-').unwrap_or(value);
            if !digits.starts_with(|first: char| first.is_ascii_digit())
                || digits.chars().any(|c| !c.is_ascii_digit() && c != '.')
                || digits.matches('.').count() > 1
            {
                return Err(ProtocolInvariantError::Model(format!(
                    "'{value}' is not a decimal literal"
                )));
            }
            if !matches!(resolved_type, TypeRef::Builtin { name: "Decimal" }) {
                return Err(ProtocolInvariantError::Model(
                    "decimal literals must resolve to Decimal".to_owned(),
                ));
            }
        }
        ExpressionNode::String { resolved_type, .. } => {
            if !matches!(
                resolved_type,
                TypeRef::Builtin {
                    name: "String" | "Id"
                }
            ) {
                return Err(ProtocolInvariantError::Model(
                    "string literals must resolve to String or Id".to_owned(),
                ));
            }
        }
        ExpressionNode::InstanceList { resolved_type, .. } => {
            if !matches!(resolved_type, TypeRef::List { .. }) {
                return Err(ProtocolInvariantError::Model(
                    "an instance list must resolve to a list".to_owned(),
                ));
            }
            check_type_ref(resolved_type, keys)?;
        }
        ExpressionNode::Negate {
            operand,
            resolved_type,
            ..
        } => {
            check_expression(operand, keys, rows)?;
            require_numeric(resolved_type, "a numeric negation")?;
        }
        ExpressionNode::Arithmetic {
            operator,
            left,
            right,
            resolved_type,
            ..
        } => {
            if !["add", "subtract", "multiply"].contains(operator) {
                return Err(ProtocolInvariantError::Model(format!(
                    "unknown arithmetic operator '{operator}'"
                )));
            }
            check_expression(left, keys, rows)?;
            check_expression(right, keys, rows)?;
            require_numeric(resolved_type, "arithmetic")?;
        }
        ExpressionNode::Call {
            function,
            arguments,
            resolved_type,
            ..
        } => {
            if BuiltinFunction::from_name(function)
                .is_none_or(|builtin| builtin.arity() != arguments.len())
            {
                return Err(ProtocolInvariantError::Model(format!(
                    "'{function}' with {} argument(s) is not a built-in call",
                    arguments.len()
                )));
            }
            for argument in arguments {
                check_expression(argument, keys, rows)?;
            }
            check_type_ref(resolved_type, keys)?;
        }
        ExpressionNode::Aggregate {
            function,
            row,
            row_type,
            source,
            filters,
            value,
            resolved_type,
            ..
        } => {
            check_path(source, keys, rows)?;
            let element = match (&source.resolved_type, row_type) {
                (
                    TypeRef::List {
                        element_semantic_key,
                    },
                    TypeRef::Entity { semantic_key },
                ) => element_semantic_key == semantic_key,
                _ => false,
            };
            if !element {
                return Err(ProtocolInvariantError::Model(format!(
                    "row '{row}' must have the element type of its list"
                )));
            }
            let mut inner = rows.to_vec();
            inner.push((row, row_type));
            for filter in filters {
                check_expression(filter, keys, &inner)?;
                require_boolean(filter.resolved_type(), "a row filter")?;
            }
            if let Some(value) = value {
                check_expression(value, keys, &inner)?;
            }
            match (*function, value) {
                ("sum", Some(value)) if value.resolved_type() == resolved_type => {
                    require_numeric(resolved_type, "a sum")?;
                }
                ("count", None)
                    if matches!(resolved_type, TypeRef::Builtin { name: "Integer" }) => {}
                ("forall", Some(predicate)) => {
                    require_boolean(predicate.resolved_type(), "a forall predicate")?;
                    require_boolean(resolved_type, "a quantifier")?;
                }
                ("exists", None) => require_boolean(resolved_type, "a quantifier")?,
                _ => {
                    return Err(ProtocolInvariantError::Model(format!(
                        "malformed aggregate '{function}'"
                    )));
                }
            }
        }
        ExpressionNode::Binary {
            left,
            right,
            resolved_type,
            ..
        } => {
            check_expression(left, keys, rows)?;
            check_expression(right, keys, rows)?;
            require_boolean(resolved_type, "a comparison")?;
        }
        ExpressionNode::Not {
            operand,
            resolved_type,
            ..
        } => {
            check_expression(operand, keys, rows)?;
            require_boolean(resolved_type, "a negation")?;
        }
        ExpressionNode::Or {
            left,
            right,
            resolved_type,
            ..
        } => {
            check_expression(left, keys, rows)?;
            check_expression(right, keys, rows)?;
            require_boolean(resolved_type, "a disjunction")?;
        }
    }
    Ok(())
}

fn require_numeric(type_ref: &TypeRef, context: &str) -> Result<(), ProtocolInvariantError> {
    if !matches!(
        type_ref,
        TypeRef::Money { .. }
            | TypeRef::Builtin {
                name: "Integer" | "Decimal"
            }
    ) {
        return Err(ProtocolInvariantError::Model(format!(
            "{context} must resolve to a numeric type"
        )));
    }
    Ok(())
}

fn check_path(
    path: &PathExpressionNode,
    keys: &ModelKeys,
    rows: &[(&str, &TypeRef)],
) -> Result<(), ProtocolInvariantError> {
    match &path.root {
        PathRootNode::ActionParameter { semantic_key } => {
            if !keys.parameters.contains(semantic_key) {
                return Err(reference_error(format!(
                    "dangling parameter reference '{semantic_key}'"
                )));
            }
        }
        PathRootNode::EntitySelf { semantic_key } => {
            if !keys.entities.contains(semantic_key) {
                return Err(reference_error(format!(
                    "dangling entity reference '{semantic_key}'"
                )));
            }
        }
        PathRootNode::ScenarioInstance { instance_type, .. } => {
            check_type_ref(instance_type, keys)?;
        }
        PathRootNode::Row { name, row_type } => {
            if !rows.contains(&(name.as_str(), row_type)) {
                return Err(reference_error(format!(
                    "row '{name}' is not bound by an enclosing aggregate"
                )));
            }
        }
    }
    if path.segments.is_empty() {
        return Err(ProtocolInvariantError::Model(
            "path expressions require at least one segment".to_owned(),
        ));
    }
    for segment in &path.segments {
        check_type_ref(&segment.resolved_type, keys)?;
    }
    check_type_ref(&path.resolved_type, keys)
}

fn check_assignment_node(
    assignment: &AssignmentNode,
    keys: &ModelKeys,
) -> Result<(), ProtocolInvariantError> {
    check_path(&assignment.target, keys, &[])?;
    check_type_ref(&assignment.target_type, keys)?;
    if !["set", "add", "subtract"].contains(&assignment.operator) {
        return Err(ProtocolInvariantError::Model(format!(
            "unknown assignment operator '{}'",
            assignment.operator
        )));
    }
    check_expression(&assignment.value, keys, &[])
}

fn check_parameters(
    parameters: &[ParameterNode],
    owner: &str,
    keys: &ModelKeys,
) -> Result<(), ProtocolInvariantError> {
    for parameter in parameters {
        if parameter.owner_semantic_key != owner {
            return Err(reference_error(format!(
                "parameter '{}' names the wrong owner '{}'",
                parameter.semantic_key, parameter.owner_semantic_key
            )));
        }
        check_type_ref(&parameter.parameter_type, keys)?;
    }
    Ok(())
}

fn check_model_references(
    model: &CheckedModel,
    keys: &ModelKeys,
) -> Result<(), ProtocolInvariantError> {
    for declaration in &model.system.declarations {
        match declaration {
            DeclarationNode::Enum(node) => {
                for member in &node.members {
                    if !keys.enums.contains(&member.enum_semantic_key) {
                        return Err(reference_error(format!(
                            "dangling enum reference '{}'",
                            member.enum_semantic_key
                        )));
                    }
                }
            }
            DeclarationNode::Entity(node) => {
                for field in &node.fields {
                    check_type_ref(&field.field_type, keys)?;
                }
                for invariant in &node.invariants {
                    check_expression(invariant, keys, &[])?;
                }
            }
            DeclarationNode::Action(node) => {
                check_parameters(&node.parameters, &node.semantic_key, keys)?;
                if let Some(idempotency) = &node.idempotency {
                    if idempotency.keys.is_empty() {
                        return Err(ProtocolInvariantError::Model(
                            "an idempotency declaration requires at least one key".to_owned(),
                        ));
                    }
                    for key in &idempotency.keys {
                        check_path(key, keys, &[])?;
                    }
                }
                for clause in &node.clauses {
                    let expected_phase = match clause.clause_kind {
                        "requires" => "pre",
                        "effects" => "effect",
                        "ensures" => "post",
                        "invariant" => "both",
                        other => {
                            return Err(ProtocolInvariantError::Model(format!(
                                "unknown clause kind '{other}'"
                            )));
                        }
                    };
                    if clause.state_phase != expected_phase {
                        return Err(ProtocolInvariantError::Model(format!(
                            "clause kind '{}' requires state phase '{expected_phase}'",
                            clause.clause_kind
                        )));
                    }
                    if clause.expressions.is_empty() {
                        return Err(ProtocolInvariantError::Model(
                            "clauses require at least one expression".to_owned(),
                        ));
                    }
                    for expression in &clause.expressions {
                        match expression {
                            ClauseExpressionNode::Predicate(expression) => {
                                if clause.clause_kind == "effects" {
                                    return Err(ProtocolInvariantError::Model(
                                        "effects clauses carry assignments only".to_owned(),
                                    ));
                                }
                                check_expression(expression, keys, &[])?;
                            }
                            ClauseExpressionNode::Assignment(assignment) => {
                                if clause.clause_kind != "effects" {
                                    return Err(ProtocolInvariantError::Model(
                                        "assignments occur only in effects clauses".to_owned(),
                                    ));
                                }
                                check_assignment_node(assignment, keys)?;
                            }
                        }
                    }
                }
            }
            DeclarationNode::Lifecycle(node) => {
                let known = keys.entities.contains(&node.entity_semantic_key)
                    && keys.fields.contains(&node.field_semantic_key)
                    && keys.enums.contains(&node.enum_semantic_key);
                if !known {
                    return Err(reference_error(format!(
                        "lifecycle '{}' governs an unknown entity, field or enum",
                        node.semantic_key
                    )));
                }
                let states = node
                    .transitions
                    .iter()
                    .flat_map(|(from, to)| [from, to])
                    .chain(&node.initial_states)
                    .chain(&node.final_states);
                for state in states {
                    if !keys.members.contains(&state.member_semantic_key) {
                        return Err(reference_error(format!(
                            "dangling enum member reference '{}'",
                            state.member_semantic_key
                        )));
                    }
                }
            }
            DeclarationNode::Dispatch(node) => {
                check_parameters(&node.parameters, &node.semantic_key, keys)?;
                if node.handlers.is_empty() {
                    return Err(ProtocolInvariantError::Model(format!(
                        "dispatch '{}' requires at least one handler",
                        node.semantic_key
                    )));
                }
                for handler in &node.handlers {
                    if !keys.actions.contains(&handler.action_semantic_key) {
                        return Err(reference_error(format!(
                            "dangling action reference '{}'",
                            handler.action_semantic_key
                        )));
                    }
                }
            }
            DeclarationNode::Scenario(node) => {
                let mut runs = 0;
                for item in &node.items {
                    match item {
                        ScenarioItemNode::Given { assignment, .. } => {
                            if runs > 0 {
                                return Err(ProtocolInvariantError::Model(
                                    "given items precede every run".to_owned(),
                                ));
                            }
                            check_assignment_node(assignment, keys)?;
                        }
                        ScenarioItemNode::Run {
                            target, arguments, ..
                        } => {
                            runs += 1;
                            let key = target.semantic_key();
                            let is_action = matches!(target, RunTargetNode::Action { .. });
                            let signature = keys
                                .signatures
                                .get(key)
                                .filter(|_| is_action == keys.actions.contains(key))
                                .ok_or_else(|| {
                                    reference_error(format!("dangling run target '{key}'"))
                                })?;
                            if !arguments
                                .iter()
                                .map(|argument| &argument.parameter_semantic_key)
                                .eq(signature)
                            {
                                return Err(reference_error(format!(
                                    "run arguments do not match the parameters of '{key}'"
                                )));
                            }
                            for argument in arguments {
                                check_type_ref(&argument.argument_type, keys)?;
                                let entity =
                                    matches!(argument.argument_type, TypeRef::Entity { .. });
                                match &argument.binding {
                                    RunArgumentBinding::Instance(_) if entity => {}
                                    RunArgumentBinding::Value(value)
                                        if !entity
                                            && value.resolved_type() == &argument.argument_type =>
                                    {
                                        check_expression(value, keys, &[])?;
                                    }
                                    _ => {
                                        return Err(ProtocolInvariantError::Model(format!(
                                            "argument for '{}' does not fit its type",
                                            argument.parameter_semantic_key
                                        )));
                                    }
                                }
                            }
                        }
                        ScenarioItemNode::Expect { expression, .. } => {
                            if runs == 0 {
                                return Err(ProtocolInvariantError::Model(
                                    "expect items follow a run".to_owned(),
                                ));
                            }
                            check_expression(expression, keys, &[])?;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn collect_model_locations<'a>(model: &'a CheckedModel, locations: &mut Vec<&'a ProtocolLocation>) {
    fn expression<'a>(node: &'a ExpressionNode, locations: &mut Vec<&'a ProtocolLocation>) {
        match node {
            ExpressionNode::Integer { location, .. }
            | ExpressionNode::Boolean { location, .. }
            | ExpressionNode::Decimal { location, .. }
            | ExpressionNode::String { location, .. }
            | ExpressionNode::EnumMember { location, .. } => locations.push(location),
            ExpressionNode::InstanceList {
                items, location, ..
            } => {
                locations.extend(items.iter().map(|item| &item.location));
                locations.push(location);
            }
            ExpressionNode::Call {
                arguments,
                location,
                ..
            } => {
                for argument in arguments {
                    expression(argument, locations);
                }
                locations.push(location);
            }
            ExpressionNode::Aggregate {
                source,
                filters,
                value,
                location,
                ..
            } => {
                path_locations(source, locations);
                for node in filters.iter().chain(value.as_deref()) {
                    expression(node, locations);
                }
                locations.push(location);
            }
            ExpressionNode::Path(path) => path_locations(path, locations),
            ExpressionNode::Binary {
                left,
                right,
                location,
                ..
            }
            | ExpressionNode::Arithmetic {
                left,
                right,
                location,
                ..
            }
            | ExpressionNode::Or {
                left,
                right,
                location,
                ..
            } => {
                expression(left, locations);
                expression(right, locations);
                locations.push(location);
            }
            ExpressionNode::Not {
                operand, location, ..
            }
            | ExpressionNode::Negate {
                operand, location, ..
            } => {
                expression(operand, locations);
                locations.push(location);
            }
        }
    }
    fn path_locations<'a>(path: &'a PathExpressionNode, locations: &mut Vec<&'a ProtocolLocation>) {
        for segment in &path.segments {
            locations.push(&segment.location);
        }
        locations.push(&path.location);
    }
    fn assignment<'a>(node: &'a AssignmentNode, locations: &mut Vec<&'a ProtocolLocation>) {
        path_locations(&node.target, locations);
        expression(&node.value, locations);
        locations.push(&node.location);
    }
    for shell in &model.system.shell_locations {
        locations.push(shell);
    }
    for declaration in &model.system.declarations {
        match declaration {
            DeclarationNode::Enum(node) => {
                locations.push(&node.location);
                for container in &node.container_path {
                    locations.push(&container.location);
                }
                for member in &node.members {
                    locations.push(&member.location);
                }
            }
            DeclarationNode::Entity(node) => {
                locations.push(&node.location);
                for container in &node.container_path {
                    locations.push(&container.location);
                }
                for field in &node.fields {
                    locations.push(&field.location);
                }
                for invariant in &node.invariants {
                    expression(invariant, locations);
                }
            }
            DeclarationNode::Action(node) => {
                locations.push(&node.location);
                for container in &node.container_path {
                    locations.push(&container.location);
                }
                for parameter in &node.parameters {
                    locations.push(&parameter.location);
                }
                if let Some(idempotency) = &node.idempotency {
                    for key in &idempotency.keys {
                        path_locations(key, locations);
                    }
                    locations.push(&idempotency.location);
                }
                for clause in &node.clauses {
                    locations.push(&clause.location);
                    for clause_expression in &clause.expressions {
                        match clause_expression {
                            ClauseExpressionNode::Predicate(node) => expression(node, locations),
                            ClauseExpressionNode::Assignment(node) => assignment(node, locations),
                        }
                    }
                }
            }
            DeclarationNode::Lifecycle(node) => {
                locations.push(&node.location);
                for container in &node.container_path {
                    locations.push(&container.location);
                }
                for state in node.initial_states.iter().chain(&node.final_states) {
                    locations.push(&state.location);
                }
                for (from, to) in &node.transitions {
                    locations.push(&from.location);
                    locations.push(&to.location);
                }
            }
            DeclarationNode::Dispatch(node) => {
                locations.push(&node.location);
                for container in &node.container_path {
                    locations.push(&container.location);
                }
                for parameter in &node.parameters {
                    locations.push(&parameter.location);
                }
                for handler in &node.handlers {
                    locations.push(&handler.location);
                }
            }
            DeclarationNode::Scenario(node) => {
                locations.push(&node.location);
                for container in &node.container_path {
                    locations.push(&container.location);
                }
                for item in &node.items {
                    match item {
                        ScenarioItemNode::Given {
                            assignment: node,
                            location,
                        } => {
                            assignment(node, locations);
                            locations.push(location);
                        }
                        ScenarioItemNode::Run {
                            arguments,
                            location,
                            ..
                        } => {
                            for argument in arguments {
                                locations.push(&argument.location);
                                if let RunArgumentBinding::Value(value) = &argument.binding {
                                    expression(value, locations);
                                }
                            }
                            locations.push(location);
                        }
                        ScenarioItemNode::Expect {
                            expression: node,
                            location,
                        } => {
                            expression(node, locations);
                            locations.push(location);
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Canonical JSON emission
// ---------------------------------------------------------------------------

fn digest_json(digest: &Digest) -> Json {
    Json::Object(vec![
        ("algorithm", Json::string("sha256")),
        ("value", Json::string(&digest.value)),
    ])
}

fn location_json(location: &ProtocolLocation) -> Json {
    match location {
        ProtocolLocation::Source {
            source_id,
            byte_range,
        } => Json::Object(vec![
            ("kind", Json::string("source")),
            ("source_id", Json::string(source_id)),
            (
                "byte_range",
                Json::Object(vec![
                    ("start", Json::UInt(byte_range.start as u64)),
                    ("end", Json::UInt(byte_range.end as u64)),
                ]),
            ),
        ]),
        ProtocolLocation::Subject => Json::Object(vec![("kind", Json::string("subject"))]),
    }
}

fn details_members(details: &CoverageDetails) -> Vec<(&'static str, Json)> {
    match details {
        CoverageDetails::CompatibilityContainer {
            container_kind,
            name,
        } => vec![
            ("kind", Json::string("compatibility_container")),
            ("container_kind", Json::string(container_kind)),
            ("name", Json::string(name)),
        ],
        CoverageDetails::ActionSoftBehavior { action, behavior } => vec![
            ("kind", Json::string("action_soft_behavior")),
            ("action", Json::string(action)),
            ("behavior", Json::string(behavior)),
        ],
        CoverageDetails::OpaqueRule { action, reason } => vec![
            ("kind", Json::string("opaque_rule")),
            ("action", Json::string(action)),
            ("reason", Json::string(reason)),
        ],
    }
}

fn type_ref_json(type_ref: &TypeRef) -> Json {
    match type_ref {
        TypeRef::Builtin { name } => Json::Object(vec![
            ("kind", Json::string("builtin")),
            ("name", Json::string(name)),
        ]),
        TypeRef::Enum { semantic_key } => Json::Object(vec![
            ("kind", Json::string("enum")),
            ("semantic_key", Json::string(semantic_key)),
        ]),
        TypeRef::Entity { semantic_key } => Json::Object(vec![
            ("kind", Json::string("entity")),
            ("semantic_key", Json::string(semantic_key)),
        ]),
        TypeRef::Money { currency } => Json::Object(vec![
            ("kind", Json::string("money")),
            ("currency", Json::string(currency)),
        ]),
        TypeRef::List {
            element_semantic_key,
        } => Json::Object(vec![
            ("kind", Json::string("list")),
            ("element_semantic_key", Json::string(element_semantic_key)),
        ]),
    }
}

fn expression_json(expression: &ExpressionNode) -> Json {
    match expression {
        ExpressionNode::Integer {
            value,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("integer")),
            ("value", Json::string(value)),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
        ExpressionNode::Boolean {
            value,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("boolean")),
            ("value", Json::Bool(*value)),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
        ExpressionNode::EnumMember {
            enum_semantic_key,
            member_semantic_key,
            member,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("enum_member")),
            ("enum_semantic_key", Json::string(enum_semantic_key)),
            ("member_semantic_key", Json::string(member_semantic_key)),
            ("member", Json::string(member)),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
        ExpressionNode::Path(path) => path_expression_json(path),
        ExpressionNode::Decimal {
            value,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("decimal")),
            ("value", Json::string(value)),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
        ExpressionNode::String {
            value,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("string")),
            ("value", Json::string(value)),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
        ExpressionNode::InstanceList {
            items,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("instance_list")),
            (
                "items",
                Json::Array(
                    items
                        .iter()
                        .map(|item| {
                            Json::Object(vec![
                                ("name", Json::string(&item.name)),
                                ("location", location_json(&item.location)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
        ExpressionNode::Negate {
            operand,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("negate")),
            ("operand", expression_json(operand)),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
        ExpressionNode::Arithmetic {
            operator,
            left,
            right,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("arithmetic")),
            ("operator", Json::string(operator)),
            ("left", expression_json(left)),
            ("right", expression_json(right)),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
        ExpressionNode::Call {
            function,
            arguments,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("call")),
            ("function", Json::string(function)),
            (
                "arguments",
                Json::Array(arguments.iter().map(expression_json).collect()),
            ),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
        ExpressionNode::Aggregate {
            function,
            row,
            row_type,
            source,
            filters,
            value,
            resolved_type,
            location,
        } => {
            let mut members = vec![
                ("kind", Json::string("aggregate")),
                ("function", Json::string(function)),
                ("row", Json::string(row)),
                ("row_type", type_ref_json(row_type)),
                ("source", path_expression_json(source)),
                (
                    "where",
                    Json::Array(filters.iter().map(expression_json).collect()),
                ),
            ];
            if let Some(value) = value {
                members.push(("value", expression_json(value)));
            }
            members.push(("resolved_type", type_ref_json(resolved_type)));
            members.push(("location", location_json(location)));
            Json::Object(members)
        }
        ExpressionNode::Binary {
            operator,
            left,
            right,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("binary")),
            ("operator", Json::string(operator)),
            ("left", expression_json(left)),
            ("right", expression_json(right)),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
        ExpressionNode::Not {
            operand,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("not")),
            ("operand", expression_json(operand)),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
        ExpressionNode::Or {
            left,
            right,
            resolved_type,
            location,
        } => Json::Object(vec![
            ("kind", Json::string("or")),
            ("left", expression_json(left)),
            ("right", expression_json(right)),
            ("resolved_type", type_ref_json(resolved_type)),
            ("location", location_json(location)),
        ]),
    }
}

fn path_expression_json(path: &PathExpressionNode) -> Json {
    let root = match &path.root {
        PathRootNode::ActionParameter { semantic_key } => Json::Object(vec![
            ("kind", Json::string("action_parameter")),
            ("semantic_key", Json::string(semantic_key)),
        ]),
        PathRootNode::EntitySelf { semantic_key } => Json::Object(vec![
            ("kind", Json::string("entity_self")),
            ("semantic_key", Json::string(semantic_key)),
        ]),
        PathRootNode::ScenarioInstance {
            name,
            instance_type,
        } => Json::Object(vec![
            ("kind", Json::string("scenario_instance")),
            ("name", Json::string(name)),
            ("type", type_ref_json(instance_type)),
        ]),
        PathRootNode::Row { name, row_type } => Json::Object(vec![
            ("kind", Json::string("row")),
            ("name", Json::string(name)),
            ("type", type_ref_json(row_type)),
        ]),
    };
    Json::Object(vec![
        ("kind", Json::string("path")),
        ("root", root),
        (
            "segments",
            Json::Array(
                path.segments
                    .iter()
                    .map(|segment| {
                        Json::Object(vec![
                            ("name", Json::string(&segment.name)),
                            ("resolved_type", type_ref_json(&segment.resolved_type)),
                            ("location", location_json(&segment.location)),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("resolved_type", type_ref_json(&path.resolved_type)),
        ("location", location_json(&path.location)),
    ])
}

fn assignment_json(assignment: &AssignmentNode) -> Json {
    Json::Object(vec![
        ("target", path_expression_json(&assignment.target)),
        ("operator", Json::string(assignment.operator)),
        ("value", expression_json(&assignment.value)),
        ("target_type", type_ref_json(&assignment.target_type)),
        ("location", location_json(&assignment.location)),
    ])
}

fn container_path_json(container_path: &[ContainerRef]) -> Json {
    Json::Array(
        container_path
            .iter()
            .map(|container| {
                Json::Object(vec![
                    ("container_kind", Json::string(&container.container_kind)),
                    ("name", Json::string(&container.name)),
                    ("location", location_json(&container.location)),
                ])
            })
            .collect(),
    )
}

fn parameters_json(parameters: &[ParameterNode], owner_member: &'static str) -> Json {
    Json::Array(
        parameters
            .iter()
            .map(|parameter| {
                Json::Object(vec![
                    ("kind", Json::string("parameter")),
                    ("node_id", Json::string(&parameter.node_id)),
                    ("semantic_key", Json::string(&parameter.semantic_key)),
                    ("name", Json::string(&parameter.name)),
                    ("location", location_json(&parameter.location)),
                    (owner_member, Json::string(&parameter.owner_semantic_key)),
                    ("type", type_ref_json(&parameter.parameter_type)),
                ])
            })
            .collect(),
    )
}

fn state_ref_json(state: &StateRefNode) -> Json {
    Json::Object(vec![
        (
            "member_semantic_key",
            Json::string(&state.member_semantic_key),
        ),
        ("location", location_json(&state.location)),
    ])
}

fn run_argument_json(argument: &RunArgumentNode) -> Json {
    Json::Object(vec![
        match &argument.binding {
            RunArgumentBinding::Instance(name) => ("name", Json::string(name)),
            RunArgumentBinding::Value(value) => ("value", expression_json(value)),
        },
        (
            "parameter_semantic_key",
            Json::string(&argument.parameter_semantic_key),
        ),
        ("type", type_ref_json(&argument.argument_type)),
        ("location", location_json(&argument.location)),
    ])
}

fn declaration_json(declaration: &DeclarationNode) -> Json {
    match declaration {
        DeclarationNode::Enum(node) => Json::Object(vec![
            ("kind", Json::string("enum")),
            ("node_id", Json::string(&node.node_id)),
            ("semantic_key", Json::string(&node.semantic_key)),
            ("name", Json::string(&node.name)),
            ("location", location_json(&node.location)),
            ("container_path", container_path_json(&node.container_path)),
            (
                "members",
                Json::Array(
                    node.members
                        .iter()
                        .map(|member| {
                            Json::Object(vec![
                                ("kind", Json::string("enum_member")),
                                ("node_id", Json::string(&member.node_id)),
                                ("semantic_key", Json::string(&member.semantic_key)),
                                ("name", Json::string(&member.name)),
                                ("location", location_json(&member.location)),
                                ("enum_semantic_key", Json::string(&member.enum_semantic_key)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]),
        DeclarationNode::Entity(node) => Json::Object(vec![
            ("kind", Json::string("entity")),
            ("node_id", Json::string(&node.node_id)),
            ("semantic_key", Json::string(&node.semantic_key)),
            ("name", Json::string(&node.name)),
            ("location", location_json(&node.location)),
            ("container_path", container_path_json(&node.container_path)),
            (
                "fields",
                Json::Array(
                    node.fields
                        .iter()
                        .map(|field| {
                            Json::Object(vec![
                                ("kind", Json::string("field")),
                                ("node_id", Json::string(&field.node_id)),
                                ("semantic_key", Json::string(&field.semantic_key)),
                                ("name", Json::string(&field.name)),
                                ("location", location_json(&field.location)),
                                ("type", type_ref_json(&field.field_type)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "invariants",
                Json::Array(node.invariants.iter().map(expression_json).collect()),
            ),
        ]),
        DeclarationNode::Action(node) => {
            let mut members = vec![
                ("kind", Json::string("action")),
                ("node_id", Json::string(&node.node_id)),
                ("semantic_key", Json::string(&node.semantic_key)),
                ("name", Json::string(&node.name)),
                ("location", location_json(&node.location)),
                ("container_path", container_path_json(&node.container_path)),
                (
                    "parameters",
                    parameters_json(&node.parameters, "action_semantic_key"),
                ),
                (
                    "clauses",
                    Json::Array(
                        node.clauses
                            .iter()
                            .map(|clause| {
                                Json::Object(vec![
                                    ("kind", Json::string("clause")),
                                    ("clause_kind", Json::string(clause.clause_kind)),
                                    ("state_phase", Json::string(clause.state_phase)),
                                    (
                                        "expressions",
                                        Json::Array(
                                            clause
                                                .expressions
                                                .iter()
                                                .map(|expression| match expression {
                                                    ClauseExpressionNode::Predicate(node) => {
                                                        Json::Object(vec![
                                                            ("kind", Json::string("predicate")),
                                                            ("expression", expression_json(node)),
                                                        ])
                                                    }
                                                    ClauseExpressionNode::Assignment(node) => {
                                                        Json::Object(vec![
                                                            ("kind", Json::string("assignment")),
                                                            ("assignment", assignment_json(node)),
                                                        ])
                                                    }
                                                })
                                                .collect(),
                                        ),
                                    ),
                                    ("location", location_json(&clause.location)),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ];
            if let Some(idempotency) = &node.idempotency {
                members.push((
                    "idempotency",
                    Json::Object(vec![
                        (
                            "keys",
                            Json::Array(
                                idempotency.keys.iter().map(path_expression_json).collect(),
                            ),
                        ),
                        ("location", location_json(&idempotency.location)),
                    ]),
                ));
            }
            Json::Object(members)
        }
        DeclarationNode::Lifecycle(node) => Json::Object(vec![
            ("kind", Json::string("lifecycle")),
            ("node_id", Json::string(&node.node_id)),
            ("semantic_key", Json::string(&node.semantic_key)),
            ("name", Json::string(&node.name)),
            ("location", location_json(&node.location)),
            ("container_path", container_path_json(&node.container_path)),
            (
                "entity_semantic_key",
                Json::string(&node.entity_semantic_key),
            ),
            ("field_semantic_key", Json::string(&node.field_semantic_key)),
            ("enum_semantic_key", Json::string(&node.enum_semantic_key)),
            (
                "initial_states",
                Json::Array(node.initial_states.iter().map(state_ref_json).collect()),
            ),
            (
                "final_states",
                Json::Array(node.final_states.iter().map(state_ref_json).collect()),
            ),
            (
                "transitions",
                Json::Array(
                    node.transitions
                        .iter()
                        .map(|(from, to)| {
                            Json::Object(vec![
                                ("from", state_ref_json(from)),
                                ("to", state_ref_json(to)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]),
        DeclarationNode::Dispatch(node) => Json::Object(vec![
            ("kind", Json::string("dispatch")),
            ("node_id", Json::string(&node.node_id)),
            ("semantic_key", Json::string(&node.semantic_key)),
            ("name", Json::string(&node.name)),
            ("location", location_json(&node.location)),
            ("container_path", container_path_json(&node.container_path)),
            (
                "parameters",
                parameters_json(&node.parameters, "dispatch_semantic_key"),
            ),
            (
                "handlers",
                Json::Array(
                    node.handlers
                        .iter()
                        .map(|handler| {
                            Json::Object(vec![
                                (
                                    "action_semantic_key",
                                    Json::string(&handler.action_semantic_key),
                                ),
                                ("location", location_json(&handler.location)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]),
        DeclarationNode::Scenario(node) => Json::Object(vec![
            ("kind", Json::string("scenario")),
            ("node_id", Json::string(&node.node_id)),
            ("semantic_key", Json::string(&node.semantic_key)),
            ("name", Json::string(&node.name)),
            ("location", location_json(&node.location)),
            ("container_path", container_path_json(&node.container_path)),
            (
                "items",
                Json::Array(
                    node.items
                        .iter()
                        .map(|item| match item {
                            ScenarioItemNode::Given {
                                assignment,
                                location,
                            } => Json::Object(vec![
                                ("kind", Json::string("given")),
                                ("assignment", assignment_json(assignment)),
                                ("location", location_json(location)),
                            ]),
                            ScenarioItemNode::Run {
                                target,
                                arguments,
                                location,
                            } => Json::Object(vec![
                                ("kind", Json::string("run")),
                                match target {
                                    RunTargetNode::Action { semantic_key } => {
                                        ("action_semantic_key", Json::string(semantic_key))
                                    }
                                    RunTargetNode::Dispatch { semantic_key } => {
                                        ("dispatch_semantic_key", Json::string(semantic_key))
                                    }
                                },
                                (
                                    "arguments",
                                    Json::Array(arguments.iter().map(run_argument_json).collect()),
                                ),
                                ("location", location_json(location)),
                            ]),
                            ScenarioItemNode::Expect {
                                expression,
                                location,
                            } => Json::Object(vec![
                                ("kind", Json::string("expect")),
                                ("expression", expression_json(expression)),
                                ("location", location_json(location)),
                            ]),
                        })
                        .collect(),
                ),
            ),
        ]),
    }
}

impl CheckedSemanticsDocument {
    pub fn to_canonical_json(&self) -> Result<String, ProtocolSerializationError> {
        self.validate().map_err(ProtocolSerializationError)?;
        let result = &self.result;
        let findings = Json::Array(
            result
                .findings
                .iter()
                .map(|finding| {
                    let mut members = vec![
                        ("finding_id", Json::string(&finding.finding_id)),
                        (
                            "severity",
                            Json::string(match finding.severity {
                                Severity::Error => "error",
                                Severity::Warning => "warning",
                            }),
                        ),
                        (
                            "category",
                            Json::string(match finding.category {
                                FindingCategory::Lexical => "lexical",
                                FindingCategory::Syntax => "syntax",
                                FindingCategory::Project => "project",
                                FindingCategory::Semantic => "semantic",
                                FindingCategory::Coverage => "coverage",
                            }),
                        ),
                        ("code", Json::string(&finding.code)),
                        ("message", Json::string(&finding.message)),
                        ("primary_location", location_json(&finding.primary_location)),
                    ];
                    if let Some(details) = &finding.details {
                        members.push(("details", Json::Object(details_members(details))));
                    }
                    Json::Object(members)
                })
                .collect(),
        );
        let coverage = Json::Object(vec![
            (
                "assessment",
                Json::string(match result.coverage.assessment {
                    CoverageAssessment::Complete => "complete",
                    CoverageAssessment::Unavailable => "unavailable",
                }),
            ),
            (
                "fully_modeled",
                match result.coverage.fully_modeled {
                    Some(value) => Json::Bool(value),
                    None => Json::Null,
                },
            ),
            (
                "unmodeled",
                Json::Array(
                    result
                        .coverage
                        .unmodeled
                        .iter()
                        .map(|item| {
                            let mut members = details_members(&item.details);
                            members.push(("location", location_json(&item.location)));
                            Json::Object(members)
                        })
                        .collect(),
                ),
            ),
        ]);
        let checked_model = match &result.checked_model {
            None => Json::Null,
            Some(model) => Json::Object(vec![
                ("language", Json::string(PROTOCOL_LANGUAGE)),
                ("language_version", Json::string(PROTOCOL_LANGUAGE_VERSION)),
                (
                    "system",
                    Json::Object(vec![
                        ("kind", Json::string("system")),
                        ("node_id", Json::string(&model.system.node_id)),
                        ("semantic_key", Json::string(&model.system.semantic_key)),
                        ("name", Json::string(&model.system.name)),
                        (
                            "shell_locations",
                            Json::Array(
                                model
                                    .system
                                    .shell_locations
                                    .iter()
                                    .map(location_json)
                                    .collect(),
                            ),
                        ),
                        (
                            "declarations",
                            Json::Array(
                                model
                                    .system
                                    .declarations
                                    .iter()
                                    .map(declaration_json)
                                    .collect(),
                            ),
                        ),
                    ]),
                ),
            ]),
        };
        let document = Json::Object(vec![
            ("protocol", Json::string(PROTOCOL_NAME)),
            ("version", Json::UInt(PROTOCOL_VERSION)),
            (
                "capabilities",
                Json::Array(
                    PROTOCOL_CAPABILITIES
                        .iter()
                        .map(|capability| Json::string(capability))
                        .collect(),
                ),
            ),
            (
                "producer",
                Json::Object(vec![
                    ("name", Json::string("morva")),
                    ("version", Json::string(&self.producer_version)),
                ]),
            ),
            (
                "subject",
                Json::Object(vec![
                    (
                        "kind",
                        Json::string(match self.subject.kind {
                            SubjectKind::File => "file",
                        }),
                    ),
                    ("name", Json::string(&self.subject.name)),
                    ("revision", digest_json(&self.subject.revision)),
                ]),
            ),
            (
                "sources",
                Json::Array(
                    self.sources
                        .iter()
                        .map(|source| {
                            Json::Object(vec![
                                ("source_id", Json::string(&source.source_id)),
                                ("name", Json::string(&source.name)),
                                ("content_encoding", Json::string("utf-8")),
                                ("content", Json::string(&source.content)),
                                ("revision", digest_json(&source.revision)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "result",
                Json::Object(vec![
                    (
                        "status",
                        Json::string(match result.status {
                            ResultStatus::Valid => "valid",
                            ResultStatus::Invalid => "invalid",
                        }),
                    ),
                    ("findings", findings),
                    ("coverage", coverage),
                    ("checked_model", checked_model),
                ]),
            ),
        ]);
        let mut out = String::new();
        document.write(&mut out, 0);
        out.push('\n');
        Ok(out)
    }
}
