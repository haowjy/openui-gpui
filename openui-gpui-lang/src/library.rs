//! A component library (spec prompt.md §2: the LibrarySpec): each component's positional
//! params and their JSON Schemas, the library's functions and actions, and the built-ins every
//! library has.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value as J;

use crate::ordered::OJ;
use crate::value::Value;

/// One positional param of a component, function or action.
#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub required: bool,
    /// The schema's `default`.
    pub default: Option<Value>,
    pub schema: Option<J>,
    /// Takes a `$name` two-way (its signature prints `$binding<…>`).
    pub bindable: bool,
}

/// Whether a call computes a value or acts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Function,
    Action,
}

/// A call the runtime knows: a built-in, or a library function or action.
#[derive(Clone, Debug)]
pub struct CallDef {
    pub kind: Kind,
    pub params: Vec<Param>,
    pub builtin: bool,
    /// Reads its args unevaluated (`@Each`, `@Run`, `@Set`, `@Reset`, `Action`).
    pub lazy: bool,
    /// A library call's params as one object schema, and its result's schema.
    pub params_schema: Option<J>,
    pub returns: Option<J>,
}

/// A library: what a program may call.
#[derive(Clone, Debug, Default)]
pub struct Library {
    pub id: String,
    pub version: String,
    /// The component a program's fallback entry calls.
    pub root: Option<String>,
    pub components: IndexMap<String, Component>,
    pub calls: IndexMap<String, CallDef>,
    /// The LibrarySpec as read.
    pub spec: OJ,
}

/// A component's params, in positional order, and its description.
#[derive(Clone, Debug)]
pub struct Component {
    pub params: Vec<Param>,
    pub description: String,
    pub signature: String,
}

/// Built-in functions and their param names, in prompt order.
pub const BUILTIN_FUNCTIONS: [(&str, &[&str]); 14] = [
    ("Count", &["array"]),
    ("First", &["array"]),
    ("Last", &["array"]),
    ("Sum", &["numbers"]),
    ("Avg", &["numbers"]),
    ("Min", &["numbers"]),
    ("Max", &["numbers"]),
    ("Sort", &["array", "field", "direction"]),
    ("Filter", &["array", "field", "operator", "value"]),
    ("Round", &["number", "decimals"]),
    ("Abs", &["number"]),
    ("Floor", &["number"]),
    ("Ceil", &["number"]),
    ("Each", &["array", "varName", "template"]),
];

/// Built-in actions and their param names.
pub const BUILTIN_ACTIONS: [(&str, &[&str]); 5] = [
    ("Run", &["ref"]),
    ("ToAssistant", &["message", "context"]),
    ("OpenUrl", &["url"]),
    ("Set", &["variable", "value"]),
    ("Reset", &["variable"]),
];

const LAZY: [&str; 5] = ["Each", "Run", "Set", "Reset", "Action"];

static BUILTINS: LazyLock<IndexMap<String, CallDef>> = LazyLock::new(|| {
    let def = |kind, names: &[&str], name: &str| CallDef {
        kind,
        params: names
            .iter()
            .map(|n| Param { name: n.to_string(), required: false, default: None, schema: None, bindable: false })
            .collect(),
        builtin: true,
        lazy: LAZY.contains(&name),
        params_schema: None,
        returns: None,
    };
    let mut calls = IndexMap::new();
    for (name, params) in BUILTIN_FUNCTIONS {
        calls.insert(name.to_string(), def(Kind::Function, params, name));
    }
    for (name, params) in BUILTIN_ACTIONS {
        calls.insert(name.to_string(), def(Kind::Action, params, name));
    }
    let mut action = def(Kind::Action, &["steps"], "Action");
    action.params[0].required = true;
    calls.insert("Action".into(), action);
    calls
});

/// A built-in function, a built-in action, or `Action`.
pub fn is_builtin(name: &str) -> bool {
    BUILTINS.contains_key(name)
}

/// `Query` or `Mutation`.
pub fn is_reserved(name: &str) -> bool {
    name == "Query" || name == "Mutation"
}

static BINDING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\w+)\??: \$binding<").unwrap());
static ZOD_LAZY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^__schema\d+$").unwrap());

impl Library {
    /// The built-ins alone.
    pub fn builtins() -> Library {
        Library { calls: BUILTINS.clone(), ..Library::default() }
    }

    /// A library from its LibrarySpec JSON text (`{id, version, root, schema, components, …}`).
    pub fn from_text(text: &str) -> Result<Library, serde_json::Error> {
        Ok(Library::from_ordered(&OJ::parse(text)?))
    }

    /// A library from a LibrarySpec, its keys in positional order.
    pub fn from_ordered(spec: &OJ) -> Library {
        let schema = spec.get("schema").unwrap_or(spec);
        let signatures = spec.get("components").and_then(OJ::as_object);
        let bindable = |name: &str| -> HashSet<String> {
            signatures
                .and_then(|c| c.get(name))
                .and_then(|c| c.get("signature"))
                .and_then(OJ::as_str)
                .map(|sig| BINDING.captures_iter(sig).map(|m| m[1].to_string()).collect())
                .unwrap_or_default()
        };
        let empty = IndexMap::new();
        let defs = schema.get("$defs").and_then(OJ::as_object).unwrap_or(&empty);
        let names: Option<HashSet<&str>> =
            schema.get("properties").and_then(OJ::as_object).map(|p| p.keys().map(String::as_str).collect());
        let actions = schema.get("actions").and_then(OJ::as_object).unwrap_or(&empty);
        let functions = schema.get("functions").and_then(OJ::as_object).unwrap_or(&empty);
        let action_names: HashSet<&str> = ["ActionExpression", "OpenUrl", "ToAssistant"]
            .into_iter()
            .chain(actions.keys().map(String::as_str))
            .collect();
        // Action shapes and named prop types are data, never components.
        let mut data: HashMap<String, J> = HashMap::new();
        for (name, body) in defs {
            if ZOD_LAZY.is_match(name) {
                continue;
            }
            let is_data = match &names {
                Some(names) => !names.contains(name.as_str()),
                None => action_names.contains(name.as_str()),
            };
            if is_data {
                data.insert(format!("#/$defs/{name}"), body.to_json());
            }
        }
        let mut components = IndexMap::new();
        for (name, def) in defs {
            let skip = match &names {
                Some(names) => !names.contains(name.as_str()),
                None => data.contains_key(&format!("#/$defs/{name}")),
            };
            if skip {
                continue;
            }
            let bindable = bindable(name);
            let mut params = compile_params(def, &data);
            for p in &mut params {
                p.bindable = bindable.contains(&p.name);
            }
            let info = signatures.and_then(|c| c.get(name));
            let text = |k: &str| info.and_then(|i| i.get(k)).and_then(OJ::as_str).unwrap_or("").to_string();
            let description =
                def.get("description").and_then(OJ::as_str).map(str::to_string).unwrap_or_else(|| text("description"));
            components.insert(name.clone(), Component { params, description, signature: text("signature") });
        }
        let mut calls = BUILTINS.clone();
        for (map, kind) in [(functions, Kind::Function), (actions, Kind::Action)] {
            for (name, f) in map {
                let p = f.get("params").cloned().unwrap_or(OJ::Null);
                calls.insert(
                    name.clone(),
                    CallDef {
                        kind,
                        params: compile_params(&p, &data),
                        builtin: false,
                        lazy: false,
                        params_schema: Some(p.to_json()),
                        returns: f.get("returns").map(OJ::to_json),
                    },
                );
            }
        }
        let text = |k: &str| spec.get(k).and_then(OJ::as_str).map(str::to_string);
        Library {
            id: text("id").unwrap_or_default(),
            version: text("version").unwrap_or_default(),
            root: text("root"),
            components,
            calls,
            spec: spec.clone(),
        }
    }

    pub fn component(&self, name: &str) -> Option<&Component> {
        self.components.get(name)
    }

    /// A built-in, or one of the library's functions or actions.
    pub fn call(&self, name: &str) -> Option<&CallDef> {
        self.calls.get(name)
    }

    /// One of the library's own functions (not a built-in).
    pub fn function(&self, name: &str) -> Option<&CallDef> {
        self.calls.get(name).filter(|c| !c.builtin && c.kind == Kind::Function)
    }

    /// One of the library's own actions (not a built-in).
    pub fn action(&self, name: &str) -> Option<&CallDef> {
        self.calls.get(name).filter(|c| !c.builtin && c.kind == Kind::Action)
    }
}

fn compile_params(def: &OJ, data: &HashMap<String, J>) -> Vec<Param> {
    let empty = IndexMap::new();
    let properties = def.get("properties").and_then(OJ::as_object).unwrap_or(&empty);
    let required: Vec<&str> = def
        .get("required")
        .and_then(OJ::as_array)
        .map(|r| r.iter().filter_map(OJ::as_str).collect())
        .unwrap_or_default();
    properties
        .iter()
        .map(|(key, schema)| {
            let schema = schema.to_json();
            let schema = if data.is_empty() { schema } else { inline(&schema, data, &mut Vec::new()) };
            Param {
                name: key.clone(),
                required: required.contains(&key.as_str()),
                default: default_of(&schema),
                schema: Some(schema),
                bindable: false,
            }
        })
        .collect()
}

/// `{ $ref: "#/$defs/Shape", … }` → that shape's body plus the keys beside the `$ref`, so action
/// slots and named prop types validate as inline schemas. A shape that refers to itself stays a
/// `$ref` inside its own body.
fn inline(node: &J, data: &HashMap<String, J>, inlining: &mut Vec<String>) -> J {
    match node {
        J::Object(fields) => {
            if let Some(r) = fields.get("$ref").and_then(J::as_str) {
                let Some(body) = data.get(r) else { return node.clone() };
                if inlining.iter().any(|i| i == r) {
                    return node.clone();
                }
                inlining.push(r.to_string());
                let mut out = match inline(body, data, inlining) {
                    J::Object(o) => o,
                    _ => serde_json::Map::new(),
                };
                inlining.pop();
                for (k, v) in fields {
                    if k != "$ref" {
                        out.insert(k.clone(), v.clone());
                    }
                }
                return J::Object(out);
            }
            J::Object(fields.iter().map(|(k, v)| (k.clone(), inline(v, data, inlining))).collect())
        }
        J::Array(items) => J::Array(items.iter().map(|v| inline(v, data, inlining)).collect()),
        other => other.clone(),
    }
}

/// A schema fragment's `default`.
pub fn default_of(schema: &J) -> Option<Value> {
    schema.as_object()?.get("default").map(Value::from_json)
}
