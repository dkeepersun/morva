//! Translates checked expressions into linear formulas (DKS-1642, DKS-1643).
//!
//! Every translation is an over-approximation: a formula allows at least the
//! states its expression allows. Whatever the linear core must not or cannot
//! reason about (non-linear arithmetic, lists, `business_date`) becomes a
//! fresh variable without any constraint, so no fact is ever derived from it.
//! A refutation of the translated formulas is therefore a refutation of the
//! original expressions.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::ast::*;
use crate::linear::{Constraint, Formula, Linear, Rational, Relation, Variable};
use crate::semantic::{BuiltinType, ResolvedType, TypeIndex, operand_type, resolve_type};

/// Names visible to one expression.
pub(crate) struct Scope<'s> {
    pub(crate) parameters: &'s HashMap<&'s str, &'s Parameter>,
    /// The instance prefix and entity whose bare field names are visible,
    /// inside an entity invariant.
    pub(crate) entity: Option<(&'s str, &'s Entity)>,
    /// Current value of every path an effect has written.
    pub(crate) written: &'s BTreeMap<String, Linear>,
}

#[derive(Clone)]
pub(crate) struct Encoder<'a> {
    index: &'a TypeIndex<'a>,
    integer: Vec<bool>,
    paths: BTreeMap<String, Variable>,
    names: HashMap<Variable, String>,
    literals: Vec<String>,
    /// Facts that define auxiliary variables or the values of a finite type.
    pub(crate) definitions: Vec<Formula>,
    /// 64-bit and calendar ranges, true of every value a run can hold.
    pub(crate) ranges: Vec<Formula>,
    /// Why a variable stands for an expression that is not reasoned about.
    unmodeled: BTreeMap<Variable, &'static str>,
}

const NON_LINEAR: &str = "non-linear arithmetic is simulated but never statically solved";
const LIST: &str = "list aggregates and quantifiers are simulated but never statically solved";
const FUNCTION: &str = "this function is simulated but not statically solved";
const TOO_LARGE: &str = "a constant is too large for static solving";
const NESTED: &str = "only scalar parameters and direct entity fields are statically solved";

/// `left <relation> right`. An overflow leaves the formula unconstrained.
pub(crate) fn compare(left: &Linear, relation: Relation, right: &Linear) -> Formula {
    left.subtract(right)
        .and_then(|difference| Constraint::new(&difference, relation))
        .map_or(Formula::Constant(true), Formula::Atom)
}

fn whole(value: i128) -> Linear {
    Linear::constant(Rational::integer(value).expect("small constant"))
}

impl<'a> Encoder<'a> {
    pub(crate) fn new(index: &'a TypeIndex<'a>) -> Self {
        Self {
            index,
            integer: Vec::new(),
            paths: BTreeMap::new(),
            names: HashMap::new(),
            literals: Vec::new(),
            definitions: Vec::new(),
            ranges: Vec::new(),
            unmodeled: BTreeMap::new(),
        }
    }

    /// Which variables only take integer values.
    pub(crate) fn integer(&self) -> &[bool] {
        &self.integer
    }

    /// The variable holding the pre-state value of `path`, if it was read.
    pub(crate) fn variable_of(&self, path: &str) -> Option<Variable> {
        self.paths.get(path).copied()
    }

    /// The path a variable stands for; auxiliary variables have none.
    pub(crate) fn path_of(&self, variable: Variable) -> Option<&str> {
        self.names.get(&variable).map(String::as_str)
    }

    pub(crate) fn literal(&self, position: i128) -> Option<&str> {
        self.literals
            .get(usize::try_from(position).ok()?)
            .map(String::as_str)
    }

    /// Reasons attached to any of `variables`, in a stable order.
    pub(crate) fn unmodeled(&self, variables: &BTreeSet<Variable>) -> Vec<String> {
        let reasons: BTreeSet<_> = variables
            .iter()
            .filter_map(|variable| self.unmodeled.get(variable))
            .collect();
        reasons.into_iter().map(|item| (*item).to_owned()).collect()
    }

    fn fresh(&mut self, integer: bool) -> Variable {
        self.integer.push(integer);
        self.integer.len() - 1
    }

    fn unknown(&mut self, reason: &'static str) -> Linear {
        let variable = self.fresh(false);
        self.unmodeled.insert(variable, reason);
        Linear::variable(variable)
    }

    pub(crate) fn or_unknown(&mut self, value: Option<Linear>) -> Linear {
        value.unwrap_or_else(|| self.unknown(TOO_LARGE))
    }

    fn within(value: &Linear, least: i128, most: i128) -> Formula {
        Formula::All(vec![
            compare(&whole(least), Relation::AtMost, value),
            compare(value, Relation::AtMost, &whole(most)),
        ])
    }

    /// The range every run-time value of `resolved` lies in, if it has one.
    pub(crate) fn range(value: &Linear, resolved: ResolvedType<'_>) -> Option<Formula> {
        match resolved {
            ResolvedType::Builtin(BuiltinType::Integer) | ResolvedType::Money(_) => Some(
                Self::within(value, i128::from(i64::MIN), i128::from(i64::MAX)),
            ),
            ResolvedType::Builtin(BuiltinType::Date) => {
                let day = |year, month, day| {
                    i128::from(crate::numeric::days_from_civil(year, month, day).expect("valid"))
                };
                Some(Self::within(value, day(1, 1, 1), day(9999, 12, 31)))
            }
            _ => None,
        }
    }

    /// The pre-state value of a scalar path.
    pub(crate) fn read(&mut self, path: &str, resolved: ResolvedType<'_>) -> Linear {
        if let Some(variable) = self.paths.get(path) {
            return Linear::variable(*variable);
        }
        let members = match resolved {
            ResolvedType::Entity(_) | ResolvedType::List(_) => return self.unknown(NESTED),
            ResolvedType::Builtin(BuiltinType::Boolean) => Some(2),
            ResolvedType::Enum(enumeration) if !enumeration.members.is_empty() => {
                Some(enumeration.members.len())
            }
            _ => None,
        };
        let variable = self.fresh(resolved != ResolvedType::Builtin(BuiltinType::Decimal));
        self.paths.insert(path.to_owned(), variable);
        self.names.insert(variable, path.to_owned());
        let value = Linear::variable(variable);
        if let Some(members) = members {
            self.definitions
                .push(Self::within(&value, 0, members as i128 - 1));
        }
        self.ranges.extend(Self::range(&value, resolved));
        value
    }

    fn path(&mut self, path: &Path, scope: &Scope<'_>) -> Linear {
        let root = path.segments[0].text.as_str();
        let (key, type_name) = match (scope.parameters.get(root), scope.entity) {
            (Some(parameter), _) => match path.segments.as_slice() {
                [_] => (root.to_owned(), &parameter.type_name),
                [_, field] => {
                    let Some(ResolvedType::Entity(entity)) =
                        resolve_type(&parameter.type_name, self.index)
                    else {
                        return self.unknown(NESTED);
                    };
                    let Some(field) = field_of(entity, &field.text) else {
                        return self.unknown(NESTED);
                    };
                    (path.display(), &field.type_name)
                }
                _ => return self.unknown(NESTED),
            },
            (None, Some((instance, entity))) if path.segments.len() == 1 => {
                let Some(field) = field_of(entity, root) else {
                    return self.unknown(NESTED);
                };
                (format!("{instance}.{root}"), &field.type_name)
            }
            _ => return self.unknown(NESTED),
        };
        if let Some(value) = scope.written.get(&key) {
            return value.clone();
        }
        match resolve_type(type_name, self.index) {
            Some(resolved) => self.read(&key, resolved),
            None => self.unknown(NESTED),
        }
    }

    fn type_of(&self, expression: &Expr, scope: &Scope<'_>) -> Option<ResolvedType<'a>> {
        let fields = scope.entity.map_or_else(HashMap::new, |(_, entity)| {
            entity
                .fields
                .iter()
                .map(|field| (field.name.text.as_str(), field))
                .collect()
        });
        operand_type(expression, &fields, scope.parameters, self.index)
    }

    fn literal_position(&mut self, text: &str) -> usize {
        if let Some(position) = self.literals.iter().position(|item| item == text) {
            return position;
        }
        self.literals.push(text.to_owned());
        self.literals.len() - 1
    }

    /// The value of an operand. `expected` is the type on the other side,
    /// which decides what a bare enum member means.
    pub(crate) fn value(
        &mut self,
        expression: &Expr,
        expected: Option<ResolvedType<'_>>,
        scope: &Scope<'_>,
    ) -> Linear {
        if crate::analysis::is_non_linear(expression) {
            return self.unknown(NON_LINEAR);
        }
        match &expression.kind {
            ExprKind::Integer(value) => whole(i128::from(*value)),
            ExprKind::Decimal(literal) => {
                let value = crate::numeric::pow10(literal.scale)
                    .and_then(|scale| Rational::new(literal.mantissa, scale))
                    .map(Linear::constant);
                self.or_unknown(value)
            }
            ExprKind::Boolean(value) => whole(i128::from(*value)),
            ExprKind::String(text) => whole(self.literal_position(text) as i128),
            ExprKind::Path(path) => {
                if path.segments.len() == 1
                    && self.type_of(expression, scope).is_none()
                    && let Some(ResolvedType::Enum(enumeration)) = expected
                    && let Some(position) = member_position(enumeration, &path.segments[0].text)
                {
                    return whole(position);
                }
                self.path(path, scope)
            }
            ExprKind::Negate(operand) => {
                let value = self
                    .value(operand, None, scope)
                    .scale(Rational::ONE.negate());
                self.or_unknown(value)
            }
            ExprKind::Arithmetic {
                left,
                operator,
                right,
            } => {
                let left = self.value(left, None, scope);
                let right = self.value(right, None, scope);
                let value = match operator {
                    ArithmeticOperator::Add => left.add(&right),
                    ArithmeticOperator::Subtract => left.subtract(&right),
                    ArithmeticOperator::Multiply => match (left.as_constant(), right.as_constant())
                    {
                        (Some(factor), _) => right.scale(factor),
                        (_, Some(factor)) => left.scale(factor),
                        (None, None) => return self.unknown(NON_LINEAR),
                    },
                };
                self.or_unknown(value)
            }
            ExprKind::Call {
                function,
                arguments,
            } => self.call(BuiltinFunction::from_name(&function.text), arguments, scope),
            ExprKind::Aggregate {
                function: AggregateFunction::Sum | AggregateFunction::Count,
                ..
            }
            | ExprKind::List(_) => self.unknown(LIST),
            ExprKind::Aggregate { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Not(_)
            | ExprKind::Or { .. } => {
                let flag = self.flag();
                let holds = self.predicate(expression, true, scope);
                let fails = self.predicate(expression, false, scope);
                self.definitions.push(Formula::Any(vec![
                    Formula::All(vec![is_set(&flag, true), holds]),
                    Formula::All(vec![is_set(&flag, false), fails]),
                ]));
                flag
            }
        }
    }

    /// A variable that is 0 or 1.
    fn flag(&mut self) -> Linear {
        let flag = Linear::variable(self.fresh(true));
        self.definitions.push(Self::within(&flag, 0, 1));
        flag
    }

    fn call(
        &mut self,
        function: Option<BuiltinFunction>,
        arguments: &[Expr],
        scope: &Scope<'_>,
    ) -> Linear {
        let values: Vec<_> = arguments
            .iter()
            .map(|argument| self.value(argument, None, scope))
            .collect();
        match (function, values.as_slice()) {
            (Some(BuiltinFunction::Min), [left, right]) => self.either(left, right, left, right),
            (Some(BuiltinFunction::Max), [left, right]) => self.either(left, right, right, left),
            (Some(BuiltinFunction::Divide(mode)), [numerator, divisor]) => {
                match divisor.as_constant() {
                    Some(divisor) if !divisor.is_zero() => {
                        let exact = divisor.invert().and_then(|factor| numerator.scale(factor));
                        match exact {
                            Some(exact) => self.rounded(&exact, mode),
                            None => self.unknown(TOO_LARGE),
                        }
                    }
                    _ => self.unknown(FUNCTION),
                }
            }
            (Some(BuiltinFunction::AddDays), [date, days]) => {
                let value = date.add(days);
                self.or_unknown(value)
            }
            (Some(BuiltinFunction::DaysBetween), [from, to]) => {
                let value = to.subtract(from);
                self.or_unknown(value)
            }
            (Some(BuiltinFunction::Date), [year, month, day]) => {
                let part = |value: &Linear| i64::try_from(value.as_constant()?.as_integer()?).ok();
                let days =
                    (|| crate::numeric::days_from_civil(part(year)?, part(month)?, part(day)?))();
                match days {
                    Some(days) => whole(i128::from(days)),
                    None => self.unknown(FUNCTION),
                }
            }
            _ => self.unknown(FUNCTION),
        }
    }

    /// `if left <= right { low } else { high }`.
    fn either(&mut self, left: &Linear, right: &Linear, low: &Linear, high: &Linear) -> Linear {
        // Integer only when both sides are; a rational variable is still a
        // sound stand-in, and the equality fixes its value either way.
        let result = Linear::variable(self.fresh(false));
        self.definitions.push(Formula::Any(vec![
            Formula::All(vec![
                compare(left, Relation::AtMost, right),
                compare(&result, Relation::Zero, low),
            ]),
            Formula::All(vec![
                compare(right, Relation::Below, left),
                compare(&result, Relation::Zero, high),
            ]),
        ]));
        result
    }

    /// The integer `exact` rounds to.
    fn rounded(&mut self, exact: &Linear, mode: RoundingMode) -> Linear {
        let result = Linear::variable(self.fresh(true));
        let half = Linear::constant(Rational::new(1, 2).expect("small constant"));
        let one = whole(1);
        let zero = whole(0);
        // result <= value < result + 1
        let floor = |value: &Linear| {
            Some(Formula::All(vec![
                compare(&result, Relation::AtMost, value),
                compare(value, Relation::Below, &result.add(&one)?),
            ]))
        };
        // result - 1 < value <= result
        let ceil = |value: &Linear| {
            Some(Formula::All(vec![
                compare(&result.subtract(&one)?, Relation::Below, value),
                compare(value, Relation::AtMost, &result),
            ]))
        };
        let by_sign = |positive: Formula, negative: Formula| {
            Formula::Any(vec![
                Formula::All(vec![compare(&zero, Relation::AtMost, exact), positive]),
                Formula::All(vec![compare(exact, Relation::Below, &zero), negative]),
            ])
        };
        let definition = (|| {
            Some(match mode {
                RoundingMode::Floor => floor(exact)?,
                RoundingMode::Ceil => ceil(exact)?,
                RoundingMode::Trunc => by_sign(floor(exact)?, ceil(exact)?),
                RoundingMode::HalfUp => {
                    by_sign(floor(&exact.add(&half)?)?, ceil(&exact.subtract(&half)?)?)
                }
                // The tie rule needs parity, so only the distance is stated.
                RoundingMode::HalfEven => Formula::All(vec![
                    compare(&result.subtract(&half)?, Relation::AtMost, exact),
                    compare(exact, Relation::AtMost, &result.add(&half)?),
                ]),
            })
        })();
        match definition {
            Some(definition) => {
                self.definitions.push(definition);
                result
            }
            None => self.unknown(TOO_LARGE),
        }
    }

    /// A formula that is implied by `expression` evaluating to `holds`.
    pub(crate) fn predicate(
        &mut self,
        expression: &Expr,
        holds: bool,
        scope: &Scope<'_>,
    ) -> Formula {
        match &expression.kind {
            ExprKind::Boolean(value) => Formula::Constant(*value == holds),
            ExprKind::Not(operand) => self.predicate(operand, !holds, scope),
            ExprKind::Or { left, right } => {
                let items = vec![
                    self.predicate(left, holds, scope),
                    self.predicate(right, holds, scope),
                ];
                if holds {
                    Formula::Any(items)
                } else {
                    Formula::All(items)
                }
            }
            ExprKind::Path(_) => {
                let value = self.value(expression, None, scope);
                is_set(&value, holds)
            }
            ExprKind::Binary {
                left,
                operator,
                right,
            } => {
                let left_type = self.type_of(left, scope);
                let right_type = self.type_of(right, scope);
                let left = self.value(left, right_type, scope);
                let right = self.value(right, left_type, scope);
                use BinaryOperator::*;
                let operator = match (operator, holds) {
                    (operator, true) => *operator,
                    (Equal, false) => NotEqual,
                    (NotEqual, false) => Equal,
                    (Greater, false) => LessEqual,
                    (GreaterEqual, false) => Less,
                    (Less, false) => GreaterEqual,
                    (LessEqual, false) => Greater,
                };
                match operator {
                    Equal => compare(&left, Relation::Zero, &right),
                    NotEqual => Formula::Any(vec![
                        compare(&left, Relation::Below, &right),
                        compare(&right, Relation::Below, &left),
                    ]),
                    Greater => compare(&right, Relation::Below, &left),
                    GreaterEqual => compare(&right, Relation::AtMost, &left),
                    Less => compare(&left, Relation::Below, &right),
                    LessEqual => compare(&left, Relation::AtMost, &right),
                }
            }
            _ => {
                let flag = self.fresh(true);
                self.unmodeled.insert(flag, LIST);
                let flag = Linear::variable(flag);
                is_set(&flag, holds)
            }
        }
    }
}

/// Whether a 0-or-1 value is 1 (`expected`) or 0.
fn is_set(value: &Linear, expected: bool) -> Formula {
    compare(value, Relation::Zero, &whole(i128::from(expected)))
}

pub(crate) fn field_of<'e>(entity: &'e Entity, name: &str) -> Option<&'e Field> {
    entity.fields.iter().find(|field| field.name.text == name)
}

pub(crate) fn member_position(enumeration: &Enum, name: &str) -> Option<i128> {
    enumeration
        .members
        .iter()
        .position(|member| member.text == name)
        .map(|position| position as i128)
}
