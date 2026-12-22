use crate::Diagnostic;
use crate::ast::*;
use crate::lexer::{Token, TokenKind, lex};

pub(crate) const SEMANTIC_DECLARATION_KINDS: &[&str] = &[
    "system",
    "module",
    "entity",
    "enum",
    "lifecycle",
    "action",
    "dispatch",
    "scenario",
];

pub(crate) const COMPATIBILITY_CONTAINER_KINDS: &[&str] = &["service", "event", "flow", "policy"];

const RESERVED_NAMES: &[&str] = &[
    "system",
    "module",
    "entity",
    "enum",
    "service",
    "action",
    "event",
    "flow",
    "lifecycle",
    "scenario",
    "dispatch",
    "policy",
    "requires",
    "effects",
    "ensures",
    "invariant",
    "atomic",
    "idempotent",
    "timeout",
    "retry",
    "implementation_hint",
    "true",
    "false",
];

pub(crate) fn parse(source: &str) -> Result<Document, Vec<Diagnostic>> {
    let tokens = lex(source)?;
    Parser {
        tokens,
        cursor: 0,
        source_len: source.len(),
    }
    .document()
}

struct Parser {
    tokens: Vec<Token>,
    cursor: usize,
    source_len: usize,
}

impl Parser {
    fn document(mut self) -> Result<Document, Vec<Diagnostic>> {
        let declarations = self.declarations(false)?;
        Ok(Document {
            declarations,
            span: Span {
                start: 0,
                end: self.source_len,
            },
        })
    }

    fn declarations(&mut self, closes: bool) -> Result<Vec<Declaration>, Vec<Diagnostic>> {
        let mut declarations = Vec::new();
        loop {
            self.newlines();
            if self.at_eof() {
                return if closes {
                    Err(self.error("MORVA1003", "unclosed declaration block"))
                } else {
                    Ok(declarations)
                };
            }
            if self.at_symbol('}') {
                if closes {
                    self.bump();
                    return Ok(declarations);
                }
                return Err(self.error("MORVA1004", "unexpected closing brace"));
            }
            if self.current_declaration_kind().is_some() {
                declarations.push(self.declaration()?);
            } else if self.at_identifier("import") {
                return Err(self.error(
                    "MORVA1033",
                    "import is only allowed directly inside a module; elsewhere use the qualified name",
                ));
            } else {
                return Err(self.error("MORVA1005", "expected a declaration"));
            }
        }
    }

    /// A module holds imports and declarations only; unlike a compatibility
    /// container it never skips text it does not understand.
    fn module(&mut self, start: Span, name: Name) -> Result<Declaration, Vec<Diagnostic>> {
        self.expect_block("expected '{' after module name")?;
        let mut imports = Vec::new();
        let mut declarations = Vec::new();
        loop {
            self.newlines();
            if self.at_eof() {
                return Err(self.error("MORVA1003", "unclosed module block"));
            }
            if self.at_symbol('}') {
                self.bump();
                break;
            }
            if self.at_identifier("import") {
                imports.push(self.import()?);
            } else if self.current_declaration_kind().is_some() {
                declarations.push(self.declaration()?);
            } else {
                return Err(self.error("MORVA1005", "expected a declaration or an import"));
            }
        }
        Ok(Declaration::Module(Module {
            name,
            imports,
            declarations,
            span: Span {
                start: start.start,
                end: self.previous().span.end,
            },
        }))
    }

    /// `lifecycle Flow for Entity.field { initial A \n final C \n A -> B, C }`.
    fn lifecycle(&mut self, start: Span, name: Name) -> Result<Declaration, Vec<Diagnostic>> {
        if !self.at_identifier("for") {
            return Err(self.error(
                "MORVA1034",
                "expected 'for Entity.field' after the lifecycle name",
            ));
        }
        self.bump();
        let first = self.reference_name("expected the entity field the lifecycle governs")?;
        let entity_start = first.span;
        let (target, field) = self.qualified_rest(first)?;
        let Some((entity, _)) = target.text.rsplit_once('.') else {
            return Err(vec![Diagnostic::new(
                "MORVA1034",
                "a lifecycle governs an entity field, for example Order.status",
                target.span,
            )]);
        };
        // The entity part ends where the last '.' and field begin.
        let entity = Name {
            text: entity.to_owned(),
            span: Span {
                start: entity_start.start,
                end: self.tokens[self.cursor - 3].span.end,
            },
        };
        self.expect_block("expected lifecycle block")?;
        let mut lifecycle = Lifecycle {
            name,
            entity,
            field,
            initial_states: Vec::new(),
            final_states: Vec::new(),
            transitions: Vec::new(),
            span: start,
        };
        loop {
            self.newlines();
            if self.at_eof() {
                return Err(self.error("MORVA1003", "unclosed lifecycle block"));
            }
            if self.at_symbol('}') {
                self.bump();
                break;
            }
            // `initial` and `final` are contextual: `initial -> Done` is a
            // transition of a state that happens to have that name.
            let first = self.reference_name("expected initial, final, or a state")?;
            if self.at_symbol('-') {
                let dash = self.bump().span;
                if !self.at_symbol('>') || self.current().span.start != dash.end {
                    return Err(self.error("MORVA1035", "expected '->' between states"));
                }
                self.bump();
                for to in self.state_list()? {
                    lifecycle.transitions.push(Transition {
                        from: first.clone(),
                        to,
                    });
                }
            } else if first.text == "initial" {
                lifecycle.initial_states.extend(self.state_list()?);
            } else if first.text == "final" {
                lifecycle.final_states.extend(self.state_list()?);
            } else {
                return Err(self.error("MORVA1035", "expected '->' after the state"));
            }
            self.line_end("unexpected token after lifecycle item")?;
        }
        lifecycle.span = Span {
            start: start.start,
            end: self.previous().span.end,
        };
        Ok(Declaration::Lifecycle(lifecycle))
    }

    fn state_list(&mut self) -> Result<Vec<Name>, Vec<Diagnostic>> {
        let mut states = vec![self.reference_name("expected a state name")?];
        while self.at_symbol(',') {
            self.bump();
            states.push(self.reference_name("expected a state name")?);
        }
        Ok(states)
    }

    fn import(&mut self) -> Result<Import, Vec<Diagnostic>> {
        let start = self.bump().span;
        let first = self.reference_name("expected the qualified name to import")?;
        let (target, last_segment) = self.qualified_rest(first)?;
        let alias = if self.at_identifier("as") {
            self.bump();
            Some(self.declared_name("expected a name after as")?)
        } else {
            None
        };
        let end = self.previous().span;
        self.line_end("unexpected token after import")?;
        Ok(Import {
            target,
            alias,
            last_segment,
            span: Span::covering(start, end),
        })
    }

    /// Continues `first` with `.Name` segments. Returns the dotted name and
    /// its last segment.
    fn qualified_rest(&mut self, first: Name) -> Result<(Name, Name), Vec<Diagnostic>> {
        let mut full = first.clone();
        let mut last = first;
        while self.at_symbol('.') {
            self.bump();
            last = self.reference_name("expected a name after '.'")?;
            full.text.push('.');
            full.text.push_str(&last.text);
            full.span = Span::covering(full.span, last.span);
        }
        Ok((full, last))
    }

    /// A reference to a declaration, optionally qualified by its modules.
    fn qualified_name(&mut self, message: &str) -> Result<Name, Vec<Diagnostic>> {
        let first = self.reference_name(message)?;
        Ok(self.qualified_rest(first)?.0)
    }

    fn declaration(&mut self) -> Result<Declaration, Vec<Diagnostic>> {
        let kind_token = self.bump().clone();
        let kind = identifier_text(&kind_token)
            .expect("declaration keyword")
            .to_owned();
        let name = self.declared_name(&format!("missing name after {kind}"))?;
        match kind.as_str() {
            "system" => self.system(kind_token.span, name),
            "module" => self.module(kind_token.span, name),
            "lifecycle" => self.lifecycle(kind_token.span, name),
            "entity" => self.entity(kind_token.span, name),
            "enum" => self.enumeration(kind_token.span, name),
            "action" => self.action(kind_token.span, name),
            "scenario" => self.scenario(kind_token.span, name),
            "dispatch" => self.dispatch(kind_token.span, name),
            _ => self.container(kind_token.span, kind, name),
        }
    }

    fn system(&mut self, start: Span, name: Name) -> Result<Declaration, Vec<Diagnostic>> {
        self.expect_block("expected '{' after system name")?;
        let declarations = self.declarations(true)?;
        Ok(Declaration::System(System {
            name,
            declarations,
            span: Span {
                start: start.start,
                end: self.previous().span.end,
            },
        }))
    }

    fn container(
        &mut self,
        start: Span,
        kind: String,
        name: Name,
    ) -> Result<Declaration, Vec<Diagnostic>> {
        self.skip_signature()?;
        self.expect_block("expected declaration block")?;
        let mut declarations = Vec::new();
        loop {
            self.newlines();
            if self.at_eof() {
                return Err(self.error("MORVA1003", "unclosed declaration block"));
            }
            if self.at_symbol('}') {
                self.bump();
                break;
            }
            if self.current_declaration_kind().is_some() {
                declarations.push(self.declaration()?);
            } else {
                self.skip_compatibility_item()?;
            }
        }
        Ok(Declaration::Container(Container {
            kind,
            name,
            declarations,
            span: Span {
                start: start.start,
                end: self.previous().span.end,
            },
        }))
    }

    fn enumeration(&mut self, start: Span, name: Name) -> Result<Declaration, Vec<Diagnostic>> {
        self.expect_block("expected '{' after enum name")?;
        let mut members = Vec::new();
        loop {
            self.newlines();
            if self.at_eof() {
                return Err(self.error("MORVA1003", "unclosed enum block"));
            }
            if self.at_symbol('}') {
                self.bump();
                break;
            }
            let member = self.declared_name("expected an enum member")?;
            members.push(member);
            if self.at_symbol(',') {
                self.bump();
            }
            self.line_end("unexpected token after enum member")?;
        }
        Ok(Declaration::Enum(Enum {
            name,
            members,
            span: Span {
                start: start.start,
                end: self.previous().span.end,
            },
        }))
    }

    fn entity(&mut self, start: Span, name: Name) -> Result<Declaration, Vec<Diagnostic>> {
        self.expect_block("expected '{' after entity name")?;
        let mut fields = Vec::new();
        let mut invariants = Vec::new();
        loop {
            self.newlines();
            if self.at_eof() {
                return Err(self.error("MORVA1003", "unclosed entity block"));
            }
            if self.at_symbol('}') {
                self.bump();
                break;
            }
            if self.at_identifier("invariant") {
                let clause = self.clause(ClauseKind::Invariant)?;
                invariants.extend(clause.expressions.into_iter().map(|item| match item {
                    ClauseExpression::Predicate(expr) => expr,
                    ClauseExpression::Assignment(_) => unreachable!("invariant predicate"),
                }));
            } else {
                fields.push(self.field()?);
            }
        }
        Ok(Declaration::Entity(Entity {
            name,
            fields,
            invariants,
            span: Span {
                start: start.start,
                end: self.previous().span.end,
            },
        }))
    }

    fn field(&mut self) -> Result<Field, Vec<Diagnostic>> {
        let name = self.declared_name("expected a field name")?;
        self.expect_symbol(':', "MORVA1006", "expected ':' after field name")?;
        let type_name = self.type_name("expected a field type")?;
        let span = Span::covering(name.span, type_name.span);
        self.line_end("unexpected token after field type")?;
        Ok(Field {
            name,
            type_name,
            span,
        })
    }

    fn action(&mut self, start: Span, name: Name) -> Result<Declaration, Vec<Diagnostic>> {
        let parameters = if self.at_symbol('(') {
            self.bump();
            self.parameters()?
        } else {
            Vec::new()
        };
        self.expect_block("expected action block")?;
        let mut clauses = Vec::new();
        let mut soft_behaviors = Vec::new();
        let mut idempotency = None;
        let mut opaque_rules = Vec::new();
        loop {
            self.newlines();
            if self.at_eof() {
                return Err(self.error("MORVA1003", "unclosed action block"));
            }
            if self.at_symbol('}') {
                self.bump();
                break;
            }
            let clause_kind = if self.at_identifier("requires") {
                Some(ClauseKind::Requires)
            } else if self.at_identifier("effects") {
                Some(ClauseKind::Effects)
            } else if self.at_identifier("ensures") {
                Some(ClauseKind::Ensures)
            } else if self.at_identifier("invariant") {
                Some(ClauseKind::Invariant)
            } else {
                None
            };
            if let Some(kind) = clause_kind {
                clauses.push(self.clause(kind)?);
            } else if self.at_identifier("implementation_hint") {
                soft_behaviors
                    .push(self.skip_implementation_hint(SoftBehaviorKind::ImplementationHint)?);
            } else if self.at_identifier("idempotency") && self.next_is_identifier("key") {
                if idempotency.is_some() {
                    return Err(self.error("MORVA1028", "duplicate idempotency declaration"));
                }
                idempotency = Some(self.idempotency()?);
            } else if self.at_identifier("opaque") {
                opaque_rules.push(self.opaque_rule()?);
            } else if let Some(kind) = self.current_soft_behavior_kind() {
                soft_behaviors.push(self.skip_soft_behavior_line(kind)?);
            } else {
                return Err(self.error("MORVA1007", "unknown item in action block"));
            }
        }
        Ok(Declaration::Action(Action {
            name,
            parameters,
            clauses,
            soft_behaviors,
            idempotency,
            opaque_rules,
            span: Span {
                start: start.start,
                end: self.previous().span.end,
            },
        }))
    }

    /// `idempotency key p.a, p.b` up to the end of the logical line.
    fn idempotency(&mut self) -> Result<Idempotency, Vec<Diagnostic>> {
        let start = self.bump().span;
        self.bump(); // key
        let mut keys = vec![self.path()?];
        while self.at_symbol(',') {
            self.bump();
            keys.push(self.path()?);
        }
        let end = keys.last().expect("one key").span;
        if !self.at_symbol('}') {
            self.line_end("expected a new line after the idempotency key")?;
        }
        Ok(Idempotency {
            keys,
            span: Span::covering(start, end),
        })
    }

    fn parameters(&mut self) -> Result<Vec<Parameter>, Vec<Diagnostic>> {
        let mut parameters = Vec::new();
        self.newlines();
        if self.at_symbol(')') {
            self.bump();
            return Ok(parameters);
        }
        loop {
            let name = self.declared_name("expected a parameter name")?;
            self.expect_symbol(':', "MORVA1008", "expected ':' after parameter name")?;
            let type_name = self.type_name("expected a parameter type")?;
            let span = Span::covering(name.span, type_name.span);
            parameters.push(Parameter {
                name,
                type_name,
                span,
            });
            self.newlines();
            if self.at_symbol(')') {
                self.bump();
                break;
            }
            self.expect_symbol(',', "MORVA1009", "expected ',' or ')' after parameter")?;
            self.newlines();
        }
        Ok(parameters)
    }

    /// `dispatch Event(p: Type, ...) { HandlerA, HandlerB }`: handler names
    /// are separated by commas or newlines.
    fn dispatch(&mut self, start: Span, name: Name) -> Result<Declaration, Vec<Diagnostic>> {
        let parameters = if self.at_symbol('(') {
            self.bump();
            self.parameters()?
        } else {
            Vec::new()
        };
        self.expect_block("expected dispatch block")?;
        let mut handlers = Vec::new();
        loop {
            self.newlines();
            if self.at_eof() {
                return Err(self.error("MORVA1003", "unclosed dispatch block"));
            }
            if self.at_symbol('}') {
                self.bump();
                break;
            }
            handlers.push(self.qualified_name("expected a handler action name")?);
            if self.at_symbol(',') {
                self.bump();
            } else if !self.at_newline() && !self.at_symbol('}') {
                return Err(self.error(
                    "MORVA1028",
                    "expected ',', a newline, or '}' after dispatch handler",
                ));
            }
        }
        Ok(Declaration::Dispatch(Dispatch {
            name,
            parameters,
            handlers,
            span: Span {
                start: start.start,
                end: self.previous().span.end,
            },
        }))
    }

    fn scenario(&mut self, start: Span, name: Name) -> Result<Declaration, Vec<Diagnostic>> {
        self.expect_block("expected scenario block")?;
        let mut items = Vec::new();
        loop {
            self.newlines();
            if self.at_eof() {
                return Err(self.error("MORVA1003", "unclosed scenario block"));
            }
            if self.at_symbol('}') {
                self.bump();
                break;
            }
            if self.at_identifier("given") {
                self.bump();
                let assignment = self.assignment()?;
                self.line_end("unexpected token after given")?;
                items.push(ScenarioItem::Given(assignment));
            } else if self.at_identifier("run") {
                items.push(ScenarioItem::Run(self.run_item()?));
            } else if self.at_identifier("expect") {
                self.bump();
                let expression = self.expression()?;
                self.line_end("unexpected token after expect")?;
                items.push(ScenarioItem::Expect(expression));
            } else {
                return Err(self.error("MORVA1021", "unknown item in scenario block"));
            }
        }
        Ok(Declaration::Scenario(Scenario {
            name,
            items,
            span: Span {
                start: start.start,
                end: self.previous().span.end,
            },
        }))
    }

    fn run_item(&mut self) -> Result<Run, Vec<Diagnostic>> {
        let start = self.bump().span;
        let action = self.qualified_name("expected an action name after run")?;
        self.expect_symbol('(', "MORVA1022", "expected '(' after run action")?;
        let mut arguments = Vec::new();
        self.newlines();
        if !self.at_symbol(')') {
            loop {
                arguments.push(self.run_argument()?);
                self.newlines();
                if self.at_symbol(')') {
                    break;
                }
                self.expect_symbol(',', "MORVA1023", "expected ',' or ')' after run argument")?;
                self.newlines();
            }
        }
        self.expect_symbol(')', "MORVA1023", "expected ')' after run arguments")?;
        let end = self.previous().span;
        self.line_end("unexpected token after run")?;
        Ok(Run {
            action,
            arguments,
            span: Span::covering(start, end),
        })
    }

    /// A bare identifier (other than `true`/`false`) followed by `,` or `)` is
    /// an instance name or enum member; anything else is a constant
    /// expression for a scalar parameter.
    fn run_argument(&mut self) -> Result<RunArgument, Vec<Diagnostic>> {
        if let TokenKind::Identifier(name) = &self.current().kind
            && name != "true"
            && name != "false"
            && !self.next_is_symbol('(')
        {
            return Ok(RunArgument::Instance(
                self.declared_name("expected a run argument name")?,
            ));
        }
        if self.at_symbol(',') || self.at_symbol(')') || self.at_newline() || self.at_eof() {
            return Err(self.error("MORVA1020", "expected a run argument name or value"));
        }
        Ok(RunArgument::Value(self.additive()?))
    }

    fn clause(&mut self, kind: ClauseKind) -> Result<Clause, Vec<Diagnostic>> {
        let start = self.bump().span;
        self.newlines();
        let braced = self.at_symbol('{');
        if braced {
            self.bump();
            self.newlines();
        }
        let mut expressions = Vec::new();
        loop {
            if braced && self.at_symbol('}') {
                self.bump();
                break;
            }
            if self.at_eof() || (!braced && (self.at_newline() || self.at_symbol('}'))) {
                break;
            }
            expressions.push(if kind == ClauseKind::Effects {
                ClauseExpression::Assignment(self.assignment()?)
            } else {
                ClauseExpression::Predicate(self.expression()?)
            });
            if braced {
                self.expression_separator()?;
                self.newlines();
            } else {
                self.line_end("unexpected token after clause expression")?;
                break;
            }
        }
        if expressions.is_empty() {
            return Err(self.error("MORVA1010", "clause requires an expression"));
        }
        let end = if braced {
            self.previous().span
        } else {
            expressions.last().expect("non-empty clause").span()
        };
        Ok(Clause {
            kind,
            expressions,
            span: Span::covering(start, end),
        })
    }

    fn assignment(&mut self) -> Result<Assignment, Vec<Diagnostic>> {
        let target = self.path()?;
        let operator = if self.at_symbol('=') {
            self.bump();
            AssignmentOperator::Set
        } else if self.at_operator("+=") {
            self.bump();
            AssignmentOperator::Add
        } else if self.at_operator("-=") {
            self.bump();
            AssignmentOperator::Subtract
        } else {
            return Err(self.error("MORVA1011", "expected assignment operator in effects"));
        };
        let value = self.expression()?;
        Ok(Assignment {
            span: Span::covering(target.span, value.span),
            target,
            operator,
            value,
        })
    }

    fn expression(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let mut left = self.unary()?;
        while self.at_operator("||") {
            self.bump();
            let right = self.unary()?;
            let span = Span::covering(left.span, right.span);
            left = Expr {
                kind: ExprKind::Or {
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        if self.at_symbol('!') {
            let operator_span = self.bump().span;
            let operand = self.unary()?;
            let span = Span::covering(operator_span, operand.span);
            return Ok(Expr {
                kind: ExprKind::Not(Box::new(operand)),
                span,
            });
        }
        if self.at_symbol('(') {
            let opening = self.bump().span;
            let inner = self.expression()?;
            if !self.at_symbol(')') {
                return Err(self.error("MORVA1026", "expected ')' to close the grouped predicate"));
            }
            let closing = self.bump().span;
            let group = Expr {
                kind: inner.kind,
                span: Span::covering(opening, closing),
            };
            // `(a + b) * c > 0`: a leading group followed by an arithmetic or
            // comparison operator is an arithmetic operand, not a predicate.
            if self.at_arithmetic_or_comparison_operator() {
                let operand = self.term_rest(group)?;
                let operand = self.additive_rest(operand)?;
                return self.comparison_rest(operand);
            }
            return Ok(group);
        }
        self.comparison()
    }

    fn at_arithmetic_or_comparison_operator(&self) -> bool {
        ['+', '-', '*', '/', '>', '<']
            .iter()
            .any(|symbol| self.at_symbol(*symbol))
            || ["==", "!=", ">=", "<="]
                .iter()
                .any(|operator| self.at_operator(operator))
    }

    fn additive(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let left = self.term()?;
        self.additive_rest(left)
    }

    fn additive_rest(&mut self, mut left: Expr) -> Result<Expr, Vec<Diagnostic>> {
        loop {
            let operator = if self.at_symbol('+') {
                ArithmeticOperator::Add
            } else if self.at_symbol('-') {
                ArithmeticOperator::Subtract
            } else {
                return Ok(left);
            };
            self.bump();
            let right = self.term()?;
            left = arithmetic(left, operator, right);
        }
    }

    fn term(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let left = self.factor()?;
        self.term_rest(left)
    }

    fn term_rest(&mut self, mut left: Expr) -> Result<Expr, Vec<Diagnostic>> {
        loop {
            if self.at_symbol('/') {
                return Err(self.error(
                    "MORVA1027",
                    "division has no operator; use an explicitly rounding function such as div_floor(a, b) or div_half_up(a, b)",
                ));
            }
            if !self.at_symbol('*') {
                return Ok(left);
            }
            self.bump();
            let right = self.factor()?;
            left = arithmetic(left, ArithmeticOperator::Multiply, right);
        }
    }

    fn factor(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        if self.at_symbol('-') {
            let operator_span = self.bump().span;
            let operand = self.factor()?;
            let span = Span::covering(operator_span, operand.span);
            return Ok(Expr {
                kind: ExprKind::Negate(Box::new(operand)),
                span,
            });
        }
        if self.at_symbol('(') {
            let opening = self.bump().span;
            let inner = self.additive()?;
            if !self.at_symbol(')') {
                return Err(self.error("MORVA1026", "expected ')' to close the grouped expression"));
            }
            let closing = self.bump().span;
            return Ok(Expr {
                kind: inner.kind,
                span: Span::covering(opening, closing),
            });
        }
        self.primary()
    }

    fn comparison(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let left = self.additive()?;
        self.comparison_rest(left)
    }

    fn comparison_rest(&mut self, left: Expr) -> Result<Expr, Vec<Diagnostic>> {
        let operator = if self.at_operator("==") {
            Some(BinaryOperator::Equal)
        } else if self.at_operator("!=") {
            Some(BinaryOperator::NotEqual)
        } else if self.at_operator(">=") {
            Some(BinaryOperator::GreaterEqual)
        } else if self.at_operator("<=") {
            Some(BinaryOperator::LessEqual)
        } else if self.at_symbol('>') {
            Some(BinaryOperator::Greater)
        } else if self.at_symbol('<') {
            Some(BinaryOperator::Less)
        } else {
            None
        };
        if let Some(operator) = operator {
            self.bump();
            let right = self.additive()?;
            let span = Span::covering(left.span, right.span);
            Ok(Expr {
                kind: ExprKind::Binary {
                    left: Box::new(left),
                    operator,
                    right: Box::new(right),
                },
                span,
            })
        } else {
            Ok(left)
        }
    }

    fn primary(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let token = self.current().clone();
        match &token.kind {
            TokenKind::Integer(value) => {
                let parsed = value.parse::<i64>().map_err(|_| {
                    vec![Diagnostic::new(
                        "MORVA1012",
                        "integer literal is outside the supported 64-bit range",
                        token.span,
                    )]
                })?;
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Integer(parsed),
                    span: token.span,
                })
            }
            TokenKind::Identifier(value) if value == "true" || value == "false" => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Boolean(value == "true"),
                    span: token.span,
                })
            }
            TokenKind::String(text) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::String(text.clone()),
                    span: token.span,
                })
            }
            TokenKind::Decimal(text) => {
                let literal = parse_decimal(text).ok_or_else(|| {
                    vec![Diagnostic::new(
                        "MORVA1012",
                        "decimal literal exceeds the supported precision",
                        token.span,
                    )]
                })?;
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Decimal(literal),
                    span: token.span,
                })
            }
            TokenKind::Identifier(name)
                if AggregateFunction::from_name(name).is_some()
                    && self.next_is_symbol('(')
                    && self.peek_is_identifier(3, "in") =>
            {
                self.aggregate()
            }
            TokenKind::Symbol('[') => {
                self.bump();
                let mut items = Vec::new();
                self.newlines();
                if !self.at_symbol(']') {
                    loop {
                        self.newlines();
                        items.push(self.reference_name("expected an instance name in the list")?);
                        self.newlines();
                        if self.at_symbol(',') {
                            self.bump();
                            continue;
                        }
                        break;
                    }
                }
                if !self.at_symbol(']') {
                    return Err(self.error("MORVA1026", "expected ']' to close the list"));
                }
                let closing = self.bump().span;
                Ok(Expr {
                    span: Span::covering(token.span, closing),
                    kind: ExprKind::List(items),
                })
            }
            TokenKind::Identifier(_) if self.next_is_symbol('(') => {
                let function = self.reference_name("expected a function name")?;
                self.bump();
                let mut arguments = Vec::new();
                if !self.at_symbol(')') {
                    loop {
                        arguments.push(self.additive()?);
                        if self.at_symbol(',') {
                            self.bump();
                            continue;
                        }
                        break;
                    }
                }
                if !self.at_symbol(')') {
                    return Err(self.error("MORVA1026", "expected ')' to close the call"));
                }
                let closing = self.bump().span;
                Ok(Expr {
                    span: Span::covering(function.span, closing),
                    kind: ExprKind::Call {
                        function,
                        arguments,
                    },
                })
            }
            TokenKind::Identifier(_) => {
                let path = self.path()?;
                Ok(Expr {
                    span: path.span,
                    kind: ExprKind::Path(path),
                })
            }
            _ => Err(self.error("MORVA1013", "expected an expression")),
        }
    }

    /// `sum(x in source where p ..., value)`, `count(x in source where p ...)`,
    /// `forall(x in source where p ..., q)` or `exists(x in source where p ...)`.
    fn aggregate(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let function_name = self.reference_name("expected an aggregate")?;
        let function = AggregateFunction::from_name(&function_name.text).expect("checked");
        self.bump(); // (
        let binder = self.declared_name("expected a row name")?;
        self.bump(); // in
        let source = self.path()?;
        let mut filters = Vec::new();
        while self.at_identifier("where") {
            self.bump();
            filters.push(self.expression()?);
        }
        let value = match function {
            AggregateFunction::Sum => {
                if !self.at_symbol(',') {
                    return Err(self.error("MORVA1029", "sum needs ', row.field' after the rows"));
                }
                self.bump();
                Some(Box::new(self.additive()?))
            }
            AggregateFunction::ForAll => {
                if !self.at_symbol(',') {
                    return Err(
                        self.error("MORVA1029", "forall needs ', predicate' after the rows")
                    );
                }
                self.bump();
                Some(Box::new(self.expression()?))
            }
            AggregateFunction::Count | AggregateFunction::Exists => None,
        };
        if !self.at_symbol(')') {
            return Err(self.error("MORVA1026", "expected ')' to close the aggregate"));
        }
        let closing = self.bump().span;
        Ok(Expr {
            span: Span::covering(function_name.span, closing),
            kind: ExprKind::Aggregate {
                function,
                binder,
                source,
                filters,
                value,
            },
        })
    }

    fn path(&mut self) -> Result<Path, Vec<Diagnostic>> {
        let mut segments = vec![self.reference_name("expected a path")?];
        while self.at_symbol('.') {
            self.bump();
            segments.push(self.reference_name("expected a name after '.'")?);
        }
        let span = Span::covering(
            segments[0].span,
            segments.last().expect("path segment").span,
        );
        Ok(Path { segments, span })
    }

    /// `opaque "reason"`, optionally followed by a skipped `{ ... }` payload.
    fn opaque_rule(&mut self) -> Result<OpaqueRule, Vec<Diagnostic>> {
        let start = self.bump().span;
        let TokenKind::String(reason) = self.current().kind.clone() else {
            return Err(self.error("MORVA1032", "expected a string reason after opaque"));
        };
        let end = self.bump().span;
        if reason.trim().is_empty() {
            return Err(vec![Diagnostic::new(
                "MORVA1032",
                "opaque reason must not be empty",
                end,
            )]);
        }
        if self.at_symbol('{') {
            self.bump();
            self.skip_balanced_contents()?;
        }
        self.line_end("unexpected token after opaque rule")?;
        Ok(OpaqueRule {
            reason,
            span: Span {
                start: start.start,
                end: end.end,
            },
        })
    }

    fn skip_implementation_hint(
        &mut self,
        kind: SoftBehaviorKind,
    ) -> Result<SoftBehavior, Vec<Diagnostic>> {
        let span = self.bump().span;
        self.expect_block("expected block after implementation_hint")?;
        self.skip_balanced_contents()?;
        self.line_end("unexpected token after implementation_hint block")?;
        Ok(SoftBehavior { kind, span })
    }

    fn skip_soft_behavior_line(
        &mut self,
        kind: SoftBehaviorKind,
    ) -> Result<SoftBehavior, Vec<Diagnostic>> {
        let span = self.bump().span;
        while !self.at_eof() && !self.at_newline() && !self.at_symbol('}') {
            if self.at_symbol('{') {
                return Err(self.error("MORVA1014", "unexpected block for soft behavior item"));
            }
            self.bump();
        }
        if self.at_newline() {
            self.bump();
        }
        Ok(SoftBehavior { kind, span })
    }

    fn skip_compatibility_item(&mut self) -> Result<(), Vec<Diagnostic>> {
        while !self.at_eof() && !self.at_newline() && !self.at_symbol('}') {
            if self.at_symbol('{') {
                self.bump();
                self.skip_balanced_contents()?;
                break;
            }
            self.bump();
        }
        if self.at_newline() {
            self.bump();
        }
        Ok(())
    }

    fn skip_balanced_contents(&mut self) -> Result<(), Vec<Diagnostic>> {
        let opening = self.previous().span;
        let mut depth = 1usize;
        while !self.at_eof() {
            if self.at_symbol('{') {
                depth += 1;
            } else if self.at_symbol('}') {
                depth -= 1;
                if depth == 0 {
                    self.bump();
                    return Ok(());
                }
            }
            self.bump();
        }
        Err(vec![Diagnostic::new(
            "MORVA1003",
            "unclosed compatibility block",
            opening,
        )])
    }

    fn skip_signature(&mut self) -> Result<(), Vec<Diagnostic>> {
        let mut depth = 0usize;
        while !self.at_eof() {
            if self.at_symbol('{') && depth == 0 {
                return Ok(());
            }
            if depth == 0 && self.current_declaration_kind().is_some() {
                return Err(self.error("MORVA1016", "expected declaration block"));
            }
            if self.at_newline() {
                if depth == 0 {
                    self.newlines();
                    return if self.at_symbol('{') {
                        Ok(())
                    } else {
                        Err(self.error("MORVA1016", "expected declaration block"))
                    };
                }
                self.bump();
                continue;
            }
            if self.at_symbol('(') {
                depth += 1;
            } else if self.at_symbol(')') {
                if depth == 0 {
                    return Err(self.error("MORVA1015", "unexpected ')'"));
                }
                depth -= 1;
            } else if self.at_symbol('}') && depth == 0 {
                return Err(self.error("MORVA1016", "expected declaration block"));
            }
            self.bump();
        }
        Err(self.error("MORVA1016", "expected declaration block"))
    }

    fn expect_block(&mut self, message: &str) -> Result<(), Vec<Diagnostic>> {
        self.newlines();
        if self.at_symbol('{') {
            self.bump();
            Ok(())
        } else {
            Err(self.error("MORVA1016", message))
        }
    }

    fn expression_separator(&mut self) -> Result<(), Vec<Diagnostic>> {
        if self.at_symbol(';') {
            self.bump();
        }
        if self.at_newline() || self.at_symbol('}') {
            Ok(())
        } else {
            Err(self.error("MORVA1017", "expected a line break between expressions"))
        }
    }

    fn line_end(&mut self, message: &str) -> Result<(), Vec<Diagnostic>> {
        if self.at_symbol(';') {
            self.bump();
        }
        if self.at_newline() {
            self.bump();
            Ok(())
        } else if self.at_symbol('}') || self.at_eof() {
            Ok(())
        } else {
            Err(self.error("MORVA1018", message))
        }
    }

    fn declared_name(&mut self, message: &str) -> Result<Name, Vec<Diagnostic>> {
        let name = self.reference_name(message)?;
        if RESERVED_NAMES.contains(&name.text.as_str()) {
            Err(vec![Diagnostic::new(
                "MORVA1019",
                format!("'{}' is reserved and cannot be used as a name", name.text),
                name.span,
            )])
        } else {
            Ok(name)
        }
    }

    fn type_name(&mut self, message: &str) -> Result<Name, Vec<Diagnostic>> {
        let name = self.reference_name(message)?;
        if name.text == "List" && self.at_symbol('<') {
            // `List<Entry>` is one type name; the checker resolves the entity.
            self.bump();
            let element = self.qualified_name("expected an entity name in List<...>")?;
            if !self.at_symbol('>') {
                return Err(self.error("MORVA1020", "expected '>' after the List element type"));
            }
            let closing = self.bump().span;
            return Ok(Name {
                text: format!("List<{}>", element.text),
                span: Span::covering(name.span, closing),
            });
        }
        if name.text != "Money" || !self.at_symbol('<') {
            return Ok(self.qualified_rest(name)?.0);
        }
        // `Money<PHP>` is one type name; the checker validates the currency.
        self.bump();
        let currency = self.reference_name("expected a currency code in Money<...>")?;
        if !self.at_symbol('>') {
            return Err(self.error("MORVA1020", "expected '>' after the Money currency"));
        }
        let closing = self.bump().span;
        Ok(Name {
            text: format!("Money<{}>", currency.text),
            span: Span::covering(name.span, closing),
        })
    }

    fn next_is_identifier(&self, expected: &str) -> bool {
        self.peek_is_identifier(1, expected)
    }

    fn peek_is_identifier(&self, offset: usize, expected: &str) -> bool {
        self.tokens.get(self.cursor + offset).is_some_and(
            |token| matches!(&token.kind, TokenKind::Identifier(value) if value == expected),
        )
    }

    fn next_is_symbol(&self, expected: char) -> bool {
        self.tokens
            .get(self.cursor + 1)
            .is_some_and(|token| token.kind == TokenKind::Symbol(expected))
    }

    fn reference_name(&mut self, message: &str) -> Result<Name, Vec<Diagnostic>> {
        let token = self.current().clone();
        if let TokenKind::Identifier(text) = token.kind {
            self.bump();
            Ok(Name {
                text,
                span: token.span,
            })
        } else {
            Err(self.error("MORVA1020", message))
        }
    }

    fn expect_symbol(
        &mut self,
        symbol: char,
        code: &'static str,
        message: &str,
    ) -> Result<(), Vec<Diagnostic>> {
        if self.at_symbol(symbol) {
            self.bump();
            Ok(())
        } else {
            Err(self.error(code, message))
        }
    }

    fn current_declaration_kind(&self) -> Option<&str> {
        let value = identifier_text(self.current())?;
        (SEMANTIC_DECLARATION_KINDS.contains(&value)
            || COMPATIBILITY_CONTAINER_KINDS.contains(&value))
        .then_some(value)
    }

    fn current_soft_behavior_kind(&self) -> Option<SoftBehaviorKind> {
        match identifier_text(self.current())? {
            "atomic" => Some(SoftBehaviorKind::Atomic),
            "idempotent" => Some(SoftBehaviorKind::Idempotent),
            "timeout" => Some(SoftBehaviorKind::Timeout),
            "retry" => Some(SoftBehaviorKind::Retry),
            _ => None,
        }
    }

    fn at_identifier(&self, expected: &str) -> bool {
        matches!(&self.current().kind, TokenKind::Identifier(value) if value == expected)
    }

    fn at_operator(&self, expected: &str) -> bool {
        matches!(&self.current().kind, TokenKind::Operator(value) if *value == expected)
    }

    fn at_symbol(&self, expected: char) -> bool {
        self.current().kind == TokenKind::Symbol(expected)
    }

    fn at_newline(&self) -> bool {
        self.current().kind == TokenKind::Newline
    }

    fn at_eof(&self) -> bool {
        self.current().kind == TokenKind::Eof
    }

    fn newlines(&mut self) {
        while self.at_newline() {
            self.bump();
        }
    }

    fn current(&self) -> &Token {
        &self.tokens[self.cursor]
    }

    fn previous(&self) -> &Token {
        &self.tokens[self.cursor - 1]
    }

    fn bump(&mut self) -> &Token {
        let index = self.cursor;
        if !self.at_eof() {
            self.cursor += 1;
        }
        &self.tokens[index]
    }

    fn error(&self, code: &'static str, message: &str) -> Vec<Diagnostic> {
        vec![Diagnostic::new(code, message, self.current().span)]
    }
}

fn arithmetic(left: Expr, operator: ArithmeticOperator, right: Expr) -> Expr {
    let span = Span::covering(left.span, right.span);
    Expr {
        kind: ExprKind::Arithmetic {
            left: Box::new(left),
            operator,
            right: Box::new(right),
        },
        span,
    }
}

/// Parses `digits.digits` into an exact mantissa and scale. Scale is capped
/// at 18 fraction digits and the mantissa must fit in 96 bits so later exact
/// arithmetic keeps head room in `i128`.
fn parse_decimal(text: &str) -> Option<DecimalLiteral> {
    let (whole, fraction) = text.split_once('.')?;
    let scale = u32::try_from(fraction.len()).ok()?;
    if scale > 18 {
        return None;
    }
    let mantissa = format!("{whole}{fraction}").parse::<i128>().ok()?;
    (mantissa < (1i128 << 96)).then_some(DecimalLiteral { mantissa, scale })
}

fn identifier_text(token: &Token) -> Option<&str> {
    match &token.kind {
        TokenKind::Identifier(value) => Some(value),
        _ => None,
    }
}
