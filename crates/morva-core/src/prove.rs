//! One-step proofs of invariants and postconditions (DKS-1643).
//!
//! For one action the question is: starting from any state that satisfies the
//! entity invariants and the action's `requires`, does running the effects
//! once always satisfy the invariants, `ensures` and lifecycles? In other
//! words, are the preconditions strong enough that the final checks never
//! have to reject a run.
//!
//! `Proved` rests on an exact refutation by [`crate::linear`]. A
//! counterexample is only reported after the simulator's own evaluator has
//! replayed it. Everything else is `Unknown` with a reason.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::ast::*;
use crate::encode::{Encoder, Scope, compare, field_of, member_position};
use crate::linear::{Formula, Linear, Outcome, Rational, Relation, solve};
use crate::semantic::{
    BuiltinType, LifecycleIndex, ResolvedType, TypeIndex, build_type_index, collect_lifecycles,
    resolve_type,
};
use crate::simulate::{Replay, ReplayGoal, StateChange, Value};
use crate::{Diagnostic, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProofReport {
    /// Actions in source order.
    pub actions: Vec<ActionProof>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionProof {
    /// The qualified action name.
    pub action: String,
    pub span: Span,
    pub obligations: Vec<Obligation>,
}

/// One rule that must hold after the action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Obligation {
    pub kind: ObligationKind,
    /// The rule's own location; for a lifecycle, the effect that writes it.
    pub span: Span,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObligationKind {
    EntityInvariant { parameter: String, entity: String },
    ActionInvariant,
    Ensures,
    Lifecycle { name: String, path: String },
}

impl ObligationKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::EntityInvariant { .. } => "entity_invariant",
            Self::ActionInvariant => "action_invariant",
            Self::Ensures => "ensures",
            Self::Lifecycle { .. } => "lifecycle",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Holds after every run that starts in a valid state, passes `requires`,
    /// and stays within the numeric range.
    Proved,
    /// A replayed input for which the rule fails.
    Counterexample(Counterexample),
    /// Neither proved nor refuted.
    Unknown { reasons: Vec<String> },
    /// No valid state passes `requires`, so the action can never run and the
    /// rule says nothing.
    Unreachable,
}

impl Verdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Proved => "proved",
            Self::Counterexample(_) => "counterexample",
            Self::Unknown { .. } => "unknown",
            Self::Unreachable => "unreachable",
        }
    }
}

/// Names are the action's parameters: `account.balance`, or `amount` for a
/// scalar parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counterexample {
    /// The values the model mentions, before the action.
    pub state: BTreeMap<String, Value>,
    /// Every write of the action, in order.
    pub changes: Vec<StateChange>,
}

impl ProofReport {
    /// True when every obligation of every action is proved.
    pub fn succeeded(&self) -> bool {
        self.actions
            .iter()
            .flat_map(|action| &action.obligations)
            .all(|obligation| obligation.verdict == Verdict::Proved)
    }

    /// Obligations with the given [`Verdict::as_str`] name.
    pub fn count(&self, verdict: &str) -> usize {
        self.actions
            .iter()
            .flat_map(|action| &action.obligations)
            .filter(|obligation| obligation.verdict.as_str() == verdict)
            .count()
    }
}

/// Proves the obligations of every action, or of the one named `action` (a
/// qualified name, or a short name that is unique in the system).
pub fn prove(document: &Document, action: Option<&str>) -> Result<ProofReport, Diagnostic> {
    if let Some(diagnostic) = crate::check(document).into_iter().next() {
        return Err(diagnostic);
    }
    let qualified = crate::qualified(document);
    let document = qualified.as_ref();
    let mut actions = Vec::new();
    collect_actions(&document.declarations, &mut actions);
    if let Some(name) = action {
        let names = || actions.iter().map(|item| item.name.text.as_str());
        let selected = if names().any(|known| known == name) {
            name
        } else {
            match crate::resolve::qualified_candidates(names(), name).as_slice() {
                [only] => *only,
                [] => {
                    return Err(Diagnostic::new(
                        "MORVA4006",
                        format!("unknown action '{name}'"),
                        document.span,
                    ));
                }
                many => {
                    return Err(Diagnostic::new(
                        "MORVA4006",
                        format!(
                            "action '{name}' is ambiguous; use one of {}",
                            many.join(", ")
                        ),
                        document.span,
                    ));
                }
            }
        };
        let selected = selected.to_owned();
        actions.retain(|item| item.name.text == selected);
    }
    let index = build_type_index(document);
    let mut lifecycles = LifecycleIndex::new();
    collect_lifecycles(&document.declarations, &mut lifecycles);
    let replay = Replay::new(document);
    Ok(ProofReport {
        actions: actions
            .into_iter()
            .map(|action| ActionProof {
                action: action.name.text.clone(),
                span: action.name.span,
                obligations: prove_action(action, &index, &lifecycles, &replay),
            })
            .collect(),
    })
}

fn collect_actions<'a>(declarations: &'a [Declaration], actions: &mut Vec<&'a Action>) {
    for declaration in declarations {
        if let Declaration::Action(action) = declaration {
            actions.push(action);
        }
        collect_actions(declaration.declarations(), actions);
    }
}

/// An obligation together with the formula that holds when it is broken.
struct Goal<'a> {
    kind: ObligationKind,
    span: Span,
    broken: Formula,
    replay: ReplayGoal<'a>,
}

fn prove_action<'a>(
    action: &'a Action,
    index: &'a TypeIndex<'a>,
    lifecycles: &LifecycleIndex<'a>,
    replay: &Replay<'a>,
) -> Vec<Obligation> {
    let parameters: HashMap<&str, &Parameter> = action
        .parameters
        .iter()
        .map(|parameter| (parameter.name.text.as_str(), parameter))
        .collect();
    let entities: Vec<(&str, &'a Entity)> = action
        .parameters
        .iter()
        .filter_map(
            |parameter| match resolve_type(&parameter.type_name, index) {
                Some(ResolvedType::Entity(entity)) => Some((parameter.name.text.as_str(), entity)),
                _ => None,
            },
        )
        .collect();
    let mut encoder = Encoder::new(index);
    let before = BTreeMap::new();
    let mut assumptions = Vec::new();
    for (parameter, entity) in &entities {
        for invariant in &entity.invariants {
            let scope = Scope {
                parameters: &HashMap::new(),
                entity: Some((parameter, entity)),
                written: &before,
            };
            assumptions.push(encoder.predicate(invariant, true, &scope));
        }
    }
    let entry = Scope {
        parameters: &parameters,
        entity: None,
        written: &before,
    };
    for expression in predicates(action, &[ClauseKind::Requires, ClauseKind::Invariant]) {
        assumptions.push(encoder.predicate(expression, true, &entry));
    }

    let mut written: BTreeMap<String, Linear> = BTreeMap::new();
    let mut last_writes: BTreeMap<String, &Assignment> = BTreeMap::new();
    for assignment in assignments(action) {
        let path = assignment.target.display();
        let resolved = target_type(&assignment.target, &entities, index);
        let scope = Scope {
            parameters: &parameters,
            entity: None,
            written: &written,
        };
        let operand = encoder.value(&assignment.value, resolved, &scope);
        let target = Expr {
            kind: ExprKind::Path(assignment.target.clone()),
            span: assignment.target.span,
        };
        let value = match assignment.operator {
            AssignmentOperator::Set => Some(operand),
            AssignmentOperator::Add => encoder.value(&target, None, &scope).add(&operand),
            AssignmentOperator::Subtract => encoder.value(&target, None, &scope).subtract(&operand),
        };
        let value = encoder.or_unknown(value);
        // A result outside the type's range rejects the run in this effect,
        // so every run that reaches the final checks stays inside it.
        if let Some(range) = resolved.and_then(|resolved| Encoder::range(&value, resolved)) {
            encoder.ranges.push(range);
        }
        written.insert(path.clone(), value);
        last_writes.insert(path, assignment);
    }

    let exit = Scope {
        parameters: &parameters,
        entity: None,
        written: &written,
    };
    let mut goals = Vec::new();
    for assignment in last_writes.values() {
        goals.extend(lifecycle_goal(
            assignment,
            &entities,
            index,
            lifecycles,
            &mut encoder,
            &entry,
            &written,
        ));
    }
    goals.sort_by_key(|goal| goal.span.start);
    for expression in predicates(action, &[ClauseKind::Invariant]) {
        goals.push(Goal {
            kind: ObligationKind::ActionInvariant,
            span: expression.span,
            broken: encoder.predicate(expression, false, &exit),
            replay: ReplayGoal::Action(expression),
        });
    }
    for (parameter, entity) in &entities {
        for invariant in &entity.invariants {
            let scope = Scope {
                parameters: &HashMap::new(),
                entity: Some((parameter, entity)),
                written: &written,
            };
            goals.push(Goal {
                kind: ObligationKind::EntityInvariant {
                    parameter: (*parameter).to_owned(),
                    entity: entity.name.text.clone(),
                },
                span: invariant.span,
                broken: encoder.predicate(invariant, false, &scope),
                replay: ReplayGoal::Entity {
                    parameter: (*parameter).to_owned(),
                    invariant,
                },
            });
        }
    }
    for expression in predicates(action, &[ClauseKind::Ensures]) {
        goals.push(Goal {
            kind: ObligationKind::Ensures,
            span: expression.span,
            broken: encoder.predicate(expression, false, &exit),
            replay: ReplayGoal::Action(expression),
        });
    }

    let prover = Prover {
        action,
        entities: &entities,
        index,
        encoder: &encoder,
        assumptions: &assumptions,
        replay,
    };
    let unreachable = !goals.is_empty() && prover.refuted(None);
    goals
        .into_iter()
        .map(|goal| Obligation {
            verdict: if let Some(rule) = action.opaque_rules.first() {
                Verdict::Unknown {
                    reasons: vec![format!(
                        "the action contains an opaque rule: {:?}",
                        rule.reason
                    )],
                }
            } else if unreachable {
                Verdict::Unreachable
            } else {
                prover.verdict(&goal)
            },
            kind: goal.kind,
            span: goal.span,
        })
        .collect()
}

fn predicates<'a>(action: &'a Action, kinds: &[ClauseKind]) -> Vec<&'a Expr> {
    crate::simulate::action_predicates(action, kinds)
}

fn assignments(action: &Action) -> Vec<&Assignment> {
    crate::simulate::action_effects(action)
}

fn target_type<'a>(
    target: &Path,
    entities: &[(&str, &'a Entity)],
    index: &'a TypeIndex<'a>,
) -> Option<ResolvedType<'a>> {
    let [root, field] = target.segments.as_slice() else {
        return None;
    };
    let (_, entity) = entities.iter().find(|(name, _)| *name == root.text)?;
    resolve_type(&field_of(entity, &field.text)?.type_name, index)
}

/// The goal that a written lifecycle field only moves along the graph.
fn lifecycle_goal<'a>(
    assignment: &'a Assignment,
    entities: &[(&str, &'a Entity)],
    index: &'a TypeIndex<'a>,
    lifecycles: &LifecycleIndex<'a>,
    encoder: &mut Encoder<'a>,
    entry: &Scope<'_>,
    written: &BTreeMap<String, Linear>,
) -> Option<Goal<'a>> {
    let [root, field] = assignment.target.segments.as_slice() else {
        return None;
    };
    let (_, entity) = entities.iter().find(|(name, _)| *name == root.text)?;
    let lifecycle = *lifecycles.get(&(entity.name.text.as_str(), field.text.as_str()))?;
    let Some(ResolvedType::Enum(enumeration)) = target_type(&assignment.target, entities, index)
    else {
        return None;
    };
    let target = Expr {
        kind: ExprKind::Path(assignment.target.clone()),
        span: assignment.target.span,
    };
    let from = encoder.value(&target, None, entry);
    let path = assignment.target.display();
    let to = &written[&path];
    let state = |value: &Linear, name: &Name| {
        let position = member_position(enumeration, &name.text).expect("declared member");
        let position = Rational::integer(position).expect("small constant");
        compare(value, Relation::Zero, &Linear::constant(position))
    };
    let mut forbidden = Vec::new();
    for before in &enumeration.members {
        for after in &enumeration.members {
            if !lifecycle.allows(&before.text, &after.text) {
                forbidden.push(Formula::All(vec![state(&from, before), state(to, after)]));
            }
        }
    }
    Some(Goal {
        kind: ObligationKind::Lifecycle {
            name: lifecycle.name.text.clone(),
            path,
        },
        span: assignment.span,
        broken: Formula::Any(forbidden),
        replay: ReplayGoal::Lifecycle(assignment),
    })
}

struct Prover<'p, 'a> {
    action: &'a Action,
    entities: &'p [(&'p str, &'a Entity)],
    index: &'a TypeIndex<'a>,
    encoder: &'p Encoder<'a>,
    assumptions: &'p [Formula],
    replay: &'p Replay<'a>,
}

impl Prover<'_, '_> {
    fn query(&self, goal: Option<&Formula>, ranges: bool) -> Outcome {
        let mut formulas = self.assumptions.to_vec();
        formulas.extend(goal.cloned());
        formulas.extend(self.encoder.definitions.iter().cloned());
        if ranges {
            formulas.extend(self.encoder.ranges.iter().cloned());
        }
        solve(&formulas, self.encoder.integer())
    }

    /// Ranges make queries larger and rarely matter, so they come second.
    fn refuted(&self, goal: Option<&Formula>) -> bool {
        self.query(goal, false) == Outcome::Unsat || self.query(goal, true) == Outcome::Unsat
    }

    fn verdict(&self, goal: &Goal<'_>) -> Verdict {
        let mut limited = false;
        for ranges in [false, true] {
            match self.query(Some(&goal.broken), ranges) {
                Outcome::Unsat => return Verdict::Proved,
                Outcome::Sat(solution) => {
                    if let Some(found) = self.counterexample(&solution, goal) {
                        return Verdict::Counterexample(found);
                    }
                }
                Outcome::Unknown => limited = true,
            }
        }
        let mut reasons = self.unmodeled(&goal.broken);
        if limited {
            reasons.push("the static solver reached its limit".to_owned());
        }
        if reasons.is_empty() {
            reasons.push("a possible violation could not be confirmed by simulation".to_owned());
        }
        Verdict::Unknown { reasons }
    }

    /// Reasons for unmodeled values that can influence `goal`: those that
    /// share variables with it, directly or through other formulas.
    fn unmodeled(&self, goal: &Formula) -> Vec<String> {
        let mut reached = BTreeSet::new();
        goal.variables(&mut reached);
        let groups: Vec<BTreeSet<_>> = self
            .assumptions
            .iter()
            .chain(&self.encoder.definitions)
            .map(|formula| {
                let mut found = BTreeSet::new();
                formula.variables(&mut found);
                found
            })
            .collect();
        loop {
            let size = reached.len();
            for group in &groups {
                if !group.is_disjoint(&reached) {
                    reached.extend(group);
                }
            }
            if reached.len() == size {
                return self.encoder.unmodeled(&reached);
            }
        }
    }

    /// Turns a solution into concrete values and keeps it only when the
    /// simulator agrees that the run reaches the rule and breaks it.
    fn counterexample(&self, solution: &[Rational], goal: &Goal<'_>) -> Option<Counterexample> {
        let mut state = BTreeMap::new();
        let mut shown = BTreeSet::new();
        let mut assign = |path: String, type_name: &Name| {
            let resolved = resolve_type(type_name, self.index)?;
            if matches!(resolved, ResolvedType::Entity(_)) {
                return Some(());
            }
            let variable = self.encoder.variable_of(&path);
            if variable.is_some() || matches!(resolved, ResolvedType::List(_)) {
                shown.insert(path.clone());
            }
            let number = variable.map_or(Rational::ZERO, |variable| solution[variable]);
            state.insert(path, self.concrete(number, resolved)?);
            Some(())
        };
        for parameter in &self.action.parameters {
            let name = parameter.name.text.as_str();
            match self.entities.iter().find(|(known, _)| *known == name) {
                Some((_, entity)) => {
                    for field in &entity.fields {
                        assign(format!("{name}.{}", field.name.text), &field.type_name)?;
                    }
                }
                None => assign(name.to_owned(), &parameter.type_name)?,
            }
        }
        let changes = self.replay.violation(self.action, &state, &goal.replay)?;
        state.retain(|path, _| {
            shown.contains(path) || changes.iter().any(|change| change.path == *path)
        });
        Some(Counterexample { state, changes })
    }

    fn concrete(&self, number: Rational, resolved: ResolvedType<'_>) -> Option<Value> {
        let whole = || i64::try_from(number.as_integer()?).ok();
        Some(match resolved {
            ResolvedType::Builtin(BuiltinType::Integer) => Value::Integer(whole()?),
            ResolvedType::Money(currency) => Value::Money {
                currency: currency.as_str().to_owned(),
                minor: whole()?,
            },
            ResolvedType::Builtin(BuiltinType::Decimal) => {
                let (scale, factor) = (0..=18).find_map(|scale| {
                    let power = crate::numeric::pow10(scale)?;
                    (power % number.denominator() == 0)
                        .then_some((scale, power / number.denominator()))
                })?;
                Value::Decimal {
                    mantissa: number.numerator().checked_mul(factor)?,
                    scale,
                }
            }
            ResolvedType::Builtin(BuiltinType::Boolean) => Value::Boolean(whole()? == 1),
            ResolvedType::Builtin(BuiltinType::Date) => {
                crate::numeric::checked_date(whole()?).ok()?
            }
            ResolvedType::Builtin(BuiltinType::String | BuiltinType::Id) => {
                let position = number.as_integer()?;
                Value::String(match self.encoder.literal(position) {
                    Some(text) => text.to_owned(),
                    None => format!("text{position}"),
                })
            }
            ResolvedType::Enum(enumeration) => Value::Enum {
                type_name: enumeration.name.text.clone(),
                member: enumeration
                    .members
                    .get(usize::try_from(whole()?).ok()?)?
                    .text
                    .clone(),
            },
            ResolvedType::List(entity) => Value::List {
                element: entity.name.text.clone(),
                items: Vec::new(),
            },
            ResolvedType::Entity(_) => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small deterministic generator, so a failure is reproducible.
    struct Generator(u64);

    impl Generator {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % limit as u64) as usize
        }

        fn pick(&mut self, items: &[&str]) -> String {
            items[self.below(items.len())].to_owned()
        }

        fn number(&mut self, depth: usize) -> String {
            if depth == 0 || self.below(3) == 0 {
                return self.pick(&["i.x", "i.y", "n", "0", "1", "2", "3"]);
            }
            let (left, right) = (self.number(depth - 1), self.number(depth - 1));
            match self.below(8) {
                0 | 1 => format!("({left} + {right})"),
                2 | 3 => format!("({left} - {right})"),
                4 => format!("{left} * 2"),
                5 => format!("min({left}, {right})"),
                6 => format!("max({left}, {right})"),
                _ => {
                    let mode = self.pick(&["floor", "ceil", "trunc", "half_up", "half_even"]);
                    let divisor = self.pick(&["2", "3", "-2"]);
                    format!("div_{mode}({left}, {divisor})")
                }
            }
        }

        fn predicate(&mut self) -> String {
            let (left, right) = (self.number(2), self.number(1));
            let operator = self.pick(&["==", "!=", "<", "<=", ">", ">="]);
            let first = format!("{left} {operator} {right}");
            match self.below(4) {
                0 => format!("{first} || i.f == true"),
                1 => format!("!({first})"),
                _ => first,
            }
        }
    }

    /// Every verdict on random actions is compared with running the simulator
    /// on all small inputs.
    #[test]
    fn verdicts_agree_with_exhaustive_simulation() {
        let mut generator = Generator(0x2545_f491_4f6c_dd1d);
        let mut seen: HashMap<&str, usize> = HashMap::new();
        for _ in 0..400 {
            let source = format!(
                "system T {{\n entity I {{\n x: Integer\n y: Integer\n f: Boolean\n invariant x >= 0\n }}\n action A(i: I, n: Integer) {{\n requires {}\n requires {}\n effects i.x = {}\n effects i.y += {}\n effects i.f = {}\n ensures {}\n }}\n}}\n",
                generator.predicate(),
                generator.predicate(),
                generator.number(2),
                generator.number(1),
                generator.pick(&["true", "false", "i.f"]),
                generator.predicate(),
            );
            let document = crate::parse(&source).unwrap_or_else(|e| panic!("{source}: {e:?}"));
            let mut actions = Vec::new();
            collect_actions(&document.declarations, &mut actions);
            let action = actions[0];
            let index = build_type_index(&document);
            let replay = Replay::new(&document);
            let obligations = prove_action(action, &index, &LifecycleIndex::new(), &replay);
            let Some(ResolvedType::Entity(entity)) =
                resolve_type(&action.parameters[0].type_name, &index)
            else {
                unreachable!()
            };
            let ensures = predicates(action, &[ClauseKind::Ensures])[0];
            let goals = [
                ReplayGoal::Entity {
                    parameter: "i".to_owned(),
                    invariant: &entity.invariants[0],
                },
                ReplayGoal::Action(ensures),
            ];
            for (obligation, goal) in obligations.iter().zip(&goals) {
                *seen.entry(obligation.verdict.as_str()).or_default() += 1;
                if !matches!(obligation.verdict, Verdict::Proved | Verdict::Unreachable) {
                    continue;
                }
                for x in 0..=4 {
                    for y in -4..=4 {
                        for n in -4..=4 {
                            for flag in [false, true] {
                                let state = BTreeMap::from([
                                    ("i.x".to_owned(), Value::Integer(x)),
                                    ("i.y".to_owned(), Value::Integer(y)),
                                    ("i.f".to_owned(), Value::Boolean(flag)),
                                    ("n".to_owned(), Value::Integer(n)),
                                ]);
                                assert_eq!(
                                    replay.violation(action, &state, goal),
                                    None,
                                    "{} is wrong for {state:?}\n{source}",
                                    obligation.verdict.as_str()
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(
            seen["proved"] > 50 && seen["counterexample"] > 50,
            "{seen:?}"
        );
    }
}
