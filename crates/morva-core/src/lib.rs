mod analysis;
mod ast;
mod capabilities;
mod diagnostic;
mod encode;
pub mod json;
mod lexer;
mod linear;
mod numeric;
mod parser;
mod project;
pub mod protocol;
mod prove;
mod reach;
mod resolve;
mod semantic;
mod sha256;
mod simulate;

pub use analysis::{
    AnalysisFinding, AnalysisReport, CheckMode, Criticality, Notice, NoticeKind,
    STRICT_BLOCKING_REASON, SupportLevel, analyze,
};
pub use ast::*;
pub use capabilities::{
    CAPABILITY_INVENTORY_VERSION, CapabilityInventory, ConstructSupport, capabilities,
};
pub use diagnostic::Diagnostic;
pub use project::{
    LocalSourceSpan, Project, ProjectAnalysisReport, ProjectDiagnostic, ProjectFinding,
    ProjectNotice, ProjectSource, SourceId, SourceMap,
};
pub use prove::{
    ActionProof, Counterexample, Fact, Obligation, ObligationKind, ProofReport, ProofScope,
    TraceArgument, TraceStep, Verdict, prove,
};
pub use reach::prove_any_steps;
pub use simulate::{
    IdempotencyDecision, IdempotencyResult, PhaseResult, SimulationFailure, SimulationOutcome,
    SimulationPhase, SimulationReport, StateChange, StepReport, Value, simulate,
    simulate_with_mode,
};

pub fn parse(source: &str) -> Result<Document, Vec<Diagnostic>> {
    parser::parse(source)
}

/// The document as the checker and simulator see it: every declaration and
/// reference inside a `module` carries its qualified name.
pub fn qualified(document: &Document) -> std::borrow::Cow<'_, Document> {
    resolve::resolve(document).document
}

pub fn check(document: &Document) -> Vec<Diagnostic> {
    semantic::check(document)
}
