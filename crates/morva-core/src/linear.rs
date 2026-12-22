//! A small, bounded decision procedure for linear arithmetic (DKS-1642).
//!
//! [`solve`] answers whether a set of formulas over linear constraints has a
//! solution. `Unsat` is only returned after an exact refutation, so callers may
//! rely on it as a proof. `Sat` carries a concrete solution that satisfies
//! every formula. Everything else, including any limit or `i128` overflow, is
//! `Unknown`; the procedure never guesses.
//!
//! Method: disjunctions are split by a solution-guided search; each
//! conjunction is solved by substituting equalities and then Fourier-Motzkin
//! elimination, with bounds over integer variables rounded to integers.

use std::cell::Cell;
use std::collections::BTreeMap;

/// Conjunctions one query may solve before it gives up.
const MAX_CONJUNCTIONS: usize = 2_000;
/// Constraint combinations one query may build before it gives up.
const MAX_COMBINATIONS: usize = 200_000;
/// Coefficients beyond this magnitude end the query as `Unknown`, which keeps
/// every later `i128` negation and absolute value in range.
const MAX_MAGNITUDE: i128 = 1 << 120;
/// Fraction digits tried when picking a non-integer value.
const MAX_SAMPLE_SCALE: u32 = 18;

pub(crate) type Variable = usize;

fn gcd(mut left: i128, mut right: i128) -> i128 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left.abs()
}

fn bounded(value: i128) -> Option<i128> {
    (-MAX_MAGNITUDE..=MAX_MAGNITUDE)
        .contains(&value)
        .then_some(value)
}

/// An exact fraction in lowest terms with a positive denominator. Operations
/// return `None` on overflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rational {
    numerator: i128,
    denominator: i128,
}

impl Rational {
    pub(crate) const ZERO: Self = Self::integer_unchecked(0);
    pub(crate) const ONE: Self = Self::integer_unchecked(1);

    const fn integer_unchecked(value: i128) -> Self {
        Self {
            numerator: value,
            denominator: 1,
        }
    }

    pub(crate) fn integer(value: i128) -> Option<Self> {
        Self::new(value, 1)
    }

    pub(crate) fn new(numerator: i128, denominator: i128) -> Option<Self> {
        let (numerator, denominator) = (bounded(numerator)?, bounded(denominator)?);
        if denominator == 0 {
            return None;
        }
        let divisor = gcd(numerator, denominator) * denominator.signum();
        Some(Self {
            numerator: numerator / divisor,
            denominator: denominator / divisor,
        })
    }

    pub(crate) fn numerator(self) -> i128 {
        self.numerator
    }

    pub(crate) fn denominator(self) -> i128 {
        self.denominator
    }

    pub(crate) fn is_zero(self) -> bool {
        self.numerator == 0
    }

    /// The value as an integer, when it is one.
    pub(crate) fn as_integer(self) -> Option<i128> {
        (self.denominator == 1).then_some(self.numerator)
    }

    pub(crate) fn add(self, other: Self) -> Option<Self> {
        let left = self.numerator.checked_mul(other.denominator)?;
        let right = other.numerator.checked_mul(self.denominator)?;
        Self::new(
            left.checked_add(right)?,
            self.denominator.checked_mul(other.denominator)?,
        )
    }

    pub(crate) fn negate(self) -> Self {
        Self {
            numerator: -self.numerator,
            denominator: self.denominator,
        }
    }

    pub(crate) fn multiply(self, other: Self) -> Option<Self> {
        Self::new(
            self.numerator.checked_mul(other.numerator)?,
            self.denominator.checked_mul(other.denominator)?,
        )
    }

    pub(crate) fn invert(self) -> Option<Self> {
        Self::new(self.denominator, self.numerator)
    }

    fn compare(self, other: Self) -> Option<std::cmp::Ordering> {
        let left = self.numerator.checked_mul(other.denominator)?;
        let right = other.numerator.checked_mul(self.denominator)?;
        Some(left.cmp(&right))
    }

    fn floor(self) -> i128 {
        self.numerator.div_euclid(self.denominator)
    }

    fn ceil(self) -> i128 {
        -(-self.numerator).div_euclid(self.denominator)
    }
}

/// `sum(coefficient * variable) + constant`. Zero coefficients are not stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Linear {
    terms: BTreeMap<Variable, Rational>,
    constant: Rational,
}

impl Linear {
    pub(crate) fn constant(value: Rational) -> Self {
        Self {
            terms: BTreeMap::new(),
            constant: value,
        }
    }

    pub(crate) fn variable(variable: Variable) -> Self {
        Self {
            terms: BTreeMap::from([(variable, Rational::ONE)]),
            constant: Rational::ZERO,
        }
    }

    /// The value, when the expression has no variables.
    pub(crate) fn as_constant(&self) -> Option<Rational> {
        self.terms.is_empty().then_some(self.constant)
    }

    pub(crate) fn scale(&self, factor: Rational) -> Option<Self> {
        if factor.is_zero() {
            return Some(Self::constant(Rational::ZERO));
        }
        Some(Self {
            terms: self
                .terms
                .iter()
                .map(|(variable, value)| Some((*variable, value.multiply(factor)?)))
                .collect::<Option<_>>()?,
            constant: self.constant.multiply(factor)?,
        })
    }

    pub(crate) fn add(&self, other: &Self) -> Option<Self> {
        let mut terms = self.terms.clone();
        for (variable, value) in &other.terms {
            let sum = terms
                .get(variable)
                .copied()
                .unwrap_or(Rational::ZERO)
                .add(*value)?;
            if sum.is_zero() {
                terms.remove(variable);
            } else {
                terms.insert(*variable, sum);
            }
        }
        Some(Self {
            terms,
            constant: self.constant.add(other.constant)?,
        })
    }

    pub(crate) fn subtract(&self, other: &Self) -> Option<Self> {
        self.add(&other.scale(Rational::ONE.negate())?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Relation {
    /// The expression is at most zero.
    AtMost,
    /// The expression is below zero.
    Below,
    /// The expression is zero.
    Zero,
}

/// `sum(coefficient * variable) + constant` compared with zero, scaled to
/// integer coefficients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Constraint {
    terms: BTreeMap<Variable, i128>,
    constant: i128,
    relation: Relation,
}

impl Constraint {
    pub(crate) fn new(expression: &Linear, relation: Relation) -> Option<Self> {
        let mut scale: i128 = 1;
        for value in expression.terms.values().chain([&expression.constant]) {
            let factor = value.denominator / gcd(scale, value.denominator);
            scale = bounded(scale.checked_mul(factor)?)?;
        }
        let whole = |value: Rational| {
            value
                .numerator
                .checked_mul(scale / value.denominator)
                .and_then(bounded)
        };
        Some(Self {
            terms: expression
                .terms
                .iter()
                .map(|(variable, value)| Some((*variable, whole(*value)?)))
                .collect::<Option<_>>()?,
            constant: whole(expression.constant)?,
            relation,
        })
    }

    /// `left * self + right * other`, keeping this constraint's relation.
    fn combine(&self, left: i128, other: &Self, right: i128) -> Option<Self> {
        let mix = |a: i128, b: i128| {
            left.checked_mul(a)?
                .checked_add(right.checked_mul(b)?)
                .and_then(bounded)
        };
        let mut terms = BTreeMap::new();
        for variable in self.terms.keys().chain(other.terms.keys()) {
            let value = mix(self.coefficient(*variable), other.coefficient(*variable))?;
            if value != 0 {
                terms.insert(*variable, value);
            }
        }
        Some(Self {
            terms,
            constant: mix(self.constant, other.constant)?,
            relation: self.relation,
        })
    }

    fn coefficient(&self, variable: Variable) -> i128 {
        self.terms.get(&variable).copied().unwrap_or(0)
    }

    /// The expression's value without `skipped`; unassigned variables are 0.
    fn value_without(&self, solution: &[Rational], skipped: Option<Variable>) -> Option<Rational> {
        let mut total = Rational::integer(self.constant)?;
        for (variable, coefficient) in &self.terms {
            if Some(*variable) != skipped {
                total =
                    total.add(solution[*variable].multiply(Rational::integer(*coefficient)?)?)?;
            }
        }
        Some(total)
    }

    fn holds(&self, solution: &[Rational]) -> Option<bool> {
        let value = self.value_without(solution, None)?.numerator;
        Some(match self.relation {
            Relation::AtMost => value <= 0,
            Relation::Below => value < 0,
            Relation::Zero => value == 0,
        })
    }
}

/// A Boolean combination of constraints. Negation is pushed into the
/// constraints when a formula is built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Formula {
    Constant(bool),
    Atom(Constraint),
    All(Vec<Formula>),
    Any(Vec<Formula>),
}

impl Formula {
    pub(crate) fn variables(&self, found: &mut std::collections::BTreeSet<Variable>) {
        match self {
            Self::Constant(_) => {}
            Self::Atom(constraint) => found.extend(constraint.terms.keys()),
            Self::All(items) | Self::Any(items) => {
                for item in items {
                    item.variables(found);
                }
            }
        }
    }

    pub(crate) fn holds(&self, solution: &[Rational]) -> Option<bool> {
        match self {
            Self::Constant(value) => Some(*value),
            Self::Atom(constraint) => constraint.holds(solution),
            Self::All(items) => items
                .iter()
                .try_fold(true, |all, item| Some(all && item.holds(solution)?)),
            Self::Any(items) => items
                .iter()
                .try_fold(false, |any, item| Some(any || item.holds(solution)?)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// No assignment satisfies the formulas.
    Unsat,
    /// One value per variable; every formula holds for them.
    Sat(Vec<Rational>),
    /// A limit was reached or no exact answer was found.
    Unknown,
}

/// Solves the conjunction of `formulas`. `integer[v]` says whether variable
/// `v` only takes integer values; other variables range over the rationals.
pub(crate) fn solve(formulas: &[Formula], integer: &[bool]) -> Outcome {
    let search = Search {
        integer,
        conjunctions: Cell::new(0),
        combinations: Cell::new(0),
    };
    let mut atoms = Vec::new();
    let mut choices = Vec::new();
    for formula in formulas {
        if !flatten(formula, &mut atoms, &mut choices) {
            return Outcome::Unsat;
        }
    }
    let outcome = search.run(atoms, choices);
    if let Outcome::Sat(solution) = &outcome
        && !formulas
            .iter()
            .all(|formula| formula.holds(solution) == Some(true))
    {
        return Outcome::Unknown;
    }
    outcome
}

/// Splits a formula into unconditional constraints and open choices. Returns
/// false when the formula is constant false.
fn flatten<'f>(
    formula: &'f Formula,
    atoms: &mut Vec<Constraint>,
    choices: &mut Vec<&'f [Formula]>,
) -> bool {
    match formula {
        Formula::Constant(value) => *value,
        Formula::Atom(constraint) => {
            atoms.push(constraint.clone());
            true
        }
        Formula::All(items) => items.iter().all(|item| flatten(item, atoms, choices)),
        Formula::Any(items) => match items.as_slice() {
            [] => false,
            [only] => flatten(only, atoms, choices),
            _ => {
                choices.push(items);
                true
            }
        },
    }
}

enum Conjunction {
    Unsat,
    Sat(Vec<Rational>),
    /// The rational relaxation holds, but this integer variable landed
    /// strictly between `floor` and `floor + 1`.
    Gap {
        variable: Variable,
        floor: i128,
    },
}

/// How to recover an eliminated variable once all later ones are known.
enum Elimination {
    Defined(Variable, Constraint),
    Bounded(Variable, Vec<Constraint>),
}

struct Search<'s> {
    integer: &'s [bool],
    conjunctions: Cell<usize>,
    combinations: Cell<usize>,
}

impl Search<'_> {
    fn run(&self, atoms: Vec<Constraint>, choices: Vec<&[Formula]>) -> Outcome {
        self.conjunctions.set(self.conjunctions.get() + 1);
        if self.conjunctions.get() > MAX_CONJUNCTIONS {
            return Outcome::Unknown;
        }
        let open = match self.conjunction(&atoms) {
            Some(Conjunction::Unsat) => return Outcome::Unsat,
            Some(Conjunction::Sat(solution)) => {
                // Only a choice this solution misses needs splitting.
                match choices
                    .iter()
                    .position(|items| !items.iter().any(|item| item.holds(&solution) == Some(true)))
                {
                    None => return Outcome::Sat(solution),
                    Some(position) => position,
                }
            }
            Some(Conjunction::Gap { variable, floor }) => {
                return self.split_gap(&atoms, &choices, variable, floor);
            }
            None if choices.is_empty() => return Outcome::Unknown,
            None => 0,
        };
        let mut rest = choices.clone();
        let alternatives = rest.remove(open);
        let mut unknown = false;
        for alternative in alternatives {
            let mut atoms = atoms.clone();
            let mut choices = rest.clone();
            if !flatten(alternative, &mut atoms, &mut choices) {
                continue;
            }
            match self.run(atoms, choices) {
                Outcome::Unsat => {}
                Outcome::Sat(solution) => return Outcome::Sat(solution),
                Outcome::Unknown => unknown = true,
            }
        }
        if unknown {
            Outcome::Unknown
        } else {
            Outcome::Unsat
        }
    }

    /// No integer lies strictly between `floor` and `floor + 1`, so the two
    /// halves cover every integer solution.
    fn split_gap(
        &self,
        atoms: &[Constraint],
        choices: &[&[Formula]],
        variable: Variable,
        floor: i128,
    ) -> Outcome {
        let mut unknown = false;
        for (coefficient, constant) in [(1, -floor), (-1, floor + 1)] {
            let mut atoms = atoms.to_vec();
            atoms.push(Constraint {
                terms: BTreeMap::from([(variable, coefficient)]),
                constant,
                relation: Relation::AtMost,
            });
            match self.run(atoms, choices.to_vec()) {
                Outcome::Unsat => {}
                Outcome::Sat(solution) => return Outcome::Sat(solution),
                Outcome::Unknown => unknown = true,
            }
        }
        if unknown {
            Outcome::Unknown
        } else {
            Outcome::Unsat
        }
    }

    /// Reduces a constraint to its tightest equivalent form. `Ok(None)` means
    /// it always holds and `Err(())` that it never does.
    fn normalize(&self, constraint: &Constraint) -> Result<Option<Constraint>, ()> {
        let Constraint {
            terms,
            mut constant,
            mut relation,
        } = constraint.clone();
        if terms.is_empty() {
            let holds = match relation {
                Relation::AtMost => constant <= 0,
                Relation::Below => constant < 0,
                Relation::Zero => constant == 0,
            };
            return if holds { Ok(None) } else { Err(()) };
        }
        let mut divisor = terms.values().fold(0, |known, value| gcd(known, *value));
        if terms.keys().all(|variable| self.integer[*variable]) {
            if relation == Relation::Below {
                constant += 1;
                relation = Relation::AtMost;
            }
            if relation == Relation::Zero && constant % divisor != 0 {
                return Err(());
            }
            // The scaled sum is an integer, so its bound rounds inward.
            constant = -(-constant).div_euclid(divisor);
        } else {
            divisor = gcd(divisor, constant);
            constant /= divisor;
        }
        Ok(Some(Constraint {
            terms: terms
                .into_iter()
                .map(|(variable, value)| (variable, value / divisor))
                .collect(),
            constant,
            relation,
        }))
    }

    /// `None` when a limit was reached.
    fn conjunction(&self, atoms: &[Constraint]) -> Option<Conjunction> {
        let mut equalities = Vec::new();
        let mut bounds = Vec::new();
        for atom in atoms {
            match self.normalize(atom) {
                Err(()) => return Some(Conjunction::Unsat),
                Ok(None) => {}
                Ok(Some(item)) if item.relation == Relation::Zero => equalities.push(item),
                Ok(Some(item)) => bounds.push(item),
            }
        }
        let mut eliminated = Vec::new();
        while let Some(equality) = equalities.pop() {
            // Solving for a rational variable, or for an integer one with
            // coefficient 1 or -1, loses no solution and adds none.
            let whole = equality
                .terms
                .keys()
                .all(|variable| self.integer[*variable]);
            let target = equality.terms.iter().find(|(variable, coefficient)| {
                !self.integer[**variable] || (whole && coefficient.abs() == 1)
            });
            let Some((&variable, &coefficient)) = target else {
                for factor in [1, -1] {
                    let mut half = equality.clone();
                    half.relation = Relation::AtMost;
                    half.constant *= factor;
                    for value in half.terms.values_mut() {
                        *value *= factor;
                    }
                    bounds.push(half);
                }
                continue;
            };
            for list in [&mut equalities, &mut bounds] {
                let mut kept = Vec::with_capacity(list.len());
                for item in list.drain(..) {
                    let other = item.coefficient(variable);
                    if other == 0 {
                        kept.push(item);
                        continue;
                    }
                    self.count_combination()?;
                    let mixed = item.combine(
                        coefficient.abs(),
                        &equality,
                        -other.checked_mul(coefficient.signum())?,
                    )?;
                    match self.normalize(&mixed) {
                        Err(()) => return Some(Conjunction::Unsat),
                        Ok(None) => {}
                        Ok(Some(item)) => kept.push(item),
                    }
                }
                *list = kept;
            }
            eliminated.push(Elimination::Defined(variable, equality));
        }
        self.eliminate(bounds, eliminated)
    }

    fn count_combination(&self) -> Option<()> {
        self.combinations.set(self.combinations.get() + 1);
        (self.combinations.get() <= MAX_COMBINATIONS).then_some(())
    }

    fn eliminate(
        &self,
        bounds: Vec<Constraint>,
        mut eliminated: Vec<Elimination>,
    ) -> Option<Conjunction> {
        let mut bounds = tightest(bounds);
        loop {
            let mut sides: BTreeMap<Variable, (usize, usize)> = BTreeMap::new();
            for bound in &bounds {
                for (variable, coefficient) in &bound.terms {
                    let side = sides.entry(*variable).or_default();
                    if *coefficient > 0 {
                        side.0 += 1;
                    } else {
                        side.1 += 1;
                    }
                }
            }
            let Some((&variable, _)) = sides
                .iter()
                .min_by_key(|(_, (upper, lower))| (upper * lower, upper + lower))
            else {
                break;
            };
            let (involved, mut kept): (Vec<_>, Vec<_>) = bounds
                .into_iter()
                .partition(|bound| bound.coefficient(variable) != 0);
            let (upper, lower): (Vec<_>, Vec<_>) = involved
                .iter()
                .partition(|bound| bound.coefficient(variable) > 0);
            for up in &upper {
                for low in &lower {
                    self.count_combination()?;
                    let mut mixed =
                        up.combine(-low.coefficient(variable), low, up.coefficient(variable))?;
                    if low.relation == Relation::Below {
                        mixed.relation = Relation::Below;
                    }
                    match self.normalize(&mixed) {
                        Err(()) => return Some(Conjunction::Unsat),
                        Ok(None) => {}
                        Ok(Some(item)) => kept.push(item),
                    }
                }
            }
            eliminated.push(Elimination::Bounded(variable, involved));
            bounds = tightest(kept);
        }
        self.recover(&eliminated)
    }

    /// Assigns eliminated variables in reverse order.
    fn recover(&self, eliminated: &[Elimination]) -> Option<Conjunction> {
        let mut solution = vec![Rational::ZERO; self.integer.len()];
        for step in eliminated.iter().rev() {
            match step {
                Elimination::Defined(variable, equality) => {
                    let rest = equality.value_without(&solution, Some(*variable))?;
                    let coefficient = Rational::integer(equality.coefficient(*variable))?;
                    solution[*variable] = rest.negate().multiply(coefficient.invert()?)?;
                }
                Elimination::Bounded(variable, bounds) => {
                    let mut lower: Option<(Rational, bool)> = None;
                    let mut upper: Option<(Rational, bool)> = None;
                    for bound in bounds {
                        let coefficient = bound.coefficient(*variable);
                        let limit = bound
                            .value_without(&solution, Some(*variable))?
                            .negate()
                            .multiply(Rational::integer(coefficient)?.invert()?)?;
                        let strict = bound.relation == Relation::Below;
                        let (side, tighter) = if coefficient > 0 {
                            (&mut upper, std::cmp::Ordering::Less)
                        } else {
                            (&mut lower, std::cmp::Ordering::Greater)
                        };
                        let replace = match side {
                            None => true,
                            Some((known, known_strict)) => {
                                let order = limit.compare(*known)?;
                                order == tighter || (order.is_eq() && strict && !*known_strict)
                            }
                        };
                        if replace {
                            *side = Some((limit, strict));
                        }
                    }
                    if self.integer[*variable] {
                        match pick(lower, upper, 1)? {
                            Some(value) => solution[*variable] = value,
                            None => {
                                let floor = lower.map_or(0, |(value, _)| value.floor());
                                return Some(Conjunction::Gap {
                                    variable: *variable,
                                    floor,
                                });
                            }
                        }
                    } else {
                        solution[*variable] = pick_fraction(lower, upper)?;
                    }
                }
            }
        }
        Some(Conjunction::Sat(solution))
    }
}

/// Keeps only the tightest bound for each left-hand side.
fn tightest(bounds: Vec<Constraint>) -> Vec<Constraint> {
    let mut kept: BTreeMap<Vec<(Variable, i128)>, Constraint> = BTreeMap::new();
    for bound in bounds {
        let key = bound.terms.iter().map(|(v, c)| (*v, *c)).collect();
        match kept.get(&key) {
            Some(known)
                if known.constant > bound.constant
                    || (known.constant == bound.constant
                        && (known.relation == Relation::Below
                            || bound.relation != Relation::Below)) => {}
            _ => {
                kept.insert(key, bound);
            }
        }
    }
    kept.into_values().collect()
}

/// The multiple of `1 / denominator` closest to zero inside the interval.
/// `None` on overflow, `Some(None)` when there is no such multiple.
#[allow(clippy::option_option)]
fn pick(
    lower: Option<(Rational, bool)>,
    upper: Option<(Rational, bool)>,
    denominator: i128,
) -> Option<Option<Rational>> {
    let scale = Rational::integer(denominator)?;
    let least = match lower {
        None => None,
        Some((value, strict)) => {
            let scaled = value.multiply(scale)?;
            Some(if strict {
                scaled.floor() + 1
            } else {
                scaled.ceil()
            })
        }
    };
    let most = match upper {
        None => None,
        Some((value, strict)) => {
            let scaled = value.multiply(scale)?;
            Some(if strict {
                scaled.ceil() - 1
            } else {
                scaled.floor()
            })
        }
    };
    if let (Some(least), Some(most)) = (least, most)
        && least > most
    {
        return Some(None);
    }
    let value = match (least, most) {
        (Some(least), _) if least > 0 => least,
        (_, Some(most)) if most < 0 => most,
        _ => 0,
    };
    Some(Some(Rational::new(value, denominator)?))
}

/// The shortest decimal inside a non-empty interval, or its only point.
fn pick_fraction(
    lower: Option<(Rational, bool)>,
    upper: Option<(Rational, bool)>,
) -> Option<Rational> {
    if let (Some((least, false)), Some((most, false))) = (lower, upper)
        && least == most
    {
        return Some(least);
    }
    (0..=MAX_SAMPLE_SCALE).find_map(|scale| pick(lower, upper, 10i128.pow(scale)).flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linear(coefficients: &[i128], constant: i128) -> Linear {
        let mut total = Linear::constant(Rational::integer(constant).unwrap());
        for (variable, value) in coefficients.iter().enumerate() {
            let term = Linear::variable(variable)
                .scale(Rational::integer(*value).unwrap())
                .unwrap();
            total = total.add(&term).unwrap();
        }
        total
    }

    fn atom(coefficients: &[i128], constant: i128, relation: Relation) -> Formula {
        Formula::Atom(Constraint::new(&linear(coefficients, constant), relation).unwrap())
    }

    #[test]
    fn disjoint_ranges_have_no_solution() {
        // x > 100 and x < 50
        let formulas = [
            atom(&[-1], 100, Relation::Below),
            atom(&[1], -50, Relation::Below),
        ];
        assert_eq!(solve(&formulas, &[true]), Outcome::Unsat);
        assert_eq!(solve(&formulas, &[false]), Outcome::Unsat);
    }

    #[test]
    fn integers_and_fractions_differ_between_neighbors() {
        // 0 < x < 1
        let formulas = [
            atom(&[-1], 0, Relation::Below),
            atom(&[1], -1, Relation::Below),
        ];
        assert_eq!(solve(&formulas, &[true]), Outcome::Unsat);
        assert_eq!(
            solve(&formulas, &[false]),
            Outcome::Sat(vec![Rational::new(1, 10).unwrap()])
        );
    }

    #[test]
    fn parity_conflict_is_found() {
        // 2x - 2y == 1 has rational but no integer solution.
        let formulas = [atom(&[2, -2], -1, Relation::Zero)];
        assert_eq!(solve(&formulas, &[true, true]), Outcome::Unsat);
        assert!(matches!(solve(&formulas, &[false, false]), Outcome::Sat(_)));
    }

    #[test]
    fn overflow_is_unknown_instead_of_wrong() {
        let huge = MAX_MAGNITUDE - 1;
        let formulas = [
            atom(&[huge, 3], 1, Relation::AtMost),
            atom(&[-huge + 2, 5], 1, Relation::AtMost),
            atom(&[7, -huge], 1, Relation::AtMost),
        ];
        assert_ne!(solve(&formulas, &[true, true]), Outcome::Unsat);
    }

    /// A small deterministic generator, so a failure is reproducible.
    struct Generator(u64);

    impl Generator {
        fn below(&mut self, limit: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % limit
        }

        fn coefficient(&mut self, magnitude: i128) -> i128 {
            i128::from(self.below(2 * magnitude as u64 + 1)) - magnitude
        }

        fn formula(&mut self, depth: u32) -> Formula {
            if depth == 0 || self.below(3) == 0 {
                let relation =
                    [Relation::AtMost, Relation::Below, Relation::Zero][self.below(3) as usize];
                let coefficients = [
                    self.coefficient(3),
                    self.coefficient(3),
                    self.coefficient(3),
                ];
                return atom(&coefficients, self.coefficient(6), relation);
            }
            let items = (0..2).map(|_| self.formula(depth - 1)).collect();
            if self.below(2) == 0 {
                Formula::All(items)
            } else {
                Formula::Any(items)
            }
        }
    }

    /// Compares the solver with exhaustive enumeration over a small box.
    #[test]
    fn agrees_with_exhaustive_enumeration() {
        const EDGE: i128 = 3;
        let mut generator = Generator(0x9e37_79b9_7f4a_7c15);
        let box_bounds: Vec<Formula> = (0..3)
            .flat_map(|variable| {
                [1, -1].map(|sign| {
                    let mut coefficients = [0; 3];
                    coefficients[variable] = sign;
                    atom(&coefficients, -EDGE, Relation::AtMost)
                })
            })
            .collect();
        let (mut unsat, mut sat) = (0, 0);
        for round in 0..2_000 {
            let mut formulas = box_bounds.clone();
            for _ in 0..3 {
                formulas.push(generator.formula(2));
            }
            let edge = -EDGE..=EDGE;
            let exists = edge.clone().any(|x| {
                edge.clone().any(|y| {
                    edge.clone().any(|z| {
                        let point = [x, y, z].map(|value| Rational::integer(value).unwrap());
                        formulas
                            .iter()
                            .all(|formula| formula.holds(&point) == Some(true))
                    })
                })
            });
            match solve(&formulas, &[true; 3]) {
                Outcome::Unsat => {
                    assert!(!exists, "round {round}: a solution exists: {formulas:?}");
                    unsat += 1;
                }
                Outcome::Sat(solution) => {
                    assert!(exists, "round {round}: no solution exists: {formulas:?}");
                    assert!(solution.iter().all(|value| value.as_integer().is_some()));
                    sat += 1;
                }
                Outcome::Unknown => panic!("round {round}: a small system must be decided"),
            }
            // A refutation over the rationals also covers the integers.
            if exists {
                assert_ne!(solve(&formulas, &[false; 3]), Outcome::Unsat);
            }
        }
        assert!(unsat > 200 && sat > 200, "unsat {unsat}, sat {sat}");
    }
}
