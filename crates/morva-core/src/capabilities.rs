use crate::analysis::{Criticality, SupportLevel};
use crate::ast::{
    ArithmeticOperator, AssignmentOperator, BinaryOperator, BuiltinFunction, ClauseKind,
    SoftBehaviorKind,
};
use crate::parser::{COMPATIBILITY_CONTAINER_KINDS, SEMANTIC_DECLARATION_KINDS};
use crate::semantic::{BUILTIN_TYPE_ALIASES, BUILTIN_TYPE_NAMES};
use crate::simulate::SimulationPhase;

/// Bumped only on reviewed contract changes to the inventory shape or content.
pub const CAPABILITY_INVENTORY_VERSION: u32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityInventory {
    pub version: u32,
    pub declarations: Vec<&'static str>,
    pub clause_kinds: Vec<&'static str>,
    pub expression_forms: Vec<&'static str>,
    pub comparison_operators: Vec<&'static str>,
    pub assignment_operators: Vec<&'static str>,
    pub arithmetic_operators: Vec<&'static str>,
    /// Built-in functions; every division names its rounding mode.
    pub functions: Vec<&'static str>,
    pub literals: Vec<&'static str>,
    pub builtin_types: Vec<&'static str>,
    pub builtin_type_aliases: Vec<(&'static str, &'static str)>,
    pub simulation_value_types: Vec<&'static str>,
    pub simulation_phases: Vec<&'static str>,
    pub compatibility_containers: Vec<&'static str>,
    pub soft_behaviors: Vec<&'static str>,
    /// How far each construct is supported: parsed only, semantically checked,
    /// or executed by simulation, plus whether strict mode blocks it.
    pub construct_support: Vec<ConstructSupport>,
    pub unsupported: Vec<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConstructSupport {
    pub construct: &'static str,
    pub level: SupportLevel,
    pub criticality: Criticality,
}

fn construct_support() -> Vec<ConstructSupport> {
    let item = |construct, level, criticality| ConstructSupport {
        construct,
        level,
        criticality,
    };
    let mut items = vec![
        item(
            "requires clause",
            SupportLevel::Executable,
            Criticality::Critical,
        ),
        item(
            "effects clause",
            SupportLevel::Executable,
            Criticality::Critical,
        ),
        item(
            "ensures clause",
            SupportLevel::Executable,
            Criticality::Critical,
        ),
        item(
            "action invariant clause",
            SupportLevel::Executable,
            Criticality::Critical,
        ),
        item(
            "entity invariant",
            SupportLevel::Executable,
            Criticality::Critical,
        ),
        item(
            "scenario given, run, and expect",
            SupportLevel::Executable,
            Criticality::Critical,
        ),
        item(
            "multi-run scenario steps with per-step expects",
            SupportLevel::Executable,
            Criticality::Critical,
        ),
        item(
            "dispatch to the one enabled handler action",
            SupportLevel::Executable,
            Criticality::Critical,
        ),
        item(
            "Integer, Decimal, and Money<CUR> arithmetic",
            SupportLevel::Executable,
            Criticality::Critical,
        ),
        item(
            "String and ID fields",
            SupportLevel::Checked,
            Criticality::Advisory,
        ),
        item(
            "compatibility container (contents still checked)",
            SupportLevel::Parsed,
            Criticality::Advisory,
        ),
    ];
    for kind in SoftBehaviorKind::ALL {
        items.push(item(
            match kind {
                SoftBehaviorKind::Atomic => "soft behavior 'atomic'",
                SoftBehaviorKind::Idempotent => "soft behavior 'idempotent'",
                SoftBehaviorKind::Timeout => "soft behavior 'timeout'",
                SoftBehaviorKind::Retry => "soft behavior 'retry'",
                SoftBehaviorKind::ImplementationHint => "soft behavior 'implementation_hint'",
            },
            SupportLevel::Parsed,
            if kind.is_critical() {
                Criticality::Critical
            } else {
                Criticality::Advisory
            },
        ));
    }
    items
}

pub fn capabilities() -> CapabilityInventory {
    CapabilityInventory {
        version: CAPABILITY_INVENTORY_VERSION,
        declarations: SEMANTIC_DECLARATION_KINDS.to_vec(),
        clause_kinds: ClauseKind::ALL.map(ClauseKind::as_str).to_vec(),
        expression_forms: vec![
            "path reference",
            "Integer literal",
            "Boolean literal",
            "binary comparison",
            "Boolean negation",
            "grouped predicate",
            "Boolean disjunction (left-associative, short-circuit)",
            "arithmetic (+, -, * and unary -, checked for overflow)",
            "grouped arithmetic",
            "built-in function call",
        ],
        comparison_operators: BinaryOperator::ALL.map(BinaryOperator::as_str).to_vec(),
        assignment_operators: AssignmentOperator::ALL
            .map(AssignmentOperator::as_str)
            .to_vec(),
        arithmetic_operators: ArithmeticOperator::ALL
            .map(ArithmeticOperator::as_str)
            .to_vec(),
        functions: BuiltinFunction::ALL.map(BuiltinFunction::as_str).to_vec(),
        literals: vec!["Integer", "Decimal", "Boolean", "enum member"],
        builtin_types: BUILTIN_TYPE_NAMES
            .iter()
            .copied()
            .chain(["Money<CUR>"])
            .collect(),
        builtin_type_aliases: BUILTIN_TYPE_ALIASES.to_vec(),
        simulation_value_types: vec!["enum member", "Boolean", "Integer", "Decimal", "Money"],
        simulation_phases: SimulationPhase::ALL.map(SimulationPhase::as_str).to_vec(),
        compatibility_containers: COMPATIBILITY_CONTAINER_KINDS.to_vec(),
        soft_behaviors: SoftBehaviorKind::ALL.map(SoftBehaviorKind::as_str).to_vec(),
        construct_support: construct_support(),
        unsupported: vec![
            "logical 'and' operator (use multiple clauses)",
            "division operator '/' (use div_* or prorate_* with an explicit rounding mode)",
            "implicit numeric or currency conversion",
            "Decimal-valued division (div_* and prorate_* return Integer or Money)",
            "String literals",
            "collections and one-to-many relationships",
            "optional fields",
            "quantifiers",
            "date, time, and duration types",
            "checked-semantics protocol projection of dispatch and multi-run scenarios",
            "module scoping and qualified names",
            "state machine semantics for lifecycle",
            "machine-readable output formats",
        ],
    }
}
