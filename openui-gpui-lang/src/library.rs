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
    pub description: String,
    pub signature: String,
}

/// A named group of components for system prompt organization.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ComponentGroup {
    pub name: String,
    pub components: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A library: what a program may call.
#[derive(Clone, Debug, Default)]
pub struct Library {
    pub id: String,
    pub version: String,
    /// The component a program's fallback entry calls.
    pub root: Option<String>,
    pub components: IndexMap<String, Component>,
    pub component_groups: Vec<ComponentGroup>,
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
        description: String::new(),
        signature: String::new(),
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

    /// Starts building a new custom library from the built-ins.
    pub fn builder() -> LibraryBuilder {
        LibraryBuilder { library: Library::builtins() }
    }

    /// Starts extending this library with added, overridden, or removed components/functions/actions.
    pub fn extend(&self) -> LibraryBuilder {
        LibraryBuilder { library: self.clone() }
    }

    /// Generates the system prompt for this library (or OpenUI Gateway's `]]>openui:config` block
    /// when `options.cloud` is true).
    pub fn prompt(&self, options: &crate::prompt::PromptOptions) -> String {
        crate::prompt::generate_system_prompt(self, options)
    }

    /// Alias for [`Library::prompt`].
    pub fn generate_system_prompt(&self, options: &crate::prompt::PromptOptions) -> String {
        crate::prompt::generate_system_prompt(self, options)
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
        let spec_functions = spec.get("functions").and_then(OJ::as_object);
        let spec_actions = spec.get("actions").and_then(OJ::as_object);
        for (map, spec_map, kind) in
            [(functions, spec_functions, Kind::Function), (actions, spec_actions, Kind::Action)]
        {
            for (name, f) in map {
                let p = f.get("params").cloned().unwrap_or(OJ::Null);
                let info = spec_map.and_then(|m| m.get(name));
                let description = f
                    .get("description")
                    .and_then(OJ::as_str)
                    .or_else(|| info.and_then(|i| i.get("description")).and_then(OJ::as_str))
                    .unwrap_or("")
                    .to_string();
                let signature = info.and_then(|i| i.get("signature")).and_then(OJ::as_str).unwrap_or("").to_string();
                calls.insert(
                    name.clone(),
                    CallDef {
                        kind,
                        params: compile_params(&p, &data),
                        builtin: false,
                        lazy: false,
                        params_schema: Some(p.to_json()),
                        returns: f.get("returns").map(OJ::to_json),
                        description,
                        signature,
                    },
                );
            }
        }
        let component_groups = spec
            .get("componentGroups")
            .and_then(OJ::as_array)
            .map(|groups| {
                groups
                    .iter()
                    .filter_map(|g| {
                        let name = g.get("name")?.as_str()?.to_string();
                        let comps = g
                            .get("components")
                            .and_then(OJ::as_array)
                            .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                            .unwrap_or_default();
                        let notes = g
                            .get("notes")
                            .and_then(OJ::as_array)
                            .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                            .unwrap_or_default();
                        Some(ComponentGroup { name, components: comps, notes })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let text = |k: &str| spec.get(k).and_then(OJ::as_str).map(str::to_string);
        Library {
            id: text("id").unwrap_or_default(),
            version: text("version").unwrap_or_default(),
            root: text("root"),
            components,
            component_groups,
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

/// Builder for creating a custom [`Library`] or extending an existing one in pure Rust.
#[derive(Clone, Debug)]
pub struct LibraryBuilder {
    library: Library,
}

impl LibraryBuilder {
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.library.id = id.into();
        self
    }

    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.library.version = version.into();
        self
    }

    pub fn root(mut self, root: impl Into<String>) -> Self {
        self.library.root = Some(root.into());
        self
    }

    /// Adds or replaces a component definition.
    pub fn component(mut self, name: impl Into<String>, component: Component) -> Self {
        self.library.components.insert(name.into(), component);
        self
    }

    /// Adds or replaces a component using a [`ComponentBuilder`].
    pub fn component_with(
        mut self,
        name: impl Into<String>,
        build: impl FnOnce(ComponentBuilder) -> ComponentBuilder,
    ) -> Self {
        let name = name.into();
        let comp = build(ComponentBuilder::new(&name)).build();
        self.library.components.insert(name, comp);
        self
    }

    /// Removes a component by name (and from any component groups).
    pub fn remove_component(mut self, name: &str) -> Self {
        self.library.components.shift_remove(name);
        for group in &mut self.library.component_groups {
            group.components.retain(|c| c != name);
        }
        self
    }

    /// Adds or replaces a component group for system prompt organization.
    pub fn group(mut self, group: ComponentGroup) -> Self {
        if let Some(existing) = self.library.component_groups.iter_mut().find(|g| g.name == group.name) {
            *existing = group;
        } else {
            self.library.component_groups.push(group);
        }
        self
    }

    /// Adds or replaces a custom library function (`@Name(...)`).
    pub fn function(mut self, name: impl Into<String>, build: impl FnOnce(CallBuilder) -> CallBuilder) -> Self {
        let name = name.into();
        let def = build(CallBuilder::new(&name, Kind::Function)).build();
        self.library.calls.insert(name, def);
        self
    }

    /// Adds or replaces a custom library action (`@Name(...)`).
    pub fn action(mut self, name: impl Into<String>, build: impl FnOnce(CallBuilder) -> CallBuilder) -> Self {
        let name = name.into();
        let def = build(CallBuilder::new(&name, Kind::Action)).build();
        self.library.calls.insert(name, def);
        self
    }

    /// Removes a custom function or action by name (built-ins are kept).
    pub fn remove_call(mut self, name: &str) -> Self {
        if self.library.calls.get(name).is_some_and(|c| !c.builtin) {
            self.library.calls.shift_remove(name);
        }
        self
    }

    pub fn build(self) -> Library {
        self.library
    }
}

/// Builder for a single [`Component`] definition.
#[derive(Clone, Debug)]
pub struct ComponentBuilder {
    name: String,
    params: Vec<Param>,
    description: String,
    signature: Option<String>,
}

impl ComponentBuilder {
    pub fn new(name: impl Into<String>) -> Self {
        ComponentBuilder { name: name.into(), params: Vec::new(), description: String::new(), signature: None }
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Overrides the auto-generated prompt signature.
    pub fn signature(mut self, signature: impl Into<String>) -> Self {
        self.signature = Some(signature.into());
        self
    }

    /// Adds a required positional parameter with its JSON Schema.
    pub fn required_param(mut self, name: impl Into<String>, schema: J) -> Self {
        self.params.push(Param {
            name: name.into(),
            required: true,
            default: default_of(&schema),
            schema: Some(schema),
            bindable: false,
        });
        self
    }

    /// Adds an optional positional parameter with its JSON Schema.
    pub fn optional_param(mut self, name: impl Into<String>, schema: J) -> Self {
        self.params.push(Param {
            name: name.into(),
            required: false,
            default: default_of(&schema),
            schema: Some(schema),
            bindable: false,
        });
        self
    }

    /// Adds a `$binding`-capable positional parameter with its JSON Schema.
    pub fn bindable_param(mut self, name: impl Into<String>, schema: J, required: bool) -> Self {
        self.params.push(Param {
            name: name.into(),
            required,
            default: default_of(&schema),
            schema: Some(schema),
            bindable: true,
        });
        self
    }

    /// Adds a fully configured [`Param`].
    pub fn param(mut self, param: Param) -> Self {
        self.params.push(param);
        self
    }

    pub fn build(self) -> Component {
        let signature = self.signature.unwrap_or_else(|| format_signature(&self.name, &self.params, None));
        Component { params: self.params, description: self.description, signature }
    }
}

/// Builder for a custom library function or action ([`CallDef`]).
#[derive(Clone, Debug)]
pub struct CallBuilder {
    name: String,
    kind: Kind,
    params: Vec<Param>,
    returns: Option<J>,
    description: String,
    signature: Option<String>,
}

impl CallBuilder {
    pub fn new(name: impl Into<String>, kind: Kind) -> Self {
        CallBuilder {
            name: name.into(),
            kind,
            params: Vec::new(),
            returns: None,
            description: String::new(),
            signature: None,
        }
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    pub fn signature(mut self, signature: impl Into<String>) -> Self {
        self.signature = Some(signature.into());
        self
    }

    pub fn required_param(mut self, name: impl Into<String>, schema: J) -> Self {
        self.params.push(Param {
            name: name.into(),
            required: true,
            default: default_of(&schema),
            schema: Some(schema),
            bindable: false,
        });
        self
    }

    pub fn optional_param(mut self, name: impl Into<String>, schema: J) -> Self {
        self.params.push(Param {
            name: name.into(),
            required: false,
            default: default_of(&schema),
            schema: Some(schema),
            bindable: false,
        });
        self
    }

    pub fn returns(mut self, schema: J) -> Self {
        self.returns = Some(schema);
        self
    }

    pub fn build(self) -> CallDef {
        let mut properties = serde_json::Map::new();
        let mut required = Vec::new();
        for p in &self.params {
            properties.insert(p.name.clone(), p.schema.clone().unwrap_or_else(|| serde_json::json!({})));
            if p.required {
                required.push(J::String(p.name.clone()));
            }
        }
        let mut obj = serde_json::Map::new();
        obj.insert("type".into(), J::String("object".into()));
        obj.insert("properties".into(), J::Object(properties));
        if !required.is_empty() {
            obj.insert("required".into(), J::Array(required));
        }
        let signature =
            self.signature.unwrap_or_else(|| format_signature(&self.name, &self.params, self.returns.as_ref()));
        CallDef {
            kind: self.kind,
            params: self.params,
            builtin: false,
            lazy: false,
            params_schema: Some(J::Object(obj)),
            returns: self.returns,
            description: self.description,
            signature,
        }
    }
}

pub(crate) fn format_signature(name: &str, params: &[Param], returns: Option<&J>) -> String {
    let args: Vec<String> = params
        .iter()
        .map(|p| {
            let opt = if p.required { "" } else { "?" };
            let base = p.schema.as_ref().map(crate::prompt::json_schema_type_str).unwrap_or_else(|| "any".into());
            let ty = if p.bindable { format!("$binding<{base}>") } else { base };
            format!("{}{opt}: {ty}", p.name)
        })
        .collect();
    match returns {
        Some(ret) => format!("{name}({}) -> {}", args.join(", "), crate::prompt::json_schema_type_str(ret)),
        None => format!("{name}({})", args.join(", ")),
    }
}
