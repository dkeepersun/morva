#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub(crate) fn covering(start: Self, end: Self) -> Self {
        Self {
            start: start.start,
            end: end.end,
        }
    }

    pub(crate) fn checked_rebase(self, base: usize) -> Option<Self> {
        Some(Self {
            start: self.start.checked_add(base)?,
            end: self.end.checked_add(base)?,
        })
    }
}

pub(crate) trait RebaseSpans {
    fn rebase_spans(&mut self, base: usize) -> Option<()>;
}

impl RebaseSpans for Span {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        *self = self.checked_rebase(base)?;
        Some(())
    }
}

impl RebaseSpans for Name {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.span.rebase_spans(base)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub declarations: Vec<Declaration>,
    pub span: Span,
}

impl RebaseSpans for Document {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.span.rebase_spans(base)?;
        for declaration in &mut self.declarations {
            declaration.rebase_spans(base)?;
        }
        Some(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Declaration {
    System(System),
    Entity(Entity),
    Enum(Enum),
    Action(Action),
    Scenario(Scenario),
    Dispatch(Dispatch),
    Container(Container),
    Module(Module),
    Lifecycle(Lifecycle),
}

impl Declaration {
    pub fn kind(&self) -> &str {
        match self {
            Self::System(_) => "system",
            Self::Entity(_) => "entity",
            Self::Enum(_) => "enum",
            Self::Action(_) => "action",
            Self::Scenario(_) => "scenario",
            Self::Dispatch(_) => "dispatch",
            Self::Container(item) => &item.kind,
            Self::Module(_) => "module",
            Self::Lifecycle(_) => "lifecycle",
        }
    }

    pub fn name(&self) -> &Name {
        match self {
            Self::System(item) => &item.name,
            Self::Entity(item) => &item.name,
            Self::Enum(item) => &item.name,
            Self::Action(item) => &item.name,
            Self::Scenario(item) => &item.name,
            Self::Dispatch(item) => &item.name,
            Self::Container(item) => &item.name,
            Self::Module(item) => &item.name,
            Self::Lifecycle(item) => &item.name,
        }
    }

    pub fn span(&self) -> Span {
        match self {
            Self::System(item) => item.span,
            Self::Entity(item) => item.span,
            Self::Enum(item) => item.span,
            Self::Action(item) => item.span,
            Self::Scenario(item) => item.span,
            Self::Dispatch(item) => item.span,
            Self::Container(item) => item.span,
            Self::Module(item) => item.span,
            Self::Lifecycle(item) => item.span,
        }
    }

    pub fn declarations(&self) -> &[Declaration] {
        match self {
            Self::System(item) => &item.declarations,
            Self::Container(item) => &item.declarations,
            Self::Module(item) => &item.declarations,
            Self::Entity(_)
            | Self::Enum(_)
            | Self::Action(_)
            | Self::Scenario(_)
            | Self::Dispatch(_)
            | Self::Lifecycle(_) => &[],
        }
    }
}

impl RebaseSpans for Declaration {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        match self {
            Self::System(item) => item.rebase_spans(base),
            Self::Entity(item) => item.rebase_spans(base),
            Self::Enum(item) => item.rebase_spans(base),
            Self::Action(item) => item.rebase_spans(base),
            Self::Scenario(item) => item.rebase_spans(base),
            Self::Dispatch(item) => item.rebase_spans(base),
            Self::Container(item) => item.rebase_spans(base),
            Self::Module(item) => item.rebase_spans(base),
            Self::Lifecycle(item) => item.rebase_spans(base),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct System {
    pub name: Name,
    pub declarations: Vec<Declaration>,
    pub span: Span,
}

macro_rules! rebase_named_declarations {
    ($type:ty) => {
        impl RebaseSpans for $type {
            fn rebase_spans(&mut self, base: usize) -> Option<()> {
                self.name.rebase_spans(base)?;
                self.span.rebase_spans(base)?;
                for declaration in &mut self.declarations {
                    declaration.rebase_spans(base)?;
                }
                Some(())
            }
        }
    };
}

rebase_named_declarations!(System);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub kind: String,
    pub name: Name,
    pub declarations: Vec<Declaration>,
    pub span: Span,
}

rebase_named_declarations!(Container);

/// A name scope (DKS-1636). Names declared inside are visible unqualified in
/// the module and its nested modules, and as `Module.Name` everywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub name: Name,
    pub imports: Vec<Import>,
    pub declarations: Vec<Declaration>,
    pub span: Span,
}

impl RebaseSpans for Module {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.name.rebase_spans(base)?;
        self.span.rebase_spans(base)?;
        for import in &mut self.imports {
            import.rebase_spans(base)?;
        }
        for declaration in &mut self.declarations {
            declaration.rebase_spans(base)?;
        }
        Some(())
    }
}

/// `import Other.Name` or `import Other.Name as Alias`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    /// The dotted name from the system root.
    pub target: Name,
    pub alias: Option<Name>,
    /// The last segment of `target`, used when there is no alias.
    pub last_segment: Name,
    pub span: Span,
}

impl Import {
    /// The name the import binds in its module.
    pub fn local_name(&self) -> &Name {
        self.alias.as_ref().unwrap_or(&self.last_segment)
    }
}

impl RebaseSpans for Import {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.target.rebase_spans(base)?;
        if let Some(alias) = &mut self.alias {
            alias.rebase_spans(base)?;
        }
        self.last_segment.rebase_spans(base)?;
        self.span.rebase_spans(base)
    }
}

/// The legal state changes of one enum field (DKS-1637):
/// `lifecycle Flow for Entity.field { initial A; final C; A -> B, C }`.
///
/// A step may leave the field unchanged or move it along one declared
/// transition, comparing the state before and after the whole action. A field
/// that had no value may only start in an initial state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lifecycle {
    pub name: Name,
    pub entity: Name,
    pub field: Name,
    pub initial_states: Vec<Name>,
    pub final_states: Vec<Name>,
    pub transitions: Vec<Transition>,
    pub span: Span,
}

impl Lifecycle {
    pub fn allows(&self, from: &str, to: &str) -> bool {
        from == to
            || self
                .transitions
                .iter()
                .any(|item| item.from.text == from && item.to.text == to)
    }

    pub fn is_initial(&self, state: &str) -> bool {
        self.initial_states.iter().any(|item| item.text == state)
    }
}

/// One `from -> to` pair. `A -> B, C` yields two transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub from: Name,
    pub to: Name,
}

impl RebaseSpans for Lifecycle {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.name.rebase_spans(base)?;
        self.entity.rebase_spans(base)?;
        self.field.rebase_spans(base)?;
        for state in self.initial_states.iter_mut().chain(&mut self.final_states) {
            state.rebase_spans(base)?;
        }
        for transition in &mut self.transitions {
            transition.from.rebase_spans(base)?;
            transition.to.rebase_spans(base)?;
        }
        self.span.rebase_spans(base)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entity {
    pub name: Name,
    pub fields: Vec<Field>,
    pub invariants: Vec<Expr>,
    pub span: Span,
}

impl RebaseSpans for Entity {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.name.rebase_spans(base)?;
        self.span.rebase_spans(base)?;
        for field in &mut self.fields {
            field.rebase_spans(base)?;
        }
        for invariant in &mut self.invariants {
            invariant.rebase_spans(base)?;
        }
        Some(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enum {
    pub name: Name,
    pub members: Vec<Name>,
    pub span: Span,
}

impl RebaseSpans for Enum {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.name.rebase_spans(base)?;
        self.span.rebase_spans(base)?;
        for member in &mut self.members {
            member.rebase_spans(base)?;
        }
        Some(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: Name,
    pub type_name: Name,
    pub span: Span,
}

impl RebaseSpans for Field {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.name.rebase_spans(base)?;
        self.type_name.rebase_spans(base)?;
        self.span.rebase_spans(base)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub name: Name,
    pub parameters: Vec<Parameter>,
    pub clauses: Vec<Clause>,
    pub soft_behaviors: Vec<SoftBehavior>,
    /// `idempotency key p.a, p.b`: the executable idempotency key (DKS-1198).
    /// The older `idempotent by ...` stays a parsed, unexecuted soft behavior.
    pub idempotency: Option<Idempotency>,
    /// `opaque "reason"` rules (DKS-1309): business rules the model admits it
    /// does not express. They are never evaluated, are always reported, and
    /// make every scenario that runs the action fail as not simulatable.
    pub opaque_rules: Vec<OpaqueRule>,
    pub span: Span,
}

/// An explicitly acknowledged black box inside an action. The optional
/// `{ ... }` payload after the reason is skipped like an implementation hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpaqueRule {
    /// The unescaped reason text.
    pub reason: String,
    /// From the `opaque` keyword through the reason literal.
    pub span: Span,
}

impl RebaseSpans for OpaqueRule {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.span.rebase_spans(base)
    }
}

/// An executable idempotency declaration. Within one scenario, a second run
/// of the same run target whose key values match an earlier committed run
/// replays it (same parameters) or is rejected as a conflict (different
/// parameters). Rejected runs are not remembered, and entries never expire
/// inside a scenario.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Idempotency {
    pub keys: Vec<Path>,
    pub span: Span,
}

impl RebaseSpans for Idempotency {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.span.rebase_spans(base)?;
        for key in &mut self.keys {
            key.rebase_spans(base)?;
        }
        Some(())
    }
}

impl RebaseSpans for Action {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.name.rebase_spans(base)?;
        self.span.rebase_spans(base)?;
        if let Some(idempotency) = &mut self.idempotency {
            idempotency.rebase_spans(base)?;
        }
        for parameter in &mut self.parameters {
            parameter.rebase_spans(base)?;
        }
        for clause in &mut self.clauses {
            clause.rebase_spans(base)?;
        }
        for behavior in &mut self.soft_behaviors {
            behavior.rebase_spans(base)?;
        }
        for rule in &mut self.opaque_rules {
            rule.rebase_spans(base)?;
        }
        Some(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoftBehaviorKind {
    Atomic,
    Idempotent,
    Timeout,
    Retry,
    ImplementationHint,
}

impl SoftBehaviorKind {
    pub const ALL: [Self; 5] = [
        Self::Atomic,
        Self::Idempotent,
        Self::Timeout,
        Self::Retry,
        Self::ImplementationHint,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Atomic => "atomic",
            Self::Idempotent => "idempotent",
            Self::Timeout => "timeout",
            Self::Retry => "retry",
            Self::ImplementationHint => "implementation_hint",
        }
    }

    /// Soft behaviors that state a business guarantee. Treating them as
    /// satisfied without execution can approve an unsafe model.
    pub fn is_critical(self) -> bool {
        !matches!(self, Self::ImplementationHint)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoftBehavior {
    pub kind: SoftBehaviorKind,
    pub span: Span,
}

impl RebaseSpans for SoftBehavior {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.span.rebase_spans(base)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    pub name: Name,
    pub type_name: Name,
    pub span: Span,
}

impl RebaseSpans for Parameter {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.name.rebase_spans(base)?;
        self.type_name.rebase_spans(base)?;
        self.span.rebase_spans(base)
    }
}

/// A named event that runs exactly one of its handler actions.
///
/// `run Event(x)` evaluates every handler's `requires` and action
/// `invariant` clauses against the committed state; exactly one handler must
/// be enabled. None or several enabled handlers reject the step. Handlers
/// take the same parameter types as the dispatch, in the same order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dispatch {
    pub name: Name,
    pub parameters: Vec<Parameter>,
    pub handlers: Vec<Name>,
    pub span: Span,
}

impl RebaseSpans for Dispatch {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.name.rebase_spans(base)?;
        self.span.rebase_spans(base)?;
        for parameter in &mut self.parameters {
            parameter.rebase_spans(base)?;
        }
        for handler in &mut self.handlers {
            handler.rebase_spans(base)?;
        }
        Some(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scenario {
    pub name: Name,
    pub items: Vec<ScenarioItem>,
    pub span: Span,
}

impl RebaseSpans for Scenario {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.name.rebase_spans(base)?;
        self.span.rebase_spans(base)?;
        for item in &mut self.items {
            item.rebase_spans(base)?;
        }
        Some(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScenarioItem {
    Given(Assignment),
    Run(Run),
    Expect(Expr),
}

impl ScenarioItem {
    pub fn span(&self) -> Span {
        match self {
            Self::Given(item) => item.span,
            Self::Run(item) => item.span,
            Self::Expect(item) => item.span,
        }
    }
}

impl RebaseSpans for ScenarioItem {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        match self {
            Self::Given(item) => item.rebase_spans(base),
            Self::Run(item) => item.rebase_spans(base),
            Self::Expect(item) => item.rebase_spans(base),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub action: Name,
    pub arguments: Vec<RunArgument>,
    pub span: Span,
}

/// One positional `run` argument (DKS-1311). An entity parameter takes an
/// instance name. A scalar parameter takes a constant: an Integer, Decimal,
/// Boolean or string literal, a negative constant, `date(...)`, or a bare
/// enum member (parsed as [`RunArgument::Instance`] and resolved by the
/// parameter's type).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunArgument {
    Instance(Name),
    Value(Expr),
}

impl RunArgument {
    pub fn span(&self) -> Span {
        match self {
            Self::Instance(name) => name.span,
            Self::Value(expression) => expression.span,
        }
    }

    /// The instance name, when the argument is a bare identifier.
    pub fn instance(&self) -> Option<&Name> {
        match self {
            Self::Instance(name) => Some(name),
            Self::Value(_) => None,
        }
    }
}

impl RebaseSpans for RunArgument {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        match self {
            Self::Instance(name) => name.rebase_spans(base),
            Self::Value(expression) => expression.rebase_spans(base),
        }
    }
}

impl RebaseSpans for Run {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.action.rebase_spans(base)?;
        self.span.rebase_spans(base)?;
        for argument in &mut self.arguments {
            argument.rebase_spans(base)?;
        }
        Some(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clause {
    pub kind: ClauseKind,
    pub expressions: Vec<ClauseExpression>,
    pub span: Span,
}

impl RebaseSpans for Clause {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.span.rebase_spans(base)?;
        for expression in &mut self.expressions {
            expression.rebase_spans(base)?;
        }
        Some(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClauseKind {
    Requires,
    Effects,
    Ensures,
    Invariant,
}

impl ClauseKind {
    pub const ALL: [Self; 4] = [
        Self::Requires,
        Self::Effects,
        Self::Ensures,
        Self::Invariant,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Requires => "requires",
            Self::Effects => "effects",
            Self::Ensures => "ensures",
            Self::Invariant => "invariant",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClauseExpression {
    Predicate(Expr),
    Assignment(Assignment),
}

impl ClauseExpression {
    pub fn span(&self) -> Span {
        match self {
            Self::Predicate(item) => item.span,
            Self::Assignment(item) => item.span,
        }
    }
}

impl RebaseSpans for ClauseExpression {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        match self {
            Self::Predicate(item) => item.rebase_spans(base),
            Self::Assignment(item) => item.rebase_spans(base),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub target: Path,
    pub operator: AssignmentOperator,
    pub value: Expr,
    pub span: Span,
}

impl RebaseSpans for Assignment {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.target.rebase_spans(base)?;
        self.value.rebase_spans(base)?;
        self.span.rebase_spans(base)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignmentOperator {
    Set,
    Add,
    Subtract,
}

impl AssignmentOperator {
    pub const ALL: [Self; 3] = [Self::Set, Self::Add, Self::Subtract];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Set => "=",
            Self::Add => "+=",
            Self::Subtract => "-=",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

impl RebaseSpans for Expr {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.span.rebase_spans(base)?;
        match &mut self.kind {
            ExprKind::Path(path) => path.rebase_spans(base),
            ExprKind::Binary { left, right, .. } => {
                left.rebase_spans(base)?;
                right.rebase_spans(base)
            }
            ExprKind::Not(operand) => operand.rebase_spans(base),
            ExprKind::Or { left, right } => {
                left.rebase_spans(base)?;
                right.rebase_spans(base)
            }
            ExprKind::Negate(operand) => operand.rebase_spans(base),
            ExprKind::Arithmetic { left, right, .. } => {
                left.rebase_spans(base)?;
                right.rebase_spans(base)
            }
            ExprKind::Call {
                function,
                arguments,
            } => {
                function.rebase_spans(base)?;
                for argument in arguments {
                    argument.rebase_spans(base)?;
                }
                Some(())
            }
            ExprKind::Aggregate {
                binder,
                source,
                filters,
                value,
                ..
            } => {
                binder.rebase_spans(base)?;
                source.rebase_spans(base)?;
                for filter in filters {
                    filter.rebase_spans(base)?;
                }
                if let Some(value) = value {
                    value.rebase_spans(base)?;
                }
                Some(())
            }
            ExprKind::List(items) => {
                for item in items {
                    item.rebase_spans(base)?;
                }
                Some(())
            }
            ExprKind::Integer(_)
            | ExprKind::Decimal(_)
            | ExprKind::Boolean(_)
            | ExprKind::String(_) => Some(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    Integer(i64),
    /// An exact decimal literal such as `0.25`: `mantissa / 10^scale`.
    Decimal(DecimalLiteral),
    Boolean(bool),
    /// A string literal (DKS-1310): the unescaped text. It is a String value,
    /// or an ID value where the other side of `==`, `!=`, or `=` is an ID.
    String(String),
    Path(Path),
    /// Arithmetic negation `-operand`.
    Negate(Box<Expr>),
    /// `left + right`, `left - right`, or `left * right`. Division has no
    /// operator; it is only available through an explicitly rounding function.
    Arithmetic {
        left: Box<Expr>,
        operator: ArithmeticOperator,
        right: Box<Expr>,
    },
    /// A call to one of the [`BuiltinFunction`]s.
    Call {
        function: Name,
        arguments: Vec<Expr>,
    },
    Binary {
        left: Box<Expr>,
        operator: BinaryOperator,
        right: Box<Expr>,
    },
    Not(Box<Expr>),
    Or {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    /// `sum(x in source where p where q, x.field)` or
    /// `count(x in source where p)` over a `List<Entity>` field (DKS-1190).
    /// Every `where` must hold for a row to count. The summed value is a
    /// numeric field of the row.
    ///
    /// `forall(x in source where p, q)` and `exists(x in source where p)`
    /// are the Boolean members of the same family (DKS-1639): `value` holds
    /// the predicate `q` of a `forall`.
    Aggregate {
        function: AggregateFunction,
        binder: Name,
        source: Path,
        filters: Vec<Expr>,
        value: Option<Box<Expr>>,
    },
    /// `[a, b, c]`: the entity instances of a list, only as a scenario
    /// `given` value.
    List(Vec<Name>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggregateFunction {
    Sum,
    Count,
    ForAll,
    Exists,
}

impl AggregateFunction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::Count => "count",
            Self::ForAll => "forall",
            Self::Exists => "exists",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "sum" => Some(Self::Sum),
            "count" => Some(Self::Count),
            "forall" => Some(Self::ForAll),
            "exists" => Some(Self::Exists),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecimalLiteral {
    pub mantissa: i128,
    pub scale: u32,
}

impl std::fmt::Display for DecimalLiteral {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        format_scaled(self.mantissa, self.scale, f)
    }
}

/// Writes `mantissa / 10^scale` exactly, keeping `scale` fraction digits.
pub(crate) fn format_scaled(
    mantissa: i128,
    scale: u32,
    f: &mut std::fmt::Formatter<'_>,
) -> std::fmt::Result {
    let digits = mantissa.unsigned_abs().to_string();
    let sign = if mantissa < 0 { "-" } else { "" };
    let scale = scale as usize;
    if scale == 0 {
        return write!(f, "{sign}{digits}");
    }
    let padded = format!("{digits:0>width$}", width = scale + 1);
    let (whole, fraction) = padded.split_at(padded.len() - scale);
    write!(f, "{sign}{whole}.{fraction}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArithmeticOperator {
    Add,
    Subtract,
    Multiply,
}

impl ArithmeticOperator {
    pub const ALL: [Self; 3] = [Self::Add, Self::Subtract, Self::Multiply];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Subtract => "-",
            Self::Multiply => "*",
        }
    }
}

/// How a quotient is rounded to an integer. Every division in Morva names one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoundingMode {
    /// Toward negative infinity.
    Floor,
    /// Toward positive infinity.
    Ceil,
    /// Toward zero.
    Trunc,
    /// To nearest, ties away from zero.
    HalfUp,
    /// To nearest, ties to the even neighbor.
    HalfEven,
}

impl RoundingMode {
    pub const ALL: [Self; 5] = [
        Self::Floor,
        Self::Ceil,
        Self::Trunc,
        Self::HalfUp,
        Self::HalfEven,
    ];
}

/// Built-in functions. Division only exists through these, so the rounding
/// mode and the point where rounding happens are explicit in the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinFunction {
    /// `div_<mode>(numerator, denominator)`.
    Divide(RoundingMode),
    /// `prorate_<mode>(amount, part, whole)`: `amount * part / whole`, rounded
    /// once. `part` and `whole` share one type; the result has `amount`'s type.
    Prorate(RoundingMode),
    Min,
    Max,
    /// `date(year, month, day)`: a calendar `Date` (DKS-1192).
    Date,
    /// `add_days(date, days)`.
    AddDays,
    /// `days_between(from, to)`: `to - from` in days, as Integer.
    DaysBetween,
    /// `business_date(epoch_seconds, utc_offset_minutes, cutoff_minutes)`:
    /// the business day an instant belongs to. Business day D starts at local
    /// D 00:00 plus the cutoff (-120 = 22:00 the evening before, 0 =
    /// midnight, 240 = 04:00).
    BusinessDate,
}

impl BuiltinFunction {
    pub const ALL: [Self; 16] = [
        Self::Divide(RoundingMode::Floor),
        Self::Divide(RoundingMode::Ceil),
        Self::Divide(RoundingMode::Trunc),
        Self::Divide(RoundingMode::HalfUp),
        Self::Divide(RoundingMode::HalfEven),
        Self::Prorate(RoundingMode::Floor),
        Self::Prorate(RoundingMode::Ceil),
        Self::Prorate(RoundingMode::Trunc),
        Self::Prorate(RoundingMode::HalfUp),
        Self::Prorate(RoundingMode::HalfEven),
        Self::Min,
        Self::Max,
        Self::Date,
        Self::AddDays,
        Self::DaysBetween,
        Self::BusinessDate,
    ];

    pub fn as_str(self) -> &'static str {
        use RoundingMode::*;
        match self {
            Self::Divide(Floor) => "div_floor",
            Self::Divide(Ceil) => "div_ceil",
            Self::Divide(Trunc) => "div_trunc",
            Self::Divide(HalfUp) => "div_half_up",
            Self::Divide(HalfEven) => "div_half_even",
            Self::Prorate(Floor) => "prorate_floor",
            Self::Prorate(Ceil) => "prorate_ceil",
            Self::Prorate(Trunc) => "prorate_trunc",
            Self::Prorate(HalfUp) => "prorate_half_up",
            Self::Prorate(HalfEven) => "prorate_half_even",
            Self::Min => "min",
            Self::Max => "max",
            Self::Date => "date",
            Self::AddDays => "add_days",
            Self::DaysBetween => "days_between",
            Self::BusinessDate => "business_date",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.as_str() == name)
    }

    pub fn arity(self) -> usize {
        match self {
            Self::Prorate(_) | Self::Date | Self::BusinessDate => 3,
            Self::Divide(_) | Self::Min | Self::Max | Self::AddDays | Self::DaysBetween => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOperator {
    Equal,
    NotEqual,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
}

impl BinaryOperator {
    pub const ALL: [Self; 6] = [
        Self::Equal,
        Self::NotEqual,
        Self::Greater,
        Self::GreaterEqual,
        Self::Less,
        Self::LessEqual,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Equal => "==",
            Self::NotEqual => "!=",
            Self::Greater => ">",
            Self::GreaterEqual => ">=",
            Self::Less => "<",
            Self::LessEqual => "<=",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    pub segments: Vec<Name>,
    pub span: Span,
}

impl Path {
    pub fn display(&self) -> String {
        self.segments
            .iter()
            .map(|item| item.text.as_str())
            .collect::<Vec<_>>()
            .join(".")
    }
}

impl RebaseSpans for Path {
    fn rebase_spans(&mut self, base: usize) -> Option<()> {
        self.span.rebase_spans(base)?;
        for segment in &mut self.segments {
            segment.rebase_spans(base)?;
        }
        Some(())
    }
}

impl std::fmt::Display for Expr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format_expr(self))
    }
}

/// Morva source text for `expression`.
fn format_expr(expression: &Expr) -> String {
    match &expression.kind {
        ExprKind::Integer(value) => value.to_string(),
        ExprKind::Boolean(value) => value.to_string(),
        ExprKind::Path(path) => path.display(),
        ExprKind::Binary {
            left,
            operator,
            right,
        } => {
            format!(
                "{} {} {}",
                format_expr(left),
                operator.as_str(),
                format_expr(right)
            )
        }
        ExprKind::Not(operand) => {
            if matches!(operand.kind, ExprKind::Binary { .. } | ExprKind::Or { .. }) {
                format!("!({})", format_expr(operand))
            } else {
                format!("!{}", format_expr(operand))
            }
        }
        ExprKind::Or { left, right } => {
            format!("{} || {}", format_expr(left), format_expr(right))
        }
        ExprKind::Decimal(literal) => literal.to_string(),
        ExprKind::String(text) => format!("{text:?}"),
        ExprKind::Negate(operand) => {
            if matches!(operand.kind, ExprKind::Arithmetic { .. }) {
                format!("-({})", format_expr(operand))
            } else {
                format!("-{}", format_expr(operand))
            }
        }
        ExprKind::Arithmetic {
            left,
            operator,
            right,
        } => {
            let additive = |expression: &Expr| {
                matches!(
                    expression.kind,
                    ExprKind::Arithmetic {
                        operator: ArithmeticOperator::Add | ArithmeticOperator::Subtract,
                        ..
                    }
                )
            };
            let wrap = |expression: &Expr, needed: bool| {
                if needed {
                    format!("({})", format_expr(expression))
                } else {
                    format_expr(expression)
                }
            };
            let multiply = *operator == ArithmeticOperator::Multiply;
            let left_text = wrap(left, multiply && additive(left));
            let right_text = wrap(
                right,
                (multiply || *operator == ArithmeticOperator::Subtract) && additive(right)
                    || multiply && matches!(right.kind, ExprKind::Arithmetic { .. }),
            );
            format!("{left_text} {} {right_text}", operator.as_str())
        }
        ExprKind::Call {
            function,
            arguments,
        } => format!(
            "{}({})",
            function.text,
            arguments
                .iter()
                .map(format_expr)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        ExprKind::Aggregate {
            function,
            binder,
            source,
            filters,
            value,
        } => {
            let mut text = format!(
                "{}({} in {}",
                function.as_str(),
                binder.text,
                source.display()
            );
            for filter in filters {
                text.push_str(&format!(" where {}", format_expr(filter)));
            }
            if let Some(value) = value {
                text.push_str(&format!(", {}", format_expr(value)));
            }
            text.push(')');
            text
        }
        ExprKind::List(items) => format!(
            "[{}]",
            items
                .iter()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}
