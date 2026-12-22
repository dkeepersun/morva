use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::Diagnostic;
use crate::ast::*;
use crate::encode::{Encoder, Scope};
use crate::linear::{Formula, Outcome, solve};
use crate::resolve::qualification_hint;

#[derive(Clone, Copy)]
enum TypeDeclaration<'a> {
    Entity(&'a Entity),
    Enum(&'a Enum),
}

impl TypeDeclaration<'_> {
    fn name(&self) -> &Name {
        match self {
            Self::Entity(item) => &item.name,
            Self::Enum(item) => &item.name,
        }
    }
}

/// Declared lifecycles by governed entity (qualified name) and field.
pub(crate) type LifecycleIndex<'a> = HashMap<(&'a str, &'a str), &'a Lifecycle>;

pub(crate) struct TypeIndex<'a> {
    declarations: HashMap<&'a str, Vec<TypeDeclaration<'a>>>,
    lifecycles: LifecycleIndex<'a>,
}

struct ExecutableIndex<'a> {
    actions: HashMap<&'a str, Vec<&'a Action>>,
    dispatches: HashMap<&'a str, Vec<&'a Dispatch>>,
    scenarios: HashMap<&'a str, Vec<&'a Scenario>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuiltinType {
    Boolean,
    Date,
    Decimal,
    Id,
    Integer,
    String,
}

impl BuiltinType {
    pub(crate) fn display(self) -> &'static str {
        match self {
            Self::Boolean => "Boolean",
            Self::Date => "Date",
            Self::Decimal => "Decimal",
            Self::Id => "ID",
            Self::Integer => "Integer",
            Self::String => "String",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolvedType<'a> {
    Builtin(BuiltinType),
    Entity(&'a Entity),
    Enum(&'a Enum),
    /// Integer amount in the currency's minor unit, e.g. `Money<PHP>`.
    Money(Currency),
    /// `List<Entity>`: rows read only through `sum`, `count`,
    /// `forall` and `exists` (DKS-1190, DKS-1639).
    List(&'a Entity),
}

/// An ISO 4217 style currency code: exactly three uppercase ASCII letters.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Currency([u8; 3]);

impl Currency {
    fn parse(code: &str) -> Option<Self> {
        let bytes: [u8; 3] = code.as_bytes().try_into().ok()?;
        bytes
            .iter()
            .all(u8::is_ascii_uppercase)
            .then_some(Self(bytes))
    }

    pub(crate) fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).expect("currency codes are ASCII")
    }
}

/// `Money<CUR>` type text to its currency code text, without validation.
fn money_currency_text(name: &str) -> Option<&str> {
    name.strip_prefix("Money<")?.strip_suffix('>')
}

/// `List<E>` type text to its element type text.
pub(crate) fn list_element_text(name: &str) -> Option<&str> {
    name.strip_prefix("List<")?.strip_suffix('>')
}

pub(crate) fn money_currency(name: &str) -> Option<Currency> {
    Currency::parse(money_currency_text(name)?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Numeric {
    Integer,
    Decimal,
    Money(Currency),
}

impl Numeric {
    fn of(resolved: ResolvedType<'_>) -> Option<Self> {
        match resolved {
            ResolvedType::Builtin(BuiltinType::Integer) => Some(Self::Integer),
            ResolvedType::Builtin(BuiltinType::Decimal) => Some(Self::Decimal),
            ResolvedType::Money(currency) => Some(Self::Money(currency)),
            _ => None,
        }
    }

    fn resolved<'a>(self) -> ResolvedType<'a> {
        match self {
            Self::Integer => ResolvedType::Builtin(BuiltinType::Integer),
            Self::Decimal => ResolvedType::Builtin(BuiltinType::Decimal),
            Self::Money(currency) => ResolvedType::Money(currency),
        }
    }
}

/// True for an expression built only from Integer literals, negation, and
/// `+ - *`. Such constants may stand for a Decimal or a Money amount (in minor
/// units) where the other side fixes that type; nothing else converts
/// implicitly.
pub(crate) fn is_string_literal(expression: &Expr) -> bool {
    matches!(expression.kind, ExprKind::String(_))
}

/// A string literal stands for an ID where the other side is an ID.
fn is_id_string_literal(expected: ResolvedType<'_>, expression: &Expr) -> bool {
    expected == ResolvedType::Builtin(BuiltinType::Id) && is_string_literal(expression)
}

pub(crate) fn is_integer_constant(expression: &Expr) -> bool {
    integer_constant_value(expression).is_some()
}

pub(crate) fn integer_constant_value(expression: &Expr) -> Option<i64> {
    match &expression.kind {
        ExprKind::Integer(value) => Some(*value),
        ExprKind::Negate(operand) => integer_constant_value(operand)?.checked_neg(),
        ExprKind::Arithmetic {
            left,
            operator,
            right,
        } => {
            let left = integer_constant_value(left)?;
            let right = integer_constant_value(right)?;
            match operator {
                ArithmeticOperator::Add => left.checked_add(right),
                ArithmeticOperator::Subtract => left.checked_sub(right),
                ArithmeticOperator::Multiply => left.checked_mul(right),
            }
        }
        _ => None,
    }
}

enum Operand<'a, 'b> {
    Typed(Option<ResolvedType<'a>>),
    Unbound(&'b Name),
}

pub(crate) fn check(document: &Document) -> Vec<Diagnostic> {
    let resolution = crate::resolve::resolve(document);
    let document = resolution.document.as_ref();
    let mut diagnostics = resolution.diagnostics;
    let top_level_systems = document
        .declarations
        .iter()
        .filter(|item| matches!(item, Declaration::System(_)))
        .count();
    if top_level_systems != 1 {
        diagnostics.push(Diagnostic::new(
            "MORVA2001",
            format!("expected exactly one top-level system declaration, found {top_level_systems}"),
            document.span,
        ));
    }

    find_nested_systems(&document.declarations, true, &mut diagnostics);
    let mut index = TypeIndex {
        declarations: HashMap::new(),
        lifecycles: HashMap::new(),
    };
    collect_types(&document.declarations, &mut index);
    collect_lifecycles(&document.declarations, &mut index.lifecycles);
    check_global_type_ambiguities(&index, &mut diagnostics);
    let mut executables = ExecutableIndex {
        actions: HashMap::new(),
        dispatches: HashMap::new(),
        scenarios: HashMap::new(),
    };
    collect_executables(&document.declarations, &mut executables);
    check_global_executable_ambiguities(&executables, &mut diagnostics);
    check_scope(
        &document.declarations,
        "document",
        &index,
        &executables,
        &mut diagnostics,
    );
    diagnostics
}

fn collect_executables<'a>(declarations: &'a [Declaration], index: &mut ExecutableIndex<'a>) {
    for declaration in declarations {
        match declaration {
            Declaration::Action(action) => index
                .actions
                .entry(&action.name.text)
                .or_default()
                .push(action),
            Declaration::Dispatch(dispatch) => index
                .dispatches
                .entry(&dispatch.name.text)
                .or_default()
                .push(dispatch),
            Declaration::Scenario(scenario) => index
                .scenarios
                .entry(&scenario.name.text)
                .or_default()
                .push(scenario),
            _ => {}
        }
        collect_executables(declaration.declarations(), index);
    }
}

fn check_global_executable_ambiguities(
    index: &ExecutableIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut duplicates = Vec::new();
    for (name, actions) in &index.actions {
        if actions.len() > 1 {
            duplicates.push((
                actions[1].name.span.start,
                Diagnostic::new(
                    "MORVA3001",
                    format!("action name '{name}' is globally ambiguous"),
                    actions[1].name.span,
                ),
            ));
        }
    }
    for (name, dispatches) in &index.dispatches {
        // A dispatch shares the run-target namespace with actions.
        let span = if dispatches.len() > 1 {
            Some(dispatches[1].name.span)
        } else if index.actions.contains_key(name) {
            Some(dispatches[0].name.span)
        } else {
            None
        };
        if let Some(span) = span {
            duplicates.push((
                span.start,
                Diagnostic::new(
                    "MORVA3001",
                    format!("run target name '{name}' is globally ambiguous"),
                    span,
                ),
            ));
        }
    }
    for (name, scenarios) in &index.scenarios {
        if scenarios.len() > 1 {
            duplicates.push((
                scenarios[1].name.span.start,
                Diagnostic::new(
                    "MORVA3002",
                    format!("scenario name '{name}' is globally ambiguous"),
                    scenarios[1].name.span,
                ),
            ));
        }
    }
    duplicates.sort_by_key(|(offset, _)| *offset);
    diagnostics.extend(duplicates.into_iter().map(|(_, diagnostic)| diagnostic));
}

fn check_global_type_ambiguities(index: &TypeIndex<'_>, diagnostics: &mut Vec<Diagnostic>) {
    let mut ambiguous = index
        .declarations
        .iter()
        .filter(|(name, candidates)| candidates.len() > 1 || resolve_builtin(name).is_some())
        .collect::<Vec<_>>();
    ambiguous.sort_by_key(|(_, candidates)| candidates[0].name().span.start);
    for (name, candidates) in ambiguous {
        let message = if resolve_builtin(name).is_some() {
            format!("type name '{name}' conflicts with a built-in type")
        } else {
            format!(
                "type name '{name}' is ambiguous across {} declarations",
                candidates.len()
            )
        };
        diagnostics.push(Diagnostic::new(
            "MORVA2008",
            message,
            candidates[candidates.len().min(2) - 1].name().span,
        ));
    }
}

fn find_nested_systems(
    declarations: &[Declaration],
    at_document: bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for declaration in declarations {
        if !at_document && let Declaration::System(system) = declaration {
            diagnostics.push(Diagnostic::new(
                "MORVA2002",
                "system declarations are only allowed at the top level",
                system.name.span,
            ));
        }
        find_nested_systems(declaration.declarations(), false, diagnostics);
    }
}

/// The first lifecycle of a field wins; the checker reports later ones.
pub(crate) fn collect_lifecycles<'a>(
    declarations: &'a [Declaration],
    index: &mut LifecycleIndex<'a>,
) {
    for declaration in declarations {
        if let Declaration::Lifecycle(lifecycle) = declaration {
            index
                .entry((&lifecycle.entity.text, &lifecycle.field.text))
                .or_insert(lifecycle);
        }
        collect_lifecycles(declaration.declarations(), index);
    }
}

pub(crate) fn collect_types<'a>(declarations: &'a [Declaration], index: &mut TypeIndex<'a>) {
    for declaration in declarations {
        match declaration {
            Declaration::Entity(entity) => index
                .declarations
                .entry(&entity.name.text)
                .or_default()
                .push(TypeDeclaration::Entity(entity)),
            Declaration::Enum(enumeration) => index
                .declarations
                .entry(&enumeration.name.text)
                .or_default()
                .push(TypeDeclaration::Enum(enumeration)),
            _ => {}
        }
        collect_types(declaration.declarations(), index);
    }
}

fn check_scope(
    declarations: &[Declaration],
    scope: &str,
    index: &TypeIndex<'_>,
    executables: &ExecutableIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut names = HashMap::new();
    for declaration in declarations {
        let name = declaration.name();
        if names.insert(name.text.as_str(), name.span).is_some() {
            diagnostics.push(Diagnostic::new(
                "MORVA2003",
                format!("duplicate declaration '{}' in {scope}", name.text),
                name.span,
            ));
        }
        match declaration {
            Declaration::Entity(entity) => check_entity(entity, index, diagnostics),
            Declaration::Enum(enumeration) => check_enum(enumeration, diagnostics),
            Declaration::Lifecycle(lifecycle) => check_lifecycle(lifecycle, index, diagnostics),
            Declaration::Action(action) => check_action(action, index, diagnostics),
            Declaration::Scenario(scenario) => {
                check_scenario(scenario, index, executables, diagnostics)
            }
            Declaration::Dispatch(dispatch) => {
                check_dispatch(dispatch, index, executables, diagnostics)
            }
            Declaration::System(_) | Declaration::Container(_) | Declaration::Module(_) => {}
        }
        check_scope(
            declaration.declarations(),
            &format!("{} '{}'", declaration.kind(), name.text),
            index,
            executables,
            diagnostics,
        );
    }
}

fn check_scenario(
    scenario: &Scenario,
    types: &TypeIndex<'_>,
    executables: &ExecutableIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let first_scenario_diagnostic = diagnostics.len();
    check_scenario_items(scenario, types, executables, diagnostics);
    diagnostics[first_scenario_diagnostic..].sort_by_key(|diagnostic| diagnostic.span.start);
}

fn run_target_hint(name: &str, executables: &ExecutableIndex<'_>) -> String {
    qualification_hint(
        executables
            .actions
            .keys()
            .chain(executables.dispatches.keys())
            .copied(),
        name,
    )
}

/// The parameters of a run target: an action, or a dispatch whose handlers
/// all share its parameter types.
fn run_target<'a>(
    run: &Run,
    executables: &ExecutableIndex<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<&'a [Parameter]> {
    let name = run.action.text.as_str();
    let actions = executables.actions.get(name);
    let dispatches = executables.dispatches.get(name);
    let parameters = match (actions, dispatches) {
        (Some(actions), None) if actions.len() == 1 => &actions[0].parameters,
        (None, Some(dispatches)) if dispatches.len() == 1 => &dispatches[0].parameters,
        (None, None) => {
            diagnostics.push(Diagnostic::new(
                "MORVA3006",
                format!(
                    "unknown action '{name}'{}",
                    run_target_hint(name, executables)
                ),
                run.action.span,
            ));
            return None;
        }
        _ => {
            diagnostics.push(Diagnostic::new(
                "MORVA3006",
                format!("action '{name}' is ambiguous"),
                run.action.span,
            ));
            return None;
        }
    };
    Some(parameters.as_slice())
}

/// Checks the scenario item order and every run.
///
/// Givens come before the first run. Each run starts a step whose expects
/// follow it until the next run. A run argument names the same entity
/// instance in every step, so it must bind the same entity type each time.
fn check_scenario_items(
    scenario: &Scenario,
    types: &TypeIndex<'_>,
    executables: &ExecutableIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut runs = Vec::new();
    let mut expect_count = 0;
    for item in &scenario.items {
        match item {
            ScenarioItem::Given(assignment) => {
                if !runs.is_empty() {
                    diagnostics.push(Diagnostic::new(
                        "MORVA3003",
                        "given items must appear before the first run",
                        assignment.span,
                    ));
                }
            }
            ScenarioItem::Run(run) => runs.push(run),
            ScenarioItem::Expect(expect) => {
                expect_count += 1;
                if runs.is_empty() {
                    diagnostics.push(Diagnostic::new(
                        "MORVA3005",
                        "expect items must appear after run",
                        expect.span,
                    ));
                }
            }
        }
    }
    if runs.is_empty() {
        diagnostics.push(Diagnostic::new(
            "MORVA3004",
            "scenario must contain at least one run",
            scenario.name.span,
        ));
    }
    if expect_count == 0 {
        diagnostics.push(Diagnostic::new(
            "MORVA3005",
            "scenario must contain at least one expect",
            scenario.name.span,
        ));
    }
    if runs.is_empty() {
        return;
    }
    let mut arguments: HashMap<&str, &Entity> = HashMap::new();
    let mut runtime_parameters = HashMap::new();
    let mut resolved = true;
    for run in runs {
        let Some(parameters) = run_target(run, executables, diagnostics) else {
            resolved = false;
            continue;
        };
        if run.arguments.len() != parameters.len() {
            diagnostics.push(Diagnostic::new(
                "MORVA3007",
                format!(
                    "action '{}' expects {} argument(s), found {}",
                    run.action.text,
                    parameters.len(),
                    run.arguments.len()
                ),
                run.span,
            ));
            resolved = false;
            continue;
        }
        let mut seen = HashSet::new();
        for (argument, parameter) in run.arguments.iter().zip(parameters) {
            let resolved_parameter = resolve_type(&parameter.type_name, types);
            let argument = match (argument, resolved_parameter) {
                (RunArgument::Instance(argument), Some(ResolvedType::Entity(_))) => argument,
                (RunArgument::Value(_), Some(ResolvedType::Entity(_))) => {
                    diagnostics.push(Diagnostic::new(
                        "MORVA3019",
                        format!(
                            "parameter '{}' has an entity type and takes an instance name",
                            parameter.name.text
                        ),
                        argument.span(),
                    ));
                    continue;
                }
                (_, Some(ResolvedType::List(_)) | None) => {
                    diagnostics.push(Diagnostic::new(
                        "MORVA3009",
                        format!(
                            "action parameter '{}' must have an entity or scalar type for simulation",
                            parameter.name.text
                        ),
                        run.span,
                    ));
                    continue;
                }
                (RunArgument::Instance(name), Some(ResolvedType::Enum(enumeration))) => {
                    check_enum_member(name, enumeration, diagnostics);
                    continue;
                }
                (RunArgument::Instance(name), Some(_)) => {
                    diagnostics.push(Diagnostic::new(
                        "MORVA3019",
                        format!(
                            "parameter '{}' has type {} and takes a constant value, not an instance name",
                            parameter.name.text, parameter.type_name.text
                        ),
                        name.span,
                    ));
                    continue;
                }
                (RunArgument::Value(value), Some(_)) => {
                    check_scenario_value(value, &parameter.type_name, types, diagnostics);
                    continue;
                }
            };
            if !seen.insert(argument.text.as_str()) {
                diagnostics.push(Diagnostic::new(
                    "MORVA3008",
                    format!("run argument '{}' must be unique", argument.text),
                    argument.span,
                ));
                continue;
            }
            match resolve_type(&parameter.type_name, types) {
                Some(ResolvedType::Entity(entity)) => match arguments.get(argument.text.as_str()) {
                    Some(previous) if !std::ptr::eq(*previous, entity) => {
                        diagnostics.push(Diagnostic::new(
                                "MORVA3016",
                                format!(
                                    "run argument '{}' is bound to entity '{}' in an earlier run, not '{}'",
                                    argument.text, previous.name.text, entity.name.text
                                ),
                                argument.span,
                            ));
                    }
                    Some(_) => {}
                    None => {
                        arguments.insert(argument.text.as_str(), entity);
                        runtime_parameters.insert(argument.text.as_str(), parameter);
                    }
                },
                _ => diagnostics.push(Diagnostic::new(
                    "MORVA3009",
                    format!(
                        "action parameter '{}' must have an entity type for simulation",
                        parameter.name.text
                    ),
                    run.span,
                )),
            }
        }
    }
    if !resolved {
        return;
    }
    bind_list_rows(scenario, &mut arguments, types, diagnostics);
    let empty_fields = HashMap::new();
    for item in &scenario.items {
        match item {
            ScenarioItem::Given(assignment) => {
                check_given(assignment, &arguments, types, diagnostics)
            }
            ScenarioItem::Expect(expect) => check_predicate(
                expect,
                &empty_fields,
                &runtime_parameters,
                types,
                diagnostics,
            ),
            ScenarioItem::Run(_) => {}
        }
    }
}

/// A dispatch takes entity parameters and lists distinct, known handler
/// actions whose parameter types match its own, position by position.
fn check_dispatch(
    dispatch: &Dispatch,
    types: &TypeIndex<'_>,
    executables: &ExecutableIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let first = diagnostics.len();
    let mut names = HashSet::new();
    for parameter in &dispatch.parameters {
        if !names.insert(parameter.name.text.as_str()) {
            diagnostics.push(Diagnostic::new(
                "MORVA2006",
                format!(
                    "duplicate parameter '{}' in dispatch '{}'",
                    parameter.name.text, dispatch.name.text
                ),
                parameter.name.span,
            ));
        }
        check_type_name(&parameter.type_name, types, diagnostics);
        if !matches!(
            resolve_type(&parameter.type_name, types),
            Some(ResolvedType::Entity(_)) | None
        ) {
            diagnostics.push(Diagnostic::new(
                "MORVA3009",
                format!(
                    "dispatch parameter '{}' must have an entity type",
                    parameter.name.text
                ),
                parameter.type_name.span,
            ));
        }
    }
    if dispatch.handlers.is_empty() {
        diagnostics.push(Diagnostic::new(
            "MORVA3015",
            format!(
                "dispatch '{}' must list at least one handler",
                dispatch.name.text
            ),
            dispatch.name.span,
        ));
    }
    let mut handlers = HashSet::new();
    for handler in &dispatch.handlers {
        if !handlers.insert(handler.text.as_str()) {
            diagnostics.push(Diagnostic::new(
                "MORVA3015",
                format!(
                    "duplicate handler '{}' in dispatch '{}'",
                    handler.text, dispatch.name.text
                ),
                handler.span,
            ));
            continue;
        }
        let Some(actions) = executables.actions.get(handler.text.as_str()) else {
            diagnostics.push(Diagnostic::new(
                "MORVA3013",
                format!(
                    "unknown handler action '{}'{}",
                    handler.text,
                    qualification_hint(executables.actions.keys().copied(), &handler.text)
                ),
                handler.span,
            ));
            continue;
        };
        if actions.len() != 1 {
            continue; // MORVA3001 already reports the ambiguity.
        }
        let action = actions[0];
        let keys = |action: &Action| {
            action.idempotency.as_ref().map(|idempotency| {
                idempotency
                    .keys
                    .iter()
                    .map(|key| {
                        // Compare by parameter position, not parameter name.
                        let position = action
                            .parameters
                            .iter()
                            .position(|parameter| parameter.name.text == key.segments[0].text);
                        (
                            position,
                            key.segments[1..]
                                .iter()
                                .map(|segment| segment.text.clone())
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect::<Vec<_>>()
            })
        };
        if let Some(first) = dispatch
            .handlers
            .first()
            .and_then(|name| executables.actions.get(name.text.as_str()))
            .filter(|actions| actions.len() == 1)
            && keys(first[0]) != keys(action)
        {
            diagnostics.push(Diagnostic::new(
                "MORVA3017",
                format!(
                    "handler '{}' must declare the same idempotency key as '{}', so a repeated event is recognized whatever the state",
                    handler.text, first[0].name.text
                ),
                handler.span,
            ));
        }
        let matches = action.parameters.len() == dispatch.parameters.len()
            && action
                .parameters
                .iter()
                .zip(&dispatch.parameters)
                .all(|(left, right)| left.type_name.text == right.type_name.text);
        if !matches {
            let signature = |parameters: &[Parameter]| {
                parameters
                    .iter()
                    .map(|parameter| parameter.type_name.text.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            diagnostics.push(Diagnostic::new(
                "MORVA3014",
                format!(
                    "handler '{}' takes ({}) but dispatch '{}' takes ({})",
                    handler.text,
                    signature(&action.parameters),
                    dispatch.name.text,
                    signature(&dispatch.parameters)
                ),
                handler.span,
            ));
        }
    }
    diagnostics[first..].sort_by_key(|diagnostic| diagnostic.span.start);
}

/// `given b.rows = [r1, r2]` names row instances of the list's element
/// entity. Their fields are then given like run-argument fields. An instance
/// keeps one entity type for the whole scenario and appears once per list.
pub(crate) fn bind_list_rows<'a>(
    scenario: &'a Scenario,
    arguments: &mut HashMap<&'a str, &'a Entity>,
    types: &'a TypeIndex<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut done = HashSet::new();
    loop {
        let known = arguments.len();
        for (position, item) in scenario.items.iter().enumerate() {
            let ScenarioItem::Given(assignment) = item else {
                continue;
            };
            let ExprKind::List(items) = &assignment.value.kind else {
                continue;
            };
            if done.contains(&position) || assignment.target.segments.len() != 2 {
                continue;
            }
            let Some(owner) = arguments.get(assignment.target.segments[0].text.as_str()) else {
                continue;
            };
            let Some(field) = owner
                .fields
                .iter()
                .find(|field| field.name.text == assignment.target.segments[1].text)
            else {
                continue;
            };
            let Some(ResolvedType::List(element)) = resolve_type(&field.type_name, types) else {
                continue;
            };
            done.insert(position);
            let mut seen = HashSet::new();
            for row in items {
                if !seen.insert(row.text.as_str()) {
                    diagnostics.push(Diagnostic::new(
                        "MORVA3018",
                        format!(
                            "instance '{}' appears twice in one list; give a second row its own instance",
                            row.text
                        ),
                        row.span,
                    ));
                    continue;
                }
                match arguments.get(row.text.as_str()) {
                    Some(previous) if !std::ptr::eq(*previous, element) => {
                        diagnostics.push(Diagnostic::new(
                            "MORVA3016",
                            format!(
                                "instance '{}' is a '{}', not a '{}'",
                                row.text, previous.name.text, element.name.text
                            ),
                            row.span,
                        ));
                    }
                    Some(_) => {}
                    None => {
                        arguments.insert(row.text.as_str(), element);
                    }
                }
            }
        }
        if arguments.len() == known {
            break;
        }
    }
}

fn check_given(
    assignment: &Assignment,
    arguments: &HashMap<&str, &Entity>,
    types: &TypeIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if assignment.operator != AssignmentOperator::Set {
        diagnostics.push(Diagnostic::new(
            "MORVA3010",
            "given only supports '=' initialization",
            assignment.span,
        ));
    }
    if assignment.target.segments.len() != 2 {
        diagnostics.push(Diagnostic::new(
            "MORVA3011",
            "given target must be a run argument field",
            assignment.target.span,
        ));
        return;
    }
    let root = &assignment.target.segments[0];
    let Some(entity) = arguments.get(root.text.as_str()) else {
        diagnostics.push(Diagnostic::new(
            "MORVA3011",
            format!("unknown run argument '{}'", root.text),
            root.span,
        ));
        return;
    };
    let field_name = &assignment.target.segments[1];
    let Some(field) = entity
        .fields
        .iter()
        .find(|field| field.name.text == field_name.text)
    else {
        diagnostics.push(Diagnostic::new(
            "MORVA3011",
            format!(
                "entity '{}' has no field named '{}'",
                entity.name.text, field_name.text
            ),
            field_name.span,
        ));
        return;
    };
    check_scenario_value(&assignment.value, &field.type_name, types, diagnostics);
}

fn check_scenario_value(
    value: &Expr,
    type_name: &Name,
    types: &TypeIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match resolve_type(type_name, types) {
        Some(ResolvedType::List(_)) => {
            if !matches!(value.kind, ExprKind::List(_)) {
                diagnostics.push(Diagnostic::new(
                    "MORVA3012",
                    "a List field is given as a list of instances, for example [r1, r2]",
                    value.span,
                ));
            }
        }
        Some(ResolvedType::Builtin(BuiltinType::Date)) => {
            let constant_date = matches!(
                &value.kind,
                ExprKind::Call { function, arguments }
                    if function.text == "date" && arguments.iter().all(is_integer_constant)
            );
            if !constant_date {
                diagnostics.push(Diagnostic::new(
                    "MORVA3012",
                    "a Date field is given as date(year, month, day) with Integer constants",
                    value.span,
                ));
            } else {
                let fields = HashMap::new();
                let parameters = HashMap::new();
                check_call_expression(value, &fields, &parameters, types, diagnostics);
            }
        }
        Some(ResolvedType::Enum(enumeration)) => {
            if let ExprKind::Path(path) = &value.kind
                && path.segments.len() == 1
            {
                check_enum_member(&path.segments[0], enumeration, diagnostics);
            } else {
                unsupported_scenario_value(value, diagnostics);
            }
        }
        Some(ResolvedType::Builtin(BuiltinType::Boolean)) => {
            if !matches!(value.kind, ExprKind::Boolean(_)) {
                unsupported_scenario_value(value, diagnostics);
            }
        }
        Some(ResolvedType::Builtin(BuiltinType::String | BuiltinType::Id)) => {
            if !is_string_literal(value) {
                unsupported_scenario_value(value, diagnostics);
            }
        }
        Some(ResolvedType::Builtin(BuiltinType::Integer) | ResolvedType::Money(_)) => {
            if !is_integer_constant(value) {
                unsupported_scenario_value(value, diagnostics);
            }
        }
        Some(ResolvedType::Builtin(BuiltinType::Decimal)) => {
            let decimal_literal = match &value.kind {
                ExprKind::Decimal(_) => true,
                ExprKind::Negate(operand) => matches!(operand.kind, ExprKind::Decimal(_)),
                _ => false,
            };
            if !decimal_literal && !is_integer_constant(value) {
                unsupported_scenario_value(value, diagnostics);
            }
        }
        _ => unsupported_scenario_value(value, diagnostics),
    }
}

fn unsupported_scenario_value(value: &Expr, diagnostics: &mut Vec<Diagnostic>) {
    diagnostics.push(Diagnostic::new(
        "MORVA3012",
        "scenario values are limited to enum members, Boolean, Integer and Money constants, Decimal and string literals",
        value.span,
    ));
}

fn check_enum(enumeration: &Enum, diagnostics: &mut Vec<Diagnostic>) {
    let mut members = HashMap::new();
    for member in &enumeration.members {
        if members.insert(member.text.as_str(), member.span).is_some() {
            diagnostics.push(Diagnostic::new(
                "MORVA2004",
                format!(
                    "duplicate member '{}' in enum '{}'",
                    member.text, enumeration.name.text
                ),
                member.span,
            ));
        }
    }
}

/// A lifecycle is a complete state machine over its enum: every member is
/// reachable from an initial state, and exactly the final states have no way
/// out. All findings are facts about the declared graph.
fn check_lifecycle(
    lifecycle: &Lifecycle,
    index: &TypeIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let first = diagnostics.len();
    let before = diagnostics.len();
    check_type_name(&lifecycle.entity, index, diagnostics);
    if diagnostics.len() != before {
        return;
    }
    let field = match resolve_type(&lifecycle.entity, index) {
        Some(ResolvedType::Entity(entity)) => entity
            .fields
            .iter()
            .find(|field| field.name.text == lifecycle.field.text),
        _ => None,
    };
    let Some(ResolvedType::Enum(enumeration)) =
        field.and_then(|field| resolve_type(&field.type_name, index))
    else {
        diagnostics.push(Diagnostic::new(
            "MORVA2038",
            format!(
                "lifecycle '{}' must govern an enum field of an entity, but '{}.{}' is not one",
                lifecycle.name.text, lifecycle.entity.text, lifecycle.field.text
            ),
            lifecycle.field.span,
        ));
        return;
    };
    let governing = index.lifecycles.get(&(
        lifecycle.entity.text.as_str(),
        lifecycle.field.text.as_str(),
    ));
    if let Some(other) = governing
        && other.span != lifecycle.span
    {
        diagnostics.push(Diagnostic::new(
            "MORVA2039",
            format!(
                "'{}.{}' already has lifecycle '{}'",
                lifecycle.entity.text, lifecycle.field.text, other.name.text
            ),
            lifecycle.name.span,
        ));
        return;
    }

    for state in lifecycle
        .initial_states
        .iter()
        .chain(&lifecycle.final_states)
        .chain(
            lifecycle
                .transitions
                .iter()
                .flat_map(|transition| [&transition.from, &transition.to]),
        )
    {
        // `A -> B, C` stores the same `A` twice; report it once.
        if !diagnostics[first..]
            .iter()
            .any(|diagnostic| diagnostic.span == state.span)
        {
            check_enum_member(state, enumeration, diagnostics);
        }
    }
    for (kind, states) in [
        ("initial", &lifecycle.initial_states),
        ("final", &lifecycle.final_states),
    ] {
        let mut seen = HashSet::new();
        for state in states {
            if !seen.insert(state.text.as_str()) {
                diagnostics.push(Diagnostic::new(
                    "MORVA2039",
                    format!("state '{}' is listed as {kind} twice", state.text),
                    state.span,
                ));
            }
        }
    }
    let mut seen = HashSet::new();
    for transition in &lifecycle.transitions {
        let (from, to) = (transition.from.text.as_str(), transition.to.text.as_str());
        if from == to {
            diagnostics.push(Diagnostic::new(
                "MORVA2039",
                format!(
                    "transition '{from} -> {to}' is redundant; keeping a state is always allowed"
                ),
                transition.to.span,
            ));
        } else if !seen.insert((from, to)) {
            diagnostics.push(Diagnostic::new(
                "MORVA2039",
                format!("transition '{from} -> {to}' is declared twice"),
                transition.to.span,
            ));
        }
    }
    if lifecycle.initial_states.is_empty() {
        diagnostics.push(Diagnostic::new(
            "MORVA2040",
            format!("lifecycle '{}' needs an initial state", lifecycle.name.text),
            lifecycle.name.span,
        ));
    }
    if diagnostics.len() != first {
        diagnostics[first..].sort_by_key(|diagnostic| diagnostic.span.start);
        return; // The graph is not trustworthy enough to analyze.
    }

    let mut reachable = lifecycle
        .initial_states
        .iter()
        .map(|state| state.text.as_str())
        .collect::<HashSet<_>>();
    loop {
        let known = reachable.len();
        for transition in &lifecycle.transitions {
            if reachable.contains(transition.from.text.as_str()) {
                reachable.insert(&transition.to.text);
            }
        }
        if reachable.len() == known {
            break;
        }
    }
    for member in &enumeration.members {
        let state = member.text.as_str();
        // Point at the lifecycle: the enum itself is fine.
        let mention = lifecycle
            .transitions
            .iter()
            .flat_map(|transition| [&transition.from, &transition.to])
            .chain(&lifecycle.final_states)
            .find(|name| name.text == state)
            .map_or(lifecycle.name.span, |name| name.span);
        if !reachable.contains(state) {
            diagnostics.push(Diagnostic::new(
                "MORVA2040",
                format!(
                    "state '{state}' cannot be reached from an initial state of lifecycle '{}'",
                    lifecycle.name.text
                ),
                mention,
            ));
            continue;
        }
        let leaves = lifecycle
            .transitions
            .iter()
            .find(|transition| transition.from.text == state);
        let is_final = lifecycle.final_states.iter().any(|item| item.text == state);
        match (is_final, leaves) {
            (true, Some(transition)) => diagnostics.push(Diagnostic::new(
                "MORVA2040",
                format!("final state '{state}' has an outgoing transition"),
                transition.from.span,
            )),
            (false, None) => diagnostics.push(Diagnostic::new(
                "MORVA2040",
                format!("state '{state}' has no outgoing transition and is not declared final"),
                mention,
            )),
            _ => {}
        }
    }
    diagnostics[first..].sort_by_key(|diagnostic| diagnostic.span.start);
}

fn check_entity(entity: &Entity, index: &TypeIndex<'_>, diagnostics: &mut Vec<Diagnostic>) {
    let mut fields = HashMap::new();
    for field in &entity.fields {
        if fields.insert(field.name.text.as_str(), field).is_some() {
            diagnostics.push(Diagnostic::new(
                "MORVA2005",
                format!(
                    "duplicate field '{}' in entity '{}'",
                    field.name.text, entity.name.text
                ),
                field.name.span,
            ));
        }
        check_type_name(&field.type_name, index, diagnostics);
    }
    let parameters = HashMap::new();
    let first_invariant_diagnostic = diagnostics.len();
    for invariant in &entity.invariants {
        check_predicate(invariant, &fields, &parameters, index, diagnostics);
    }
    if diagnostics.len() == first_invariant_diagnostic {
        let mut group = LinearGroup::new(index);
        let written = BTreeMap::new();
        let scope = Scope {
            parameters: &parameters,
            entity: Some((entity.name.text.as_str(), entity)),
            written: &written,
        };
        for invariant in &entity.invariants {
            if let Some(message) = group.conflict(invariant, &scope) {
                diagnostics.push(Diagnostic::new("MORVA2018", message, invariant.span));
            }
        }
    }
}

/// Predicates of one state that have to hold together (DKS-1642). Each new
/// predicate is refuted against the earlier ones by linear reasoning, which
/// covers ranges, sums and constant factors that exact facts cannot.
struct LinearGroup<'a> {
    encoder: Encoder<'a>,
    accepted: Vec<Formula>,
}

impl<'a> LinearGroup<'a> {
    fn new(index: &'a TypeIndex<'a>) -> Self {
        Self {
            encoder: Encoder::new(index),
            accepted: Vec::new(),
        }
    }

    fn refuted(&self, formulas: impl Iterator<Item = Formula>) -> bool {
        let formulas: Vec<_> = formulas
            .chain(self.encoder.definitions.iter().cloned())
            .collect();
        solve(&formulas, self.encoder.integer()) == Outcome::Unsat
    }

    /// The conflict message when `expression` cannot hold together with the
    /// accepted predicates. Otherwise it is accepted.
    fn conflict(&mut self, expression: &Expr, scope: &Scope<'_>) -> Option<String> {
        let formula = self.encoder.predicate(expression, true, scope);
        if !self.refuted(self.accepted.iter().chain([&formula]).cloned()) {
            self.accepted.push(formula);
            return None;
        }
        // Drop every earlier predicate the conflict does not need, so the
        // message only names paths that take part in it.
        let mut core = self.accepted.clone();
        let mut position = 0;
        while position < core.len() {
            let dropped = core.remove(position);
            if !self.refuted(core.iter().chain([&formula]).cloned()) {
                core.insert(position, dropped);
                position += 1;
            }
        }
        if core.is_empty() {
            return Some("predicate is always false".to_owned());
        }
        let mut variables = BTreeSet::new();
        for item in core.iter().chain([&formula]) {
            item.variables(&mut variables);
        }
        let paths = variables
            .iter()
            .filter_map(|variable| self.encoder.path_of(*variable))
            .map(|path| format!("'{path}'"))
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!(
            "predicate cannot hold together with the earlier constraints on {paths}"
        ))
    }
}

fn check_action(action: &Action, index: &TypeIndex<'_>, diagnostics: &mut Vec<Diagnostic>) {
    let first_action_diagnostic = diagnostics.len();
    let mut parameters = HashMap::new();
    for parameter in &action.parameters {
        if parameters
            .insert(parameter.name.text.as_str(), parameter)
            .is_some()
        {
            diagnostics.push(Diagnostic::new(
                "MORVA2006",
                format!(
                    "duplicate parameter '{}' in action '{}'",
                    parameter.name.text, action.name.text
                ),
                parameter.name.span,
            ));
        }
        check_type_name(&parameter.type_name, index, diagnostics);
    }
    let fields = HashMap::new();
    for clause in &action.clauses {
        for expression in &clause.expressions {
            match expression {
                ClauseExpression::Predicate(expression) => {
                    check_predicate(expression, &fields, &parameters, index, diagnostics)
                }
                ClauseExpression::Assignment(assignment) => {
                    let expected =
                        check_effect_target(&assignment.target, &parameters, index, diagnostics);
                    check_assignment_value(assignment, expected, &parameters, index, diagnostics);
                }
            }
        }
    }
    if let Some(idempotency) = &action.idempotency {
        for key in &idempotency.keys {
            let resolved = if key.segments.len() < 2
                || !parameters.contains_key(key.segments[0].text.as_str())
            {
                None
            } else {
                match resolve_path(key, &fields, &parameters, index, diagnostics) {
                    Operand::Typed(resolved) => resolved,
                    Operand::Unbound(_) => None,
                }
            };
            let scalar = resolved.is_some_and(|resolved| is_scalar_or_enum(resolved));
            if !scalar {
                diagnostics.push(Diagnostic::new(
                    "MORVA2035",
                    format!(
                        "idempotency key '{}' must be a scalar or enum field of an action parameter",
                        key.display()
                    ),
                    key.span,
                ));
            }
        }
    }
    if diagnostics.len() == first_action_diagnostic {
        check_obvious_action_contradictions(action, &parameters, index, diagnostics);
        diagnostics[first_action_diagnostic..].sort_by_key(|diagnostic| diagnostic.span.start);
    }
}

#[derive(Clone, PartialEq, Eq)]
enum LiteralFactValue {
    Boolean(bool),
    Integer(i64),
    String(String),
    Enum { declaration: usize, member: String },
}

enum LiteralFact {
    Equal(String, LiteralFactValue),
    NotEqual(String, LiteralFactValue),
}

#[derive(Default)]
struct PathConstraints {
    equal: Option<LiteralFactValue>,
    not_equal: Vec<LiteralFactValue>,
}

fn check_obvious_action_contradictions(
    action: &Action,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut emitted = HashSet::new();
    check_predicate_group(
        action,
        parameters,
        index,
        |kind| matches!(kind, ClauseKind::Requires | ClauseKind::Invariant),
        &mut emitted,
        diagnostics,
    );
    check_predicate_group(
        action,
        parameters,
        index,
        |kind| matches!(kind, ClauseKind::Invariant | ClauseKind::Ensures),
        &mut emitted,
        diagnostics,
    );
    check_final_effect_contradictions(action, parameters, index, diagnostics);
    check_lifecycle_effects(action, parameters, index, diagnostics);
}

/// Reports an effect whose final literal state no possible pre-state may move
/// to. The possible pre-states are the enum members that `requires` and action
/// `invariant` do not rule out for certain, so a finding means every run of
/// the action is rejected.
fn check_lifecycle_effects(
    action: &Action,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut last_writes: Vec<&Assignment> = Vec::new();
    for clause in &action.clauses {
        for expression in &clause.expressions {
            if let ClauseExpression::Assignment(assignment) = expression {
                last_writes.retain(|known| known.target.display() != assignment.target.display());
                last_writes.push(assignment);
            }
        }
    }
    for write in last_writes {
        let [root, field] = write.target.segments.as_slice() else {
            continue;
        };
        let Some(parameter) = parameters.get(root.text.as_str()) else {
            continue;
        };
        let Some(lifecycle) = index
            .lifecycles
            .get(&(parameter.type_name.text.as_str(), field.text.as_str()))
        else {
            continue;
        };
        let Some(ResolvedType::Enum(enumeration)) =
            resolve_path_without_diagnostics(&write.target, parameters, index)
        else {
            continue;
        };
        let Some(LiteralFactValue::Enum {
            declaration,
            member,
        }) = contextual_literal(&write.value, ResolvedType::Enum(enumeration), parameters)
        else {
            continue;
        };
        let possible = enumeration
            .members
            .iter()
            .filter(|state| {
                let facts = HashMap::from([(
                    write.target.display(),
                    PathConstraints {
                        equal: Some(LiteralFactValue::Enum {
                            declaration,
                            member: state.text.clone(),
                        }),
                        not_equal: Vec::new(),
                    },
                )]);
                !action
                    .clauses
                    .iter()
                    .filter(|clause| {
                        matches!(clause.kind, ClauseKind::Requires | ClauseKind::Invariant)
                    })
                    .flat_map(|clause| &clause.expressions)
                    .any(|expression| {
                        matches!(expression, ClauseExpression::Predicate(expression)
                            if evaluate_formula(expression, &facts, parameters, index, &mut Vec::new())
                                == Tri::False)
                    })
            })
            .map(|state| state.text.as_str())
            .collect::<Vec<_>>();
        if !possible.is_empty() && !possible.iter().any(|from| lifecycle.allows(from, &member)) {
            diagnostics.push(Diagnostic::new(
                "MORVA2041",
                format!(
                    "lifecycle '{}' has no transition to '{member}' from {}",
                    lifecycle.name.text,
                    possible.join(", ")
                ),
                write.span,
            ));
        }
    }
}

fn check_final_effect_contradictions(
    action: &Action,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut final_facts: HashMap<String, PathConstraints> = HashMap::new();
    for clause in &action.clauses {
        if clause.kind != ClauseKind::Effects {
            continue;
        }
        for expression in &clause.expressions {
            let ClauseExpression::Assignment(assignment) = expression else {
                continue;
            };
            let path = assignment.target.display();
            let value = if assignment.operator == AssignmentOperator::Set {
                resolve_path_without_diagnostics(&assignment.target, parameters, index).and_then(
                    |expected| contextual_literal(&assignment.value, expected, parameters),
                )
            } else {
                None
            };
            match value {
                Some(value) => {
                    final_facts.insert(
                        path,
                        PathConstraints {
                            equal: Some(value),
                            not_equal: Vec::new(),
                        },
                    );
                }
                None => {
                    final_facts.remove(&path);
                }
            }
        }
    }

    for clause in &action.clauses {
        if !matches!(clause.kind, ClauseKind::Invariant | ClauseKind::Ensures) {
            continue;
        }
        for expression in &clause.expressions {
            let ClauseExpression::Predicate(expression) = expression else {
                continue;
            };
            let mut used_paths = Vec::new();
            let value =
                evaluate_formula(expression, &final_facts, parameters, index, &mut used_paths);
            let Some(path) = used_paths.first() else {
                continue;
            };
            let already_reported = diagnostics.iter().any(|diagnostic| {
                diagnostic.code == "MORVA2018" && diagnostic.span == expression.span
            });
            if value == Tri::False && !already_reported {
                diagnostics.push(Diagnostic::new(
                    "MORVA2019",
                    format!("postcondition conflicts with final literal effect for '{path}'"),
                    expression.span,
                ));
            }
        }
    }
}

fn check_predicate_group(
    action: &Action,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
    include: impl Fn(ClauseKind) -> bool,
    emitted: &mut HashSet<(usize, usize)>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut constraints: HashMap<String, PathConstraints> = HashMap::new();
    let mut group = LinearGroup::new(index);
    let written = BTreeMap::new();
    let scope = Scope {
        parameters,
        entity: None,
        written: &written,
    };
    for clause in &action.clauses {
        if !include(clause.kind) {
            continue;
        }
        for expression in &clause.expressions {
            let ClauseExpression::Predicate(expression) = expression else {
                continue;
            };
            let mut used_paths = Vec::new();
            let value =
                evaluate_formula(expression, &constraints, parameters, index, &mut used_paths);
            if value == Tri::False && emitted.insert((expression.span.start, expression.span.end)) {
                let message = match used_paths.first() {
                    Some(path) => {
                        format!(
                            "predicate conflicts with an earlier literal constraint on '{path}'"
                        )
                    }
                    None => "predicate is always false".to_owned(),
                };
                diagnostics.push(Diagnostic::new("MORVA2018", message, expression.span));
            } else if value != Tri::False
                && let Some(message) = group.conflict(expression, &scope)
                && emitted.insert((expression.span.start, expression.span.end))
            {
                diagnostics.push(Diagnostic::new("MORVA2018", message, expression.span));
            }
            // Only unconditional top-level exact facts join the group's fact
            // set; facts inside '!' or a '||' branch never leak out.
            match literal_fact(expression, parameters, index) {
                Some(LiteralFact::Equal(path, value)) => {
                    let entry = constraints.entry(path).or_default();
                    if entry.equal.is_none() {
                        entry.equal = Some(value);
                    }
                }
                Some(LiteralFact::NotEqual(path, value)) => {
                    let entry = constraints.entry(path).or_default();
                    if !entry.not_equal.contains(&value) {
                        entry.not_equal.push(value);
                    }
                }
                None => {}
            }
        }
    }
}

/// Conservative three-valued evaluation of a predicate formula against known
/// exact per-path facts. `used_paths` records, in evaluation order, every path
/// whose fact determined a sub-result; an empty list on a False result means
/// the formula is constant-false on its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tri {
    True,
    False,
    Unknown,
}

fn evaluate_formula(
    expression: &Expr,
    facts: &HashMap<String, PathConstraints>,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
    used_paths: &mut Vec<String>,
) -> Tri {
    match &expression.kind {
        ExprKind::Boolean(true) => Tri::True,
        ExprKind::Boolean(false) => Tri::False,
        ExprKind::Integer(_)
        | ExprKind::Decimal(_)
        | ExprKind::String(_)
        | ExprKind::Path(_)
        | ExprKind::Negate(_)
        | ExprKind::Arithmetic { .. }
        | ExprKind::Call { .. }
        | ExprKind::Aggregate { .. }
        | ExprKind::List(_) => Tri::Unknown,
        ExprKind::Not(operand) => {
            match evaluate_formula(operand, facts, parameters, index, used_paths) {
                Tri::True => Tri::False,
                Tri::False => Tri::True,
                Tri::Unknown => Tri::Unknown,
            }
        }
        ExprKind::Or { left, right } => {
            let left = evaluate_formula(left, facts, parameters, index, used_paths);
            if left == Tri::True {
                return Tri::True;
            }
            let right = evaluate_formula(right, facts, parameters, index, used_paths);
            match (left, right) {
                (_, Tri::True) => Tri::True,
                (Tri::False, Tri::False) => Tri::False,
                _ => Tri::Unknown,
            }
        }
        ExprKind::Binary {
            left,
            operator,
            right,
        } => {
            if let (Some(left), Some(right)) = (plain_literal(left), plain_literal(right)) {
                return match evaluate_literal_comparison(left, *operator, right) {
                    Some(true) => Tri::True,
                    Some(false) => Tri::False,
                    None => Tri::Unknown,
                };
            }
            let fact = path_literal_fact(left, *operator, right, parameters, index)
                .or_else(|| path_literal_fact(right, *operator, left, parameters, index));
            let (path, value, expects_equal) = match fact {
                Some(LiteralFact::Equal(path, value)) => (path, value, true),
                Some(LiteralFact::NotEqual(path, value)) => (path, value, false),
                None => return Tri::Unknown,
            };
            let Some(entry) = facts.get(&path) else {
                return Tri::Unknown;
            };
            if let Some(known) = &entry.equal {
                used_paths.push(path.clone());
                let equal = known == &value;
                return if equal == expects_equal {
                    Tri::True
                } else {
                    Tri::False
                };
            }
            if entry.not_equal.contains(&value) {
                used_paths.push(path.clone());
                return if expects_equal { Tri::False } else { Tri::True };
            }
            Tri::Unknown
        }
    }
}

fn literal_fact(
    expression: &Expr,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
) -> Option<LiteralFact> {
    match &expression.kind {
        ExprKind::Boolean(_) => None,
        ExprKind::Binary {
            left,
            operator,
            right,
        } => {
            if plain_literal(left).is_some() && plain_literal(right).is_some() {
                return None;
            }
            if !matches!(operator, BinaryOperator::Equal | BinaryOperator::NotEqual) {
                return None;
            }
            path_literal_fact(left, *operator, right, parameters, index)
                .or_else(|| path_literal_fact(right, *operator, left, parameters, index))
        }
        ExprKind::Integer(_)
        | ExprKind::Decimal(_)
        | ExprKind::String(_)
        | ExprKind::Path(_)
        | ExprKind::Not(_)
        | ExprKind::Or { .. }
        | ExprKind::Negate(_)
        | ExprKind::Arithmetic { .. }
        | ExprKind::Call { .. }
        | ExprKind::Aggregate { .. }
        | ExprKind::List(_) => None,
    }
}

fn path_literal_fact(
    path_expression: &Expr,
    operator: BinaryOperator,
    literal_expression: &Expr,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
) -> Option<LiteralFact> {
    let ExprKind::Path(path) = &path_expression.kind else {
        return None;
    };
    let resolved = resolve_path_without_diagnostics(path, parameters, index)?;
    let value = contextual_literal(literal_expression, resolved, parameters)?;
    let path = path.display();
    Some(match operator {
        BinaryOperator::Equal => LiteralFact::Equal(path, value),
        BinaryOperator::NotEqual => LiteralFact::NotEqual(path, value),
        _ => return None,
    })
}

fn resolve_path_without_diagnostics<'a>(
    path: &Path,
    parameters: &HashMap<&str, &Parameter>,
    index: &'a TypeIndex<'a>,
) -> Option<ResolvedType<'a>> {
    let fields = HashMap::new();
    let mut ignored = Vec::new();
    match resolve_path(path, &fields, parameters, index, &mut ignored) {
        Operand::Typed(resolved) if ignored.is_empty() => resolved,
        Operand::Typed(_) | Operand::Unbound(_) => None,
    }
}

fn contextual_literal(
    expression: &Expr,
    expected: ResolvedType<'_>,
    parameters: &HashMap<&str, &Parameter>,
) -> Option<LiteralFactValue> {
    match (&expression.kind, expected) {
        (ExprKind::Boolean(value), ResolvedType::Builtin(BuiltinType::Boolean)) => {
            Some(LiteralFactValue::Boolean(*value))
        }
        (
            ExprKind::Integer(value),
            ResolvedType::Builtin(BuiltinType::Integer | BuiltinType::Decimal),
        ) => Some(LiteralFactValue::Integer(*value)),
        (ExprKind::String(value), ResolvedType::Builtin(BuiltinType::String | BuiltinType::Id)) => {
            Some(LiteralFactValue::String(value.clone()))
        }
        (ExprKind::Path(path), ResolvedType::Enum(enumeration))
            if path.segments.len() == 1
                && !parameters.contains_key(path.segments[0].text.as_str())
                && enumeration
                    .members
                    .iter()
                    .any(|member| member.text == path.segments[0].text) =>
        {
            Some(LiteralFactValue::Enum {
                declaration: enumeration.name.span.start,
                member: path.segments[0].text.clone(),
            })
        }
        _ => None,
    }
}

fn plain_literal(expression: &Expr) -> Option<LiteralFactValue> {
    match &expression.kind {
        ExprKind::Boolean(value) => Some(LiteralFactValue::Boolean(*value)),
        ExprKind::Integer(value) => Some(LiteralFactValue::Integer(*value)),
        ExprKind::String(value) => Some(LiteralFactValue::String(value.clone())),
        ExprKind::Decimal(_)
        | ExprKind::Path(_)
        | ExprKind::Binary { .. }
        | ExprKind::Not(_)
        | ExprKind::Or { .. }
        | ExprKind::Negate(_)
        | ExprKind::Arithmetic { .. }
        | ExprKind::Call { .. }
        | ExprKind::Aggregate { .. }
        | ExprKind::List(_) => None,
    }
}

fn evaluate_literal_comparison(
    left: LiteralFactValue,
    operator: BinaryOperator,
    right: LiteralFactValue,
) -> Option<bool> {
    match (left, right) {
        (LiteralFactValue::Boolean(left), LiteralFactValue::Boolean(right)) => match operator {
            BinaryOperator::Equal => Some(left == right),
            BinaryOperator::NotEqual => Some(left != right),
            _ => None,
        },
        (LiteralFactValue::String(left), LiteralFactValue::String(right)) => match operator {
            BinaryOperator::Equal => Some(left == right),
            BinaryOperator::NotEqual => Some(left != right),
            _ => None,
        },
        (LiteralFactValue::Integer(left), LiteralFactValue::Integer(right)) => {
            Some(match operator {
                BinaryOperator::Equal => left == right,
                BinaryOperator::NotEqual => left != right,
                BinaryOperator::Greater => left > right,
                BinaryOperator::GreaterEqual => left >= right,
                BinaryOperator::Less => left < right,
                BinaryOperator::LessEqual => left <= right,
            })
        }
        _ => None,
    }
}

fn check_type_name(name: &Name, index: &TypeIndex<'_>, diagnostics: &mut Vec<Diagnostic>) {
    if resolve_builtin(&name.text).is_some() {
        return;
    }
    if let Some(element) = list_element_text(&name.text) {
        let element_name = Name {
            text: element.to_owned(),
            span: name.span,
        };
        let before = diagnostics.len();
        check_type_name(&element_name, index, diagnostics);
        if diagnostics.len() == before
            && !matches!(
                resolve_type(&element_name, index),
                Some(ResolvedType::Entity(_))
            )
        {
            diagnostics.push(Diagnostic::new(
                "MORVA2031",
                format!("List element type '{element}' must be an entity"),
                name.span,
            ));
        }
        return;
    }
    if let Some(code) = money_currency_text(&name.text) {
        if Currency::parse(code).is_none() {
            diagnostics.push(Diagnostic::new(
                "MORVA2025",
                format!("Money currency '{code}' must be three uppercase ASCII letters"),
                name.span,
            ));
        }
        return;
    }
    if name.text == "Money" && !index.declarations.contains_key("Money") {
        diagnostics.push(Diagnostic::new(
            "MORVA2025",
            "Money requires a currency, for example Money<PHP>",
            name.span,
        ));
        return;
    }
    match index.declarations.get(name.text.as_str()) {
        None => diagnostics.push(Diagnostic::new(
            "MORVA2007",
            format!(
                "unknown type '{}'{}",
                name.text,
                qualification_hint(index.declarations.keys().copied(), &name.text)
            ),
            name.span,
        )),
        Some(candidates) if candidates.len() > 1 => diagnostics.push(Diagnostic::new(
            "MORVA2008",
            format!(
                "type name '{}' is ambiguous across {} declarations",
                name.text,
                candidates.len()
            ),
            name.span,
        )),
        Some(_) => {}
    }
}

pub(crate) fn resolve_type<'a>(name: &Name, index: &TypeIndex<'a>) -> Option<ResolvedType<'a>> {
    if let Some(builtin) = resolve_builtin(&name.text) {
        return Some(ResolvedType::Builtin(builtin));
    }
    if money_currency_text(&name.text).is_some() {
        return money_currency(&name.text).map(ResolvedType::Money);
    }
    if let Some(element) = list_element_text(&name.text) {
        let candidates = index.declarations.get(element)?;
        return match candidates.as_slice() {
            [TypeDeclaration::Entity(entity)] => Some(ResolvedType::List(entity)),
            _ => None,
        };
    }
    let candidates = index.declarations.get(name.text.as_str())?;
    if candidates.len() != 1 {
        return None;
    }
    Some(match candidates[0] {
        TypeDeclaration::Entity(entity) => ResolvedType::Entity(entity),
        TypeDeclaration::Enum(enumeration) => ResolvedType::Enum(enumeration),
    })
}

pub(crate) const BUILTIN_TYPE_NAMES: &[&str] =
    &["Boolean", "Date", "Decimal", "ID", "Integer", "String"];

pub(crate) const BUILTIN_TYPE_ALIASES: &[(&str, &str)] =
    &[("Bool", "Boolean"), ("Id", "ID"), ("Int", "Integer")];

pub(crate) fn is_builtin_type_name(name: &str) -> bool {
    resolve_builtin(name).is_some()
}

fn resolve_builtin(name: &str) -> Option<BuiltinType> {
    match name {
        "Bool" | "Boolean" => Some(BuiltinType::Boolean),
        "Date" => Some(BuiltinType::Date),
        "Decimal" => Some(BuiltinType::Decimal),
        "ID" | "Id" => Some(BuiltinType::Id),
        "Int" | "Integer" => Some(BuiltinType::Integer),
        "String" => Some(BuiltinType::String),
        _ => None,
    }
}

fn check_predicate(
    expression: &Expr,
    fields: &HashMap<&str, &Field>,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let ExprKind::Not(operand) = &expression.kind {
        check_predicate(operand, fields, parameters, index, diagnostics);
    } else if let ExprKind::Or { left, right } = &expression.kind {
        check_predicate(left, fields, parameters, index, diagnostics);
        check_predicate(right, fields, parameters, index, diagnostics);
    } else if let ExprKind::Binary {
        left,
        operator,
        right,
    } = &expression.kind
    {
        let left = resolve_operand(left, fields, parameters, index, diagnostics);
        let right = resolve_operand(right, fields, parameters, index, diagnostics);
        match (left, right) {
            (Operand::Unbound(name), Operand::Typed(Some(ResolvedType::Enum(enumeration))))
            | (Operand::Typed(Some(ResolvedType::Enum(enumeration))), Operand::Unbound(name)) => {
                let diagnostic_count = diagnostics.len();
                check_enum_member(name, enumeration, diagnostics);
                if diagnostics.len() == diagnostic_count {
                    check_binary_types(
                        expression,
                        *operator,
                        ResolvedType::Enum(enumeration),
                        ResolvedType::Enum(enumeration),
                        diagnostics,
                    );
                }
            }
            (Operand::Unbound(left), Operand::Unbound(right)) => {
                unknown_reference(left, diagnostics);
                unknown_reference(right, diagnostics);
            }
            (Operand::Unbound(name), _) | (_, Operand::Unbound(name)) => {
                unknown_reference(name, diagnostics)
            }
            (Operand::Typed(Some(left)), Operand::Typed(Some(right))) => {
                check_binary_types(expression, *operator, left, right, diagnostics)
            }
            _ => {}
        }
    } else {
        match resolve_operand(expression, fields, parameters, index, diagnostics) {
            Operand::Unbound(name) => unknown_reference(name, diagnostics),
            Operand::Typed(Some(resolved)) if !is_boolean(resolved) => {
                diagnostics.push(Diagnostic::new(
                    "MORVA2013",
                    format!(
                        "predicate must evaluate to Boolean, found {}",
                        type_display(resolved)
                    ),
                    expression.span,
                ));
            }
            Operand::Typed(_) => {}
        }
    }
}

fn check_binary_types(
    expression: &Expr,
    operator: BinaryOperator,
    left: ResolvedType<'_>,
    right: ResolvedType<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let (ResolvedType::Money(left), ResolvedType::Money(right)) = (left, right)
        && left != right
    {
        mixed_currency(left, right, expression.span, diagnostics);
        return;
    }
    if matches!(operator, BinaryOperator::Equal | BinaryOperator::NotEqual)
        && (!is_scalar_or_enum(left)
            || (left != right && !has_decimal_integer_constant(expression, left, right)))
    {
        diagnostics.push(Diagnostic::new(
            "MORVA2014",
            format!(
                "operator '{}' requires compatible operand types, found {} and {}",
                binary_operator_display(operator),
                type_display(left),
                type_display(right)
            ),
            expression.span,
        ));
    } else if !matches!(operator, BinaryOperator::Equal | BinaryOperator::NotEqual)
        && !ordered_types_are_compatible(expression, left, right)
    {
        diagnostics.push(Diagnostic::new(
            "MORVA2015",
            format!(
                "operator '{}' requires Integer, Decimal, Date, or same-currency Money operands, found {} and {}",
                binary_operator_display(operator),
                type_display(left),
                type_display(right)
            ),
            expression.span,
        ));
    }
}

fn ordered_types_are_compatible(
    expression: &Expr,
    left: ResolvedType<'_>,
    right: ResolvedType<'_>,
) -> bool {
    let same_numeric_type = left == right
        && matches!(
            left,
            ResolvedType::Builtin(BuiltinType::Integer | BuiltinType::Decimal | BuiltinType::Date)
                | ResolvedType::Money(_)
        );
    if same_numeric_type {
        return true;
    }
    has_decimal_integer_constant(expression, left, right)
}

fn has_decimal_integer_constant(
    expression: &Expr,
    left: ResolvedType<'_>,
    right: ResolvedType<'_>,
) -> bool {
    let ExprKind::Binary {
        left: left_expression,
        right: right_expression,
        ..
    } = &expression.kind
    else {
        return false;
    };
    let widens = |target: ResolvedType<'_>| {
        matches!(
            target,
            ResolvedType::Builtin(BuiltinType::Decimal) | ResolvedType::Money(_)
        )
    };
    match (left, right) {
        (ResolvedType::Builtin(BuiltinType::Id), ResolvedType::Builtin(BuiltinType::String)) => {
            is_string_literal(right_expression)
        }
        (ResolvedType::Builtin(BuiltinType::String), ResolvedType::Builtin(BuiltinType::Id)) => {
            is_string_literal(left_expression)
        }
        (target, ResolvedType::Builtin(BuiltinType::Integer)) if widens(target) => {
            is_integer_constant(right_expression)
        }
        (ResolvedType::Builtin(BuiltinType::Integer), target) if widens(target) => {
            is_integer_constant(left_expression)
        }
        _ => false,
    }
}

fn mixed_currency(left: Currency, right: Currency, span: Span, diagnostics: &mut Vec<Diagnostic>) {
    diagnostics.push(Diagnostic::new(
        "MORVA2026",
        format!(
            "cannot mix currencies {} and {} without an explicit conversion",
            left.as_str(),
            right.as_str()
        ),
        span,
    ));
}

fn is_scalar_or_enum(resolved: ResolvedType<'_>) -> bool {
    matches!(
        resolved,
        ResolvedType::Builtin(_) | ResolvedType::Enum(_) | ResolvedType::Money(_)
    )
}

fn binary_operator_display(operator: BinaryOperator) -> &'static str {
    match operator {
        BinaryOperator::Equal => "==",
        BinaryOperator::NotEqual => "!=",
        BinaryOperator::Greater => ">",
        BinaryOperator::GreaterEqual => ">=",
        BinaryOperator::Less => "<",
        BinaryOperator::LessEqual => "<=",
    }
}

fn check_assignment_value(
    assignment: &Assignment,
    expected: Option<ResolvedType<'_>>,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let expression = &assignment.value;
    let fields = HashMap::new();
    if assignment.operator != AssignmentOperator::Set {
        let actual = if matches!(
            expression.kind,
            ExprKind::Binary { .. } | ExprKind::Not(_) | ExprKind::Or { .. }
        ) {
            let diagnostic_count = diagnostics.len();
            check_predicate(expression, &fields, parameters, index, diagnostics);
            if diagnostics.len() != diagnostic_count {
                return;
            }
            ResolvedType::Builtin(BuiltinType::Boolean)
        } else {
            match resolve_operand(expression, &fields, parameters, index, diagnostics) {
                Operand::Unbound(name) => {
                    if let Some(ResolvedType::Enum(enumeration)) = expected {
                        let diagnostic_count = diagnostics.len();
                        check_enum_member(name, enumeration, diagnostics);
                        if diagnostics.len() != diagnostic_count {
                            return;
                        }
                        ResolvedType::Enum(enumeration)
                    } else {
                        unknown_reference(name, diagnostics);
                        return;
                    }
                }
                Operand::Typed(Some(actual)) => actual,
                Operand::Typed(None) => return,
            }
        };
        let Some(expected) = expected else {
            return;
        };
        if let (ResolvedType::Money(target), ResolvedType::Money(value)) = (expected, actual)
            && target != value
        {
            mixed_currency(target, value, assignment.span, diagnostics);
            return;
        }
        let compatible = match (expected, actual) {
            (
                ResolvedType::Builtin(BuiltinType::Integer),
                ResolvedType::Builtin(BuiltinType::Integer),
            )
            | (
                ResolvedType::Builtin(BuiltinType::Decimal),
                ResolvedType::Builtin(BuiltinType::Decimal),
            )
            | (ResolvedType::Money(_), ResolvedType::Money(_)) => true,
            (
                ResolvedType::Builtin(BuiltinType::Decimal) | ResolvedType::Money(_),
                ResolvedType::Builtin(BuiltinType::Integer),
            ) => is_integer_constant(expression),
            _ => false,
        };
        if !compatible {
            diagnostics.push(Diagnostic::new(
                "MORVA2017",
                format!(
                    "operator '{}' requires numeric target and value of the same type, found {} and {}",
                    assignment_operator_display(assignment.operator),
                    type_display(expected),
                    type_display(actual)
                ),
                assignment.span,
            ));
        }
        return;
    }
    if matches!(
        expression.kind,
        ExprKind::Binary { .. } | ExprKind::Not(_) | ExprKind::Or { .. }
    ) {
        let diagnostic_count = diagnostics.len();
        check_predicate(expression, &fields, parameters, index, diagnostics);
        if diagnostics.len() == diagnostic_count
            && let Some(expected) = expected
        {
            check_set_compatibility(
                expression,
                expected,
                ResolvedType::Builtin(BuiltinType::Boolean),
                diagnostics,
            );
        }
        return;
    }
    match resolve_operand(expression, &fields, parameters, index, diagnostics) {
        Operand::Unbound(name) => {
            if let Some(ResolvedType::Enum(enumeration)) = expected {
                check_enum_member(name, enumeration, diagnostics);
            } else {
                unknown_reference(name, diagnostics);
            }
        }
        Operand::Typed(Some(actual)) => {
            if let Some(expected) = expected {
                check_set_compatibility(expression, expected, actual, diagnostics);
            }
        }
        Operand::Typed(None) => {}
    }
}

fn assignment_operator_display(operator: AssignmentOperator) -> &'static str {
    match operator {
        AssignmentOperator::Set => "=",
        AssignmentOperator::Add => "+=",
        AssignmentOperator::Subtract => "-=",
    }
}

fn check_set_compatibility(
    expression: &Expr,
    expected: ResolvedType<'_>,
    actual: ResolvedType<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let (ResolvedType::Money(target), ResolvedType::Money(value)) = (expected, actual)
        && target != value
    {
        mixed_currency(target, value, expression.span, diagnostics);
        return;
    }
    let decimal_integer_constant = matches!(
        (expected, actual),
        (
            ResolvedType::Builtin(BuiltinType::Decimal) | ResolvedType::Money(_),
            ResolvedType::Builtin(BuiltinType::Integer)
        )
    ) && is_integer_constant(expression);
    let decimal_integer_constant =
        decimal_integer_constant || is_id_string_literal(expected, expression);
    if !decimal_integer_constant && (!is_scalar_or_enum(expected) || expected != actual) {
        diagnostics.push(Diagnostic::new(
            "MORVA2016",
            format!(
                "cannot assign {} to target of type {}",
                type_display(actual),
                type_display(expected)
            ),
            expression.span,
        ));
    }
}

fn resolve_operand<'a, 'b>(
    expression: &'b Expr,
    fields: &HashMap<&str, &Field>,
    parameters: &HashMap<&str, &Parameter>,
    index: &'a TypeIndex<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Operand<'a, 'b> {
    match &expression.kind {
        ExprKind::Integer(_) => Operand::Typed(Some(ResolvedType::Builtin(BuiltinType::Integer))),
        ExprKind::Boolean(_) => Operand::Typed(Some(ResolvedType::Builtin(BuiltinType::Boolean))),
        ExprKind::Decimal(_) => Operand::Typed(Some(ResolvedType::Builtin(BuiltinType::Decimal))),
        ExprKind::String(_) => Operand::Typed(Some(ResolvedType::Builtin(BuiltinType::String))),
        ExprKind::Path(path) => resolve_path(path, fields, parameters, index, diagnostics),
        ExprKind::Binary { .. } | ExprKind::Not(_) | ExprKind::Or { .. } => Operand::Typed(None),
        ExprKind::Negate(operand) => Operand::Typed(
            numeric_operand(operand, "-", fields, parameters, index, diagnostics)
                .map(Numeric::resolved),
        ),
        ExprKind::Arithmetic {
            left,
            operator,
            right,
        } => {
            let symbol = operator.as_str();
            let left_type = numeric_operand(left, symbol, fields, parameters, index, diagnostics);
            let right_type = numeric_operand(right, symbol, fields, parameters, index, diagnostics);
            let (Some(left_type), Some(right_type)) = (left_type, right_type) else {
                return Operand::Typed(None);
            };
            let combined = if *operator == ArithmeticOperator::Multiply {
                combine_product(
                    left,
                    left_type,
                    right,
                    right_type,
                    expression.span,
                    diagnostics,
                )
            } else {
                combine_same(
                    symbol,
                    left,
                    left_type,
                    right,
                    right_type,
                    expression.span,
                    diagnostics,
                )
            };
            Operand::Typed(combined.map(Numeric::resolved))
        }
        ExprKind::Call {
            function,
            arguments,
        } => Operand::Typed(check_call(
            function,
            arguments,
            expression.span,
            fields,
            parameters,
            index,
            diagnostics,
        )),
        ExprKind::Aggregate {
            function,
            binder,
            source,
            filters,
            value,
        } => Operand::Typed(check_aggregate(
            *function,
            binder,
            source,
            filters,
            value.as_deref(),
            fields,
            parameters,
            index,
            diagnostics,
        )),
        ExprKind::List(_) => {
            diagnostics.push(Diagnostic::new(
                "MORVA2032",
                "a list of instances is only allowed as a scenario given value",
                expression.span,
            ));
            Operand::Typed(None)
        }
    }
}

/// `sum(x in rows where p, x.field)`, `count(x in rows where p)`,
/// `forall(x in rows where p, q)` and `exists(x in rows where p)`.
///
/// `rows` must be a `List<Entity>` path. Inside the aggregate `x` names one
/// row; every `where` is a Boolean predicate. `sum` adds a numeric field of
/// the row, so an empty list sums to zero of that field's type and mixed
/// currencies are a type error, not a runtime surprise. `forall` and `exists`
/// are Boolean and never feed static contradiction facts.
#[allow(clippy::too_many_arguments)]
fn check_aggregate<'a>(
    function: AggregateFunction,
    binder: &Name,
    source: &Path,
    filters: &[Expr],
    value: Option<&Expr>,
    fields: &HashMap<&str, &Field>,
    parameters: &HashMap<&str, &Parameter>,
    index: &'a TypeIndex<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ResolvedType<'a>> {
    let element = match resolve_path(source, fields, parameters, index, diagnostics) {
        Operand::Typed(Some(ResolvedType::List(entity))) => entity,
        Operand::Typed(None) => return None,
        Operand::Unbound(name) => {
            unknown_reference(name, diagnostics);
            return None;
        }
        Operand::Typed(Some(other)) => {
            diagnostics.push(Diagnostic::new(
                "MORVA2033",
                format!(
                    "'{}' aggregates a List, found {}",
                    function.as_str(),
                    type_display(other)
                ),
                source.span,
            ));
            return None;
        }
    };
    if parameters.contains_key(binder.text.as_str()) || fields.contains_key(binder.text.as_str()) {
        diagnostics.push(Diagnostic::new(
            "MORVA2033",
            format!("row name '{}' shadows an existing name", binder.text),
            binder.span,
        ));
        return None;
    }
    let row = Parameter {
        name: binder.clone(),
        type_name: element.name.clone(),
        span: binder.span,
    };
    let mut scope = parameters.clone();
    scope.insert(binder.text.as_str(), &row);
    for filter in filters {
        check_predicate(filter, fields, &scope, index, diagnostics);
    }
    match function {
        AggregateFunction::Count => Some(ResolvedType::Builtin(BuiltinType::Integer)),
        AggregateFunction::Exists => Some(ResolvedType::Builtin(BuiltinType::Boolean)),
        AggregateFunction::ForAll => {
            let predicate = value.expect("parser requires a predicate");
            check_predicate(predicate, fields, &scope, index, diagnostics);
            Some(ResolvedType::Builtin(BuiltinType::Boolean))
        }
        AggregateFunction::Sum => {
            let value = value.expect("parser requires a summed value");
            let ExprKind::Path(path) = &value.kind else {
                diagnostics.push(Diagnostic::new(
                    "MORVA2033",
                    format!(
                        "sum adds a field of '{}', for example {}.amount",
                        binder.text, binder.text
                    ),
                    value.span,
                ));
                return None;
            };
            if path.segments.len() != 2 || path.segments[0].text != binder.text {
                diagnostics.push(Diagnostic::new(
                    "MORVA2033",
                    format!(
                        "sum adds a field of '{}', for example {}.amount",
                        binder.text, binder.text
                    ),
                    value.span,
                ));
                return None;
            }
            numeric_operand(value, "sum", fields, &scope, index, diagnostics).map(Numeric::resolved)
        }
    }
}

fn numeric_operand(
    expression: &Expr,
    operator: &str,
    fields: &HashMap<&str, &Field>,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Numeric> {
    if matches!(
        expression.kind,
        ExprKind::Binary { .. } | ExprKind::Not(_) | ExprKind::Or { .. }
    ) {
        check_predicate(expression, fields, parameters, index, diagnostics);
        non_numeric(
            operator,
            ResolvedType::Builtin(BuiltinType::Boolean),
            expression.span,
            diagnostics,
        );
        return None;
    }
    match resolve_operand(expression, fields, parameters, index, diagnostics) {
        Operand::Unbound(name) => {
            unknown_reference(name, diagnostics);
            None
        }
        Operand::Typed(Some(resolved)) => {
            let numeric = Numeric::of(resolved);
            if numeric.is_none() {
                non_numeric(operator, resolved, expression.span, diagnostics);
            }
            numeric
        }
        Operand::Typed(None) => None,
    }
}

fn non_numeric(
    operator: &str,
    resolved: ResolvedType<'_>,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) {
    diagnostics.push(Diagnostic::new(
        "MORVA2027",
        format!(
            "'{operator}' requires Integer, Decimal, or Money operands, found {}",
            type_display(resolved)
        ),
        span,
    ));
}

fn incompatible_numeric(
    operator: &str,
    left: Numeric,
    right: Numeric,
    detail: &str,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) {
    diagnostics.push(Diagnostic::new(
        "MORVA2027",
        format!(
            "'{operator}' cannot combine {} and {}{detail}",
            type_display(left.resolved()),
            type_display(right.resolved())
        ),
        span,
    ));
}

/// `+`, `-`, `min`, and `max`: both sides share one type. An Integer constant
/// may stand for the Decimal or Money on the other side.
fn combine_same(
    operator: &str,
    left_expression: &Expr,
    left: Numeric,
    right_expression: &Expr,
    right: Numeric,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Numeric> {
    match (left, right) {
        (Numeric::Money(a), Numeric::Money(b)) if a != b => {
            mixed_currency(a, b, span, diagnostics);
            None
        }
        _ if left == right => Some(left),
        (target, Numeric::Integer) if is_integer_constant(right_expression) => Some(target),
        (Numeric::Integer, target) if is_integer_constant(left_expression) => Some(target),
        _ => {
            incompatible_numeric(
                operator,
                left,
                right,
                " without an explicit conversion",
                span,
                diagnostics,
            );
            None
        }
    }
}

/// `*`: Money scales only by an Integer (for example a basis-point rate);
/// fractional rates go through an explicitly rounding division.
fn combine_product(
    left_expression: &Expr,
    left: Numeric,
    right_expression: &Expr,
    right: Numeric,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Numeric> {
    match (left, right) {
        (Numeric::Integer, Numeric::Integer) => Some(Numeric::Integer),
        (Numeric::Decimal, Numeric::Decimal) => Some(Numeric::Decimal),
        (Numeric::Money(currency), Numeric::Integer)
        | (Numeric::Integer, Numeric::Money(currency)) => Some(Numeric::Money(currency)),
        (Numeric::Decimal, Numeric::Integer) if is_integer_constant(right_expression) => {
            Some(Numeric::Decimal)
        }
        (Numeric::Integer, Numeric::Decimal) if is_integer_constant(left_expression) => {
            Some(Numeric::Decimal)
        }
        _ => {
            incompatible_numeric(
                "*",
                left,
                right,
                "; Money scales only by Integer, use div_* for fractional rates",
                span,
                diagnostics,
            );
            None
        }
    }
}

fn check_call<'a>(
    function: &Name,
    arguments: &[Expr],
    span: Span,
    fields: &HashMap<&str, &Field>,
    parameters: &HashMap<&str, &Parameter>,
    index: &'a TypeIndex<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ResolvedType<'a>> {
    let Some(builtin) = BuiltinFunction::from_name(&function.text) else {
        diagnostics.push(Diagnostic::new(
            "MORVA2028",
            format!(
                "unknown function '{}'; available: {}",
                function.text,
                BuiltinFunction::ALL.map(BuiltinFunction::as_str).join(", ")
            ),
            function.span,
        ));
        return None;
    };
    if arguments.len() != builtin.arity() {
        diagnostics.push(Diagnostic::new(
            "MORVA2029",
            format!(
                "function '{}' expects {} arguments, found {}",
                builtin.as_str(),
                builtin.arity(),
                arguments.len()
            ),
            span,
        ));
        return None;
    }
    if matches!(
        builtin,
        BuiltinFunction::Date
            | BuiltinFunction::AddDays
            | BuiltinFunction::DaysBetween
            | BuiltinFunction::BusinessDate
    ) {
        return check_date_call(builtin, arguments, fields, parameters, index, diagnostics);
    }
    check_numeric_call(
        builtin,
        arguments,
        span,
        fields,
        parameters,
        index,
        diagnostics,
    )
    .map(Numeric::resolved)
}

/// Calendar functions (DKS-1192). A `Date` is a calendar day with no time
/// zone; `business_date` is the only way from an instant (Integer epoch
/// seconds) to a day, and it names the UTC offset and the day cutoff.
fn check_call_expression(
    expression: &Expr,
    fields: &HashMap<&str, &Field>,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let _ = resolve_operand(expression, fields, parameters, index, diagnostics);
}

fn check_date_call<'a>(
    builtin: BuiltinFunction,
    arguments: &[Expr],
    fields: &HashMap<&str, &Field>,
    parameters: &HashMap<&str, &Parameter>,
    index: &'a TypeIndex<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ResolvedType<'a>> {
    let date = ResolvedType::Builtin(BuiltinType::Date);
    let integer = ResolvedType::Builtin(BuiltinType::Integer);
    let expected: &[ResolvedType<'_>] = match builtin {
        BuiltinFunction::Date | BuiltinFunction::BusinessDate => &[integer, integer, integer],
        BuiltinFunction::AddDays => &[date, integer],
        BuiltinFunction::DaysBetween => &[date, date],
        _ => unreachable!("date functions only"),
    };
    let mut valid = true;
    for (argument, want) in arguments.iter().zip(expected) {
        let actual = match resolve_operand(argument, fields, parameters, index, diagnostics) {
            Operand::Typed(Some(actual)) => actual,
            Operand::Typed(None) => {
                valid = false;
                continue;
            }
            Operand::Unbound(name) => {
                unknown_reference(name, diagnostics);
                valid = false;
                continue;
            }
        };
        if actual != *want {
            diagnostics.push(Diagnostic::new(
                "MORVA2027",
                format!(
                    "'{}' expects {} here, found {}",
                    builtin.as_str(),
                    type_display(*want),
                    type_display(actual)
                ),
                argument.span,
            ));
            valid = false;
        }
    }
    if builtin == BuiltinFunction::Date
        && valid
        && let [year, month, day] = arguments
        && let (Some(year), Some(month), Some(day)) = (
            integer_constant_value(year),
            integer_constant_value(month),
            integer_constant_value(day),
        )
        && crate::numeric::days_from_civil(year, month, day).is_none()
    {
        diagnostics.push(Diagnostic::new(
            "MORVA2034",
            format!("{year:04}-{month:02}-{day:02} is not a calendar date"),
            arguments[0].span,
        ));
        return None;
    }
    valid.then_some(match builtin {
        BuiltinFunction::DaysBetween => integer,
        _ => date,
    })
}

fn check_numeric_call(
    builtin: BuiltinFunction,
    arguments: &[Expr],
    span: Span,
    fields: &HashMap<&str, &Field>,
    parameters: &HashMap<&str, &Parameter>,
    index: &TypeIndex<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Numeric> {
    let name = builtin.as_str();
    let types = arguments
        .iter()
        .map(|argument| numeric_operand(argument, name, fields, parameters, index, diagnostics))
        .collect::<Option<Vec<_>>>()?;
    let divisor = arguments.last().expect("every builtin takes arguments");
    if matches!(
        builtin,
        BuiltinFunction::Divide(_) | BuiltinFunction::Prorate(_)
    ) && (integer_constant_value(divisor) == Some(0)
        || matches!(divisor.kind, ExprKind::Decimal(literal) if literal.mantissa == 0))
    {
        diagnostics.push(Diagnostic::new(
            "MORVA2030",
            format!("'{name}' divides by zero"),
            divisor.span,
        ));
        return None;
    }
    match builtin {
        BuiltinFunction::Min | BuiltinFunction::Max => combine_same(
            name,
            &arguments[0],
            types[0],
            &arguments[1],
            types[1],
            span,
            diagnostics,
        ),
        BuiltinFunction::Divide(_) => match (types[0], types[1]) {
            (Numeric::Integer, Numeric::Integer) => Some(Numeric::Integer),
            (Numeric::Money(currency), Numeric::Integer) => Some(Numeric::Money(currency)),
            (Numeric::Money(a), Numeric::Money(b)) if a == b => Some(Numeric::Integer),
            (Numeric::Money(a), Numeric::Money(b)) => {
                mixed_currency(a, b, span, diagnostics);
                None
            }
            (Numeric::Decimal, Numeric::Decimal | Numeric::Integer)
            | (Numeric::Integer, Numeric::Decimal) => Some(Numeric::Integer),
            (left, right) => {
                incompatible_numeric(
                    name,
                    left,
                    right,
                    "; divide Money by Integer or by Money of the same currency",
                    span,
                    diagnostics,
                );
                None
            }
        },
        BuiltinFunction::Prorate(_) => {
            let (amount, part, whole) = (types[0], types[1], types[2]);
            if amount == Numeric::Decimal {
                incompatible_numeric(
                    name,
                    amount,
                    part,
                    "; the prorated amount must be Integer or Money",
                    span,
                    diagnostics,
                );
                return None;
            }
            match (part, whole) {
                (Numeric::Money(a), Numeric::Money(b)) if a != b => {
                    mixed_currency(a, b, span, diagnostics);
                    None
                }
                (Numeric::Money(_), Numeric::Money(_))
                | (Numeric::Integer | Numeric::Decimal, Numeric::Integer | Numeric::Decimal) => {
                    Some(amount)
                }
                (part, whole) => {
                    incompatible_numeric(
                        name,
                        part,
                        whole,
                        "; part and whole must both be Money of one currency or both be numbers",
                        span,
                        diagnostics,
                    );
                    None
                }
            }
        }
        BuiltinFunction::Date
        | BuiltinFunction::AddDays
        | BuiltinFunction::DaysBetween
        | BuiltinFunction::BusinessDate => unreachable!("handled by check_date_call"),
    }
}

fn is_boolean(resolved: ResolvedType<'_>) -> bool {
    matches!(resolved, ResolvedType::Builtin(BuiltinType::Boolean))
}

fn type_display(resolved: ResolvedType<'_>) -> String {
    match resolved {
        ResolvedType::Builtin(builtin) => builtin.display().to_owned(),
        ResolvedType::Entity(entity) => entity.name.text.clone(),
        ResolvedType::Enum(enumeration) => enumeration.name.text.clone(),
        ResolvedType::Money(currency) => format!("Money<{}>", currency.as_str()),
        ResolvedType::List(entity) => format!("List<{}>", entity.name.text),
    }
}

fn resolve_path<'a, 'b>(
    path: &'b Path,
    fields: &HashMap<&str, &Field>,
    parameters: &HashMap<&str, &Parameter>,
    index: &'a TypeIndex<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Operand<'a, 'b> {
    let root = &path.segments[0];
    let initial = if let Some(parameter) = parameters.get(root.text.as_str()) {
        resolve_type(&parameter.type_name, index)
    } else if let Some(field) = fields.get(root.text.as_str()) {
        resolve_type(&field.type_name, index)
    } else if path.segments.len() == 1 {
        return Operand::Unbound(root);
    } else {
        diagnostics.push(Diagnostic::new(
            "MORVA2009",
            format!("unknown reference '{}'", root.text),
            root.span,
        ));
        return Operand::Typed(None);
    };
    Operand::Typed(resolve_fields(
        initial,
        &path.segments[1..],
        index,
        diagnostics,
    ))
}

fn resolve_fields<'a>(
    mut resolved: Option<ResolvedType<'a>>,
    segments: &[Name],
    index: &'a TypeIndex<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ResolvedType<'a>> {
    for segment in segments {
        let Some(ResolvedType::Entity(entity)) = resolved else {
            diagnostics.push(Diagnostic::new(
                "MORVA2010",
                format!("value has no field named '{}'", segment.text),
                segment.span,
            ));
            return None;
        };
        let Some(field) = entity
            .fields
            .iter()
            .find(|field| field.name.text == segment.text)
        else {
            diagnostics.push(Diagnostic::new(
                "MORVA2010",
                format!(
                    "entity '{}' has no field named '{}'",
                    entity.name.text, segment.text
                ),
                segment.span,
            ));
            return None;
        };
        resolved = resolve_type(&field.type_name, index);
    }
    resolved
}

fn check_effect_target<'a>(
    path: &Path,
    parameters: &HashMap<&str, &Parameter>,
    index: &'a TypeIndex<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ResolvedType<'a>> {
    let root = &path.segments[0];
    let Some(parameter) = parameters.get(root.text.as_str()) else {
        diagnostics.push(Diagnostic::new(
            "MORVA2011",
            format!(
                "effect target '{}' must start with an action parameter",
                path.display()
            ),
            path.span,
        ));
        return None;
    };
    if path.segments.len() < 2 {
        diagnostics.push(Diagnostic::new(
            "MORVA2011",
            format!(
                "effect target '{}' must name a parameter field",
                path.display()
            ),
            path.span,
        ));
        return None;
    }
    resolve_fields(
        resolve_type(&parameter.type_name, index),
        &path.segments[1..],
        index,
        diagnostics,
    )
}

fn check_enum_member(name: &Name, enumeration: &Enum, diagnostics: &mut Vec<Diagnostic>) {
    if !enumeration
        .members
        .iter()
        .any(|member| member.text == name.text)
    {
        diagnostics.push(Diagnostic::new(
            "MORVA2012",
            format!(
                "unknown member '{}' for enum '{}'",
                name.text, enumeration.name.text
            ),
            name.span,
        ));
    }
}

fn unknown_reference(name: &Name, diagnostics: &mut Vec<Diagnostic>) {
    diagnostics.push(Diagnostic::new(
        "MORVA2009",
        format!("unknown reference '{}'", name.text),
        name.span,
    ));
}

/// The type the checker gives an operand of an already checked document. None
/// for a bare enum member and for comparisons and other predicates.
pub(crate) fn operand_type<'a>(
    expression: &Expr,
    fields: &HashMap<&str, &Field>,
    parameters: &HashMap<&str, &Parameter>,
    index: &'a TypeIndex<'a>,
) -> Option<ResolvedType<'a>> {
    match resolve_operand(expression, fields, parameters, index, &mut Vec::new()) {
        Operand::Typed(resolved) => resolved,
        Operand::Unbound(_) => None,
    }
}

/// Projection support for the checked-semantics protocol: a read-only type
/// index built with the checker's own collection rules.
pub(crate) fn build_type_index(document: &Document) -> TypeIndex<'_> {
    let mut index = TypeIndex {
        declarations: HashMap::new(),
        lifecycles: HashMap::new(),
    };
    collect_types(&document.declarations, &mut index);
    collect_lifecycles(&document.declarations, &mut index.lifecycles);
    index
}
