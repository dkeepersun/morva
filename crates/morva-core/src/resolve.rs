//! Module scoping (DKS-1636).
//!
//! `module` is a name scope. Resolution rewrites a parsed document so that
//! every type, action, dispatch, and scenario declared in a module carries its
//! qualified name (`Payments.Order`) and every reference names its target the
//! same way. The checker, simulator, and protocol projection then work on
//! unique flat names and share one set of scoping rules.
//!
//! Rules:
//! - An unqualified reference is looked up in the enclosing modules from the
//!   innermost outwards, ending at the system root. In each module, its own
//!   declarations and its imports are visible.
//! - A qualified reference always starts at the system root, so it means the
//!   same thing wherever it is written.
//! - Compatibility containers are not scopes: their declarations belong to the
//!   enclosing module.
//!
//! References that do not resolve keep their source text, and the checker
//! reports them as unknown.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::Diagnostic;
use crate::ast::*;
use crate::semantic;

/// Types and run targets are separate namespaces, as they were before modules.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Namespace {
    Type,
    /// Actions and dispatches.
    RunTarget,
}

pub(crate) struct Resolution<'a> {
    pub(crate) document: Cow<'a, Document>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

/// The document with module-qualified names. Without modules the document is
/// returned unchanged.
pub(crate) fn resolve(document: &Document) -> Resolution<'_> {
    if !contains_module(&document.declarations) {
        return Resolution {
            document: Cow::Borrowed(document),
            diagnostics: Vec::new(),
        };
    }
    let mut resolver = Resolver::default();
    // Document-level declarations next to the system are already an error;
    // collecting from the document keeps their references checkable.
    resolver.collect(&document.declarations, "");
    resolver.bind_imports(&document.declarations, "");
    let mut resolved = document.clone();
    for declaration in &mut resolved.declarations {
        resolver.rewrite(declaration, "");
    }
    resolver
        .diagnostics
        .sort_by_key(|diagnostic| diagnostic.span.start);
    Resolution {
        document: Cow::Owned(resolved),
        diagnostics: resolver.diagnostics,
    }
}

/// The last segment of a possibly qualified name.
pub(crate) fn short_name(qualified: &str) -> &str {
    qualified.rsplit('.').next().unwrap_or(qualified)
}

/// Declared names whose last segment is `short`, sorted, for a hint after an
/// unqualified name was not found in scope.
pub(crate) fn qualified_candidates<'a>(
    names: impl Iterator<Item = &'a str>,
    short: &str,
) -> Vec<&'a str> {
    let mut found = names
        .filter(|name| *name != short && short_name(name) == short)
        .collect::<Vec<_>>();
    found.sort_unstable();
    found.dedup();
    found
}

/// `; did you mean A.X or B.X?`-style suffix, empty without candidates.
pub(crate) fn qualification_hint<'a>(
    names: impl Iterator<Item = &'a str>,
    missing: &str,
) -> String {
    let candidates = qualified_candidates(names, missing);
    if candidates.is_empty() {
        String::new()
    } else {
        format!(
            "; not in scope here, use its qualified name or import it: {}",
            candidates.join(", ")
        )
    }
}

fn contains_module(declarations: &[Declaration]) -> bool {
    declarations.iter().any(|declaration| {
        matches!(declaration, Declaration::Module(_)) || contains_module(declaration.declarations())
    })
}

fn qualify(module: &str, name: &str) -> String {
    if module.is_empty() {
        name.to_owned()
    } else {
        format!("{module}.{name}")
    }
}

#[derive(Default)]
struct Resolver {
    declared: HashSet<(Namespace, String)>,
    /// Qualified import name (`Module.Alias`) to its qualified target.
    imports: HashMap<(Namespace, String), String>,
    diagnostics: Vec<Diagnostic>,
}

impl Resolver {
    fn collect(&mut self, declarations: &[Declaration], module: &str) {
        for declaration in declarations {
            let name = declaration.name();
            let namespace = match declaration {
                Declaration::Entity(_) | Declaration::Enum(_) => Some(Namespace::Type),
                Declaration::Action(_) | Declaration::Dispatch(_) => Some(Namespace::RunTarget),
                _ => None,
            };
            if let Some(namespace) = namespace {
                self.declared
                    .insert((namespace, qualify(module, &name.text)));
            }
            if namespace == Some(Namespace::Type)
                && !module.is_empty()
                && semantic::is_builtin_type_name(&name.text)
            {
                // At the root the checker reports this itself.
                self.builtin_conflict(name);
            }
            match declaration {
                Declaration::Module(item) => {
                    self.collect(&item.declarations, &qualify(module, &item.name.text));
                }
                other => self.collect(other.declarations(), module),
            }
        }
    }

    fn builtin_conflict(&mut self, name: &Name) {
        self.diagnostics.push(Diagnostic::new(
            "MORVA2008",
            format!("type name '{}' conflicts with a built-in type", name.text),
            name.span,
        ));
    }

    fn bind_imports(&mut self, declarations: &[Declaration], module: &str) {
        for declaration in declarations {
            let Declaration::Module(item) = declaration else {
                self.bind_imports(declaration.declarations(), module);
                continue;
            };
            let path = qualify(module, &item.name.text);
            for import in &item.imports {
                self.bind_import(import, &path);
            }
            self.bind_imports(&item.declarations, &path);
        }
    }

    fn bind_import(&mut self, import: &Import, module: &str) {
        let local = import.local_name();
        let bound = qualify(module, &local.text);
        let mut found = false;
        for namespace in [Namespace::Type, Namespace::RunTarget] {
            let target = (namespace, import.target.text.clone());
            if !self.declared.contains(&target) {
                continue;
            }
            found = true;
            if namespace == Namespace::Type && semantic::is_builtin_type_name(&local.text) {
                self.builtin_conflict(local);
                continue;
            }
            let key = (namespace, bound.clone());
            if self.declared.contains(&key) || self.imports.contains_key(&key) {
                self.diagnostics.push(Diagnostic::new(
                    "MORVA2037",
                    format!(
                        "imported name '{}' is already used in module '{module}'; import it with 'as'",
                        local.text
                    ),
                    local.span,
                ));
                continue;
            }
            self.imports.insert(key, target.1);
        }
        if !found {
            self.diagnostics.push(Diagnostic::new(
                "MORVA2036",
                format!(
                    "import target '{}' is not a declared entity, enum, action, or dispatch; imports use the full name from the system root",
                    import.target.text
                ),
                import.target.span,
            ));
        }
    }

    /// The qualified target of a reference written inside `module`.
    fn lookup(&self, namespace: Namespace, text: &str, module: &str) -> Option<String> {
        if text.contains('.') {
            return None; // Already a name from the root.
        }
        let mut scope = module;
        loop {
            let key = (namespace, qualify(scope, text));
            if self.declared.contains(&key) {
                return Some(key.1);
            }
            if let Some(target) = self.imports.get(&key) {
                return Some(target.clone());
            }
            if scope.is_empty() {
                return None;
            }
            scope = scope.rsplit_once('.').map_or("", |(outer, _)| outer);
        }
    }

    fn reference(&self, namespace: Namespace, name: &mut Name, module: &str) {
        if let Some(target) = self.lookup(namespace, &name.text, module) {
            name.text = target;
        }
    }

    fn type_reference(&self, name: &mut Name, module: &str) {
        if semantic::is_builtin_type_name(&name.text) {
            return;
        }
        if let Some(element) = semantic::list_element_text(&name.text) {
            if !semantic::is_builtin_type_name(element)
                && let Some(target) = self.lookup(Namespace::Type, element, module)
            {
                name.text = format!("List<{target}>");
            }
            return;
        }
        self.reference(Namespace::Type, name, module);
    }

    fn rewrite(&self, declaration: &mut Declaration, module: &str) {
        match declaration {
            Declaration::System(item) => {
                for declaration in &mut item.declarations {
                    self.rewrite(declaration, module);
                }
            }
            Declaration::Module(item) => {
                item.name.text = qualify(module, &item.name.text);
                let path = item.name.text.clone();
                for declaration in &mut item.declarations {
                    self.rewrite(declaration, &path);
                }
            }
            Declaration::Container(item) => {
                item.name.text = qualify(module, &item.name.text);
                for declaration in &mut item.declarations {
                    self.rewrite(declaration, module);
                }
            }
            Declaration::Entity(item) => {
                item.name.text = qualify(module, &item.name.text);
                for field in &mut item.fields {
                    self.type_reference(&mut field.type_name, module);
                }
            }
            Declaration::Lifecycle(item) => {
                item.name.text = qualify(module, &item.name.text);
                self.type_reference(&mut item.entity, module);
            }
            Declaration::Enum(item) => item.name.text = qualify(module, &item.name.text),
            Declaration::Action(item) => {
                item.name.text = qualify(module, &item.name.text);
                for parameter in &mut item.parameters {
                    self.type_reference(&mut parameter.type_name, module);
                }
            }
            Declaration::Dispatch(item) => {
                item.name.text = qualify(module, &item.name.text);
                for parameter in &mut item.parameters {
                    self.type_reference(&mut parameter.type_name, module);
                }
                for handler in &mut item.handlers {
                    self.reference(Namespace::RunTarget, handler, module);
                }
            }
            Declaration::Scenario(item) => {
                item.name.text = qualify(module, &item.name.text);
                for item in &mut item.items {
                    if let ScenarioItem::Run(run) = item {
                        self.reference(Namespace::RunTarget, &mut run.action, module);
                    }
                }
            }
        }
    }
}
