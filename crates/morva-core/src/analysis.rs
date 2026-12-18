use crate::{Declaration, Diagnostic, Document, SoftBehaviorKind, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeKind {
    CompatibilityContainer {
        kind: String,
        name: String,
    },
    ActionSoftBehavior {
        action: String,
        behavior: SoftBehaviorKind,
    },
    /// An `opaque "reason"` rule: a business rule the model admits it does not
    /// express (DKS-1309).
    OpaqueRule {
        action: String,
        reason: String,
    },
}

impl NoticeKind {
    /// How far Morva goes with the noticed construct. Every notice today is
    /// emitted for something that is only parsed: it is neither validated nor
    /// executed by simulation.
    pub fn support(&self) -> SupportLevel {
        SupportLevel::Parsed
    }

    /// Whether ignoring the construct can make a model look safer than it is.
    /// Compatibility containers only group declarations that are still checked,
    /// and implementation hints carry no business rule, so both are advisory.
    /// The remaining soft behaviors state guarantees (atomicity, idempotency,
    /// timeouts, retries) that nothing enforces yet, so they are critical.
    /// An opaque rule is a business rule outside the model, so it is critical.
    pub fn criticality(&self) -> Criticality {
        match self {
            Self::CompatibilityContainer { .. } => Criticality::Advisory,
            Self::OpaqueRule { .. } => Criticality::Critical,
            Self::ActionSoftBehavior { behavior, .. } => {
                if behavior.is_critical() {
                    Criticality::Critical
                } else {
                    Criticality::Advisory
                }
            }
        }
    }
}

/// The deepest level Morva reaches for a construct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SupportLevel {
    /// Accepted by the parser only.
    Parsed,
    /// Parsed and semantically validated by `check`.
    Checked,
    /// Checked and evaluated by `simulate`.
    Executable,
}

impl SupportLevel {
    pub const ALL: [Self; 3] = [Self::Parsed, Self::Checked, Self::Executable];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Parsed => "parsed",
            Self::Checked => "checked",
            Self::Executable => "executable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Criticality {
    /// Ignoring the construct can hide a broken business guarantee.
    Critical,
    /// The construct is informational or structural.
    Advisory,
}

impl Criticality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::Advisory => "advisory",
        }
    }
}

/// How `check` and `simulate` treat critical constructs that Morva does not
/// execute. `Compatible` keeps the historical warning-only behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CheckMode {
    #[default]
    Compatible,
    Strict,
}

impl CheckMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compatible => "compatible",
            Self::Strict => "strict",
        }
    }
}

/// Stable machine reason attached to a notice that strict mode turns into an
/// error.
pub const STRICT_BLOCKING_REASON: &str = "critical_declaration_not_executed";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub kind: NoticeKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalysisReport {
    pub errors: Vec<Diagnostic>,
    pub notices: Vec<Notice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalysisFinding<'a> {
    Error(&'a Diagnostic),
    Notice(&'a Notice),
}

impl Notice {
    pub fn support(&self) -> SupportLevel {
        self.kind.support()
    }

    pub fn criticality(&self) -> Criticality {
        self.kind.criticality()
    }

    /// True when `mode` turns this notice into a failing finding.
    pub fn blocks(&self, mode: CheckMode) -> bool {
        mode == CheckMode::Strict && self.criticality() == Criticality::Critical
    }
}

impl AnalysisFinding<'_> {
    pub fn span(&self) -> Span {
        match self {
            Self::Error(error) => error.span,
            Self::Notice(notice) => notice.span,
        }
    }
}

impl AnalysisReport {
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    /// True when the model passes `check` in `mode`: no semantic errors and,
    /// in strict mode, no critical construct that is only parsed.
    pub fn passes(&self, mode: CheckMode) -> bool {
        !self.has_errors() && !self.notices.iter().any(|notice| notice.blocks(mode))
    }

    pub fn findings(&self) -> Vec<AnalysisFinding<'_>> {
        let mut findings = self
            .errors
            .iter()
            .map(AnalysisFinding::Error)
            .chain(self.notices.iter().map(AnalysisFinding::Notice))
            .collect::<Vec<_>>();
        findings.sort_by_key(|finding| {
            let span = finding.span();
            let severity = match finding {
                AnalysisFinding::Error(_) => 0u8,
                AnalysisFinding::Notice(_) => 1u8,
            };
            (span.start, span.end, severity)
        });
        findings
    }
}

pub fn analyze(document: &Document) -> AnalysisReport {
    let errors = crate::semantic::check(document);
    let mut notices = Vec::new();
    collect_notices(&document.declarations, &mut notices);
    notices.sort_by_key(|notice| (notice.span.start, notice.span.end));
    AnalysisReport { errors, notices }
}

fn collect_notices(declarations: &[Declaration], notices: &mut Vec<Notice>) {
    for declaration in declarations {
        if let Declaration::Container(container) = declaration {
            notices.push(Notice {
                code: "MORVA5001",
                message: format!(
                    "compatibility {} '{}' is parsed but not semantically validated",
                    container.kind, container.name.text
                ),
                span: container.name.span,
                kind: NoticeKind::CompatibilityContainer {
                    kind: container.kind.clone(),
                    name: container.name.text.clone(),
                },
            });
        }
        if let Declaration::Action(action) = declaration {
            for behavior in &action.soft_behaviors {
                notices.push(Notice {
                    code: "MORVA5002",
                    message: format!(
                        "action '{}' soft behavior '{}' is parsed but not semantically validated or executed by simulation",
                        action.name.text,
                        behavior.kind.as_str()
                    ),
                    span: behavior.span,
                    kind: NoticeKind::ActionSoftBehavior {
                        action: action.name.text.clone(),
                        behavior: behavior.kind,
                    },
                });
            }
            for rule in &action.opaque_rules {
                notices.push(Notice {
                    code: "MORVA5003",
                    message: format!(
                        "action '{}' contains an opaque rule that is not modeled and cannot be simulated: {:?}",
                        action.name.text, rule.reason
                    ),
                    span: rule.span,
                    kind: NoticeKind::OpaqueRule {
                        action: action.name.text.clone(),
                        reason: rule.reason.clone(),
                    },
                });
            }
        }
        collect_notices(declaration.declarations(), notices);
    }
}
