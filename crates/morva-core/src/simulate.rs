use std::collections::{BTreeMap, HashMap};
use std::fmt;

use crate::ast::*;
use crate::numeric;
use crate::{CheckMode, Diagnostic};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Boolean(bool),
    Integer(i64),
    /// Exact decimal `mantissa / 10^scale`.
    Decimal {
        mantissa: i128,
        scale: u32,
    },
    /// Amount in the minor unit of `currency`.
    Money {
        currency: String,
        minor: i64,
    },
    Enum {
        type_name: String,
        member: String,
    },
    /// Calendar day as days since 1970-01-01 (DKS-1192).
    Date(i32),
    /// Text of a String or ID field (DKS-1310). Only `==` and `!=` apply.
    String(String),
    /// The entity instances of a `List<element>` field, in given order
    /// (DKS-1190). Row fields live in the state under `instance.field`.
    List {
        element: String,
        items: Vec<String>,
    },
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Boolean(value) => write!(f, "{value}"),
            Self::Integer(value) => write!(f, "{value}"),
            Self::Decimal { mantissa, scale } => crate::ast::format_scaled(*mantissa, *scale, f),
            Self::Money { currency, minor } => write!(f, "{minor} {currency}"),
            Self::Enum { member, .. } => f.write_str(member),
            Self::Date(days) => {
                let (year, month, day) = numeric::civil_from_days(*days);
                write!(f, "{year:04}-{month:02}-{day:02}")
            }
            Self::List { items, .. } => write!(f, "[{}]", items.join(", ")),
            Self::String(text) => write!(f, "{text:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimulationPhase {
    Givens,
    InitialInvariants,
    Requires,
    Effects,
    FinalInvariants,
    Ensures,
    Expects,
}

impl SimulationPhase {
    pub const ALL: [Self; 7] = [
        Self::Givens,
        Self::InitialInvariants,
        Self::Requires,
        Self::Effects,
        Self::FinalInvariants,
        Self::Ensures,
        Self::Expects,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Givens => "givens",
            Self::InitialInvariants => "initial invariants",
            Self::Requires => "requires",
            Self::Effects => "effects",
            Self::FinalInvariants => "final invariants",
            Self::Ensures => "ensures",
            Self::Expects => "expects",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseResult {
    pub phase: SimulationPhase,
    pub passed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateChange {
    pub path: String,
    pub before: Option<Value>,
    pub after: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimulationFailure {
    pub phase: SimulationPhase,
    pub message: String,
    pub span: Span,
    /// 1-based index of the run whose step failed; `None` when the givens
    /// failed before any step ran.
    pub step: Option<usize>,
}

/// One `run` of a scenario and the expects that follow it.
///
/// A step is a trial on a copy of the previous step's committed state. Only
/// an accepted step's post-state reaches the next step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepReport {
    /// 1-based position of the run in the scenario.
    pub index: usize,
    /// The run target as written: an action or a dispatch.
    pub run: String,
    /// The action that ran. For a dispatch this is the one enabled handler,
    /// or `None` when no single handler was enabled.
    pub action: Option<String>,
    /// Action phases from initial invariants through this step's expects.
    pub phases: Vec<PhaseResult>,
    pub changes: Vec<StateChange>,
    /// Committed state the step started from.
    pub initial: BTreeMap<String, Value>,
    /// Attempted state when the step stopped.
    pub state: BTreeMap<String, Value>,
    pub outcome: SimulationOutcome,
    pub failure: Option<SimulationFailure>,
    /// Set when the run target declares `idempotency key` (DKS-1198).
    pub idempotency: Option<IdempotencyResult>,
}

/// What an executable idempotency key did for one step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyResult {
    /// The key values, rendered in declaration order.
    pub key: Vec<String>,
    pub decision: IdempotencyDecision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdempotencyDecision {
    /// First committed use of the key: the step ran and its result is kept.
    First,
    /// Same key, same parameters as committed step `first_step`: nothing
    /// ran again and nothing changed.
    Replayed { first_step: usize },
    /// Same key, different parameters: the step was rejected.
    Conflict { first_step: usize },
    /// The step ran but was not committed, so the key stays unused.
    NotRecorded,
}

impl IdempotencyDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::First => "first",
            Self::Replayed { .. } => "replayed",
            Self::Conflict { .. } => "conflict",
            Self::NotRecorded => "not_recorded",
        }
    }

    pub fn first_step(self) -> Option<usize> {
        match self {
            Self::Replayed { first_step } | Self::Conflict { first_step } => Some(first_step),
            Self::First | Self::NotRecorded => None,
        }
    }
}

impl StepReport {
    /// The state the next step may read: the post-state of an accepted step
    /// or the unchanged pre-state of a rejected one.
    pub fn committed_state(&self) -> &BTreeMap<String, Value> {
        match self.outcome {
            SimulationOutcome::Committed | SimulationOutcome::ExpectationFailed => &self.state,
            SimulationOutcome::Rejected | SimulationOutcome::InvalidScenario => &self.initial,
        }
    }
}

/// What a simulation run means for the action's state transition.
///
/// A run is a trial: effects are applied to a scratch copy of the pre-state
/// and only an accepted transition is committed. A business failure (a
/// precondition, effect, invariant, or postcondition that does not hold)
/// rejects the whole transition atomically, so nothing that runs after it may
/// read the attempted values. A missed scenario `expect` is a test failure on
/// an already committed transition, not a business failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimulationOutcome {
    /// Every action phase and every expectation passed.
    Committed,
    /// The action committed, but a scenario `expect` did not hold.
    ExpectationFailed,
    /// The action was rejected; the committed state is the pre-state.
    Rejected,
    /// The scenario could not establish its pre-state; nothing is committed.
    InvalidScenario,
}

impl SimulationOutcome {
    pub const ALL: [Self; 4] = [
        Self::Committed,
        Self::ExpectationFailed,
        Self::Rejected,
        Self::InvalidScenario,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Committed => "committed",
            Self::ExpectationFailed => "expectation_failed",
            Self::Rejected => "rejected",
            Self::InvalidScenario => "invalid_scenario",
        }
    }

    fn of_failed_phase(phase: SimulationPhase) -> Self {
        match phase {
            SimulationPhase::Givens => Self::InvalidScenario,
            SimulationPhase::InitialInvariants
            | SimulationPhase::Requires
            | SimulationPhase::Effects
            | SimulationPhase::FinalInvariants
            | SimulationPhase::Ensures => Self::Rejected,
            SimulationPhase::Expects => Self::ExpectationFailed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimulationReport {
    pub scenario: String,
    /// The action of the last attempted step (the run target's name when a
    /// dispatch selected no handler or no step ran).
    pub action: String,
    /// The givens phase followed by the last attempted step's phases.
    pub phases: Vec<PhaseResult>,
    /// Effects that were attempted across all steps, in order. They are
    /// committed only when [`Self::committed_state`] reflects them.
    pub changes: Vec<StateChange>,
    /// Pre-state established by the scenario givens.
    pub initial: BTreeMap<String, Value>,
    /// Attempted state: the trial state when the run stopped. On a rejected
    /// run this is a diagnostic trace, not a state anything may build on.
    pub state: BTreeMap<String, Value>,
    pub outcome: SimulationOutcome,
    pub failure: Option<SimulationFailure>,
    /// Every attempted step in order. Simulation stops at the first step
    /// that is not committed; later runs do not appear.
    pub steps: Vec<StepReport>,
}

impl SimulationReport {
    pub fn succeeded(&self) -> bool {
        self.failure.is_none()
    }

    /// True when the action's transition was accepted, even if a scenario
    /// expectation then failed.
    pub fn action_committed(&self) -> bool {
        matches!(
            self.outcome,
            SimulationOutcome::Committed | SimulationOutcome::ExpectationFailed
        )
    }

    /// The only state a later step may read: the post-state of the last
    /// accepted transition, the unchanged pre-state of a rejected step, or
    /// `None` when the scenario never established a pre-state.
    pub fn committed_state(&self) -> Option<&BTreeMap<String, Value>> {
        match self.outcome {
            SimulationOutcome::Committed | SimulationOutcome::ExpectationFailed => {
                Some(&self.state)
            }
            SimulationOutcome::Rejected => Some(
                self.steps
                    .last()
                    .map_or(&self.initial, |step| &step.initial),
            ),
            SimulationOutcome::InvalidScenario => None,
        }
    }

    /// 1-based index of the first step that was not committed.
    pub fn failed_step(&self) -> Option<usize> {
        self.failure.as_ref().and_then(|failure| failure.step)
    }
}

struct Model<'a> {
    actions: HashMap<&'a str, Vec<&'a Action>>,
    dispatches: HashMap<&'a str, Vec<&'a Dispatch>>,
    scenarios: HashMap<&'a str, Vec<&'a Scenario>>,
    entities: HashMap<&'a str, Vec<&'a Entity>>,
    enums: HashMap<&'a str, Vec<&'a Enum>>,
    lifecycles: crate::semantic::LifecycleIndex<'a>,
}

struct Binding<'a> {
    parameter: &'a Parameter,
    argument: &'a Name,
    entity: &'a Entity,
}

#[derive(Default)]
struct EvaluationContext<'a> {
    aliases: HashMap<&'a str, &'a str>,
    /// Scalar run arguments by parameter name (DKS-1311).
    scalars: HashMap<&'a str, Value>,
    entity_argument: Option<&'a str>,
    entity: Option<&'a Entity>,
}

struct RuntimeError {
    message: String,
    span: Span,
}

pub fn simulate(document: &Document, scenario_name: &str) -> Result<SimulationReport, Diagnostic> {
    simulate_with_mode(document, scenario_name, CheckMode::Compatible)
}

/// Simulates `scenario_name`. In [`CheckMode::Strict`] a scenario whose action
/// declares a critical soft behavior is rejected with `MORVA4004` before any
/// phase runs, because a PASS would claim a guarantee simulation never
/// exercised.
pub fn simulate_with_mode(
    document: &Document,
    scenario_name: &str,
    mode: CheckMode,
) -> Result<SimulationReport, Diagnostic> {
    if let Some(diagnostic) = crate::check(document).into_iter().next() {
        return Err(diagnostic);
    }
    let qualified = crate::qualified(document);
    let document = qualified.as_ref();
    let model = build_model(document);
    // A scenario in a module may be selected by its short name while only one
    // module declares it.
    let candidates =
        crate::resolve::qualified_candidates(model.scenarios.keys().copied(), scenario_name);
    let selected = match (model.scenarios.get(scenario_name), candidates.as_slice()) {
        (Some(scenarios), _) => scenarios,
        (None, [only]) => &model.scenarios[only],
        (None, []) => {
            return Err(Diagnostic::new(
                "MORVA4001",
                format!("unknown scenario '{scenario_name}'"),
                document.span,
            ));
        }
        (None, many) => {
            return Err(Diagnostic::new(
                "MORVA4001",
                format!(
                    "scenario '{scenario_name}' is ambiguous; use one of {}",
                    many.join(", ")
                ),
                model.scenarios[many[1]][0].name.span,
            ));
        }
    };
    let scenarios = selected;
    if scenarios.len() != 1 {
        return Err(Diagnostic::new(
            "MORVA4001",
            format!("scenario '{scenario_name}' is ambiguous"),
            scenarios[1].name.span,
        ));
    }
    let scenario = scenarios[0];
    let runs = scenario
        .items
        .iter()
        .filter_map(|item| match item {
            ScenarioItem::Run(run) => Some(run),
            _ => None,
        })
        .collect::<Vec<_>>();
    if runs.is_empty() {
        return Err(Diagnostic::new(
            "MORVA4002",
            "scenario has no runnable action",
            scenario.name.span,
        ));
    }
    let mut targets = Vec::new();
    for run in &runs {
        targets.push(resolve_target(run, &model)?);
    }
    if mode == CheckMode::Strict {
        for target in &targets {
            for action in target.candidates() {
                if let Some(behavior) = action
                    .soft_behaviors
                    .iter()
                    .find(|behavior| behavior.kind.is_critical())
                {
                    return Err(Diagnostic::new(
                        "MORVA4004",
                        format!(
                            "strict mode: action '{}' declares critical soft behavior '{}' that simulation does not execute",
                            action.name.text,
                            behavior.kind.as_str()
                        ),
                        behavior.span,
                    ));
                }
            }
        }
    }
    // An opaque rule is never evaluated, so a PASS would be a false claim
    // whatever the mode (DKS-1309).
    for target in &targets {
        for action in target.candidates() {
            if let Some(rule) = action.opaque_rules.first() {
                return Err(Diagnostic::new(
                    "MORVA4005",
                    format!(
                        "action '{}' contains an opaque rule and cannot be simulated: {:?}",
                        action.name.text, rule.reason
                    ),
                    rule.span,
                ));
            }
        }
    }
    // Every run argument names one entity instance for the whole scenario.
    let mut scenario_bindings: Vec<Binding<'_>> = Vec::new();
    for (run, target) in runs.iter().zip(&targets) {
        let bindings = build_bindings(target.parameters(), run, &model).ok_or_else(|| {
            Diagnostic::new(
                "MORVA4003",
                "scenario action binding is not simulatable",
                run.span,
            )
        })?;
        for binding in bindings {
            if !scenario_bindings
                .iter()
                .any(|known| known.argument.text == binding.argument.text)
            {
                scenario_bindings.push(binding);
            }
        }
    }
    // Run arguments plus the row instances named by list givens.
    let mut instances: Vec<(&str, &Entity)> = scenario_bindings
        .iter()
        .map(|binding| (binding.argument.text.as_str(), binding.entity))
        .collect();
    let scenario_context = EvaluationContext::default();
    let mut report = SimulationReport {
        scenario: scenario.name.text.clone(),
        action: targets[0].display_action(),
        phases: Vec::new(),
        changes: Vec::new(),
        initial: BTreeMap::new(),
        state: BTreeMap::new(),
        outcome: SimulationOutcome::Committed,
        failure: None,
        steps: Vec::new(),
    };

    // List givens name row instances; bind them before any row field given.
    loop {
        let known = instances.len();
        for item in &scenario.items {
            let ScenarioItem::Given(assignment) = item else {
                continue;
            };
            let ExprKind::List(items) = &assignment.value.kind else {
                continue;
            };
            let Some(field) = scenario_field(&assignment.target, &instances) else {
                continue;
            };
            let Some(element) = crate::semantic::list_element_text(&field.type_name.text)
                .and_then(|name| model.entities.get(name))
                .filter(|entities| entities.len() == 1)
                .map(|entities| entities[0])
            else {
                continue;
            };
            for row in items {
                match instances.iter().find(|(name, _)| *name == row.text) {
                    Some((_, entity)) if !std::ptr::eq(*entity, element) => {
                        return Ok(fail(
                            report,
                            SimulationPhase::Givens,
                            format!(
                                "instance '{}' is already a '{}', not a '{}'",
                                row.text, entity.name.text, element.name.text
                            ),
                            row.span,
                        ));
                    }
                    Some(_) => {}
                    None => instances.push((row.text.as_str(), element)),
                }
            }
        }
        if instances.len() == known {
            break;
        }
    }
    for item in &scenario.items {
        if let ScenarioItem::Given(assignment) = item {
            if assignment.operator != AssignmentOperator::Set {
                return Ok(fail(
                    report,
                    SimulationPhase::Givens,
                    "given only supports '=' initialization",
                    assignment.span,
                ));
            }
            let Some(field) = scenario_field(&assignment.target, &instances) else {
                return Ok(fail(
                    report,
                    SimulationPhase::Givens,
                    "given target is not a bound entity field",
                    assignment.target.span,
                ));
            };
            let value = match evaluate_value(
                &assignment.value,
                Some(&field.type_name),
                &scenario_context,
                &report.state,
                &model,
            ) {
                Ok(value) => value,
                Err(error) => {
                    return Ok(fail(
                        report,
                        SimulationPhase::Givens,
                        error.message,
                        error.span,
                    ));
                }
            };
            let value = coerce(value, &field.type_name);
            let path = assignment.target.display();
            if report.state.contains_key(&path) {
                return Ok(fail(
                    report,
                    SimulationPhase::Givens,
                    format!("duplicate initialization of '{path}'"),
                    assignment.target.span,
                ));
            }
            report.state.insert(path, value);
        }
    }
    report.initial = report.state.clone();
    let givens = PhaseResult {
        phase: SimulationPhase::Givens,
        passed: true,
    };

    // Expects belong to the run that precedes them.
    let mut step_expects: Vec<Vec<&Expr>> = vec![Vec::new(); runs.len()];
    let mut current = None;
    for item in &scenario.items {
        match item {
            ScenarioItem::Run(_) => current = Some(current.map_or(0, |index| index + 1)),
            ScenarioItem::Expect(expression) => {
                if let Some(index) = current {
                    step_expects[index].push(expression);
                }
            }
            ScenarioItem::Given(_) => {}
        }
    }

    let mut committed = report.initial.clone();
    let mut keys = IdempotencyStore::new();
    for (position, ((run, target), expects)) in
        runs.iter().zip(&targets).zip(&step_expects).enumerate()
    {
        let step = idempotent_step(
            position + 1,
            run,
            target,
            expects,
            committed,
            &model,
            &mut keys,
        );
        report.changes.extend(step.changes.iter().cloned());
        report.state = step.state.clone();
        report.action = step
            .action
            .clone()
            .unwrap_or_else(|| run.action.text.clone());
        report.phases = std::iter::once(givens.clone())
            .chain(step.phases.iter().cloned())
            .collect();
        committed = step.committed_state().clone();
        let stop = step.outcome != SimulationOutcome::Committed;
        if stop {
            report.outcome = step.outcome;
            report.failure = step.failure.clone();
        }
        report.steps.push(step);
        if stop {
            break;
        }
    }
    Ok(report)
}

/// What a `run` names: one action, or a dispatch over handler actions.
enum Target<'a> {
    Action(&'a Action),
    Dispatch(&'a Dispatch, Vec<&'a Action>),
}

impl<'a> Target<'a> {
    fn parameters(&self) -> &'a [Parameter] {
        match self {
            Self::Action(action) => &action.parameters,
            Self::Dispatch(dispatch, _) => &dispatch.parameters,
        }
    }

    fn candidates(&self) -> Vec<&'a Action> {
        match self {
            Self::Action(action) => vec![action],
            Self::Dispatch(_, handlers) => handlers.clone(),
        }
    }

    fn display_action(&self) -> String {
        match self {
            Self::Action(action) => action.name.text.clone(),
            Self::Dispatch(dispatch, _) => dispatch.name.text.clone(),
        }
    }
}

fn resolve_target<'a>(run: &Run, model: &Model<'a>) -> Result<Target<'a>, Diagnostic> {
    let name = run.action.text.as_str();
    let unique = |count: usize| {
        if count == 1 {
            Ok(())
        } else {
            Err(Diagnostic::new(
                "MORVA4002",
                format!("action '{name}' is ambiguous"),
                run.action.span,
            ))
        }
    };
    if let Some(actions) = model.actions.get(name) {
        unique(actions.len() + model.dispatches.get(name).map_or(0, Vec::len))?;
        return Ok(Target::Action(actions[0]));
    }
    let Some(dispatches) = model.dispatches.get(name) else {
        return Err(Diagnostic::new(
            "MORVA4002",
            format!("unknown action '{name}'"),
            run.action.span,
        ));
    };
    unique(dispatches.len())?;
    let dispatch = dispatches[0];
    let mut handlers = Vec::new();
    for handler in &dispatch.handlers {
        match model.actions.get(handler.text.as_str()) {
            Some(actions) if actions.len() == 1 => handlers.push(actions[0]),
            _ => {
                return Err(Diagnostic::new(
                    "MORVA4002",
                    format!("handler '{}' is not a unique action", handler.text),
                    handler.span,
                ));
            }
        }
    }
    Ok(Target::Dispatch(dispatch, handlers))
}

fn action_context<'a>(
    bindings: &[Binding<'a>],
    scalars: HashMap<&'a str, Value>,
) -> EvaluationContext<'a> {
    EvaluationContext {
        scalars,
        aliases: bindings
            .iter()
            .map(|binding| {
                (
                    binding.parameter.name.text.as_str(),
                    binding.argument.text.as_str(),
                )
            })
            .collect(),
        entity_argument: None,
        entity: None,
    }
}

/// Picks the one dispatch handler whose `requires` and action `invariant`
/// clauses hold on the committed state. An evaluation error is reported, not
/// treated as a disabled handler.
fn select_handler<'a>(
    run: &'a Run,
    dispatch: &Dispatch,
    handlers: &[&'a Action],
    state: &BTreeMap<String, Value>,
    model: &Model<'a>,
) -> Result<&'a Action, RuntimeError> {
    let mut enabled = Vec::new();
    for handler in handlers {
        let bindings = build_bindings(&handler.parameters, run, model).ok_or(RuntimeError {
            message: format!("handler '{}' binding is not simulatable", handler.name.text),
            span: run.span,
        })?;
        let context = action_context(&bindings, HashMap::new());
        let mut holds = true;
        for expression in action_predicates(handler, &[ClauseKind::Requires, ClauseKind::Invariant])
        {
            match evaluate_value(expression, None, &context, state, model) {
                Ok(Value::Boolean(true)) => {}
                Ok(Value::Boolean(false)) => {
                    holds = false;
                    break;
                }
                Ok(_) => {
                    return Err(RuntimeError {
                        message: "predicate did not evaluate to Boolean".to_owned(),
                        span: expression.span,
                    });
                }
                Err(error) => {
                    return Err(RuntimeError {
                        message: format!("handler '{}': {}", handler.name.text, error.message),
                        span: error.span,
                    });
                }
            }
        }
        if holds {
            enabled.push(*handler);
        }
    }
    match enabled.as_slice() {
        [action] => Ok(action),
        [] => Err(RuntimeError {
            message: format!("no handler of dispatch '{}' is enabled", dispatch.name.text),
            span: run.span,
        }),
        many => Err(RuntimeError {
            message: format!(
                "dispatch '{}' is ambiguous: handlers {} are all enabled",
                dispatch.name.text,
                many.iter()
                    .map(|action| action.name.text.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            span: run.span,
        }),
    }
}

fn run_step<'a>(
    index: usize,
    run: &'a Run,
    target: &Target<'a>,
    expects: &[&Expr],
    pre_state: BTreeMap<String, Value>,
    model: &Model<'a>,
) -> StepReport {
    let mut step = empty_step(index, run, target, pre_state);
    let scenario_context = EvaluationContext::default();
    let entity_bindings = build_bindings(target.parameters(), run, model).expect("resolved");
    for binding in &entity_bindings {
        let context = EvaluationContext {
            aliases: HashMap::new(),
            scalars: HashMap::new(),
            entity_argument: Some(&binding.argument.text),
            entity: Some(binding.entity),
        };
        for invariant in &binding.entity.invariants {
            if let Err(error) = require_true(invariant, &context, &step.state, model) {
                return step_fail(step, SimulationPhase::InitialInvariants, error);
            }
        }
    }
    step_pass(&mut step, SimulationPhase::InitialInvariants);

    let action = match target {
        Target::Action(action) => *action,
        Target::Dispatch(dispatch, handlers) => {
            match select_handler(run, dispatch, handlers, &step.state, model) {
                Ok(action) => {
                    step.action = Some(action.name.text.clone());
                    action
                }
                Err(error) => return step_fail(step, SimulationPhase::Requires, error),
            }
        }
    };
    let bindings = build_bindings(&action.parameters, run, model).expect("resolved");
    let scalars = match scalar_arguments(&action.parameters, run, model) {
        Ok(scalars) => scalars,
        Err(error) => return step_fail(step, SimulationPhase::Requires, error),
    };
    let action_context = action_context(&bindings, scalars);

    for expression in action_predicates(action, &[ClauseKind::Requires, ClauseKind::Invariant]) {
        if let Err(error) = require_true(expression, &action_context, &step.state, model) {
            return step_fail(step, SimulationPhase::Requires, error);
        }
    }
    step_pass(&mut step, SimulationPhase::Requires);

    if let Err(error) = apply_effects(
        action,
        &bindings,
        &action_context,
        &mut step.state,
        &mut step.changes,
        model,
    ) {
        return step_fail(step, SimulationPhase::Effects, error);
    }
    step_pass(&mut step, SimulationPhase::Effects);

    if let Err(error) = check_transitions(action, &bindings, &step.initial, &step.state, model) {
        return step_fail(step, SimulationPhase::FinalInvariants, error);
    }

    for expression in action_predicates(action, &[ClauseKind::Invariant]) {
        if let Err(error) = require_true(expression, &action_context, &step.state, model) {
            return step_fail(step, SimulationPhase::FinalInvariants, error);
        }
    }
    for binding in &entity_bindings {
        let context = EvaluationContext {
            aliases: HashMap::new(),
            scalars: HashMap::new(),
            entity_argument: Some(&binding.argument.text),
            entity: Some(binding.entity),
        };
        for invariant in &binding.entity.invariants {
            if let Err(error) = require_true(invariant, &context, &step.state, model) {
                return step_fail(step, SimulationPhase::FinalInvariants, error);
            }
        }
    }
    step_pass(&mut step, SimulationPhase::FinalInvariants);

    for expression in action_predicates(action, &[ClauseKind::Ensures]) {
        if let Err(error) = require_true(expression, &action_context, &step.state, model) {
            return step_fail(step, SimulationPhase::Ensures, error);
        }
    }
    step_pass(&mut step, SimulationPhase::Ensures);

    for expression in expects {
        if let Err(error) = require_true(expression, &scenario_context, &step.state, model) {
            return step_fail(step, SimulationPhase::Expects, error);
        }
    }
    step_pass(&mut step, SimulationPhase::Expects);
    step
}

/// Applies the effects of `action` in source order to `state`, recording each
/// write. On an error the earlier writes stay in place as a trace.
fn apply_effects(
    action: &Action,
    bindings: &[Binding<'_>],
    context: &EvaluationContext<'_>,
    state: &mut BTreeMap<String, Value>,
    changes: &mut Vec<StateChange>,
    model: &Model<'_>,
) -> Result<(), RuntimeError> {
    for assignment in action_effects(action) {
        let Some((path, field)) = action_field(&assignment.target, bindings) else {
            return Err(RuntimeError {
                message: "effect target is not a directly bound entity field".to_owned(),
                span: assignment.target.span,
            });
        };
        let value = evaluate_value(
            &assignment.value,
            Some(&field.type_name),
            context,
            state,
            model,
        )?;
        let value = coerce(value, &field.type_name);
        if assignment.operator == AssignmentOperator::Set
            && let Err(error) =
                ensure_value_type(&value, &field.type_name, model, assignment.value.span)
        {
            return Err(error);
        }
        let before = state.get(&path).cloned();
        let after = match assignment.operator {
            AssignmentOperator::Set => value,
            AssignmentOperator::Add | AssignmentOperator::Subtract => {
                let Some(current) = before.as_ref().filter(|value| numeric::is_numeric(value))
                else {
                    return Err(RuntimeError {
                        message: format!("uninitialized or non-numeric compound target '{path}'"),
                        span: assignment.target.span,
                    });
                };
                let result = numeric::add(
                    current,
                    &value,
                    assignment.operator == AssignmentOperator::Subtract,
                )
                .map(|result| coerce(result, &field.type_name))
                .and_then(|result| {
                    ensure_value_type(&result, &field.type_name, model, assignment.span)
                        .map(|()| result)
                        .map_err(|error| error.message)
                });
                match result {
                    Ok(result) => result,
                    Err(message) => {
                        return Err(RuntimeError {
                            message,
                            span: assignment.span,
                        });
                    }
                }
            }
        };
        state.insert(path.clone(), after.clone());
        changes.push(StateChange {
            path,
            before,
            after,
        });
    }
    Ok(())
}

/// Compares every written lifecycle field before and after the whole action,
/// so intermediate effect values are not transitions of their own.
fn check_transitions(
    action: &Action,
    bindings: &[Binding<'_>],
    initial: &BTreeMap<String, Value>,
    state: &BTreeMap<String, Value>,
    model: &Model<'_>,
) -> Result<(), RuntimeError> {
    // The last write to a field decides its final value and the error span.
    let mut writes: Vec<(String, &Assignment, &Lifecycle)> = Vec::new();
    for assignment in action_effects(action) {
        let Some(binding) = bindings
            .iter()
            .find(|binding| binding.parameter.name.text == assignment.target.segments[0].text)
        else {
            continue;
        };
        let Some((path, field)) = action_field(&assignment.target, bindings) else {
            continue;
        };
        if let Some(lifecycle) = model
            .lifecycles
            .get(&(binding.entity.name.text.as_str(), field.name.text.as_str()))
        {
            writes.retain(|(known, _, _)| *known != path);
            writes.push((path, assignment, lifecycle));
        }
    }
    for (path, assignment, lifecycle) in writes {
        let Some(Value::Enum { member: after, .. }) = state.get(&path) else {
            continue;
        };
        let message = match initial.get(&path) {
            Some(Value::Enum { member: before, .. }) if !lifecycle.allows(before, after) => {
                format!(
                    "lifecycle '{}' does not allow '{path}' to change from {before} to {after}",
                    lifecycle.name.text
                )
            }
            None if !lifecycle.is_initial(after) => format!(
                "lifecycle '{}' does not allow '{path}' to start in {after}; it had no value before this step",
                lifecycle.name.text
            ),
            _ => continue,
        };
        return Err(RuntimeError {
            message,
            span: assignment.span,
        });
    }
    Ok(())
}

/// Committed key uses within one scenario: (run target, key) to the
/// parameter fingerprint and the 1-based step that first committed it.
type IdempotencyStore =
    BTreeMap<(String, Vec<String>), (Vec<(String, Option<Value>)>, usize, String)>;

/// The action whose `idempotency key` governs a run target. Every dispatch
/// handler declares the same key (MORVA3017), so the first one stands for all.
fn idempotency_of<'a>(target: &Target<'a>) -> Option<(&'a Action, &'a Idempotency)> {
    target
        .candidates()
        .into_iter()
        .find_map(|action| action.idempotency.as_ref().map(|idem| (action, idem)))
}

/// Runs one step under the run target's idempotency key, if it has one.
///
/// The key is read from the committed pre-state. A key already committed in
/// this scenario replays (same fingerprint: nothing runs, nothing changes) or
/// conflicts (different fingerprint: rejected). See [`fingerprint`]. Only
/// committed steps are remembered, and nothing expires. A rejected step ends
/// the scenario, so its key is reported as `not_recorded`.
fn idempotent_step<'a>(
    index: usize,
    run: &'a Run,
    target: &Target<'a>,
    expects: &[&Expr],
    pre_state: BTreeMap<String, Value>,
    model: &Model<'a>,
    store: &mut IdempotencyStore,
) -> StepReport {
    let Some((declaring, idempotency)) = idempotency_of(target) else {
        return run_step(index, run, target, expects, pre_state, model);
    };
    let bindings = build_bindings(&declaring.parameters, run, model).expect("resolved");
    let context = action_context(&bindings, HashMap::new());
    let mut key = Vec::new();
    for path in &idempotency.keys {
        match evaluate_value(
            &Expr {
                kind: ExprKind::Path(path.clone()),
                span: path.span,
            },
            None,
            &context,
            &pre_state,
            model,
        ) {
            Ok(value) => key.push(format!("{value}")),
            Err(error) => {
                let mut step = empty_step(index, run, target, pre_state);
                step.phases.push(PhaseResult {
                    phase: SimulationPhase::InitialInvariants,
                    passed: true,
                });
                return step_fail(step, SimulationPhase::Requires, error);
            }
        }
    }
    let owners = idempotency
        .keys
        .iter()
        .filter_map(|key| {
            declaring
                .parameters
                .iter()
                .position(|parameter| parameter.name.text == key.segments[0].text)
        })
        .collect::<Vec<_>>();
    let fingerprint = fingerprint(run, target, &owners, &pre_state, model);
    let slot = (run.action.text.clone(), key.clone());
    if let Some((first_print, first_step, first_action)) = store.get(&slot) {
        let first_step = *first_step;
        if *first_print == fingerprint {
            let mut step = empty_step(index, run, target, pre_state);
            step.action = Some(first_action.clone());
            step.idempotency = Some(IdempotencyResult {
                key,
                decision: IdempotencyDecision::Replayed { first_step },
            });
            let scenario_context = EvaluationContext::default();
            for expression in expects {
                if let Err(error) = require_true(expression, &scenario_context, &step.state, model)
                {
                    return step_fail(step, SimulationPhase::Expects, error);
                }
            }
            step_pass(&mut step, SimulationPhase::Expects);
            return step;
        }
        let difference = first_print
            .iter()
            .zip(&fingerprint)
            .find(|(left, right)| left != right)
            .map(|((field, before), (_, now))| {
                let show = |value: &Option<Value>| {
                    value
                        .as_ref()
                        .map_or("unset".to_owned(), ToString::to_string)
                };
                format!("; {field} was {} and is now {}", show(before), show(now))
            })
            .unwrap_or_default();
        let mut step = empty_step(index, run, target, pre_state);
        step.phases.push(PhaseResult {
            phase: SimulationPhase::InitialInvariants,
            passed: true,
        });
        step.idempotency = Some(IdempotencyResult {
            key: key.clone(),
            decision: IdempotencyDecision::Conflict { first_step },
        });
        return step_fail(
            step,
            SimulationPhase::Requires,
            RuntimeError {
                message: format!(
                    "idempotency conflict: key [{}] was committed at step {first_step} with different parameters{difference}",
                    key.join(", ")
                ),
                span: idempotency.span,
            },
        );
    }
    let mut step = run_step(index, run, target, expects, pre_state, model);
    let decision = if matches!(
        step.outcome,
        SimulationOutcome::Committed | SimulationOutcome::ExpectationFailed
    ) {
        store.insert(
            slot,
            (
                fingerprint,
                index,
                step.action
                    .clone()
                    .unwrap_or_else(|| run.action.text.clone()),
            ),
        );
        IdempotencyDecision::First
    } else {
        IdempotencyDecision::NotRecorded
    };
    step.idempotency = Some(IdempotencyResult { key, decision });
    step
}

/// The request a key belongs to: every field of the arguments that hold a
/// key path (`owners`, by parameter position), except fields the action
/// writes itself.
fn fingerprint(
    run: &Run,
    target: &Target<'_>,
    owners: &[usize],
    state: &BTreeMap<String, Value>,
    model: &Model<'_>,
) -> Vec<(String, Option<Value>)> {
    let parameters = target.parameters();
    let mut written = Vec::new();
    for action in target.candidates() {
        for assignment in action_effects(action) {
            let segments = &assignment.target.segments;
            if let Some(position) = action
                .parameters
                .iter()
                .position(|parameter| parameter.name.text == segments[0].text)
                && segments.len() == 2
            {
                written.push((position, segments[1].text.clone()));
            }
        }
    }
    let mut print = Vec::new();
    // Scalar run arguments are part of the request itself (DKS-1311).
    if let Ok(scalars) = scalar_arguments(parameters, run, model) {
        for parameter in parameters {
            if let Some(value) = scalars.get(parameter.name.text.as_str()) {
                print.push((parameter.name.text.clone(), Some(value.clone())));
            }
        }
    }
    for (position, (parameter, argument)) in parameters.iter().zip(&run.arguments).enumerate() {
        if !owners.contains(&position) {
            continue;
        }
        let Some(argument) = argument.instance() else {
            continue;
        };
        let Some(entity) = model
            .entities
            .get(parameter.type_name.text.as_str())
            .and_then(|entities| entities.first())
        else {
            continue;
        };
        for field in &entity.fields {
            if written.contains(&(position, field.name.text.clone())) {
                continue;
            }
            print.push((
                format!("{}.{}", parameter.name.text, field.name.text),
                state
                    .get(&format!("{}.{}", argument.text, field.name.text))
                    .cloned(),
            ));
        }
    }
    print
}

fn empty_step(
    index: usize,
    run: &Run,
    target: &Target<'_>,
    pre_state: BTreeMap<String, Value>,
) -> StepReport {
    StepReport {
        index,
        run: run.action.text.clone(),
        action: match target {
            Target::Action(action) => Some(action.name.text.clone()),
            Target::Dispatch(..) => None,
        },
        phases: Vec::new(),
        changes: Vec::new(),
        initial: pre_state.clone(),
        state: pre_state,
        outcome: SimulationOutcome::Committed,
        failure: None,
        idempotency: None,
    }
}

fn step_pass(step: &mut StepReport, phase: SimulationPhase) {
    step.phases.push(PhaseResult {
        phase,
        passed: true,
    });
}

fn step_fail(mut step: StepReport, phase: SimulationPhase, error: RuntimeError) -> StepReport {
    step.phases.push(PhaseResult {
        phase,
        passed: false,
    });
    step.outcome = SimulationOutcome::of_failed_phase(phase);
    step.failure = Some(SimulationFailure {
        phase,
        message: error.message,
        span: error.span,
        step: Some(step.index),
    });
    step
}

fn build_model(document: &Document) -> Model<'_> {
    let mut model = Model {
        actions: HashMap::new(),
        dispatches: HashMap::new(),
        scenarios: HashMap::new(),
        entities: HashMap::new(),
        enums: HashMap::new(),
        lifecycles: HashMap::new(),
    };
    collect_model(&document.declarations, &mut model);
    crate::semantic::collect_lifecycles(&document.declarations, &mut model.lifecycles);
    model
}

/// The rule a replayed run is expected to break.
pub(crate) enum ReplayGoal<'a> {
    /// An action `invariant` or `ensures`.
    Action(&'a Expr),
    Entity {
        parameter: String,
        invariant: &'a Expr,
    },
    /// The last write to a lifecycle field.
    Lifecycle(&'a Assignment),
}

/// Runs single actions on explicit states with the evaluator scenarios use,
/// to confirm the counterexamples of [`crate::prove`].
pub(crate) struct Replay<'a> {
    model: Model<'a>,
}

impl<'a> Replay<'a> {
    pub(crate) fn new(document: &'a Document) -> Self {
        Self {
            model: build_model(document),
        }
    }

    /// Runs `action` on `state`, whose keys are `parameter.field` and, for
    /// scalar parameters, `parameter`. Returns the writes when the run starts
    /// valid, passes `requires`, completes its effects, and then breaks
    /// `goal`. A rule that fails to evaluate does not count as broken.
    pub(crate) fn violation(
        &self,
        action: &'a Action,
        state: &BTreeMap<String, Value>,
        goal: &ReplayGoal<'a>,
    ) -> Option<Vec<StateChange>> {
        let model = &self.model;
        // Each entity parameter is its own instance, named after itself.
        let mut bindings = Vec::new();
        for parameter in &action.parameters {
            if let Some(entities) = model.entities.get(parameter.type_name.text.as_str()) {
                bindings.push(Binding {
                    parameter,
                    argument: &parameter.name,
                    entity: entities.first()?,
                });
            }
        }
        let mut after = state.clone();
        let mut scalars = HashMap::new();
        for parameter in &action.parameters {
            let name = parameter.name.text.as_str();
            if let Some(value) = after.remove(name) {
                scalars.insert(name, value);
            }
        }
        let initial = after.clone();
        let context = action_context(&bindings, scalars);
        let entity_context = |binding: &Binding<'a>| EvaluationContext {
            aliases: HashMap::new(),
            scalars: HashMap::new(),
            entity_argument: Some(binding.parameter.name.text.as_str()),
            entity: Some(binding.entity),
        };
        for binding in &bindings {
            for invariant in &binding.entity.invariants {
                require_true(invariant, &entity_context(binding), &after, model).ok()?;
            }
        }
        for expression in action_predicates(action, &[ClauseKind::Requires, ClauseKind::Invariant])
        {
            require_true(expression, &context, &after, model).ok()?;
        }
        let mut changes = Vec::new();
        apply_effects(action, &bindings, &context, &mut after, &mut changes, model).ok()?;
        let is_false = |expression: &Expr, context: &EvaluationContext<'_>| {
            matches!(
                evaluate_value(expression, None, context, &after, model),
                Ok(Value::Boolean(false))
            )
        };
        let broken = match goal {
            ReplayGoal::Action(expression) => is_false(expression, &context),
            ReplayGoal::Entity {
                parameter,
                invariant,
            } => {
                let binding = bindings
                    .iter()
                    .find(|binding| binding.parameter.name.text == *parameter)?;
                is_false(invariant, &entity_context(binding))
            }
            ReplayGoal::Lifecycle(assignment) => {
                check_transitions(action, &bindings, &initial, &after, model)
                    .is_err_and(|error| error.span == assignment.span)
            }
        };
        broken.then_some(changes)
    }

    /// The state after one run, if it commits.
    #[cfg(test)]
    pub(crate) fn committed(
        &self,
        state: &BTreeMap<String, Value>,
        run: &Run,
    ) -> Option<BTreeMap<String, Value>> {
        let action = *self.model.actions.get(run.action.text.as_str())?.first()?;
        let target = Target::Action(action);
        let step = run_step(1, run, &target, &[], state.clone(), &self.model);
        (step.outcome == SimulationOutcome::Committed).then_some(step.state)
    }

    /// Runs `runs` in order from `initial` exactly as a scenario would,
    /// idempotency keys included. Returns the writes of every step when all
    /// steps but the last commit and the last one breaks `goal`.
    pub(crate) fn trace(
        &self,
        initial: &BTreeMap<String, Value>,
        runs: &[Run],
        goal: &ReplayGoal<'a>,
    ) -> Option<Vec<Vec<StateChange>>> {
        let model = &self.model;
        let mut state = initial.clone();
        let mut keys = IdempotencyStore::new();
        let mut changes = Vec::new();
        for (position, run) in runs.iter().enumerate() {
            let action = *model.actions.get(run.action.text.as_str())?.first()?;
            let target = Target::Action(action);
            build_bindings(&action.parameters, run, model)?;
            let step = idempotent_step(position + 1, run, &target, &[], state, model, &mut keys);
            if position + 1 == runs.len() {
                let rejected = step.failure.as_ref().is_some_and(|failure| {
                    matches!(
                        failure.phase,
                        SimulationPhase::FinalInvariants | SimulationPhase::Ensures
                    )
                });
                // The step may break several rules; this one must be among them.
                let mut named: BTreeMap<String, Value> =
                    scalar_arguments(&action.parameters, run, model)
                        .ok()?
                        .into_iter()
                        .map(|(name, value)| (name.to_owned(), value))
                        .collect();
                for (parameter, argument) in action.parameters.iter().zip(&run.arguments) {
                    let Some(instance) = argument.instance() else {
                        continue;
                    };
                    let prefix = format!("{}.", instance.text);
                    for (path, value) in &step.initial {
                        if let Some(field) = path.strip_prefix(&prefix) {
                            named.insert(format!("{}.{field}", parameter.name.text), value.clone());
                        }
                    }
                }
                self.violation(action, &named, goal)?;
                changes.push(step.changes);
                return rejected.then_some(changes);
            }
            let replayed = matches!(
                step.idempotency,
                Some(IdempotencyResult {
                    decision: IdempotencyDecision::Replayed { .. },
                    ..
                })
            );
            if step.outcome != SimulationOutcome::Committed || replayed {
                return None;
            }
            changes.push(step.changes);
            state = step.state;
        }
        None
    }
}

/// The scenario argument that stands for a scalar `value`.
pub(crate) fn constant_argument(value: &Value) -> Option<RunArgument> {
    let expression = |kind| Expr {
        kind,
        span: crate::Span::default(),
    };
    let integer = |value: i64| {
        Some(expression(if value < 0 {
            ExprKind::Negate(Box::new(expression(ExprKind::Integer(
                value.checked_neg()?,
            ))))
        } else {
            ExprKind::Integer(value)
        }))
    };
    let name = |text: &str| Name {
        text: text.to_owned(),
        span: crate::Span::default(),
    };
    Some(RunArgument::Value(match value {
        Value::Enum { member, .. } => return Some(RunArgument::Instance(name(member))),
        Value::Integer(value) | Value::Money { minor: value, .. } => integer(*value)?,
        Value::Boolean(value) => expression(ExprKind::Boolean(*value)),
        Value::String(text) => expression(ExprKind::String(text.clone())),
        Value::Decimal { mantissa, scale } => {
            let literal = expression(ExprKind::Decimal(DecimalLiteral {
                mantissa: mantissa.checked_abs()?,
                scale: *scale,
            }));
            if *mantissa < 0 {
                expression(ExprKind::Negate(Box::new(literal)))
            } else {
                literal
            }
        }
        Value::Date(days) => {
            let (year, month, day) = numeric::civil_from_days(*days);
            expression(ExprKind::Call {
                function: name(BuiltinFunction::Date.as_str()),
                arguments: vec![integer(year)?, integer(month)?, integer(day)?],
            })
        }
        Value::List { .. } => return None,
    }))
}

fn collect_model<'a>(declarations: &'a [Declaration], model: &mut Model<'a>) {
    for declaration in declarations {
        match declaration {
            Declaration::Action(action) => model
                .actions
                .entry(&action.name.text)
                .or_default()
                .push(action),
            Declaration::Dispatch(dispatch) => model
                .dispatches
                .entry(&dispatch.name.text)
                .or_default()
                .push(dispatch),
            Declaration::Scenario(scenario) => model
                .scenarios
                .entry(&scenario.name.text)
                .or_default()
                .push(scenario),
            Declaration::Entity(entity) => model
                .entities
                .entry(&entity.name.text)
                .or_default()
                .push(entity),
            Declaration::Enum(enumeration) => model
                .enums
                .entry(&enumeration.name.text)
                .or_default()
                .push(enumeration),
            _ => {}
        }
        collect_model(declaration.declarations(), model);
    }
}

fn build_bindings<'a>(
    parameters: &'a [Parameter],
    run: &'a Run,
    model: &Model<'a>,
) -> Option<Vec<Binding<'a>>> {
    if parameters.len() != run.arguments.len() {
        return None;
    }
    let mut bindings = Vec::new();
    for (parameter, argument) in parameters.iter().zip(&run.arguments) {
        let Some(entities) = model.entities.get(parameter.type_name.text.as_str()) else {
            // A scalar parameter: its value comes from [`scalar_arguments`].
            continue;
        };
        if entities.len() != 1 {
            return None;
        }
        bindings.push(Binding {
            parameter,
            argument: argument.instance()?,
            entity: entities[0],
        });
    }
    Some(bindings)
}

/// Evaluates the constant run arguments of scalar parameters (DKS-1311).
fn scalar_arguments<'a>(
    parameters: &'a [Parameter],
    run: &'a Run,
    model: &Model<'a>,
) -> Result<HashMap<&'a str, Value>, RuntimeError> {
    let context = EvaluationContext::default();
    let state = BTreeMap::new();
    let mut scalars = HashMap::new();
    for (parameter, argument) in parameters.iter().zip(&run.arguments) {
        if model
            .entities
            .contains_key(parameter.type_name.text.as_str())
        {
            continue;
        }
        let value = match argument {
            RunArgument::Instance(name) => enum_member_value(name, &parameter.type_name, model)?,
            RunArgument::Value(expression) => {
                let value = evaluate_value(
                    expression,
                    Some(&parameter.type_name),
                    &context,
                    &state,
                    model,
                )?;
                coerce(value, &parameter.type_name)
            }
        };
        ensure_value_type(&value, &parameter.type_name, model, argument.span())?;
        scalars.insert(parameter.name.text.as_str(), value);
    }
    Ok(scalars)
}

fn scenario_field<'a>(path: &Path, instances: &[(&str, &'a Entity)]) -> Option<&'a Field> {
    if path.segments.len() != 2 {
        return None;
    }
    let (_, entity) = instances
        .iter()
        .find(|(name, _)| *name == path.segments[0].text)?;
    let field = entity
        .fields
        .iter()
        .find(|field| field.name.text == path.segments[1].text)?;
    Some(field)
}

fn action_field<'a>(path: &Path, bindings: &'a [Binding<'a>]) -> Option<(String, &'a Field)> {
    if path.segments.len() != 2 {
        return None;
    }
    let binding = bindings
        .iter()
        .find(|binding| binding.parameter.name.text == path.segments[0].text)?;
    let field = binding
        .entity
        .fields
        .iter()
        .find(|field| field.name.text == path.segments[1].text)?;
    Some((
        format!("{}.{}", binding.argument.text, field.name.text),
        field,
    ))
}

pub(crate) fn action_predicates<'a>(action: &'a Action, kinds: &[ClauseKind]) -> Vec<&'a Expr> {
    action
        .clauses
        .iter()
        .filter(|clause| kinds.contains(&clause.kind))
        .flat_map(|clause| &clause.expressions)
        .filter_map(|expression| match expression {
            ClauseExpression::Predicate(expression) => Some(expression),
            ClauseExpression::Assignment(_) => None,
        })
        .collect()
}

pub(crate) fn action_effects(action: &Action) -> Vec<&Assignment> {
    action
        .clauses
        .iter()
        .filter(|clause| clause.kind == ClauseKind::Effects)
        .flat_map(|clause| &clause.expressions)
        .filter_map(|expression| match expression {
            ClauseExpression::Assignment(assignment) => Some(assignment),
            ClauseExpression::Predicate(_) => None,
        })
        .collect()
}

fn require_true(
    expression: &Expr,
    context: &EvaluationContext<'_>,
    state: &BTreeMap<String, Value>,
    model: &Model<'_>,
) -> Result<(), RuntimeError> {
    match evaluate_value(expression, None, context, state, model)? {
        Value::Boolean(true) => Ok(()),
        Value::Boolean(false) => Err(RuntimeError {
            message: "predicate evaluated to false".to_owned(),
            span: expression.span,
        }),
        _ => Err(RuntimeError {
            message: "predicate did not evaluate to Boolean".to_owned(),
            span: expression.span,
        }),
    }
}

fn evaluate_value(
    expression: &Expr,
    expected: Option<&Name>,
    context: &EvaluationContext<'_>,
    state: &BTreeMap<String, Value>,
    model: &Model<'_>,
) -> Result<Value, RuntimeError> {
    match &expression.kind {
        ExprKind::Integer(value) => {
            if let Some(expected) = expected {
                if expected.text == "Decimal" {
                    return Ok(Value::Decimal {
                        mantissa: i128::from(*value),
                        scale: 0,
                    });
                }
                if let Some(currency) = crate::semantic::money_currency(&expected.text) {
                    return Ok(Value::Money {
                        currency: currency.as_str().to_owned(),
                        minor: *value,
                    });
                }
            }
            ensure_literal_type(expected, &["Int", "Integer"], expression.span)?;
            Ok(Value::Integer(*value))
        }
        ExprKind::String(text) => {
            ensure_literal_type(expected, &["String", "ID", "Id"], expression.span)?;
            Ok(Value::String(text.clone()))
        }
        ExprKind::Decimal(literal) => {
            ensure_literal_type(expected, &["Decimal"], expression.span)?;
            Ok(Value::Decimal {
                mantissa: literal.mantissa,
                scale: literal.scale,
            })
        }
        ExprKind::Negate(operand) => {
            let value = evaluate_value(operand, expected, context, state, model)?;
            numeric::negate(&value).map_err(|message| RuntimeError {
                message,
                span: expression.span,
            })
        }
        ExprKind::Arithmetic {
            left,
            operator,
            right,
        } => {
            let left = evaluate_value(left, None, context, state, model)?;
            let right = evaluate_value(right, None, context, state, model)?;
            match operator {
                ArithmeticOperator::Add => numeric::add(&left, &right, false),
                ArithmeticOperator::Subtract => numeric::add(&left, &right, true),
                ArithmeticOperator::Multiply => numeric::multiply(&left, &right),
            }
            .map_err(|message| RuntimeError {
                message,
                span: expression.span,
            })
        }
        ExprKind::Call {
            function,
            arguments,
        } => {
            let Some(builtin) = BuiltinFunction::from_name(&function.text) else {
                return Err(RuntimeError {
                    message: format!("unknown function '{}'", function.text),
                    span: function.span,
                });
            };
            let values = arguments
                .iter()
                .map(|argument| evaluate_value(argument, None, context, state, model))
                .collect::<Result<Vec<_>, _>>()?;
            if values.len() != builtin.arity() {
                return Err(RuntimeError {
                    message: format!(
                        "function '{}' expects {} arguments",
                        builtin.as_str(),
                        builtin.arity()
                    ),
                    span: expression.span,
                });
            }
            match builtin {
                BuiltinFunction::Date => match values.as_slice() {
                    [
                        Value::Integer(year),
                        Value::Integer(month),
                        Value::Integer(day),
                    ] => numeric::days_from_civil(*year, *month, *day)
                        .map(Value::Date)
                        .ok_or_else(|| {
                            format!("{year:04}-{month:02}-{day:02} is not a calendar date")
                        }),
                    _ => Err("date expects three Integer values".to_owned()),
                },
                BuiltinFunction::AddDays => match values.as_slice() {
                    [Value::Date(date), Value::Integer(days)] => i64::from(*date)
                        .checked_add(*days)
                        .ok_or_else(|| "date is outside years 1..=9999".to_owned())
                        .and_then(numeric::checked_date),
                    _ => Err("add_days expects a Date and an Integer".to_owned()),
                },
                BuiltinFunction::DaysBetween => match values.as_slice() {
                    [Value::Date(from), Value::Date(to)] => {
                        Ok(Value::Integer(i64::from(*to) - i64::from(*from)))
                    }
                    _ => Err("days_between expects two Date values".to_owned()),
                },
                BuiltinFunction::BusinessDate => match values.as_slice() {
                    [
                        Value::Integer(seconds),
                        Value::Integer(offset),
                        Value::Integer(cutoff),
                    ] => business_date(*seconds, *offset, *cutoff),
                    _ => Err("business_date expects three Integer values".to_owned()),
                },
                BuiltinFunction::Divide(mode) => {
                    numeric::divide_values(&values[0], &values[1], mode)
                }
                BuiltinFunction::Prorate(mode) => {
                    numeric::prorate_values(&values[0], &values[1], &values[2], mode)
                }
                BuiltinFunction::Min => numeric::minimum_or_maximum(&values[0], &values[1], false),
                BuiltinFunction::Max => numeric::minimum_or_maximum(&values[0], &values[1], true),
            }
            .map_err(|message| RuntimeError {
                message,
                span: expression.span,
            })
        }
        ExprKind::Boolean(value) => {
            ensure_literal_type(expected, &["Bool", "Boolean"], expression.span)?;
            Ok(Value::Boolean(*value))
        }
        ExprKind::List(items) => {
            let element = expected
                .and_then(|name| crate::semantic::list_element_text(&name.text))
                .ok_or_else(|| RuntimeError {
                    message: "a list of instances needs a List field".to_owned(),
                    span: expression.span,
                })?;
            let mut names: Vec<String> = Vec::new();
            for item in items {
                if names.contains(&item.text) {
                    return Err(RuntimeError {
                        message: format!(
                            "instance '{}' appears twice in one list; give a second row its own instance",
                            item.text
                        ),
                        span: item.span,
                    });
                }
                names.push(item.text.clone());
            }
            Ok(Value::List {
                element: element.to_owned(),
                items: names,
            })
        }
        ExprKind::Aggregate {
            function,
            binder,
            source,
            filters,
            value,
        } => evaluate_aggregate(
            *function,
            binder,
            source,
            filters,
            value.as_deref(),
            expression.span,
            context,
            state,
            model,
        ),
        ExprKind::Path(path) => evaluate_path(path, expected, context, state, model),
        ExprKind::Binary {
            left,
            operator,
            right,
        } => evaluate_binary(
            left,
            *operator,
            right,
            expression.span,
            context,
            state,
            model,
        ),
        ExprKind::Not(operand) => match evaluate_value(operand, None, context, state, model)? {
            Value::Boolean(value) => Ok(Value::Boolean(!value)),
            _ => Err(RuntimeError {
                message: "negation requires a Boolean value".to_owned(),
                span: operand.span,
            }),
        },
        ExprKind::Or { left, right } => match evaluate_value(left, None, context, state, model)? {
            Value::Boolean(true) => Ok(Value::Boolean(true)),
            Value::Boolean(false) => match evaluate_value(right, None, context, state, model)? {
                Value::Boolean(value) => Ok(Value::Boolean(value)),
                _ => Err(RuntimeError {
                    message: "disjunction requires Boolean values".to_owned(),
                    span: right.span,
                }),
            },
            _ => Err(RuntimeError {
                message: "disjunction requires Boolean values".to_owned(),
                span: left.span,
            }),
        },
    }
}

/// The business day of `seconds` (UTC epoch seconds). Business day D starts
/// at local D 00:00 plus `cutoff_minutes`: a cutoff of -120 starts it at
/// 22:00 the evening before, 240 at 04:00 on D. So the instant is shifted to
/// local time, back by the cutoff, and floored to a day.
fn business_date(seconds: i64, offset_minutes: i64, cutoff_minutes: i64) -> Result<Value, String> {
    if !(-18 * 60..=18 * 60).contains(&offset_minutes) {
        return Err("UTC offset must be within -18:00..=+18:00".to_owned());
    }
    if !(-12 * 60..12 * 60).contains(&cutoff_minutes) {
        return Err("day cutoff must be within -12:00..+12:00 of midnight".to_owned());
    }
    let shifted = seconds
        .checked_add((offset_minutes - cutoff_minutes) * 60)
        .ok_or_else(|| "instant is out of range".to_owned())?;
    numeric::checked_date(shifted.div_euclid(86_400))
}

/// Folds the rows of a list whose every filter holds.
///
/// Rows are visited in list order. `forall` stops at the first row that breaks
/// its predicate and `exists` at the first selected row, so an empty selection
/// is `true` for `forall` and `false` for `exists`.
#[allow(clippy::too_many_arguments)]
fn evaluate_aggregate(
    function: AggregateFunction,
    binder: &Name,
    source: &Path,
    filters: &[Expr],
    value: Option<&Expr>,
    span: Span,
    context: &EvaluationContext<'_>,
    state: &BTreeMap<String, Value>,
    model: &Model<'_>,
) -> Result<Value, RuntimeError> {
    let Value::List { element, items } = evaluate_path(source, None, context, state, model)? else {
        return Err(RuntimeError {
            message: format!("'{}' is not a list", source.display()),
            span: source.span,
        });
    };
    let mut total = match (function, value) {
        (AggregateFunction::Count, _) => Value::Integer(0),
        (AggregateFunction::ForAll, _) => Value::Boolean(true),
        (AggregateFunction::Exists, _) => Value::Boolean(false),
        (AggregateFunction::Sum, Some(value)) => {
            let ExprKind::Path(path) = &value.kind else {
                unreachable!("checker requires a row field");
            };
            let field = model
                .entities
                .get(element.as_str())
                .and_then(|entities| entities.first())
                .and_then(|entity| {
                    entity
                        .fields
                        .iter()
                        .find(|field| field.name.text == path.segments[1].text)
                })
                .ok_or_else(|| RuntimeError {
                    message: format!("unknown row field '{}'", path.display()),
                    span: value.span,
                })?;
            coerce(Value::Integer(0), &field.type_name)
        }
        (AggregateFunction::Sum, None) => unreachable!("parser requires a summed value"),
    };
    for item in &items {
        let mut row = EvaluationContext {
            aliases: context.aliases.clone(),
            scalars: context.scalars.clone(),
            entity_argument: context.entity_argument,
            entity: context.entity,
        };
        row.aliases.insert(binder.text.as_str(), item.as_str());
        let mut selected = true;
        for filter in filters {
            match evaluate_value(filter, None, &row, state, model)? {
                Value::Boolean(true) => {}
                Value::Boolean(false) => {
                    selected = false;
                    break;
                }
                _ => {
                    return Err(RuntimeError {
                        message: "where must evaluate to Boolean".to_owned(),
                        span: filter.span,
                    });
                }
            }
        }
        if !selected {
            continue;
        }
        if function == AggregateFunction::Exists {
            return Ok(Value::Boolean(true));
        }
        if let (AggregateFunction::ForAll, Some(predicate)) = (function, value) {
            match evaluate_value(predicate, None, &row, state, model)? {
                Value::Boolean(true) => continue,
                Value::Boolean(false) => return Ok(Value::Boolean(false)),
                _ => {
                    return Err(RuntimeError {
                        message: "forall predicate must evaluate to Boolean".to_owned(),
                        span: predicate.span,
                    });
                }
            }
        }
        let addend = match value {
            Some(value) => evaluate_value(value, None, &row, state, model)?,
            None => Value::Integer(1),
        };
        total = numeric::add(&total, &addend, false).map_err(|message| RuntimeError {
            message: format!("{} overflow: {message}", function.as_str()),
            span,
        })?;
    }
    Ok(total)
}

fn evaluate_binary(
    left: &Expr,
    operator: BinaryOperator,
    right: &Expr,
    span: Span,
    context: &EvaluationContext<'_>,
    state: &BTreeMap<String, Value>,
    model: &Model<'_>,
) -> Result<Value, RuntimeError> {
    let left_bare = bare_unbound(left, context);
    let right_bare = bare_unbound(right, context);
    let (left, right) = if let Some(name) = left_bare {
        let right = evaluate_value(right, None, context, state, model)?;
        let left = evaluate_enum_name(name, &right, model)?;
        (left, right)
    } else if let Some(name) = right_bare {
        let left = evaluate_value(left, None, context, state, model)?;
        let right = evaluate_enum_name(name, &left, model)?;
        (left, right)
    } else {
        (
            evaluate_value(left, None, context, state, model)?,
            evaluate_value(right, None, context, state, model)?,
        )
    };
    if let (Value::Date(left), Value::Date(right)) = (&left, &right) {
        let ordering = left.cmp(right);
        return Ok(Value::Boolean(match operator {
            BinaryOperator::Equal => ordering.is_eq(),
            BinaryOperator::NotEqual => ordering.is_ne(),
            BinaryOperator::Greater => ordering.is_gt(),
            BinaryOperator::GreaterEqual => ordering.is_ge(),
            BinaryOperator::Less => ordering.is_lt(),
            BinaryOperator::LessEqual => ordering.is_le(),
        }));
    }
    if numeric::is_numeric(&left) && numeric::is_numeric(&right) {
        let ordering =
            numeric::compare(&left, &right).map_err(|message| RuntimeError { message, span })?;
        return Ok(Value::Boolean(match operator {
            BinaryOperator::Equal => ordering.is_eq(),
            BinaryOperator::NotEqual => ordering.is_ne(),
            BinaryOperator::Greater => ordering.is_gt(),
            BinaryOperator::GreaterEqual => ordering.is_ge(),
            BinaryOperator::Less => ordering.is_lt(),
            BinaryOperator::LessEqual => ordering.is_le(),
        }));
    }
    let result = match operator {
        BinaryOperator::Equal | BinaryOperator::NotEqual => {
            if !same_value_type(&left, &right) {
                return Err(RuntimeError {
                    message: "equality comparison requires values of the same type".to_owned(),
                    span,
                });
            }
            if operator == BinaryOperator::Equal {
                left == right
            } else {
                left != right
            }
        }
        BinaryOperator::Greater
        | BinaryOperator::GreaterEqual
        | BinaryOperator::Less
        | BinaryOperator::LessEqual => {
            let (Value::Integer(left), Value::Integer(right)) = (left, right) else {
                return Err(RuntimeError {
                    message: "ordered comparison requires Integer values".to_owned(),
                    span,
                });
            };
            match operator {
                BinaryOperator::Greater => left > right,
                BinaryOperator::GreaterEqual => left >= right,
                BinaryOperator::Less => left < right,
                BinaryOperator::LessEqual => left <= right,
                BinaryOperator::Equal | BinaryOperator::NotEqual => unreachable!(),
            }
        }
    };
    Ok(Value::Boolean(result))
}

fn ensure_literal_type(
    expected: Option<&Name>,
    supported: &[&str],
    span: Span,
) -> Result<(), RuntimeError> {
    if let Some(expected) = expected
        && !supported.contains(&expected.text.as_str())
    {
        return Err(RuntimeError {
            message: format!("unsupported value type '{}'", expected.text),
            span,
        });
    }
    Ok(())
}

fn bare_unbound<'a>(expression: &'a Expr, context: &EvaluationContext<'_>) -> Option<&'a Name> {
    let ExprKind::Path(path) = &expression.kind else {
        return None;
    };
    let name = path.segments.first()?;
    let is_entity_field = context.entity.is_some_and(|entity| {
        entity
            .fields
            .iter()
            .any(|field| field.name.text == name.text)
    });
    (path.segments.len() == 1
        && !is_entity_field
        && !context.aliases.contains_key(name.text.as_str())
        && !context.scalars.contains_key(name.text.as_str()))
    .then_some(name)
}

fn evaluate_path(
    path: &Path,
    expected: Option<&Name>,
    context: &EvaluationContext<'_>,
    state: &BTreeMap<String, Value>,
    model: &Model<'_>,
) -> Result<Value, RuntimeError> {
    if path.segments.len() == 1
        && let Some(value) = context.scalars.get(path.segments[0].text.as_str())
    {
        return Ok(value.clone());
    }
    if let Some(key) = state_key(path, context) {
        return state.get(&key).cloned().ok_or_else(|| RuntimeError {
            message: format!("uninitialized read of '{key}'"),
            span: path.span,
        });
    }
    if path.segments.len() == 1
        && let Some(type_name) = expected
    {
        return enum_member_value(&path.segments[0], type_name, model);
    }
    Err(RuntimeError {
        message: format!("uninitialized read of '{}'", path.display()),
        span: path.span,
    })
}

fn state_key(path: &Path, context: &EvaluationContext<'_>) -> Option<String> {
    let root = path.segments.first()?;
    if let Some(argument) = context.aliases.get(root.text.as_str()) {
        return Some(
            std::iter::once(*argument)
                .chain(path.segments[1..].iter().map(|item| item.text.as_str()))
                .collect::<Vec<_>>()
                .join("."),
        );
    }
    if let Some(argument) = context.entity_argument
        && path.segments.len() == 1
    {
        return Some(format!("{argument}.{}", path.segments[0].text));
    }
    (path.segments.len() > 1).then(|| path.display())
}

fn same_value_type(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Boolean(_), Value::Boolean(_))
        | (Value::Integer(_), Value::Integer(_))
        | (Value::String(_), Value::String(_)) => true,
        (
            Value::Enum {
                type_name: left, ..
            },
            Value::Enum {
                type_name: right, ..
            },
        ) => left == right,
        _ => false,
    }
}

fn ensure_value_type(
    value: &Value,
    expected: &Name,
    model: &Model<'_>,
    span: Span,
) -> Result<(), RuntimeError> {
    let matches = match value {
        Value::Boolean(_) => matches!(expected.text.as_str(), "Bool" | "Boolean"),
        Value::Integer(_) => matches!(expected.text.as_str(), "Int" | "Integer"),
        Value::Decimal { .. } => expected.text == "Decimal",
        Value::Money { currency, .. } => crate::semantic::money_currency(&expected.text)
            .is_some_and(|expected| expected.as_str() == currency),
        Value::Enum { type_name, .. } => {
            type_name == &expected.text && model.enums.contains_key(expected.text.as_str())
        }
        Value::Date(_) => expected.text == "Date",
        Value::String(_) => matches!(expected.text.as_str(), "String" | "ID" | "Id"),
        Value::List { element, .. } => {
            crate::semantic::list_element_text(&expected.text) == Some(element.as_str())
        }
    };
    if matches {
        Ok(())
    } else {
        Err(RuntimeError {
            message: format!("value is not compatible with type '{}'", expected.text),
            span,
        })
    }
}

/// Gives an Integer the field's Decimal or Money type. The checker only lets
/// Integer constants reach such fields, so this never reinterprets a computed
/// Integer as an amount.
fn coerce(value: Value, type_name: &Name) -> Value {
    let Value::Integer(integer) = value else {
        return value;
    };
    if type_name.text == "Decimal" {
        return Value::Decimal {
            mantissa: i128::from(integer),
            scale: 0,
        };
    }
    match crate::semantic::money_currency(&type_name.text) {
        Some(currency) => Value::Money {
            currency: currency.as_str().to_owned(),
            minor: integer,
        },
        None => value,
    }
}

fn evaluate_enum_name(
    name: &Name,
    other: &Value,
    model: &Model<'_>,
) -> Result<Value, RuntimeError> {
    let Value::Enum { type_name, .. } = other else {
        return Err(RuntimeError {
            message: format!("uninitialized read of '{}'", name.text),
            span: name.span,
        });
    };
    enum_member_value(
        name,
        &Name {
            text: type_name.clone(),
            span: name.span,
        },
        model,
    )
}

fn enum_member_value(
    member: &Name,
    type_name: &Name,
    model: &Model<'_>,
) -> Result<Value, RuntimeError> {
    let Some(enumerations) = model.enums.get(type_name.text.as_str()) else {
        return Err(RuntimeError {
            message: format!("unsupported value type '{}'", type_name.text),
            span: member.span,
        });
    };
    if enumerations.len() != 1
        || !enumerations[0]
            .members
            .iter()
            .any(|item| item.text == member.text)
    {
        return Err(RuntimeError {
            message: format!(
                "unknown member '{}' for enum '{}'",
                member.text, type_name.text
            ),
            span: member.span,
        });
    }
    Ok(Value::Enum {
        type_name: type_name.text.clone(),
        member: member.text.clone(),
    })
}

fn fail(
    mut report: SimulationReport,
    phase: SimulationPhase,
    message: impl Into<String>,
    span: Span,
) -> SimulationReport {
    report.phases.push(PhaseResult {
        phase,
        passed: false,
    });
    report.outcome = SimulationOutcome::of_failed_phase(phase);
    report.failure = Some(SimulationFailure {
        phase,
        message: message.into(),
        span,
        step: None,
    });
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_equality_evaluator_rejects_different_value_types() {
        let left = Expr {
            kind: ExprKind::Integer(1),
            span: Span { start: 4, end: 5 },
        };
        let right = Expr {
            kind: ExprKind::Boolean(true),
            span: Span { start: 9, end: 13 },
        };
        let comparison_span = Span { start: 4, end: 13 };
        let context = EvaluationContext::default();
        let state = BTreeMap::new();
        let model = Model {
            actions: HashMap::new(),
            dispatches: HashMap::new(),
            scenarios: HashMap::new(),
            entities: HashMap::new(),
            enums: HashMap::new(),
            lifecycles: HashMap::new(),
        };

        let error = evaluate_binary(
            &left,
            BinaryOperator::Equal,
            &right,
            comparison_span,
            &context,
            &state,
            &model,
        )
        .expect_err("runtime equality guard must reject different value types");

        assert_eq!(
            error.message,
            "equality comparison requires values of the same type"
        );
        assert_eq!(error.span, comparison_span);
    }

    #[test]
    fn runtime_effect_guard_preserves_expected_field_type() {
        let model = Model {
            actions: HashMap::new(),
            dispatches: HashMap::new(),
            scenarios: HashMap::new(),
            entities: HashMap::new(),
            enums: HashMap::new(),
            lifecycles: HashMap::new(),
        };
        let integer = Name {
            text: "Integer".to_owned(),
            span: Span::default(),
        };
        let int_alias = Name {
            text: "Int".to_owned(),
            span: Span::default(),
        };
        assert!(ensure_value_type(&Value::Integer(1), &int_alias, &model, Span::default()).is_ok());
        let error = ensure_value_type(&Value::Boolean(true), &integer, &model, Span::default())
            .expect_err("runtime guard must reject a mismatched effect value");
        assert_eq!(error.message, "value is not compatible with type 'Integer'");
    }
}
