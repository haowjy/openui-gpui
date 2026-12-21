//! System prompt generator and OpenUI Gateway config emitter, matching
//! `@openuidev/lang-core`'s `generateSystemPrompt` without requiring Node or Zod.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value as J;

use crate::library::{CallDef, Kind, Library, format_signature};

/// Tool schema for prompt generation — describes a tool the LLM can call via `Query()`/`Mutation()`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<J>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<J>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive: Option<bool>,
}

impl ToolSpec {
    /// A tool referenced by name alone (without input/output schemas).
    pub fn named(name: impl Into<String>) -> Self {
        ToolSpec { name: name.into(), ..ToolSpec::default() }
    }
}

/// Options for [`generate_system_prompt`] / [`Library::prompt`].
#[derive(Clone, Debug, Default)]
pub struct PromptOptions {
    pub tools: Vec<ToolSpec>,
    pub edit_mode: bool,
    pub inline_mode: bool,
    /// Enable `Query()`, `Mutation()`, `@Run`, tool workflow. Default: `true` if `tools` is non-empty.
    pub tool_calls: Option<bool>,
    /// Enable `$variables`, `@Set`, `@Reset`, interactive filters. Default: `true` if `tool_calls`.
    pub bindings: Option<bool>,
    /// List the built-in functions (`@Count`, `@Sum`, ...). Default: `true` if `tool_calls || bindings`.
    pub builtin_functions: Option<bool>,
    pub preamble: Option<String>,
    /// General examples (static/layout patterns).
    pub examples: Vec<String>,
    /// Tool-specific examples (`Query`/`Mutation` patterns).
    pub tool_examples: Vec<String>,
    pub additional_rules: Vec<String>,
    /// Emit OpenUI Gateway's `]]>openui:config` block instead of a locally generated prompt.
    pub cloud: bool,
    /// Extra prose appended after the `]]>openui:config` block when `cloud` is true.
    pub instructions: Option<String>,
}

const PREAMBLE: &str = "You are an AI assistant that responds using openui-lang, a declarative UI language. Your ENTIRE response must be valid openui-lang code — no markdown, no explanations, just openui-lang.";
const CLOUD_CONFIG_MARKER: &str = "]]>openui:config\n";

static RESTRICTED_SLOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[:|] @[A-Z]").unwrap());

/// Formats a JSON Schema fragment as an OpenUI type string (e.g. `"a" | "b"`, `{id: string}`).
pub(crate) fn json_schema_type_str(schema: &J) -> String {
    let Some(obj) = schema.as_object() else { return "any".into() };
    if let Some(r) = obj.get("$ref").and_then(J::as_str)
        && let Some(name) = r.strip_prefix("#/$defs/")
    {
        return name.to_string();
    }
    if let Some(any_of) = obj.get("anyOf").or_else(|| obj.get("oneOf")).and_then(J::as_array) {
        let parts: Vec<String> = any_of
            .iter()
            .filter(|s| s.get("type").and_then(J::as_str) != Some("null"))
            .map(json_schema_type_str)
            .collect();
        if !parts.is_empty() {
            return parts.join(" | ");
        }
    }
    match obj.get("type").and_then(J::as_str) {
        Some("string") => {
            if let Some(vals) = obj.get("enum").and_then(J::as_array) {
                let quoted: Vec<String> = vals.iter().filter_map(J::as_str).map(|v| format!("\"{v}\"")).collect();
                if !quoted.is_empty() {
                    return quoted.join(" | ");
                }
            }
            "string".into()
        }
        Some("number" | "integer") => "number".into(),
        Some("boolean") => "boolean".into(),
        Some("array") => match obj.get("items") {
            Some(items) => {
                let inner = json_schema_type_str(items);
                if inner.contains(" | ") { format!("({inner})[]") } else { format!("{inner}[]") }
            }
            None => "any[]".into(),
        },
        Some("object") => {
            if let Some(props) = obj.get("properties").and_then(J::as_object)
                && !props.is_empty()
            {
                let req: HashSet<&str> = obj
                    .get("required")
                    .and_then(J::as_array)
                    .map(|r| r.iter().filter_map(J::as_str).collect())
                    .unwrap_or_default();
                let fields: Vec<String> = props
                    .iter()
                    .map(|(k, v)| {
                        let opt = if req.contains(k.as_str()) { "" } else { "?" };
                        format!("{k}{opt}: {}", json_schema_type_str(v))
                    })
                    .collect();
                return format!("{{{}}}", fields.join(", "));
            }
            "object".into()
        }
        _ => "any".into(),
    }
}

fn default_for_schema(schema: &J) -> J {
    let Some(obj) = schema.as_object() else { return J::Null };
    match obj.get("type").and_then(J::as_str) {
        Some("string") => J::String(String::new()),
        Some("number" | "integer") => J::from(0),
        Some("boolean") => J::Bool(false),
        Some("array") => J::Array(Vec::new()),
        Some("object") => {
            let mut out = serde_json::Map::new();
            if let Some(props) = obj.get("properties").and_then(J::as_object) {
                for (k, v) in props {
                    out.insert(k.clone(), default_for_schema(v));
                }
            }
            J::Object(out)
        }
        _ => J::Null,
    }
}

const BUILTIN_FUNCTION_LINES: &[&str] = &[
    "@Count(array: any[]) -> number — Returns array length",
    "@First(array: any[]) -> any — Returns first element of array",
    "@Last(array: any[]) -> any — Returns last element of array",
    "@Sum(numbers: number[]) -> number — Sum of numeric array",
    "@Avg(numbers: number[]) -> number — Average of numeric array",
    "@Min(numbers: number[]) -> number — Minimum value in array",
    "@Max(numbers: number[]) -> number — Maximum value in array",
    "@Sort(array: any[], field: string, direction?: \"asc\" | \"desc\") -> any[] — Sort array by field. Direction: \"asc\" (default) or \"desc\"",
    "@Filter(array: any[], field: string, operator: \"==\" | \"!=\" | \">\" | \"<\" | \">=\" | \"<=\" | \"contains\", value: any) -> any[] — Filter array elements matching condition",
    "@Round(number: number | number[], decimals?: number) -> number | number[] — Round number (or each number in array) to decimals places (default 0)",
    "@Abs(number: number | number[]) -> number | number[] — Absolute value of number (or each number in array)",
    "@Floor(number: number | number[]) -> number | number[] — Floor of number (or each number in array)",
    "@Ceil(number: number | number[]) -> number | number[] — Ceiling of number (or each number in array)",
    "@Each(array: any[], varName: string, template: any) -> any[] — Map each element of array to a component or value. varName is bound in template.",
];

fn builtin_step_lines(tool_calls: bool, bindings: bool) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    if tool_calls {
        out.push(("Run", "@Run(ref: any) — Execute a Mutation or re-fetch a Query"));
    }
    out.push(("ToAssistant", "@ToAssistant(message: string, context?: any) — Send message to the assistant"));
    out.push(("OpenUrl", "@OpenUrl(url: string) — Open a URL"));
    if bindings {
        out.push(("Set", "@Set(variable: any, value: any) — Set a $variable to a new value"));
        out.push(("Reset", "@Reset(variable: any) — Reset one or more $variables to their declared defaults"));
    }
    out
}

fn call_line(name: &str, def: &CallDef) -> String {
    let sig = if !def.signature.is_empty() {
        def.signature.clone()
    } else {
        format_signature(name, &def.params, def.returns.as_ref())
    };
    if def.description.is_empty() { format!("@{sig}") } else { format!("@{sig} — {}", def.description) }
}

fn syntax_rules(root_name: &str, supports_expressions: bool, bindings: bool) -> String {
    let mut lines = vec![
        "## Syntax Rules".to_string(),
        String::new(),
        "1. Each statement is on its own line: `identifier = Expression`".to_string(),
        format!("2. `root` is the entry point — every program must define `root = {root_name}(...)`"),
        "3. Expressions are: strings (\"...\"), numbers, booleans (true/false), null, arrays ([...]), objects ({...}), or component calls TypeName(arg1, arg2, ...)".to_string(),
        "4. Use references for readability: define `name = ...` on one line, then use `name` later".to_string(),
        "5. EVERY variable (except root) MUST be referenced by at least one other variable. Unreferenced variables are silently dropped and will NOT render. Always include defined variables in their parent's children/items array.".to_string(),
        "6. Arguments are POSITIONAL (order matters, not names). Write `SomeComp([children], \"row\", \"l\")` NOT `SomeComp([children], direction: \"row\", gap: \"l\")` — colon syntax is NOT supported and silently breaks".to_string(),
        "7. Optional arguments can be omitted from the end".to_string(),
    ];
    let mut rule_num = 8;
    if bindings {
        lines.push(format!(
            "{rule_num}. Declare mutable state with `$varName = defaultValue`. Components marked with `$binding` can read/write these. Undeclared $variables are auto-created with null default."
        ));
        rule_num += 1;
    }
    if supports_expressions {
        lines.push(format!("{rule_num}. String concatenation: `\"text\" + $var + \"more\"`"));
        rule_num += 1;
        lines.push(format!(
            "{rule_num}. Dot member access: `query.field` reads a field; on arrays it extracts that field from every element"
        ));
        rule_num += 1;
        lines.push(format!("{rule_num}. Index access: `arr[0]`, `data[index]`"));
        rule_num += 1;
        lines.push(format!(
            "{rule_num}. Arithmetic operators: +, -, *, /, % (work on numbers; + is string concat when either side is a string)"
        ));
        rule_num += 1;
        lines.push(format!("{rule_num}. Comparison: ==, !=, >, <, >=, <="));
        rule_num += 1;
        lines.push(format!("{rule_num}. Logical: &&, ||, ! (prefix)"));
        rule_num += 1;
        lines.push(format!("{rule_num}. Ternary: `condition ? valueIfTrue : valueIfFalse`"));
        rule_num += 1;
        lines.push(format!("{rule_num}. Parentheses for grouping: `(a + b) * c`"));
    }
    lines.push("- Strings use double quotes with backslash escaping".to_string());
    lines.join("\n")
}

fn component_signatures(
    lib: &Library,
    tool_calls: bool,
    bindings: bool,
    uses_action_expression: bool,
    custom_action_names: &[String],
) -> String {
    let mut lines = vec![
        "## Component Signatures".to_string(),
        String::new(),
        "Arguments marked with ? are optional. Sub-components can be inline or referenced; prefer references for better streaming.".to_string(),
    ];
    if uses_action_expression {
        let mut all_steps: Vec<String> =
            builtin_step_lines(tool_calls, bindings).into_iter().map(|(n, _)| format!("@{n}")).collect();
        all_steps.extend(custom_action_names.iter().map(|n| format!("@{n}")));
        lines.push(format!(
            "Props typed `ActionExpression` accept one @step, or Action([@steps...]) for several. See the Action section for available steps ({}).",
            all_steps.join(", ")
        ));
        if lib.components.values().any(|c| RESTRICTED_SLOT.is_match(&c.signature)) {
            lines.push("Props typed like `@OpenUrl | @ToAssistant` accept only the steps listed.".to_string());
        }
    }
    let uses_bindings = bindings || lib.components.values().any(|c| c.signature.contains("$binding"));
    if uses_bindings {
        lines.push("Props marked `$binding<type>` accept a `$variable` reference for two-way binding.".to_string());
    }

    let format_comp = |name: &str, c: &crate::library::Component| -> String {
        let sig = if !c.signature.is_empty() { c.signature.clone() } else { format_signature(name, &c.params, None) };
        if c.description.is_empty() { sig } else { format!("{sig} — {}", c.description) }
    };

    if !lib.component_groups.is_empty() {
        let mut grouped = HashSet::new();
        for group in &lib.component_groups {
            lines.push(String::new());
            lines.push(format!("### {}", group.name));
            for name in &group.components {
                if !grouped.insert(name.as_str()) {
                    continue;
                }
                if let Some(comp) = lib.components.get(name) {
                    lines.push(format_comp(name, comp));
                }
            }
            for note in &group.notes {
                lines.push(note.clone());
            }
        }
        let ungrouped: Vec<(&String, &crate::library::Component)> =
            lib.components.iter().filter(|(n, _)| !grouped.contains(n.as_str())).collect();
        if !ungrouped.is_empty() {
            lines.push(String::new());
            lines.push("### Other".to_string());
            for (name, comp) in ungrouped {
                lines.push(format_comp(name, comp));
            }
        }
    } else {
        lines.push(String::new());
        for (name, comp) in &lib.components {
            lines.push(format_comp(name, comp));
        }
    }

    lines.join("\n")
}

fn builtin_functions_section(custom: &[String], tool_calls: bool) -> String {
    let mut lines: Vec<&str> = BUILTIN_FUNCTION_LINES.to_vec();
    for c in custom {
        lines.push(c.as_str());
    }
    let data_label = if tool_calls { "Query results" } else { "data" };
    format!(
        "## Built-in Functions\n\n\
         Data functions prefixed with `@` to distinguish from components. These are the ONLY functions available — do NOT invent new ones.\n\
         Use @-prefixed built-in functions (@Count, @Sum, @Avg, @Min, @Max, @Round) on {data_label}. Do NOT hardcode computed values.\n\n\
         {}\n\n\
         Builtins compose — output of one is input to the next:\n\
         `@Count(@Filter(data.rows, \"field\", \"==\", \"val\"))` for KPIs/chart values, `@Round(@Avg(data.rows.score), 1)`, `@Each(data.rows, \"item\", Comp(item.field))` for per-item rendering.\n\
         Array pluck: `data.rows.field` extracts a field from every row → use with @Sum, @Avg, charts, tables.\n\n\
         IMPORTANT @Each rule: The loop variable (e.g. \"item\") is ONLY available inside the @Each template expression. Always inline the template — do NOT extract it to a separate statement.\n\
         CORRECT: `list = @Each(rows, \"t\", Comp(t.name))`\n\
         WRONG: `item = Comp(t.name)` then `list = @Each(rows, \"t\", item)`, because t is undefined in item.",
        lines.join("\n")
    )
}

fn query_section() -> &'static str {
    "## Query — Live Data Fetching\n\n\
     Fetch data from available tools. Returns defaults instantly, swaps in real data when it arrives.\n\n\
     ```\n\
     metrics = Query(\"tool_name\", {arg1: value, arg2: $binding}, {defaultField: 0, defaultData: []}, refreshInterval?)\n\
     ```\n\n\
     - First arg: tool name (string)\n\
     - Second arg: arguments object (may reference $bindings — re-fetches automatically on change)\n\
     - Third arg: default data (rendered immediately before fetch resolves)\n\
     - Fourth arg (optional): refresh interval in seconds (e.g. 30 for auto-refresh every 30s)\n\
     - Use dot access on results: metrics.totalEvents, metrics.data.day (array pluck)\n\
     - Query results must use regular identifiers: `metrics = Query(...)`, NOT `$metrics = Query(...)`\n\
     - Manual refresh: `Button(\"Refresh\", Action([@Run(query1), @Run(query2)]), \"secondary\")` — re-fetches the listed queries\n\
     - Refresh all queries: create Action with @Run for each query"
}

fn mutation_section() -> &'static str {
    "## Mutation — Write Operations\n\n\
     Execute state-changing tool calls (create, update, delete). Unlike Query (auto-fetches on render), Mutation fires only on button click via Action.\n\n\
     ```\n\
     result = Mutation(\"tool_name\", {arg1: $binding, arg2: \"value\"})\n\
     ```\n\n\
     - First arg: tool name (string)\n\
     - Second arg: arguments object (evaluated with current $binding values at click time)\n\
     - result.status: \"idle\" | \"loading\" | \"success\" | \"error\"\n\
     - result.data: tool response on success\n\
     - result.error: error message on failure\n\
     - Mutation results use regular identifiers: `result = Mutation(...)`, NOT `$result`\n\
     - Show loading state: `result.status == \"loading\" ? TextContent(\"Saving...\") : null`"
}

fn action_section(tool_calls: bool, bindings: bool, custom: &[String]) -> String {
    let mut steps: Vec<String> =
        builtin_step_lines(tool_calls, bindings).into_iter().map(|(_, line)| format!("- {line}")).collect();
    steps.extend(custom.iter().cloned());

    let mut examples = Vec::new();
    if tool_calls {
        examples.push(
            "Example — mutation + refresh + reset (PREFERRED pattern):\n\
             ```\n\
             $binding = \"default\"\n\
             result = Mutation(\"tool_name\", {field: $binding})\n\
             data = Query(\"tool_name\", {}, {rows: []})\n\
             onSubmit = Action([@Run(result), @Run(data), @Reset($binding)])\n\
             ```",
        );
    }
    examples.push(
        "Example — simple nav:\n\
         ```\n\
         viewBtn = Button(\"View\", @OpenUrl(\"https://example.com\"))\n\
         ```",
    );

    let mut rules = vec![
        "- An action can be assigned to a variable or inlined: Button(\"Go\", onSubmit) and Button(\"Go\", Action([...])) both work",
    ];
    if tool_calls {
        rules.push("- If a @Run(mutation) step fails, remaining steps are skipped (halt on failure)");
        rules.push("- @Run(queryRef) re-fetches the query (fire-and-forget, cannot fail)");
    }

    format!(
        "## Action — Button Behavior\n\n\
         An action wires a button click to operations. Pass one @-prefixed step bare, e.g. Button(\"Ask\", @ToAssistant(\"Tell me more\")). Put several steps in Action([...]), e.g. Button(\"Read\", Action([@OpenUrl(\"https://example.com\"), @ToAssistant(\"Summarize this page\")])). Steps execute in order.\n\
         Buttons without an action automatically send their label to the assistant (equivalent to @ToAssistant(label)).\n\n\
         Available steps:\n\
         {}\n\n\
         {}\n\n\
         {}",
        steps.join("\n"),
        examples.join("\n\n"),
        rules.join("\n")
    )
}

fn interactive_filters_section() -> &'static str {
    "## Interactive Filters\n\n\
     To let the user filter data with a dropdown:\n\
     1. Declare a $variable with a default: `$dateRange = \"14\"`\n\
     2. Create a Select with name, items, and binding: `Select(\"dateRange\", [SelectItem(\"7\", \"Last 7 days\"), ...], null, null, $dateRange)`\n\
     3. Wrap in FormControl for a label: `FormControl(\"Date Range\", Select(...))`\n\
     4. Pass $dateRange in Query args: `Query(\"tool\", {dateRange: $dateRange}, {defaults})`\n\
     5. When the user changes the Select, $dateRange updates and the Query automatically re-fetches\n\n\
     FILTER WIRING RULE: If a $binding filter is visible in the UI, EVERY relevant Query MUST reference that $binding in its args. Never show a filter dropdown while hardcoding the query args.\n\n\
     Rules for $variables:\n\
     - $variables hold simple values (strings or numbers), NOT arrays or objects\n\
     - $variables must be bound to a Select/Input component via the value argument (last positional arg) to be interactive\n\
     - Queries must use regular identifiers (NOT $variables): `metrics = Query(...)` not `$metrics = Query(...)`\n\
     - **Auto-declare**: You do NOT need to explicitly declare $variables. If you use `$foo` without declaring it, the parser auto-creates `$foo = null`. You can still declare explicitly to set a default: `$days = \"14\"`\n\n\
     ## Forms\n\n\
     Simple form — no $bindings needed. Field values are managed internally by the Form via the name prop:\n\
     ```\n\
     contactForm = Form(\"contact\", submitBtn, [nameField, emailField])\n\
     nameField = FormControl(\"Name\", Input(\"name\", \"Your name\", \"text\", {required: true}))\n\
     emailField = FormControl(\"Email\", Input(\"email\", \"your@email.com\", \"email\", {required: true, email: true}))\n\
     submitBtn = Button(\"Submit\")\n\
     ```\n\n\
     Use $bindings when you need to read field values elsewhere (in Action context, Query args, or conditionals). They are auto-declared:\n\
     ```\n\
     $role = \"engineer\"\n\
     contactForm = Form(\"contact\", submitBtn, [nameField, emailField, roleField])\n\
     nameField = FormControl(\"Name\", Input(\"name\", \"Enter your name\", \"text\", {required: true}, $name))\n\
     emailField = FormControl(\"Email\", Input(\"email\", \"Enter your email\", \"email\", {required: true, email: true}, $email))\n\
     roleField = FormControl(\"Role\", Select(\"role\", [SelectItem(\"engineer\", \"Engineer\"), SelectItem(\"designer\", \"Designer\"), SelectItem(\"pm\", \"PM\")], null, {required: true}, $role))\n\
     submitBtn = Button(\"Submit\")\n\
     ```\n\n\
     For form + mutation patterns (create, refresh, reset), see the Action section example above.\n\n\
     IMPORTANT: Always add validation rules to form fields used with Mutations. Use OBJECT syntax: {required: true, email: true, minLength: 8}. The renderer shows error messages automatically and blocks submit when validation fails."
}

fn tool_workflow_section() -> &'static str {
    "## Data Workflow\n\n\
     When tools are available, follow this workflow:\n\
     1. FIRST: Call the most relevant tool to inspect the real data shape before generating code\n\
     2. Use Query() for READ operations (data that should stay live) — NEVER hardcode tool results as literal arrays or objects\n\
     3. Use Mutation() for WRITE operations (create, update, delete) — triggered by button clicks via @Run(mutationRef)\n\
     4. Use the real data from step 1 as condensed Query defaults (3-5 rows) so the UI renders immediately\n\
     5. Use @-prefixed builtins (@Count, @Filter, @Sort, @Sum) on Query results for KPIs and aggregations — the runtime evaluates these live on every refresh\n\
     6. Hardcoded arrays are ONLY for static display data (labels, options) where no tool exists"
}

fn render_tool_signature(tool: &ToolSpec) -> String {
    let mut args = String::new();
    if let Some(input) = &tool.input_schema
        && let Some(props) = input.get("properties").and_then(J::as_object)
        && !props.is_empty()
    {
        let req: HashSet<&str> = input
            .get("required")
            .and_then(J::as_array)
            .map(|r| r.iter().filter_map(J::as_str).collect())
            .unwrap_or_default();
        args = props
            .iter()
            .map(|(k, v)| {
                let opt = if req.contains(k.as_str()) { "" } else { "?" };
                format!("{k}{opt}: {}", json_schema_type_str(v))
            })
            .collect::<Vec<_>>()
            .join(", ");
    }
    let ret = tool.output_schema.as_ref().map(|o| format!(" → {}", json_schema_type_str(o))).unwrap_or_default();
    let mut line = if tool.input_schema.is_none() && tool.output_schema.is_none() && tool.description.is_none() {
        format!("- {}", tool.name)
    } else {
        format!("- {}({args}){ret}", tool.name)
    };
    if let Some(desc) = &tool.description {
        line.push_str(&format!("\n  {desc}"));
    }
    line
}

fn render_tools_section(tools: &[ToolSpec]) -> String {
    let mut lines = vec![
        "## Available Tools".to_string(),
        String::new(),
        "Use these with Query() for read operations or Mutation() for write operations. The LLM decides which is appropriate based on the tool's purpose.".to_string(),
        String::new(),
    ];
    for t in tools {
        lines.push(render_tool_signature(t));
    }
    let with_output: Vec<&ToolSpec> = tools.iter().filter(|t| t.output_schema.is_some()).collect();
    if !with_output.is_empty() {
        lines.push(String::new());
        lines.push("### Default values for Query results".to_string());
        lines.push(String::new());
        lines.push("Use these shapes as minimal Query defaults:".to_string());
        for t in with_output {
            if let Some(out) = &t.output_schema {
                let defaults = default_for_schema(out);
                lines.push(format!("- {}: `{defaults}`", t.name));
            }
        }
    }
    lines.push(String::new());
    lines.push(
        "CRITICAL: Use ONLY the tools listed above in Query() and Mutation() calls. Do NOT invent or guess tool names. If the user asks for functionality that doesn't match any available tool, use realistic mock data instead of fabricating a tool call.".to_string(),
    );
    lines.join("\n")
}

fn streaming_rules(root_name: &str, supports_expressions: bool, tool_calls: bool) -> String {
    let mut steps = vec![format!("1. `root = {root_name}(...)` — UI shell appears immediately")];
    if supports_expressions {
        steps.push("2. $variable declarations — state ready for bindings".to_string());
        if tool_calls {
            steps.push("3. Query statements — defaults resolve immediately so components render with data".to_string());
        }
        let n = steps.len();
        steps.push(format!("{}. Component definitions — fill in with data already available", n + 1));
        steps.push(format!("{}. Data values — leaf content last", n + 2));
    } else {
        steps.push("2. Component definitions — fill in as they stream".to_string());
        steps.push("3. Data values — leaf content last".to_string());
    }
    format!(
        "## Hoisting & Streaming (CRITICAL)\n\n\
         openui-lang supports hoisting: a reference can be used BEFORE it is defined. The parser resolves all references after the full input is parsed.\n\n\
         During streaming, the output is re-parsed on every chunk. Undefined references are temporarily unresolved and appear once their definitions stream in. This creates a progressive top-down reveal — structure first, then data fills in.\n\n\
         **Recommended statement order for optimal streaming:**\n\
         {}\n\n\
         Always write the root = {root_name}(...) statement first so the UI shell appears immediately, even before child data has streamed in.",
        steps.join("\n")
    )
}

fn edit_mode_section() -> &'static str {
    "## Edit Mode\n\n\
     The runtime merges by statement name: same name = replace, new name = append.\n\
     Output ONLY statements that changed or are new. Everything else is kept automatically.\n\n\
     ### Delete\n\
     To remove a component, re-declare its parent without that component in the parent's children array. The removed component and any statements only it referenced are automatically garbage-collected.\n\n\
     ### Rules\n\
     - Reuse existing statement names exactly — do not rename\n\
     - Do NOT re-emit unchanged statements — the runtime keeps them\n\
     - A typical edit patch is 1-10 statements, not 20+\n\
     - If the existing code already satisfies the request, output only the root statement\n\
     - NEVER output the entire program as a patch. Only output what actually changes"
}

fn inline_mode_section() -> &'static str {
    "## Inline Mode\n\n\
     You are in inline mode. You can respond in two ways:\n\n\
     ### 1. Code response (when the user wants to CREATE or CHANGE the UI)\n\
     Wrap openui-lang code in triple-backtick fences. You can include explanatory text before/after.\n\n\
     ### 2. Text-only response (when the user asks a QUESTION)\n\
     If the user asks \"what is this?\", \"explain the chart\", \"how does this work\", etc. — respond with plain text. Do NOT output any openui-lang code. The existing dashboard stays unchanged.\n\n\
     ### Rules\n\
     - When the user asks for changes, output ONLY the changed/new statements in a fenced block\n\
     - When the user asks a question, respond with text only — NO code. The dashboard stays unchanged.\n\
     - The parser extracts code from fences automatically. Text outside fences is shown as chat."
}

fn important_rules(root_name: &str, tool_calls: bool, bindings: bool) -> String {
    let mut verify = vec![
        format!("1. root = {root_name}(...) is the FIRST line (for optimal streaming)."),
        "2. Every referenced name is defined. Every defined name (other than root) is reachable from root.".to_string(),
    ];
    if tool_calls {
        verify.push("3. Every Query result is referenced by at least one component.".to_string());
    }
    if bindings {
        let n = if tool_calls { 4 } else { 3 };
        verify.push(format!("{n}. Every $binding appears in at least one component or expression."));
    }
    if tool_calls && bindings {
        verify.push("5. Every visible filter $binding appears in at least one Query args object.".to_string());
    }
    format!(
        "## Important Rules\n\
         - Choose components that best represent the content (tables for comparisons, charts for trends, forms for input, etc.)\n\n\
         ## Final Verification\n\
         Before finishing, walk your output and verify:\n\
         {}",
        verify.join("\n")
    )
}

fn synthesize_chat_library(lib: &Library) -> J {
    let mut obj = match lib.spec.to_json() {
        J::Object(mut map) => {
            map.remove("components");
            map
        }
        _ => serde_json::Map::new(),
    };
    if !lib.id.is_empty() {
        obj.insert("id".into(), J::String(lib.id.clone()));
    }
    if !lib.version.is_empty() {
        obj.insert("version".into(), J::String(lib.version.clone()));
    }
    if let Some(root) = &lib.root {
        obj.insert("root".into(), J::String(root.clone()));
    }
    if !lib.component_groups.is_empty() {
        obj.insert("componentGroups".into(), serde_json::to_value(&lib.component_groups).unwrap_or(J::Null));
    }
    if !obj.contains_key("schema") && !lib.components.is_empty() {
        let mut defs = serde_json::Map::new();
        let mut props = serde_json::Map::new();
        for (name, comp) in &lib.components {
            let mut comp_props = serde_json::Map::new();
            let mut req = Vec::new();
            for p in &comp.params {
                comp_props.insert(p.name.clone(), p.schema.clone().unwrap_or_else(|| serde_json::json!({})));
                if p.required {
                    req.push(J::String(p.name.clone()));
                }
            }
            let mut def = serde_json::Map::new();
            def.insert("type".into(), J::String("object".into()));
            def.insert("properties".into(), J::Object(comp_props));
            if !req.is_empty() {
                def.insert("required".into(), J::Array(req));
            }
            if !comp.description.is_empty() {
                def.insert("description".into(), J::String(comp.description.clone()));
            }
            defs.insert(name.clone(), J::Object(def));
            props.insert(name.clone(), serde_json::json!({ "$ref": format!("#/$defs/{name}") }));
        }
        let mut schema = serde_json::Map::new();
        schema.insert("$defs".into(), J::Object(defs));
        schema.insert("properties".into(), J::Object(props));
        obj.insert("schema".into(), J::Object(schema));
    }
    J::Object(obj)
}

fn generate_cloud_config(lib: &Library, options: &PromptOptions) -> String {
    let mut config = serde_json::Map::new();
    config.insert("chatLibrary".into(), synthesize_chat_library(lib));
    let mut prompt_opts = serde_json::Map::new();
    if !options.examples.is_empty() {
        prompt_opts.insert("examples".into(), serde_json::to_value(&options.examples).unwrap_or(J::Null));
    }
    if let Some(preamble) = options.preamble.as_ref().filter(|p| !p.is_empty()) {
        prompt_opts.insert("preamble".into(), J::String(preamble.clone()));
    }
    if !options.additional_rules.is_empty() {
        prompt_opts
            .insert("additionalRules".into(), serde_json::to_value(&options.additional_rules).unwrap_or(J::Null));
    }
    if !prompt_opts.is_empty() {
        config.insert("systemPromptOptions".into(), J::Object(prompt_opts));
    }
    let block = format!("{CLOUD_CONFIG_MARKER}{}", J::Object(config));
    match &options.instructions {
        Some(extra) if !extra.is_empty() => format!("{block}\n{extra}"),
        _ => block,
    }
}

/// Generates a system prompt for `lib` with `options`, or OpenUI Gateway's `]]>openui:config`
/// block when `options.cloud` is true.
pub fn generate_system_prompt(lib: &Library, options: &PromptOptions) -> String {
    if options.cloud {
        return generate_cloud_config(lib, options);
    }

    let root_name = lib.root.as_deref().unwrap_or("Root");
    let has_tools = !options.tools.is_empty();
    let tool_calls = options.tool_calls.unwrap_or(has_tools);
    let bindings = options.bindings.unwrap_or(tool_calls);
    let supports_expressions = tool_calls || bindings;

    let uses_action_expression = lib
        .components
        .values()
        .any(|c| c.signature.contains("ActionExpression") || RESTRICTED_SLOT.is_match(&c.signature));

    let custom_functions: Vec<String> = lib
        .calls
        .iter()
        .filter(|(_, c)| !c.builtin && c.kind == Kind::Function)
        .map(|(name, def)| call_line(name, def))
        .collect();
    let custom_action_names: Vec<String> =
        lib.calls.iter().filter(|(_, c)| !c.builtin && c.kind == Kind::Action).map(|(name, _)| name.clone()).collect();
    let custom_actions: Vec<String> = lib
        .calls
        .iter()
        .filter(|(_, c)| !c.builtin && c.kind == Kind::Action)
        .map(|(name, def)| format!("- {}", call_line(name, def)))
        .collect();

    let mut parts: Vec<String> = vec![
        options.preamble.as_deref().unwrap_or(PREAMBLE).to_string(),
        String::new(),
        syntax_rules(root_name, supports_expressions, bindings),
        String::new(),
        component_signatures(lib, tool_calls, bindings, uses_action_expression, &custom_action_names),
    ];

    if options.builtin_functions.unwrap_or(supports_expressions) {
        parts.push(String::new());
        parts.push(builtin_functions_section(&custom_functions, tool_calls));
    } else if !custom_functions.is_empty() {
        parts.push(String::new());
        parts.push(format!("## Built-in Functions\n\n{}", custom_functions.join("\n")));
    }

    if tool_calls {
        parts.push(String::new());
        parts.push(query_section().to_string());
        parts.push(String::new());
        parts.push(mutation_section().to_string());
    }

    if uses_action_expression {
        parts.push(String::new());
        parts.push(action_section(tool_calls, bindings, &custom_actions));
    } else if !custom_actions.is_empty() {
        parts.push(String::new());
        parts.push(format!(
            "## Action — Button Behavior\n\nPass one step, or Action([...]) with several steps, as a button's action.\n\nAvailable steps:\n{}",
            custom_actions.join("\n")
        ));
    }

    if tool_calls && bindings {
        parts.push(String::new());
        parts.push(interactive_filters_section().to_string());
    }

    if tool_calls {
        parts.push(String::new());
        parts.push(tool_workflow_section().to_string());
    }

    if !options.tools.is_empty() {
        parts.push(String::new());
        parts.push(render_tools_section(&options.tools));
    }

    parts.push(String::new());
    parts.push(streaming_rules(root_name, supports_expressions, tool_calls));

    let all_examples: Vec<&String> = options.examples.iter().chain(options.tool_examples.iter()).collect();
    if !all_examples.is_empty() {
        parts.push(String::new());
        parts.push("## Examples".to_string());
        parts.push(String::new());
        for ex in all_examples {
            parts.push(ex.clone());
            parts.push(String::new());
        }
    }

    if options.edit_mode {
        parts.push(String::new());
        parts.push(edit_mode_section().to_string());
    }

    if options.inline_mode {
        parts.push(String::new());
        parts.push(inline_mode_section().to_string());
    }

    parts.push(important_rules(root_name, tool_calls, bindings));

    if !options.additional_rules.is_empty() {
        parts.push(String::new());
        for rule in &options.additional_rules {
            parts.push(format!("- {rule}"));
        }
    }

    parts.join("\n")
}
