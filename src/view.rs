//! [`OpenUiView`]: the entity a host drops into its window. It owns the stream and the
//! runtime, re-parses on every chunk, carries out what the runtime asks (fetch, wake, emit,
//! redraw) and renders the evaluated tree through the [`Registry`].

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, Context, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Task, Window};
use gpui_component::v_flex;
use openui_gpui_lang::message;
use openui_gpui_lang::runtime::{Effect, Event, LibFn, Reply, Runtime, SavedRead, ToolError};
use openui_gpui_lang::{Element, Library, Map, Parsed, Problem, Stream, Value};

use crate::components::forms::Passwords;
use crate::render::{Registry, RenderCx, RuntimeHandle, placeholder};

type StateChangeCallback = Rc<dyn Fn(&Value, &mut App)>;
type ErrorCallback = Rc<dyn Fn(&[Problem], &mut App)>;

/// Answers the page's `Query` and `Mutation` statements: `tool` is the tool name the model
/// wrote, `args` its evaluated arguments. Return [`ToolError::NotFound`] for a tool you don't
/// have, listing the ones you do.
pub trait Tools {
    fn call(&self, tool: &str, args: &Value, cx: &mut App) -> Task<Result<Value, ToolError>>;
}

/// A page of OpenUI Lang, drawn as it streams in.
///
/// Feed it with [`push_chunk`](Self::push_chunk) as the reply arrives and
/// [`finish`](Self::finish) when it ends (queries run then), or [`stop`](Self::stop) when it is
/// cut short. Subscribe to it for the
/// [`Event`]s its actions raise (`continue_conversation`, `open_url`, library actions).
///
/// The view sizes to its content; put it in a scrollable parent for long pages.
pub struct OpenUiView {
    library: Arc<Library>,
    registry: Rc<Registry>,
    tools: Option<Rc<dyn Tools>>,
    functions: HashMap<String, LibFn>,
    on_state_change: Option<StateChangeCallback>,
    on_error: Option<ErrorCallback>,
    last_changed_state: Map,
    /// Raw buffer used only when the incoming stream contains `]]>openui:` framing markers.
    raw_framed: Option<String>,
    framed_context_applied: bool,
    stream: Stream,
    runtime: Runtime,
    /// What the view draws from, worked out when the runtime changes rather than on every
    /// frame (animations re-render the view each frame).
    drawn: Drawn,
    /// Kept out of the events that reach the assistant.
    passwords: Passwords,
    /// Bumped by [`reset`](Self::reset): widget state and late tool answers from an earlier
    /// reply never reach the new one.
    generation: u64,
    started: Instant,
    wake: Option<Task<()>>,
}

impl EventEmitter<Event> for OpenUiView {}

/// Everything a frame of the page is drawn from. A new chunk that leaves all of it as it was
/// (whitespace, a comment, a statement nothing refers to yet) needs no new frame.
#[derive(Default)]
struct Drawn {
    /// The evaluated tree; while streaming, the last one there was.
    tree: Option<Arc<Element>>,
    streaming: bool,
    /// Some query is fetching (`RenderCx::loading`).
    fetching: bool,
    problems: Vec<Problem>,
    /// `$state` and form fields, which controls and bindings read outside the tree.
    state: Map,
    /// The statement being written: its section's header shows a pulsing dot
    /// (`layout::streaming_section`).
    newest: Option<String>,
}

impl PartialEq for Drawn {
    fn eq(&self, other: &Self) -> bool {
        self.streaming == other.streaming
            && self.fetching == other.fetching
            && self.newest == other.newest
            && self.problems == other.problems
            && self.state == other.state
            && match (&self.tree, &other.tree) {
                (Some(a), Some(b)) => same_element(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

/// Structural equality that short-circuits on pointer-equal shared subtrees: `Arc<Element>::eq`
/// cannot do this in std because `Value::Num(f64)` is `PartialEq` rather than `Eq`, but two
/// frames pointing at the same `Element` always draw identically.
fn same_element(a: &Arc<Element>, b: &Arc<Element>) -> bool {
    Arc::ptr_eq(a, b)
        || (a.name == b.name
            && a.statement == b.statement
            && a.partial == b.partial
            && a.dynamic == b.dynamic
            && same_map(&a.props, &b.props))
}

fn same_map(a: &Map, b: &Map) -> bool {
    a.len() == b.len() && a.iter().all(|(k, va)| b.get(k).is_some_and(|vb| same_value(va, vb)))
}

fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Element(a), Value::Element(b)) => same_element(a, b),
        (Value::List(a), Value::List(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_value(x, y)),
        (Value::Map(a), Value::Map(b)) => same_map(a, b),
        _ => a == b,
    }
}

impl Drawn {
    fn of(runtime: &Runtime, streaming: bool) -> Drawn {
        let (tree, problems) = runtime.tree_and_problems();
        let parsed = runtime.parsed();
        Drawn {
            tree,
            streaming,
            fetching: runtime.queries_loading(),
            problems,
            state: runtime.store().snapshot(),
            newest: streaming.then(|| parsed.statements.keys().last().cloned()).flatten(),
        }
    }
}

impl OpenUiView {
    /// An empty page for OpenUI's standard library.
    pub fn new(cx: &mut Context<Self>) -> OpenUiView {
        crate::components::syntax::warm(cx);
        OpenUiView::with_library(crate::standard_library(), Registry::standard())
    }

    /// An empty page for a custom library and the renderers that draw it.
    pub fn with_library(library: Arc<Library>, registry: Registry) -> OpenUiView {
        OpenUiView {
            runtime: Runtime::new(library.clone()),
            library,
            registry: Rc::new(registry),
            tools: None,
            functions: HashMap::new(),
            on_state_change: None,
            on_error: None,
            last_changed_state: Map::new(),
            raw_framed: None,
            framed_context_applied: false,
            stream: Stream::new(),
            drawn: Drawn::default(),
            passwords: Passwords::default(),
            generation: 0,
            started: Instant::now(),
            wake: None,
        }
    }

    /// Where `Query` and `Mutation` statements fetch from. Without tools they fail with
    /// "tool not found" and show their defaults.
    pub fn with_tools(mut self, tools: impl Tools + 'static) -> OpenUiView {
        self.tools = Some(Rc::new(tools));
        self
    }

    /// Registers a custom library function (`@Name(...)`), preserved across [`reset`](Self::reset).
    pub fn with_function(
        mut self,
        name: impl Into<String>,
        f: impl Fn(&Map) -> Result<Value, String> + Send + Sync + 'static,
    ) -> OpenUiView {
        self.register_function(name, f);
        self
    }

    /// Registers or replaces a custom library function (`@Name(...)`).
    pub fn register_function(
        &mut self,
        name: impl Into<String>,
        f: impl Fn(&Map) -> Result<Value, String> + Send + Sync + 'static,
    ) {
        let name = name.into();
        let func: LibFn = Arc::new(f);
        self.functions.insert(name.clone(), func.clone());
        self.runtime.register_function_arc(name, func);
    }

    /// Hydrates initial persisted state before any reply is loaded (skips firing `on_state_change`).
    pub fn with_initial_state(mut self, state: Value) -> OpenUiView {
        if let Value::Map(m) = state {
            self.runtime.restore(&m, Default::default());
            self.last_changed_state = self.changed_map();
            self.drawn.state = self.runtime.store().snapshot();
        }
        self
    }

    /// Restores persisted user state and saved query results onto the page.
    pub fn restore(
        &mut self,
        state: &Value,
        saved: impl IntoIterator<Item = (String, SavedRead)>,
        cx: &mut Context<Self>,
    ) {
        let map = match state {
            Value::Map(m) => m.clone(),
            _ => Map::new(),
        };
        self.runtime.restore(&map, saved.into_iter().collect());
        self.last_changed_state = self.changed_map();
        self.carry_out(vec![Effect::Redraw], self.drawn.streaming, cx);
    }

    /// Saved query results read so far (or restored earlier), keyed by statement ID.
    pub fn saved_reads(&self) -> Vec<(String, SavedRead)> {
        self.runtime.saved().into_iter().collect()
    }

    /// Full state snapshot (including declared defaults and user edits).
    pub fn state_snapshot(&self) -> Value {
        Value::Map(self.passwords.strip_state(self.runtime.store().snapshot(), &self.runtime))
    }

    /// User-modified state only (excluding untouched declared defaults).
    pub fn changed_state(&self) -> Value {
        Value::Map(self.changed_map())
    }

    /// What the person changed, without what they typed into password inputs.
    fn changed_map(&self) -> Map {
        self.passwords.strip_state(self.runtime.store().changed(), &self.runtime)
    }

    /// Called whenever user or action state changes (skipping untouched initial defaults).
    pub fn on_state_change(mut self, f: impl Fn(&Value, &mut App) + 'static) -> OpenUiView {
        self.on_state_change = Some(Rc::new(f));
        self
    }

    /// Called whenever the page's problems change (deduplicated; called with `&[]` when cleared).
    pub fn on_error(mut self, f: impl Fn(&[Problem], &mut App) + 'static) -> OpenUiView {
        self.on_error = Some(Rc::new(f));
        self
    }

    /// Retries only failed queries, leaving succeeded queries untouched.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        let effects = self.runtime.retry_failed();
        self.apply(effects, cx);
    }

    /// Refetches all queries on the page.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let effects = self.runtime.refresh();
        self.apply(effects, cx);
    }

    /// True if any `Query` is currently fetching or waiting on an upstream query.
    pub fn is_query_loading(&self) -> bool {
        self.runtime.queries_loading()
    }

    pub(crate) fn hydrate_default(&mut self, form: Option<&str>, component: &str, name: &str, value: Value) {
        if self.runtime.hydrate_default(form, component, name, value) {
            self.drawn.state = self.runtime.store().snapshot();
        }
    }

    /// The renderers, to add or override components.
    pub fn registry_mut(&mut self) -> &mut Registry {
        Rc::make_mut(&mut self.registry)
    }

    fn apply_framed_context(&mut self, msg: &message::Message) {
        if self.framed_context_applied || msg.context.is_none() {
            return;
        }
        let state = msg.context_state().unwrap_or_default();
        let saved = msg.context_saved();
        if !state.is_empty() || !saved.is_empty() {
            self.runtime.restore(&state, saved);
            self.last_changed_state = self.changed_map();
            self.framed_context_applied = true;
        }
    }

    /// The next piece of the reply.
    pub fn push_chunk(&mut self, chunk: &str, cx: &mut Context<Self>) {
        if let Some(raw) = &mut self.raw_framed {
            raw.push_str(chunk);
            let msg = message::read(raw, true);
            self.apply_framed_context(&msg);
            let parsed = self.stream.set(&msg.content, false, &self.library);
            self.load(parsed, Reply::Streaming, cx);
            return;
        }
        // A marker can arrive split over any number of chunks: look at the text's tail that could
        // start one, plus this chunk.
        let text = self.stream.text();
        let mut tail = text.len().saturating_sub(message::PREFIX.len() - 1);
        while !text.is_char_boundary(tail) {
            tail -= 1;
        }
        let enters_framed = format!("{}{chunk}", &text[tail..]).contains(message::PREFIX);
        if enters_framed {
            let mut raw = self.stream.text().to_string();
            raw.push_str(chunk);
            let msg = message::read(&raw, true);
            self.raw_framed = Some(raw);
            self.apply_framed_context(&msg);
            let parsed = self.stream.set(&msg.content, false, &self.library);
            self.load(parsed, Reply::Streaming, cx);
            return;
        }
        let parsed = self.stream.push(chunk, false, &self.library);
        self.load(parsed, Reply::Streaming, cx);
    }

    /// The reply ended: the page is complete and its queries run.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        if let Some(raw) = &self.raw_framed {
            let msg = message::read(raw, false);
            self.apply_framed_context(&msg);
            let parsed = self.stream.set(&msg.content, true, &self.library);
            self.load(parsed, Reply::Ended, cx);
            return;
        }
        let parsed = self.stream.push("", true, &self.library);
        self.load(parsed, Reply::Ended, cx);
    }

    /// The reply was cut short (cancelled, or the connection dropped): the page stops streaming
    /// and stays as far as it got. Its queries never run: the reply didn't finish writing them.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(raw) = &self.raw_framed {
            let msg = message::read(raw, false);
            self.apply_framed_context(&msg);
            let parsed = self.stream.set(&msg.content, false, &self.library);
            self.load(parsed, Reply::Stopped, cx);
            return;
        }
        // The last streaming parse, not a complete one: a complete parse drops what still
        // waits on text that will never come (a `Form` before its buttons, and what the person
        // typed in it). Its pending values draw as nothing once the view isn't streaming.
        let parsed = self.stream.push("", false, &self.library);
        self.load(parsed, Reply::Stopped, cx);
    }

    /// The whole reply so far, e.g. from a host that keeps the text itself, and where it stands
    /// ([`Reply::Ended`] as [`finish`](Self::finish), [`Reply::Stopped`] as
    /// [`stop`](Self::stop)). Text that extends the previous text parses incrementally; anything
    /// else starts over.
    pub fn set_source(&mut self, text: &str, reply: Reply, cx: &mut Context<Self>) {
        if text.contains(message::PREFIX) {
            self.raw_framed = Some(text.to_string());
            let msg = message::read(text, reply == Reply::Streaming);
            self.apply_framed_context(&msg);
            let parsed = self.stream.set(&msg.content, reply == Reply::Ended, &self.library);
            self.load(parsed, reply, cx);
            return;
        }
        self.raw_framed = None;
        self.framed_context_applied = false;
        let parsed = self.stream.set(text, reply == Reply::Ended, &self.library);
        self.load(parsed, reply, cx);
    }

    /// Clears the page for a new reply: text, state, widget state and pending fetches.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.stream = Stream::new();
        let mut runtime = Runtime::new(self.library.clone());
        for (name, func) in &self.functions {
            runtime.register_function_arc(name.clone(), func.clone());
        }
        self.runtime = runtime;
        self.last_changed_state = Map::new();
        self.raw_framed = None;
        self.framed_context_applied = false;
        self.drawn = Drawn::default();
        self.passwords = Passwords::default();
        self.generation += 1;
        self.wake = None;
        cx.notify();
    }

    /// The reply text received so far.
    pub fn source(&self) -> &str {
        self.stream.text()
    }

    /// Chunks are arriving and neither [`finish`](Self::finish) nor [`stop`](Self::stop) has
    /// been called.
    pub fn is_streaming(&self) -> bool {
        self.drawn.streaming
    }

    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    /// The parser's, evaluator's and failed fetches' problems, for a host to log or show.
    pub fn problems(&self) -> &[Problem] {
        &self.drawn.problems
    }

    pub(crate) fn runtime_mut(&mut self) -> &mut Runtime {
        &mut self.runtime
    }

    fn load(&mut self, parsed: Parsed, reply: Reply, cx: &mut Context<Self>) {
        let effects = self.runtime.set_program(parsed, reply);
        self.carry_out(effects, reply == Reply::Streaming, cx);
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// Carries out what the runtime asked for.
    pub(crate) fn apply(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        self.carry_out(effects, self.drawn.streaming, cx);
    }

    /// Carries out effects, `streaming` saying where the reply stands. A redraw that leaves
    /// what is drawn as it was notifies nothing, so GPUI lays out and paints nothing.
    fn carry_out(&mut self, effects: Vec<Effect>, streaming: bool, cx: &mut Context<Self>) {
        let mut redraw = streaming != self.drawn.streaming;
        for effect in effects {
            match effect {
                Effect::Redraw => redraw = true,
                Effect::Event(event) => cx.emit(self.passwords.strip(event, &self.runtime)),
                // A refresh or `@Run` starts a fetch without a redraw: loading may have changed.
                Effect::Fetch { id, tool, args, .. } => {
                    self.fetch(id, &tool, &args, cx);
                    redraw = true;
                }
                Effect::Wake { at_ms } => self.wake_at(at_ms, cx),
            }
        }
        let changed = self.changed_map();
        if changed != self.last_changed_state {
            self.last_changed_state = changed;
            if let Some(cb) = self.on_state_change.clone() {
                let snapshot = Value::Map(self.last_changed_state.clone());
                cb(&snapshot, cx);
            }
        }
        if redraw {
            let mut drawn = Drawn::of(&self.runtime, streaming);
            // A chunk can leave a streaming page with no root for a moment (a statement that
            // reads differently once the next line arrives): keep drawing the last one rather
            // than flashing blank. Once the reply ends or stops, its real state shows.
            if streaming && drawn.tree.is_none() {
                drawn.tree = self.drawn.tree.clone();
            }
            if drawn != self.drawn {
                let problems_changed = drawn.problems != self.drawn.problems;
                if let Some(tree) = &drawn.tree {
                    self.passwords.collect(tree);
                }
                self.drawn = drawn;
                if problems_changed && let Some(cb) = self.on_error.clone() {
                    cb(&self.drawn.problems, cx);
                }
                cx.notify();
            }
        }
    }

    fn fetch(&mut self, id: u64, tool: &str, args: &Value, cx: &mut Context<Self>) {
        let answer = match &self.tools {
            Some(tools) => tools.call(tool, args, cx),
            None => Task::ready(Err(ToolError::NotFound { tools: Vec::new() })),
        };
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            this.update(cx, |view, cx| {
                // Fetch ids restart with each runtime: an answer for an earlier reply must not
                // land on a query of this one.
                if view.generation == generation {
                    let effects = view.runtime.deliver(id, result, view.now_ms());
                    view.apply(effects, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn wake_at(&mut self, at_ms: u64, cx: &mut Context<Self>) {
        let delay = Duration::from_millis(at_ms.saturating_sub(self.now_ms()));
        self.wake = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |view, cx| {
                let effects = view.runtime.tick(view.now_ms());
                view.apply(effects, cx);
            })
            .ok();
        }));
    }
}

impl Render for OpenUiView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let handle = RuntimeHandle::new(cx.weak_entity());
        let streaming = self.drawn.streaming;
        let mut rcx = RenderCx::new(window, cx, &self.runtime, &self.registry, handle, streaming, self.generation);
        // What the page refers to but hasn't arrived yet holds its place inside its container
        // (`RenderCx::children`); before there is a page at all, one skeleton shows the reply
        // has started.
        let page = match &self.drawn.tree {
            Some(root) => rcx.render(root, "root"),
            None if streaming => placeholder().into_any_element(),
            None => gpui::Empty.into_any_element(),
        };
        v_flex().w_full().gap_3().child(page)
    }
}
