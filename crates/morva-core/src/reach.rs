//! Proofs over any number of steps (DKS-1710).
//!
//! A one-step proof starts from every state the entity invariants allow, also
//! from states no run ever reaches. Here the start is an *initial state*, in
//! which the entity invariants hold and every lifecycle field is in an
//! `initial` state, followed by any number of runs of any actions.
//!
//! Proving is induction. Candidate facts are taken from the model's own
//! clauses, for example "when `state == Submitted`, `amount > 0`". A fact stays
//! only while it holds initially and every action preserves it, assuming the
//! facts that are still left. The survivors hold in every reachable state, and
//! each rule is then proved for one more step from there.
//!
//! Refuting is a bounded search for a run from an initial state. A
//! counterexample is reported only after the simulator has replayed the whole
//! run. Everything else is `Unknown`.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use crate::ast::*;
use crate::encode::{Encoder, Scope, field_of, member_position};
use crate::linear::{Formula, Linear, Outcome, Rational, Relation};
use crate::prove::{
    ActionProof, Counterexample, EncodedStep, Fact, Goal, Obligation, ProofReport, ProofScope,
    Solver, TraceArgument, TraceStep, Verdict, assignments, collect_actions, concrete, encode_step,
    entity_parameters, opaque_reason, predicates, select_action,
};
use crate::semantic::{
    BuiltinType, LifecycleIndex, ResolvedType, TypeIndex, build_type_index, collect_lifecycles,
    resolve_type,
};
use crate::simulate::{Replay, Value, constant_argument};
use crate::{Diagnostic, Span};

/// Candidate facts per entity; later candidates are not tried.
const MAX_CANDIDATES: usize = 400;
/// Steps in the longest run the counterexample search tries.
const MAX_STEPS: usize = 6;
/// Solver queries of one counterexample search.
const MAX_QUERIES: usize = 1_500;

/// Proves the obligations of every action, or of the one named `action`, for
/// every state that any sequence of runs reaches from an initial state.
pub fn prove_any_steps(
    document: &Document,
    action: Option<&str>,
) -> Result<ProofReport, Diagnostic> {
    if let Some(diagnostic) = crate::check(document).into_iter().next() {
        return Err(diagnostic);
    }
    let qualified = crate::qualified(document);
    let document = qualified.as_ref();
    let mut actions = Vec::new();
    collect_actions(&document.declarations, &mut actions);
    let selected = select_action(document, &actions, action)?;
    let index = build_type_index(document);
    let mut lifecycles = LifecycleIndex::new();
    collect_lifecycles(&document.declarations, &mut lifecycles);
    let model = Model {
        actions,
        index: &index,
        lifecycles: &lifecycles,
    };
    let replay = Replay::new(document);
    let facts = model.facts();
    Ok(ProofReport {
        scope: ProofScope::AnySteps,
        actions: model.verdicts(&facts, selected.as_deref(), &replay),
        facts: model.describe(&facts),
    })
}

struct Model<'a> {
    actions: Vec<&'a Action>,
    index: &'a TypeIndex<'a>,
    lifecycles: &'a LifecycleIndex<'a>,
}

/// "When `field == value`, `body`", or just `body`, over one entity's fields.
#[derive(Clone)]
struct Candidate<'a> {
    entity: &'a Entity,
    /// The guarding field and the whole condition on it.
    guard: Option<(String, Expr)>,
    body: Expr,
    /// Every field the candidate reads.
    fields: BTreeSet<String>,
}

fn synthetic(kind: ExprKind) -> Expr {
    Expr {
        kind,
        span: Span::default(),
    }
}

fn name_path(text: &str) -> Expr {
    synthetic(ExprKind::Path(Path {
        segments: vec![Name {
            text: text.to_owned(),
            span: Span::default(),
        }],
        span: Span::default(),
    }))
}

fn compared(field: &str, operator: BinaryOperator, value: Expr) -> Expr {
    synthetic(ExprKind::Binary {
        left: Box::new(name_path(field)),
        operator,
        right: Box::new(value),
    })
}

/// Rewrites an action expression over `parameter` into one over the fields of
/// `entity`. `renames` maps a scalar parameter to the field that stores it.
/// `None` when it reads anything else or uses arithmetic that is never solved.
fn localize(
    expression: &Expr,
    parameter: &str,
    entity: &Entity,
    action: &Action,
    renames: &HashMap<&str, &str>,
    fields: &mut BTreeSet<String>,
) -> Option<Expr> {
    if crate::analysis::is_non_linear(expression) {
        return None;
    }
    let mut inner =
        |item: &Expr| localize(item, parameter, entity, action, renames, fields).map(Box::new);
    let kind = match &expression.kind {
        ExprKind::Integer(_)
        | ExprKind::Decimal(_)
        | ExprKind::Boolean(_)
        | ExprKind::String(_) => expression.kind.clone(),
        ExprKind::Path(path) => {
            let field = match path.segments.as_slice() {
                [root, field] if root.text == parameter => field.text.as_str(),
                [single] => match renames.get(single.text.as_str()) {
                    Some(field) => field,
                    // Otherwise an enum member, unless something shadows it.
                    None => {
                        let shadowed = field_of(entity, &single.text).is_some()
                            || action
                                .parameters
                                .iter()
                                .any(|item| item.name.text == single.text);
                        return (!shadowed).then(|| name_path(&single.text));
                    }
                },
                _ => return None,
            };
            fields.insert(field.to_owned());
            return Some(name_path(field));
        }
        ExprKind::Negate(operand) => ExprKind::Negate(inner(operand)?),
        ExprKind::Not(operand) => ExprKind::Not(inner(operand)?),
        ExprKind::Arithmetic {
            left,
            operator,
            right,
        } => ExprKind::Arithmetic {
            left: inner(left)?,
            operator: *operator,
            right: inner(right)?,
        },
        ExprKind::Binary {
            left,
            operator,
            right,
        } => ExprKind::Binary {
            left: inner(left)?,
            operator: *operator,
            right: inner(right)?,
        },
        ExprKind::Or { left, right } => ExprKind::Or {
            left: inner(left)?,
            right: inner(right)?,
        },
        ExprKind::Call {
            function,
            arguments,
        } => match BuiltinFunction::from_name(&function.text)? {
            BuiltinFunction::Date | BuiltinFunction::AddDays | BuiltinFunction::DaysBetween => {
                ExprKind::Call {
                    function: function.clone(),
                    arguments: arguments
                        .iter()
                        .map(|item| inner(item).map(|item| *item))
                        .collect::<Option<_>>()?,
                }
            }
            _ => return None,
        },
        ExprKind::Aggregate { .. } | ExprKind::List(_) => return None,
    };
    Some(synthetic(kind))
}

impl<'a> Candidate<'a> {
    /// What the candidate says (`holds`) or its negation, for the instance
    /// `prefix` with the values in `state`.
    fn formula(
        &self,
        encoder: &mut Encoder<'a>,
        prefix: &str,
        state: &BTreeMap<String, Linear>,
        holds: bool,
    ) -> Formula {
        let parameters = HashMap::new();
        let scope = Scope {
            parameters: &parameters,
            entity: Some((prefix, self.entity)),
            written: state,
        };
        let body = encoder.predicate(&self.body, holds, &scope);
        match &self.guard {
            None => body,
            Some((_, guard)) => {
                let guard = encoder.predicate(guard, !holds, &scope);
                if holds {
                    Formula::Any(vec![guard, body])
                } else {
                    Formula::All(vec![guard, body])
                }
            }
        }
    }
}

/// One action with every candidate encoded before and after it.
struct Transition<'a> {
    encoder: Encoder<'a>,
    assumptions: Vec<Formula>,
    /// Candidate positions with what they say before the run.
    known: Vec<(usize, Formula)>,
    /// Candidates over written fields, with their violation after the run.
    at_risk: Vec<(usize, Formula)>,
}

impl<'a> Model<'a> {
    /// The entities some action takes, in order of first use.
    fn entities(&self) -> Vec<&'a Entity> {
        let mut entities: Vec<&'a Entity> = Vec::new();
        for action in &self.actions {
            for (_, entity) in entity_parameters(action, self.index) {
                if !entities.iter().any(|known| std::ptr::eq(*known, entity)) {
                    entities.push(entity);
                }
            }
        }
        entities
    }

    fn resolved(&self, field: &Field) -> Option<ResolvedType<'a>> {
        resolve_type(&field.type_name, self.index)
    }

    /// Whether a run may change `entity` in ways the model does not state.
    fn touched_by_opaque(&self, entity: &Entity) -> bool {
        self.actions.iter().any(|action| {
            !action.opaque_rules.is_empty()
                && entity_parameters(action, self.index)
                    .iter()
                    .any(|(_, known)| std::ptr::eq(*known, entity))
        })
    }

    fn candidates(&self, entity: &'a Entity) -> Vec<Candidate<'a>> {
        let mut bodies: Vec<(Expr, BTreeSet<String>)> = Vec::new();
        for action in &self.actions {
            for (parameter, known) in entity_parameters(action, self.index) {
                if std::ptr::eq(known, entity) {
                    self.stated_bodies(action, parameter, entity, &mut bodies);
                }
            }
        }
        let mut guards: Vec<(String, Expr)> = Vec::new();
        for field in &entity.fields {
            let name = field.name.text.as_str();
            let mut add = |operator, value| {
                bodies.push((
                    compared(name, operator, value),
                    BTreeSet::from([name.to_owned()]),
                ));
            };
            match self.resolved(field) {
                Some(ResolvedType::Enum(enumeration)) => {
                    for member in &enumeration.members {
                        // A field of that name would hide the member.
                        if field_of(entity, &member.text).is_none() {
                            let value = name_path(&member.text);
                            add(BinaryOperator::NotEqual, value.clone());
                            guards.push((
                                name.to_owned(),
                                compared(name, BinaryOperator::Equal, value),
                            ));
                        }
                    }
                }
                Some(ResolvedType::Builtin(BuiltinType::Boolean)) => {
                    for value in [false, true] {
                        let value = synthetic(ExprKind::Boolean(value));
                        add(BinaryOperator::Equal, value.clone());
                        guards.push((
                            name.to_owned(),
                            compared(name, BinaryOperator::Equal, value),
                        ));
                    }
                }
                Some(
                    ResolvedType::Builtin(BuiltinType::Integer | BuiltinType::Decimal)
                    | ResolvedType::Money(_),
                ) => {
                    let zero = synthetic(ExprKind::Integer(0));
                    add(BinaryOperator::GreaterEqual, zero.clone());
                    add(BinaryOperator::Equal, zero);
                }
                _ => {}
            }
        }
        let mut seen = BTreeSet::new();
        bodies.retain(|(body, fields)| !fields.is_empty() && seen.insert(body.to_string()));
        let mut candidates = Vec::new();
        for (body, fields) in bodies {
            candidates.push(Candidate {
                entity,
                guard: None,
                body: body.clone(),
                fields: fields.clone(),
            });
            for guard in &guards {
                if fields.len() == 1 && fields.contains(&guard.0) {
                    continue;
                }
                let mut fields = fields.clone();
                fields.insert(guard.0.clone());
                candidates.push(Candidate {
                    entity,
                    guard: Some(guard.clone()),
                    body: body.clone(),
                    fields,
                });
            }
        }
        candidates.truncate(MAX_CANDIDATES);
        candidates
    }

    /// Conditions `action` states or establishes about its `parameter`.
    fn stated_bodies(
        &self,
        action: &'a Action,
        parameter: &str,
        entity: &'a Entity,
        bodies: &mut Vec<(Expr, BTreeSet<String>)>,
    ) {
        let mut stored: HashMap<&str, &str> = HashMap::new();
        let mut equalities = Vec::new();
        for assignment in assignments(action) {
            let [root, field] = assignment.target.segments.as_slice() else {
                continue;
            };
            if root.text != parameter || assignment.operator != AssignmentOperator::Set {
                continue;
            }
            if let ExprKind::Path(path) = &assignment.value.kind
                && let [single] = path.segments.as_slice()
                && action
                    .parameters
                    .iter()
                    .any(|item| item.name.text == single.text)
            {
                stored.insert(&single.text, &field.text);
            } else {
                equalities.push((field, &assignment.value));
            }
        }
        let kinds = [
            ClauseKind::Requires,
            ClauseKind::Ensures,
            ClauseKind::Invariant,
        ];
        for expression in predicates(action, &kinds) {
            let mut fields = BTreeSet::new();
            if let Some(body) =
                localize(expression, parameter, entity, action, &stored, &mut fields)
            {
                bodies.push((body, fields));
            }
        }
        for (field, value) in equalities {
            let mut fields = BTreeSet::from([field.text.clone()]);
            if let Some(value) = localize(value, parameter, entity, action, &stored, &mut fields) {
                bodies.push((compared(&field.text, BinaryOperator::Equal, value), fields));
            }
        }
    }

    /// The constraints of an initial state of the instance `prefix`.
    fn initial(
        &self,
        encoder: &mut Encoder<'a>,
        entity: &'a Entity,
        prefix: &str,
        state: &BTreeMap<String, Linear>,
    ) -> Vec<Formula> {
        let parameters = HashMap::new();
        let scope = Scope {
            parameters: &parameters,
            entity: Some((prefix, entity)),
            written: state,
        };
        let mut formulas: Vec<_> = entity
            .invariants
            .iter()
            .map(|invariant| encoder.predicate(invariant, true, &scope))
            .collect();
        for field in &entity.fields {
            let key = (entity.name.text.as_str(), field.name.text.as_str());
            if let Some(lifecycle) = self.lifecycles.get(&key)
                && let Some(ResolvedType::Enum(enumeration)) = self.resolved(field)
            {
                let value = encoder.value(&name_path(&field.name.text), None, &scope);
                let states = lifecycle.initial_states.iter().map(|state| {
                    let position =
                        member_position(enumeration, &state.text).expect("declared member");
                    let position = Rational::integer(position).expect("small constant");
                    crate::encode::compare(&value, Relation::Zero, &Linear::constant(position))
                });
                formulas.push(Formula::Any(states.collect()));
            }
        }
        formulas
    }

    /// Rules a committed run satisfies afterwards. The simulator rejects any
    /// other run, so no later state builds on one.
    fn committed(
        &self,
        encoder: &mut Encoder<'a>,
        action: &'a Action,
        after: &BTreeMap<String, Linear>,
    ) -> Vec<Formula> {
        let parameters: HashMap<&str, &Parameter> = action
            .parameters
            .iter()
            .map(|parameter| (parameter.name.text.as_str(), parameter))
            .collect();
        let exit = Scope {
            parameters: &parameters,
            entity: None,
            written: after,
        };
        let mut formulas: Vec<_> =
            predicates(action, &[ClauseKind::Invariant, ClauseKind::Ensures])
                .into_iter()
                .map(|expression| encoder.predicate(expression, true, &exit))
                .collect();
        for (parameter, entity) in entity_parameters(action, self.index) {
            let parameters = HashMap::new();
            let scope = Scope {
                parameters: &parameters,
                entity: Some((parameter, entity)),
                written: after,
            };
            for invariant in &entity.invariants {
                formulas.push(encoder.predicate(invariant, true, &scope));
            }
        }
        formulas
    }

    /// The largest set of candidates that hold initially and that every
    /// action preserves together, without the ones that add nothing.
    fn facts(&self) -> Vec<Candidate<'a>> {
        let mut candidates = Vec::new();
        for entity in self.entities() {
            // An opaque rule may change anything, so nothing is known.
            if self.touched_by_opaque(entity) {
                continue;
            }
            let state = BTreeMap::new();
            for candidate in self.candidates(entity) {
                let mut encoder = Encoder::new(self.index);
                let mut assumptions = self.initial(&mut encoder, entity, "it", &state);
                assumptions.push(candidate.formula(&mut encoder, "it", &state, false));
                let solver = Solver {
                    encoder: &encoder,
                    assumptions: &assumptions,
                };
                if solver.query(None, false) == Outcome::Unsat {
                    candidates.push(candidate);
                }
            }
        }
        let transitions: Vec<_> = self
            .actions
            .iter()
            .filter(|action| action.opaque_rules.is_empty())
            .map(|action| self.transition(action, &candidates))
            .collect();
        let mut alive = vec![true; candidates.len()];
        loop {
            let mut changed = false;
            for transition in &transitions {
                for (position, broken) in &transition.at_risk {
                    if !alive[*position] {
                        continue;
                    }
                    let mut assumptions = transition.assumptions.clone();
                    assumptions.extend(
                        transition
                            .known
                            .iter()
                            .filter(|(known, _)| alive[*known])
                            .map(|(_, formula)| formula.clone()),
                    );
                    let solver = Solver {
                        encoder: &transition.encoder,
                        assumptions: &assumptions,
                    };
                    match solver.query(Some(broken), false) {
                        Outcome::Unsat => {}
                        Outcome::Unknown => {
                            alive[*position] = false;
                            changed = true;
                        }
                        // One solution often breaks several candidates.
                        Outcome::Sat(solution) => {
                            alive[*position] = false;
                            changed = true;
                            for (other, broken) in &transition.at_risk {
                                if broken.holds(&solution) == Some(true) {
                                    alive[*other] = false;
                                }
                            }
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let mut alive = alive.into_iter();
        candidates.retain(|_| alive.next() == Some(true));
        self.without_redundant(candidates)
    }

    fn transition(&self, action: &'a Action, candidates: &[Candidate<'a>]) -> Transition<'a> {
        let mut encoder = Encoder::new(self.index);
        let before = BTreeMap::new();
        let step = encode_step(&mut encoder, action, self.index, self.lifecycles, &before);
        let mut assumptions = step.assumptions;
        assumptions.extend(self.committed(&mut encoder, action, &step.written));
        let written: BTreeSet<String> = assignments(action)
            .into_iter()
            .map(|assignment| assignment.target.display())
            .collect();
        let mut known = Vec::new();
        let mut at_risk = Vec::new();
        for (parameter, entity) in entity_parameters(action, self.index) {
            let mut guards = HashMap::new();
            for (position, candidate) in candidates.iter().enumerate() {
                if !std::ptr::eq(candidate.entity, entity) {
                    continue;
                }
                if let Some(formula) = self.known_before(
                    candidate,
                    parameter,
                    &before,
                    &mut encoder,
                    &assumptions,
                    &mut guards,
                ) {
                    known.push((position, formula));
                }
                if candidate
                    .fields
                    .iter()
                    .any(|field| written.contains(&format!("{parameter}.{field}")))
                {
                    let broken = candidate.formula(&mut encoder, parameter, &step.written, false);
                    at_risk.push((position, broken));
                }
            }
        }
        Transition {
            encoder,
            assumptions,
            known,
            at_risk,
        }
    }

    /// What `candidate` contributes before a run. `requires` often settles the
    /// guard; using that keeps the solver from splitting on it every time.
    fn known_before(
        &self,
        candidate: &Candidate<'a>,
        parameter: &str,
        before: &BTreeMap<String, Linear>,
        encoder: &mut Encoder<'a>,
        assumptions: &[Formula],
        guards: &mut HashMap<String, Option<bool>>,
    ) -> Option<Formula> {
        let Some((_, guard)) = &candidate.guard else {
            return Some(candidate.formula(encoder, parameter, before, true));
        };
        let settled = *guards.entry(guard.to_string()).or_insert_with(|| {
            let condition = Candidate {
                guard: None,
                body: guard.clone(),
                ..candidate.clone()
            };
            [true, false].into_iter().find(|holds| {
                let opposite = condition.formula(encoder, parameter, before, !holds);
                let solver = Solver {
                    encoder,
                    assumptions,
                };
                solver.query(Some(&opposite), false) == Outcome::Unsat
            })
        });
        match settled {
            Some(false) => None,
            Some(true) => {
                let body = Candidate {
                    guard: None,
                    ..candidate.clone()
                };
                Some(body.formula(encoder, parameter, before, true))
            }
            None => Some(candidate.formula(encoder, parameter, before, true)),
        }
    }

    /// Drops facts that the invariants and the remaining facts imply. The
    /// conjunction stays the same, so it is still preserved by every action.
    fn without_redundant(&self, facts: Vec<Candidate<'a>>) -> Vec<Candidate<'a>> {
        let mut kept = vec![true; facts.len()];
        let state = BTreeMap::new();
        for entity in self.entities() {
            let mut encoder = Encoder::new(self.index);
            let parameters = HashMap::new();
            let scope = Scope {
                parameters: &parameters,
                entity: Some(("it", entity)),
                written: &state,
            };
            let invariants: Vec<_> = entity
                .invariants
                .iter()
                .map(|invariant| encoder.predicate(invariant, true, &scope))
                .collect();
            let own: Vec<_> = facts
                .iter()
                .enumerate()
                .filter(|(_, fact)| std::ptr::eq(fact.entity, entity))
                .map(|(position, fact)| {
                    let holds = fact.formula(&mut encoder, "it", &state, true);
                    let fails = fact.formula(&mut encoder, "it", &state, false);
                    (position, holds, fails)
                })
                .collect();
            // Guarded facts come after the plain ones and go first.
            for (position, _, fails) in own.iter().rev() {
                let mut assumptions = invariants.clone();
                assumptions.extend(
                    own.iter()
                        .filter(|(other, _, _)| other != position && kept[*other])
                        .map(|(_, holds, _)| holds.clone()),
                );
                let solver = Solver {
                    encoder: &encoder,
                    assumptions: &assumptions,
                };
                if solver.query(Some(fails), false) == Outcome::Unsat {
                    kept[*position] = false;
                }
            }
        }
        let mut kept = kept.into_iter();
        facts
            .into_iter()
            .filter(|_| kept.next() == Some(true))
            .collect()
    }

    /// Facts as text; those that differ only in the guard share one entry.
    fn describe(&self, facts: &[Candidate<'a>]) -> Vec<Fact> {
        let mut described: Vec<Fact> = Vec::new();
        for fact in facts {
            let entity = fact.entity.name.text.clone();
            let holds = fact.body.to_string();
            let when = fact.guard.as_ref().map(|(_, guard)| guard.to_string());
            match described.iter_mut().find(|known| {
                known.entity == entity && known.holds == holds && !known.when.is_empty()
            }) {
                Some(known) if when.is_some() => known.when.extend(when),
                _ => described.push(Fact {
                    entity,
                    when: when.into_iter().collect(),
                    holds,
                }),
            }
        }
        described
    }

    fn verdicts(
        &self,
        facts: &[Candidate<'a>],
        selected: Option<&str>,
        replay: &Replay<'a>,
    ) -> Vec<ActionProof> {
        let mut proofs = Vec::new();
        let mut open: BTreeMap<(usize, usize), Vec<String>> = BTreeMap::new();
        for (number, action) in self.actions.iter().enumerate() {
            if selected.is_some_and(|name| name != action.name.text) {
                continue;
            }
            let mut encoder = Encoder::new(self.index);
            let before = BTreeMap::new();
            let EncodedStep {
                mut assumptions,
                goals,
                ..
            } = encode_step(&mut encoder, action, self.index, self.lifecycles, &before);
            for (parameter, entity) in entity_parameters(action, self.index) {
                let mut guards = HashMap::new();
                for fact in facts {
                    if std::ptr::eq(fact.entity, entity)
                        && let Some(formula) = self.known_before(
                            fact,
                            parameter,
                            &before,
                            &mut encoder,
                            &assumptions,
                            &mut guards,
                        )
                    {
                        assumptions.push(formula);
                    }
                }
            }
            let solver = Solver {
                encoder: &encoder,
                assumptions: &assumptions,
            };
            let unreachable = !goals.is_empty() && solver.refuted(None);
            let obligations = goals
                .into_iter()
                .enumerate()
                .map(|(position, goal)| {
                    let verdict = if let Some(rule) = action.opaque_rules.first() {
                        Verdict::Unknown {
                            reasons: vec![opaque_reason(rule)],
                        }
                    } else if unreachable {
                        Verdict::Unreachable
                    } else if solver.refuted(Some(&goal.broken)) {
                        Verdict::Proved
                    } else {
                        let mut reasons = solver.unmodeled(&goal.broken);
                        if solver.query(Some(&goal.broken), true) == Outcome::Unknown {
                            reasons.push("the static solver reached its limit".to_owned());
                        }
                        open.insert((number, position), reasons.clone());
                        Verdict::Unknown { reasons }
                    };
                    Obligation {
                        kind: goal.kind,
                        span: goal.span,
                        verdict,
                    }
                })
                .collect();
            proofs.push((
                number,
                ActionProof {
                    action: action.name.text.clone(),
                    span: action.name.span,
                    obligations,
                },
            ));
        }
        let (mut found, depth) = self.search(open.keys().copied().collect(), replay);
        for (number, proof) in &mut proofs {
            for (position, obligation) in proof.obligations.iter_mut().enumerate() {
                let Some(mut reasons) = open.remove(&(*number, position)) else {
                    continue;
                };
                obligation.verdict = match found.remove(&(*number, position)) {
                    Some(trace) => Verdict::Counterexample(trace),
                    None => {
                        let entities = entity_parameters(self.actions[*number], self.index);
                        if entities
                            .iter()
                            .any(|(_, entity)| self.touched_by_opaque(entity))
                        {
                            reasons.push(
                                "an action with an opaque rule may change the same entities"
                                    .to_owned(),
                            );
                        }
                        reasons.push(format!(
                            "no proof was found, and a search of runs of up to {depth} steps from an initial state found no violation"
                        ));
                        Verdict::Unknown { reasons }
                    }
                };
            }
        }
        proofs.into_iter().map(|(_, proof)| proof).collect()
    }
}

/// A run under construction: the constraints of its steps so far.
struct Prefix<'a> {
    encoder: Encoder<'a>,
    assumptions: Vec<Formula>,
    /// Current values by `instance.field`.
    state: BTreeMap<String, Linear>,
    /// Instances in use per position in [`Pool::entities`].
    used: Vec<usize>,
    /// Action positions, each with one instance name per entity parameter.
    steps: Vec<(usize, Vec<String>)>,
}

/// The instances a searched run may use: one more per entity than any action
/// takes at once, so that a later step can also name a different one.
struct Pool<'a> {
    entities: Vec<(&'a Entity, Vec<String>)>,
}

impl<'a> Pool<'a> {
    fn new(model: &Model<'a>) -> Self {
        let mut taken = BTreeSet::new();
        let entities = model
            .entities()
            .into_iter()
            .map(|entity| {
                let size = model
                    .actions
                    .iter()
                    .map(|action| {
                        entity_parameters(action, model.index)
                            .iter()
                            .filter(|(_, known)| std::ptr::eq(*known, entity))
                            .count()
                    })
                    .max()
                    .unwrap_or(0)
                    + 1;
                let text = entity.name.text.as_str();
                let base = text.rsplit('.').next().unwrap_or(text).to_lowercase();
                let names = (1..=size)
                    .map(|number| {
                        let mut name = format!("{base}{number}");
                        while !taken.insert(name.clone()) {
                            name.push('_');
                        }
                        name
                    })
                    .collect();
                (entity, names)
            })
            .collect();
        Self { entities }
    }

    fn position(&self, entity: &Entity) -> usize {
        self.entities
            .iter()
            .position(|(known, _)| std::ptr::eq(*known, entity))
            .expect("the pool covers every entity parameter")
    }

    /// Every way to pick different instances for `parameters`. A new instance
    /// is always the next unused one, because unused instances are alike.
    fn choices(&self, parameters: &[(&str, &'a Entity)], used: &[usize]) -> Vec<Vec<String>> {
        let mut choices = vec![(Vec::new(), used.to_vec())];
        for (_, entity) in parameters {
            let position = self.position(entity);
            let names = &self.entities[position].1;
            let mut extended = Vec::new();
            for (picked, used) in &choices {
                for (number, name) in names.iter().enumerate().take(used[position] + 1) {
                    if picked.contains(name) {
                        continue;
                    }
                    let mut picked: Vec<String> = picked.clone();
                    picked.push(name.clone());
                    let mut used = used.clone();
                    used[position] = used[position].max(number + 1);
                    extended.push((picked, used));
                }
            }
            choices = extended;
        }
        choices.into_iter().map(|(picked, _)| picked).collect()
    }
}

type Found = HashMap<(usize, usize), Counterexample>;

/// The solver's name for a scalar argument of step `step`.
fn argument_path(step: usize, parameter: &str) -> String {
    format!("#{step}.{parameter}")
}

impl<'a> Model<'a> {
    /// Searches runs from an initial state, shortest first, for violations of
    /// the `open` obligations (action and goal position). Also returns the
    /// length up to which every run over the pool was considered.
    fn search(&self, mut open: BTreeSet<(usize, usize)>, replay: &Replay<'a>) -> (Found, usize) {
        let pool = Pool::new(self);
        let mut found = Found::new();
        let mut queries = 0;
        let mut queue = VecDeque::from([Prefix {
            encoder: Encoder::new(self.index),
            assumptions: Vec::new(),
            state: BTreeMap::new(),
            used: vec![0; pool.entities.len()],
            steps: Vec::new(),
        }]);
        while let Some(prefix) = queue.pop_front() {
            for (number, action) in self.actions.iter().enumerate() {
                if !action.opaque_rules.is_empty() {
                    continue;
                }
                let parameters = entity_parameters(action, self.index);
                for instances in pool.choices(&parameters, &prefix.used) {
                    if open.is_empty() {
                        return (found, MAX_STEPS);
                    }
                    if queries >= MAX_QUERIES {
                        return (found, prefix.steps.len());
                    }
                    let (mut next, goals) = self.extend(&prefix, number, &instances, &pool);
                    for (position, goal) in goals.iter().enumerate() {
                        if !open.contains(&(number, position)) {
                            continue;
                        }
                        let solver = Solver {
                            encoder: &next.encoder,
                            assumptions: &next.assumptions,
                        };
                        queries += 1;
                        if let Outcome::Sat(solution) = solver.query(Some(&goal.broken), false)
                            && let Some(trace) =
                                self.replayed(&next, &solution, goal, &pool, replay)
                        {
                            found.insert((number, position), trace);
                            open.remove(&(number, position));
                        }
                    }
                    if next.steps.len() == MAX_STEPS {
                        continue;
                    }
                    self.commit(&mut next, number, &instances);
                    let solver = Solver {
                        encoder: &next.encoder,
                        assumptions: &next.assumptions,
                    };
                    queries += 1;
                    if solver.query(None, false) != Outcome::Unsat {
                        queue.push_back(next);
                    }
                }
            }
        }
        (found, MAX_STEPS)
    }

    /// `prefix` followed by one more run, up to but without its final checks,
    /// which are the returned goals.
    fn extend(
        &self,
        prefix: &Prefix<'a>,
        number: usize,
        instances: &[String],
        pool: &Pool<'a>,
    ) -> (Prefix<'a>, Vec<Goal<'a>>) {
        let action = self.actions[number];
        let mut encoder = prefix.encoder.clone();
        let mut assumptions = prefix.assumptions.clone();
        let mut state = prefix.state.clone();
        let mut used = prefix.used.clone();
        let mut before = BTreeMap::new();
        for ((parameter, entity), instance) in
            entity_parameters(action, self.index).iter().zip(instances)
        {
            let position = pool.position(entity);
            let known = pool.entities[position]
                .1
                .iter()
                .position(|name| name == instance)
                .expect("an instance of the pool");
            if known >= used[position] {
                used[position] = known + 1;
                for field in &entity.fields {
                    if let Some(resolved) = self.scalar(&field.type_name) {
                        let path = format!("{instance}.{}", field.name.text);
                        let value = encoder.read(&path, resolved);
                        state.insert(path, value);
                    }
                }
                assumptions.extend(self.initial(&mut encoder, entity, instance, &state));
            }
            for field in &entity.fields {
                let field = &field.name.text;
                if let Some(value) = state.get(&format!("{instance}.{field}")) {
                    before.insert(format!("{parameter}.{field}"), value.clone());
                }
            }
        }
        for parameter in &action.parameters {
            if let Some(resolved) = self.scalar(&parameter.type_name) {
                let name = &parameter.name.text;
                let path = argument_path(prefix.steps.len(), name);
                before.insert(name.clone(), encoder.read(&path, resolved));
            }
        }
        let step = encode_step(&mut encoder, action, self.index, self.lifecycles, &before);
        assumptions.extend(step.assumptions);
        for ((parameter, entity), instance) in
            entity_parameters(action, self.index).iter().zip(instances)
        {
            for field in &entity.fields {
                let field = &field.name.text;
                if let Some(value) = step.written.get(&format!("{parameter}.{field}")) {
                    state.insert(format!("{instance}.{field}"), value.clone());
                }
            }
        }
        for (name, value) in step.written {
            if !name.contains('.') {
                state.insert(argument_path(prefix.steps.len(), &name), value);
            }
        }
        let mut steps = prefix.steps.clone();
        steps.push((number, instances.to_vec()));
        (
            Prefix {
                encoder,
                assumptions,
                state,
                used,
                steps,
            },
            step.goals,
        )
    }

    /// Adds that the last run passed its final checks.
    fn commit(&self, prefix: &mut Prefix<'a>, number: usize, instances: &[String]) {
        let action = self.actions[number];
        let mut after = BTreeMap::new();
        for ((parameter, entity), instance) in
            entity_parameters(action, self.index).iter().zip(instances)
        {
            for field in &entity.fields {
                let field = &field.name.text;
                if let Some(value) = prefix.state.get(&format!("{instance}.{field}")) {
                    after.insert(format!("{parameter}.{field}"), value.clone());
                }
            }
        }
        for parameter in &action.parameters {
            let name = &parameter.name.text;
            let path = argument_path(prefix.steps.len() - 1, name);
            if let Some(value) = prefix.state.get(&path) {
                after.insert(name.clone(), value.clone());
            }
        }
        let formulas = self.committed(&mut prefix.encoder, action, &after);
        prefix.assumptions.extend(formulas);
    }

    fn scalar(&self, type_name: &Name) -> Option<ResolvedType<'a>> {
        resolve_type(type_name, self.index)
            .filter(|resolved| !matches!(resolved, ResolvedType::Entity(_) | ResolvedType::List(_)))
    }

    /// Turns a solution into a concrete run and keeps it only when the
    /// simulator agrees with every step of it.
    fn replayed(
        &self,
        prefix: &Prefix<'a>,
        solution: &[Rational],
        goal: &Goal<'a>,
        pool: &Pool<'a>,
        replay: &Replay<'a>,
    ) -> Option<Counterexample> {
        let value_at = |path: &str, resolved| {
            let number = prefix
                .encoder
                .variable_of(path)
                .map_or(Rational::ZERO, |variable| solution[variable]);
            concrete(&prefix.encoder, number, resolved)
        };
        let mut state = BTreeMap::new();
        for ((entity, names), used) in pool.entities.iter().zip(&prefix.used) {
            for name in &names[..*used] {
                for field in &entity.fields {
                    let resolved = self.resolved(field)?;
                    if !matches!(resolved, ResolvedType::Entity(_)) {
                        let path = format!("{name}.{}", field.name.text);
                        let value = value_at(&path, resolved)?;
                        state.insert(path, value);
                    }
                }
            }
        }
        let mut runs = Vec::new();
        let mut steps = Vec::new();
        for (position, (number, instances)) in prefix.steps.iter().enumerate() {
            let action = self.actions[*number];
            let mut instances = instances.iter();
            let mut arguments = Vec::new();
            let mut shown = Vec::new();
            for parameter in &action.parameters {
                let name = parameter.name.text.clone();
                match self.scalar(&parameter.type_name) {
                    Some(resolved) => {
                        let value: Value = value_at(&argument_path(position, &name), resolved)?;
                        arguments.push(constant_argument(&value)?);
                        shown.push((name, TraceArgument::Value(value)));
                    }
                    None => {
                        let instance = instances.next()?.clone();
                        arguments.push(RunArgument::Instance(Name {
                            text: instance.clone(),
                            span: Span::default(),
                        }));
                        shown.push((name, TraceArgument::Instance(instance)));
                    }
                }
            }
            runs.push(Run {
                action: action.name.clone(),
                arguments,
                span: Span::default(),
            });
            steps.push(TraceStep {
                action: action.name.text.clone(),
                arguments: shown,
                changes: Vec::new(),
            });
        }
        let changes = replay.trace(&state, &runs, &goal.replay)?;
        for (step, changes) in steps.iter_mut().zip(changes) {
            step.changes = changes;
        }
        // Values no rule of the run looks at would only be noise.
        let mut relevant = BTreeSet::new();
        goal.broken.variables(&mut relevant);
        for formula in prefix.assumptions.iter().chain(&prefix.encoder.definitions) {
            formula.variables(&mut relevant);
        }
        state.retain(|path, _| {
            prefix
                .encoder
                .variable_of(path)
                .is_some_and(|variable| relevant.contains(&variable))
                || steps
                    .iter()
                    .any(|step| step.changes.iter().any(|change| change.path == *path))
        });
        Some(Counterexample {
            state,
            changes: steps.last()?.changes.clone(),
            steps,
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

        fn condition(&mut self, two: bool) -> String {
            let left = self.pick(if two {
                &["i.x", "n", "j.x", "i.x + j.x"]
            } else {
                &["i.x", "n", "i.x + n"]
            });
            let operator = self.pick(&["==", "!=", "<", "<=", ">", ">="]);
            let right = self.pick(&["0", "1", "n"]);
            let first = format!("{left} {operator} {right}");
            match self.below(5) {
                0 => format!("{first} || i.f == true"),
                1 => "i.f == false".to_owned(),
                _ => first,
            }
        }

        fn action(&mut self, name: &str, two: bool) -> String {
            let mut text = format!(
                "action {name}(i: I, {}n: Integer) {{\n",
                if two { "j: I, " } else { "" }
            );
            let states = ["A", "B", "C"];
            if self.below(5) > 0 {
                text += &format!("requires i.s == {}\n", self.pick(&states));
            }
            for _ in 0..self.below(3) {
                text += &format!("requires {}\n", self.condition(two));
            }
            if self.below(4) > 0 {
                text += &format!("effects i.s = {}\n", self.pick(&states));
            }
            let effects: &[&str] = if two {
                &["i.x = n", "i.x += n", "j.x -= n", "j.x = i.x", "j.f = i.f"]
            } else {
                &[
                    "i.x = n",
                    "i.x += n",
                    "i.x -= 1",
                    "i.f = true",
                    "i.f = false",
                ]
            };
            for _ in 0..1 + self.below(2) {
                text += &format!("effects {}\n", self.pick(effects));
            }
            if self.below(2) == 0 {
                text += &format!("ensures {}\n", self.condition(two));
            }
            text + "}\n"
        }
    }

    /// Checks every verdict and fact on random models against every state the
    /// simulator reaches from small initial states.
    fn compare_with_exploration(seed: u64, models: usize, two: bool, width: i64) {
        let mut generator = Generator(seed);
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let mut gained = 0;
        let mut facts_seen = 0;
        for _ in 0..models {
            let source = format!(
                "system T {{\nenum S {{\nA\nB\nC\n}}\nentity I {{\ns: S\nx: Integer\nf: Boolean\n{}}}\nlifecycle L for I.s {{\ninitial A\nfinal C\nA -> B\nB -> C\n}}\n{}{}{}}}\n",
                generator.pick(&["", "invariant x >= 0\n"]),
                generator.action("P", false),
                generator.action("Q", false),
                generator.action("R", two),
            );
            let document = crate::parse(&source).unwrap_or_else(|e| panic!("{source}: {e:?}"));
            if !crate::check(&document).is_empty() {
                continue;
            }
            let one_step = crate::prove(&document, None).unwrap();
            let report = prove_any_steps(&document, None).unwrap();
            for (before, after) in one_step.actions.iter().zip(&report.actions) {
                for (before, after) in before.obligations.iter().zip(&after.obligations) {
                    *seen.entry(after.verdict.as_str()).or_default() += 1;
                    if before.verdict == Verdict::Proved {
                        assert!(
                            matches!(after.verdict, Verdict::Proved | Verdict::Unreachable),
                            "{source}"
                        );
                    } else if after.verdict == Verdict::Proved {
                        gained += 1;
                    }
                }
            }

            let index = build_type_index(&document);
            let mut lifecycles = LifecycleIndex::new();
            collect_lifecycles(&document.declarations, &mut lifecycles);
            let mut actions = Vec::new();
            collect_actions(&document.declarations, &mut actions);
            let model = Model {
                actions,
                index: &index,
                lifecycles: &lifecycles,
            };
            let facts = model.facts();
            facts_seen += facts.len();
            let replay = Replay::new(&document);
            let goals: Vec<_> = model
                .actions
                .iter()
                .map(|action| {
                    let mut encoder = Encoder::new(&index);
                    let before = BTreeMap::new();
                    encode_step(&mut encoder, action, &index, &lifecycles, &before).goals
                })
                .collect();
            let instances: &[&str] = if two { &["a", "b"] } else { &["a"] };

            let mut states = vec![BTreeMap::new()];
            for instance in instances {
                let mut extended = Vec::new();
                for state in &states {
                    for x in -1..=1 {
                        for flag in [false, true] {
                            let mut state = state.clone();
                            state.insert(
                                format!("{instance}.s"),
                                Value::Enum {
                                    type_name: "S".to_owned(),
                                    member: "A".to_owned(),
                                },
                            );
                            state.insert(format!("{instance}.x"), Value::Integer(x));
                            state.insert(format!("{instance}.f"), Value::Boolean(flag));
                            if x >= 0 || !source.contains("invariant") {
                                extended.push(state);
                            }
                        }
                    }
                }
                states = extended;
            }
            let key = |state: &BTreeMap<String, Value>| {
                state.values().map(ToString::to_string).collect::<Vec<_>>()
            };
            let mut visited: BTreeSet<_> = states.iter().map(key).collect();
            while let Some(state) = states.pop() {
                for instance in instances {
                    for fact in &facts {
                        let mut encoder = Encoder::new(&index);
                        let values = numbers(&state);
                        let formula = fact.formula(&mut encoder, instance, &values, true);
                        assert_eq!(formula.holds(&[]), Some(true), "{state:?}\n{source}");
                    }
                }
                for ((action, proof), goals) in
                    model.actions.iter().zip(&report.actions).zip(&goals)
                {
                    let takes_two = action.parameters.len() == 3;
                    for picked in instances {
                        let other = if *picked == "a" { "b" } else { "a" };
                        for n in -width.min(2)..=width.min(2) {
                            let mut names = vec![("i", *picked)];
                            if takes_two {
                                names.push(("j", other));
                            }
                            let run = run(action, &names, n);
                            let named = seen_by(&state, &names, n);
                            for (goal, item) in goals.iter().zip(&proof.obligations) {
                                if matches!(item.verdict, Verdict::Proved | Verdict::Unreachable) {
                                    assert_eq!(
                                        replay.violation(action, &named, &goal.replay),
                                        None,
                                        "{} is wrong for {named:?}\n{source}",
                                        item.verdict.as_str()
                                    );
                                }
                            }
                            let Some(next) = replay.committed(&state, &run) else {
                                continue;
                            };
                            assert!(
                                proof
                                    .obligations
                                    .iter()
                                    .all(|item| item.verdict != Verdict::Unreachable),
                                "{named:?}\n{source}"
                            );
                            let small = next.values().all(
                                |value| !matches!(value, Value::Integer(x) if x.abs() > width),
                            );
                            if small && visited.insert(key(&next)) {
                                states.push(next);
                            }
                        }
                    }
                }
            }
        }
        assert!(
            seen["proved"] > models / 4 && seen["counterexample"] > models / 4,
            "{seen:?}"
        );
        assert!(
            gained > 0 && facts_seen > models / 8,
            "{gained} {facts_seen}"
        );
    }

    fn numbers(state: &BTreeMap<String, Value>) -> BTreeMap<String, Linear> {
        state
            .iter()
            .map(|(path, value)| {
                let number = match value {
                    Value::Integer(value) => i128::from(*value),
                    Value::Boolean(value) => i128::from(*value),
                    Value::Enum { member, .. } => {
                        "ABC".find(member.as_str()).expect("a member") as i128
                    }
                    _ => unreachable!("not in this model"),
                };
                let number = Rational::integer(number).expect("small");
                (path.clone(), Linear::constant(number))
            })
            .collect()
    }

    fn run(action: &Action, names: &[(&str, &str)], n: i64) -> Run {
        let mut arguments: Vec<_> = names
            .iter()
            .map(|(_, instance)| {
                RunArgument::Instance(Name {
                    text: (*instance).to_owned(),
                    span: Span::default(),
                })
            })
            .collect();
        arguments.push(constant_argument(&Value::Integer(n)).expect("a constant"));
        Run {
            action: action.name.clone(),
            arguments,
            span: Span::default(),
        }
    }

    /// The state as one run of an action sees it, keyed by parameter.
    fn seen_by(
        state: &BTreeMap<String, Value>,
        names: &[(&str, &str)],
        n: i64,
    ) -> BTreeMap<String, Value> {
        let mut named = BTreeMap::from([("n".to_owned(), Value::Integer(n))]);
        for (parameter, instance) in names {
            for field in ["s", "x", "f"] {
                named.insert(
                    format!("{parameter}.{field}"),
                    state[&format!("{instance}.{field}")].clone(),
                );
            }
        }
        named
    }

    #[test]
    fn verdicts_agree_with_exploring_one_instance() {
        compare_with_exploration(0x2545_f491_4f6c_dd1d, 400, false, 4);
    }

    #[test]
    fn verdicts_agree_with_exploring_two_instances() {
        compare_with_exploration(0x9e37_79b9_7f4a_7c15, 40, true, 1);
    }
}
