//! Checking a program before it is kept: the parser's problems, the runtime's at its defaults,
//! and what the host does not allow (a [`Profile`]).

use crate::eval::{Eval, Host};
use crate::library::Library;
use crate::parse::{Parsed, Statement, parse};
use crate::problem::Problem;
use crate::schema::{Issue, Report};
use crate::value::{Map, Node, Value};

/// A data tool a program may query.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    pub description: String,
    /// The args object, as a signature prints it: `{id: string, status?: string}`.
    pub args: String,
    /// What it returns, the same way.
    pub returns: String,
}

/// What a program may use beyond its library.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub mutation: bool,
    pub run: bool,
    /// The data tools; None allows any tool name.
    pub tools: Option<Vec<Tool>>,
    /// Told to the model with a `Mutation` or `@Run` it may not use.
    pub not_allowed: String,
}

impl Profile {
    /// OpenUI as specified: everything.
    pub fn conformance() -> Profile {
        Profile { mutation: true, run: true, tools: None, not_allowed: String::new() }
    }

    /// A page that only reads: queries from `tools`, no mutations, no `@Run`. Change
    /// `not_allowed` to name the host's own actions.
    pub fn read_only(tools: Vec<Tool>) -> Profile {
        Profile {
            mutation: false,
            run: false,
            tools: Some(tools),
            not_allowed: "Allowed actions: @Set, @Reset, @OpenUrl, @ToAssistant. Data comes from Query only; this page never changes anything itself.".into(),
        }
    }

    fn allowed(&self) -> String {
        self.not_allowed.clone()
    }
}

/// The page at its defaults: queries read their defaults, no state set.
struct Defaults<'a> {
    parsed: &'a Parsed,
    lib: &'a Library,
}

impl Host for Defaults<'_> {
    fn state(&self, name: &str) -> Value {
        self.parsed.state.get(name).cloned().unwrap_or(Value::Null)
    }
    fn result(&self, name: &str) -> Value {
        match self.parsed.queries.iter().find(|q| q.id == name).and_then(|q| q.defaults.as_ref()) {
            Some(d) => Eval::new(self.lib, self).eval(d, false),
            None => Value::Null,
        }
    }
    fn function(&self, _: &str, _: &Map) -> Result<Value, String> {
        Ok(Value::Null)
    }
}

/// `text` parsed, with every problem found: the parser's, the runtime's at the page's
/// defaults, and the profile's.
pub fn check(text: &str, lib: &Library, profile: &Profile) -> (Parsed, Vec<Problem>) {
    let parsed = parse(text, lib);
    let mut report = Report::default();
    for s in parsed.statements.values() {
        report.current = Some(s.id().to_string());
        match &**s {
            Statement::Mutation { .. } if !profile.mutation => {
                report.push("Mutation", "", Issue::NotAllowed { hint: profile.allowed() });
            }
            Statement::Query { args, .. } => {
                if let Some(tools) = &profile.tools {
                    match args.first() {
                        Some(Node::Str(t)) if tools.iter().any(|x| x.name == *t) => {}
                        Some(Node::Str(t)) => report.push(
                            t,
                            "/tool",
                            Issue::UnknownTool { tools: tools.iter().map(|x| x.name.clone()).collect() },
                        ),
                        _ => report.push(
                            "Query",
                            "/tool",
                            Issue::NotAllowed {
                                hint: "A Query's tool is a string literal, e.g. Query(\"runs\", {}, [])".into(),
                            },
                        ),
                    }
                }
            }
            _ => {}
        }
        if !profile.run {
            let mut runs = false;
            s.expr().walk(&mut |n| {
                if let Node::Call(c) = n
                    && c.name == "Run"
                {
                    runs = true;
                }
            });
            if runs {
                report.push("Run", "", Issue::NotAllowed { hint: profile.allowed() });
            }
        }
    }
    let mut problems = parsed.errors.clone();
    problems.extend(report.errors);
    let host = Defaults { parsed: &parsed, lib };
    let ev = Eval::new(lib, &host);
    ev.root(&parsed);
    problems.extend(ev.problems.into_inner());
    (parsed, problems)
}

/// Problems as lines for the agent that wrote the program: `statement: message (hint)`.
pub fn lines(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(|p| {
            let at = p.statement_id.as_deref().map(|s| format!("{s}: ")).unwrap_or_default();
            let path = p.path.as_deref().map(|s| format!(" at {s}")).unwrap_or_default();
            let hint = p.hint.as_deref().map(|h| format!(" ({h})")).unwrap_or_default();
            format!("{at}[{}]{path} {}{hint}", p.code, p.message)
        })
        .collect::<Vec<_>>()
        .join("\n")
}
