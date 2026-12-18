mod analysis;
mod ast;
mod capabilities;
mod diagnostic;
pub mod json;
mod lexer;
mod numeric;
mod parser;
mod project;
pub mod protocol;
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
pub use simulate::{
    IdempotencyDecision, IdempotencyResult, PhaseResult, SimulationFailure, SimulationOutcome,
    SimulationPhase, SimulationReport, StateChange, StepReport, Value, simulate,
    simulate_with_mode,
};

pub fn parse(source: &str) -> Result<Document, Vec<Diagnostic>> {
    parser::parse(source)
}

pub fn check(document: &Document) -> Vec<Diagnostic> {
    semantic::check(document)
}
