//! A component library (spec prompt.md §2: the LibrarySpec): each component's positional
//! params and their JSON Schemas, the library's functions and actions, and the built-ins every
//! library has.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, LazyLock};

use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value as J;

use crate::ordered::OJ;
use crate::value::{Map, Value};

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

/// A library function's implementation: its args by param name in, its value or an error out.
pub type LibFn = Arc<dyn Fn(&Map) -> Result<Value, String> + Send + Sync>;

/// A call the runtime knows: a built-in, or a library function or action.
#[derive(Clone)]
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
    /// A library function's implementation; `@Name(...)` without one is a problem.
    pub run: Option<LibFn>,
}

impl fmt::Debug for CallDef {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("CallDef")
            .field("kind", &self.kind)
            .field("params", &self.params)
            .field("builtin", &self.builtin)
            .field("lazy", &self.lazy)
            .field("signature", &self.signature)
            .field("run", &self.run.is_some())
            .finish_non_exhaustive()
    }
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
        run: None,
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

    /// Starts building a new library: the built-ins and nothing else.
    pub fn builder() -> LibraryBuilder {
        LibraryBuilder { spec: OJ::Obj(IndexMap::new()), runs: IndexMap::new() }
    }

    /// Starts a new library from this one, to add, replace or remove components, functions and
    /// actions.
    pub fn extend(&self) -> LibraryBuilder {
        let runs = self.calls.iter().filter_map(|(name, c)| Some((name.clone(), c.run.clone()?))).collect();
        LibraryBuilder { spec: self.spec.clone(), runs }
    }

    /// The system prompt that teaches a model this library.
    pub fn prompt(&self, options: &crate::prompt::PromptOptions) -> String {
        crate::prompt::system_prompt(self, options)
    }

    /// OpenUI Gateway's `]]>openui:config` block for this library: the Gateway assembles the
    /// prompt itself from the spec and `options`' examples, preamble and additional rules, then
    /// `instructions` follow the block.
    pub fn gateway_config(&self, options: &crate::prompt::PromptOptions, instructions: Option<&str>) -> String {
        crate::prompt::gateway_config(self, options, instructions)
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
                        run: None,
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

/// Builds a [`Library`] by editing its LibrarySpec: every component, function, action and group
/// is written into the spec, and [`build`](Self::build) compiles the spec, so the parser, the
/// prompt and the Gateway config all read the same library.
#[derive(Clone)]
pub struct LibraryBuilder {
    spec: OJ,
    /// Function implementations, by name: closures the spec can't hold.
    runs: IndexMap<String, LibFn>,
}

impl LibraryBuilder {
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.top().insert("id".into(), OJ::Str(id.into()));
        self
    }

    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.top().insert("version".into(), OJ::Str(version.into()));
        self
    }

    pub fn root(mut self, root: impl Into<String>) -> Self {
        self.top().insert("root".into(), OJ::Str(root.into()));
        self
    }

    /// Adds or replaces a component.
    pub fn component_with(
        mut self,
        name: impl Into<String>,
        build: impl FnOnce(ComponentBuilder) -> ComponentBuilder,
    ) -> Self {
        let name = name.into();
        let c = build(ComponentBuilder { params: Vec::new(), description: String::new(), signature: None });
        let signature = c.signature.unwrap_or_else(|| format_signature(&name, &c.params, None));
        let mut def = object_schema(&c.params);
        if !c.description.is_empty()
            && let OJ::Obj(d) = &mut def
        {
            d.insert("description".into(), OJ::Str(c.description.clone()));
        }
        object(self.schema(), "$defs").insert(name.clone(), def);
        object(self.schema(), "properties")
            .insert(name.clone(), OJ::obj([("$ref", OJ::from(format!("#/$defs/{name}")))]));
        object(self.top(), "components").insert(name, prompt_entry(signature, c.description));
        self
    }

    /// Removes a component, and its name from every component group.
    pub fn remove_component(mut self, name: &str) -> Self {
        object(self.top(), "components").shift_remove(name);
        for key in ["$defs", "properties"] {
            object(self.schema(), key).shift_remove(name);
        }
        if let Some(OJ::List(required)) = self.schema().get_mut("required") {
            required.retain(|r| r.as_str() != Some(name));
        }
        if let Some(OJ::List(groups)) = self.top().get_mut("componentGroups") {
            for group in groups {
                if let OJ::Obj(g) = group
                    && let Some(OJ::List(members)) = g.get_mut("components")
                {
                    members.retain(|m| m.as_str() != Some(name));
                }
            }
        }
        self
    }

    /// Adds or replaces a component group, which orders and annotates the prompt.
    pub fn group(mut self, group: ComponentGroup) -> Self {
        let mut entry = IndexMap::from([
            ("name".to_string(), OJ::Str(group.name.clone())),
            ("components".to_string(), OJ::List(group.components.into_iter().map(OJ::Str).collect())),
        ]);
        if !group.notes.is_empty() {
            entry.insert("notes".into(), OJ::List(group.notes.into_iter().map(OJ::Str).collect()));
        }
        let groups = self.top().entry("componentGroups".to_string()).or_insert_with(|| OJ::List(Vec::new()));
        if let OJ::List(groups) = groups {
            let at = groups.iter().position(|g| g.get("name").and_then(OJ::as_str) == Some(group.name.as_str()));
            match at {
                Some(i) => groups[i] = OJ::Obj(entry),
                None => groups.push(OJ::Obj(entry)),
            }
        }
        self
    }

    /// Adds or replaces a library function (`@Name(...)`), implemented by the closure given to
    /// [`CallBuilder::run`].
    pub fn function(self, name: impl Into<String>, build: impl FnOnce(CallBuilder) -> CallBuilder) -> Self {
        self.call(name.into(), "functions", build)
    }

    /// Adds or replaces a library action (`@Name(...)`): running it emits an event of that name.
    pub fn action(self, name: impl Into<String>, build: impl FnOnce(CallBuilder) -> CallBuilder) -> Self {
        self.call(name.into(), "actions", build)
    }

    fn call(mut self, name: String, key: &str, build: impl FnOnce(CallBuilder) -> CallBuilder) -> Self {
        let c = build(CallBuilder { params: Vec::new(), returns: None, description: String::new(), run: None });
        let signature = format_signature(&name, &c.params, c.returns.as_ref());
        let mut def = IndexMap::from([
            ("description".to_string(), OJ::Str(c.description.clone())),
            ("params".to_string(), object_schema(&c.params)),
        ]);
        if let Some(returns) = &c.returns {
            def.insert("returns".into(), OJ::from_json(returns));
        }
        object(self.schema(), key).insert(name.clone(), OJ::Obj(def));
        object(self.top(), key).insert(name.clone(), prompt_entry(signature, c.description));
        match c.run {
            Some(run) => self.runs.insert(name, run),
            None => self.runs.shift_remove(&name),
        };
        self
    }

    /// Removes a library function or action (built-ins stay).
    pub fn remove_call(mut self, name: &str) -> Self {
        for key in ["functions", "actions"] {
            object(self.top(), key).shift_remove(name);
            object(self.schema(), key).shift_remove(name);
        }
        self.runs.shift_remove(name);
        self
    }

    pub fn build(self) -> Library {
        let mut lib = Library::from_ordered(&self.spec);
        for (name, run) in self.runs {
            if let Some(call) = lib.calls.get_mut(&name) {
                call.run = Some(run);
            }
        }
        lib
    }

    fn top(&mut self) -> &mut IndexMap<String, OJ> {
        if !matches!(self.spec, OJ::Obj(_)) {
            self.spec = OJ::Obj(IndexMap::new());
        }
        let OJ::Obj(top) = &mut self.spec else { unreachable!() };
        top
    }

    fn schema(&mut self) -> &mut IndexMap<String, OJ> {
        object(self.top(), "schema")
    }
}

/// The object at `parent[key]`, created (or replacing a non-object) when missing.
fn object<'a>(parent: &'a mut IndexMap<String, OJ>, key: &str) -> &'a mut IndexMap<String, OJ> {
    let slot = parent.entry(key.to_string()).or_insert_with(|| OJ::Obj(IndexMap::new()));
    if !matches!(slot, OJ::Obj(_)) {
        *slot = OJ::Obj(IndexMap::new());
    }
    let OJ::Obj(m) = slot else { unreachable!() };
    m
}

/// `{type: "object", properties, required}` for params in positional order.
fn object_schema(params: &[Param]) -> OJ {
    let properties = params
        .iter()
        .map(|p| (p.name.clone(), p.schema.as_ref().map_or_else(|| OJ::Obj(IndexMap::new()), OJ::from_json)))
        .collect();
    let mut out =
        IndexMap::from([("type".to_string(), OJ::from("object")), ("properties".to_string(), OJ::Obj(properties))]);
    let required: Vec<OJ> = params.iter().filter(|p| p.required).map(|p| OJ::Str(p.name.clone())).collect();
    if !required.is_empty() {
        out.insert("required".into(), OJ::List(required));
    }
    OJ::Obj(out)
}

/// A component's, function's or action's prompt entry: `{signature, description?}`.
fn prompt_entry(signature: String, description: String) -> OJ {
    let mut out = IndexMap::from([("signature".to_string(), OJ::Str(signature))]);
    if !description.is_empty() {
        out.insert("description".into(), OJ::Str(description));
    }
    OJ::Obj(out)
}

fn param(name: impl Into<String>, schema: J, required: bool, bindable: bool) -> Param {
    Param { name: name.into(), required, default: default_of(&schema), schema: Some(schema), bindable }
}

/// A component's params and prompt text, for [`LibraryBuilder::component_with`].
#[derive(Clone, Debug)]
pub struct ComponentBuilder {
    params: Vec<Param>,
    description: String,
    signature: Option<String>,
}

impl ComponentBuilder {
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Overrides the signature the prompt shows (by default worked out from the params).
    pub fn signature(mut self, signature: impl Into<String>) -> Self {
        self.signature = Some(signature.into());
        self
    }

    /// Adds a required positional param with its JSON Schema.
    pub fn required_param(mut self, name: impl Into<String>, schema: J) -> Self {
        self.params.push(param(name, schema, true, false));
        self
    }

    /// Adds an optional positional param with its JSON Schema.
    pub fn optional_param(mut self, name: impl Into<String>, schema: J) -> Self {
        self.params.push(param(name, schema, false, false));
        self
    }

    /// Adds a positional param that takes a `$binding` two-way.
    pub fn bindable_param(mut self, name: impl Into<String>, schema: J, required: bool) -> Self {
        self.params.push(param(name, schema, required, true));
        self
    }
}

/// A library function's or action's params, result and prompt text, for
/// [`LibraryBuilder::function`] and [`LibraryBuilder::action`].
#[derive(Clone)]
pub struct CallBuilder {
    params: Vec<Param>,
    returns: Option<J>,
    description: String,
    run: Option<LibFn>,
}

impl CallBuilder {
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    pub fn required_param(mut self, name: impl Into<String>, schema: J) -> Self {
        self.params.push(param(name, schema, true, false));
        self
    }

    pub fn optional_param(mut self, name: impl Into<String>, schema: J) -> Self {
        self.params.push(param(name, schema, false, false));
        self
    }

    pub fn returns(mut self, schema: J) -> Self {
        self.returns = Some(schema);
        self
    }

    /// What a function computes from its args by param name. An error shows as a problem and
    /// the call reads as `null`. Functions only: an action emits an event instead.
    pub fn run(mut self, f: impl Fn(&Map) -> Result<Value, String> + Send + Sync + 'static) -> Self {
        self.run = Some(Arc::new(f));
        self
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
