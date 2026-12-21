//! [`OpenUiView`]: the entity a host drops into its window. It owns the stream and the
//! runtime, re-parses on every chunk, carries out what the runtime asks (fetch, wake, emit,
//! redraw) and renders the evaluated tree through the [`Registry`].

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use std::time::{Instant, SystemTime, UNIX_EPOCH};
// std's clocks panic on wasm32-unknown-unknown.
#[cfg(target_family = "wasm")]
use web_time::{Instant, SystemTime, UNIX_EPOCH};

use gpui::{App, Context, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Task, Window};
use gpui_component::v_flex;
use openui_gpui_lang::message::{self, KeptState};
use openui_gpui_lang::runtime::{Effect, Event, Reply, Runtime, ToolError};
use openui_gpui_lang::{Element, Library, Map, Problem, Stream, Value};

use crate::components::forms::Passwords;
use crate::render::{Registry, RenderCx, RuntimeHandle, placeholder};

type StateChangeCallback = Rc<dyn Fn(&KeptState, &mut App)>;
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
    on_state_change: Option<StateChangeCallback>,
    on_error: Option<ErrorCallback>,
    /// The kept state last reported to `on_state_change` (or restored).
    kept_state: Map,
    /// The reply as received: the program, or a stored message whose content is the program
    /// (`]]>openui:` marker lines, see `message`).
    raw: String,
    /// A stored message's kept state (its `context`) is on the page: restored once per reply.
    context_restored: bool,
    /// The program: `raw`, or a stored message's content.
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
    started_at_ms: u64,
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
        let (tree, problems) = runtime.tree();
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
        OpenUiView::with_library(crate::standard_library(), Registry::standard(), cx)
    }

    /// An empty page for a custom library and the renderers that draw it.
    pub fn with_library(library: Arc<Library>, registry: Registry, cx: &mut Context<Self>) -> OpenUiView {
        // Compiles the common code grammars in the background, before the first code block.
        crate::components::syntax::warm(cx);
        OpenUiView {
            runtime: Runtime::new(library.clone()),
            library,
            registry: Rc::new(registry),
            tools: None,
            on_state_change: None,
            on_error: None,
            kept_state: Map::new(),
            raw: String::new(),
            context_restored: false,
            stream: Stream::new(),
            drawn: Drawn::default(),
            passwords: Passwords::default(),
            generation: 0,
            started: Instant::now(),
            started_at_ms: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64),
            wake: None,
        }
    }

    /// Where `Query` and `Mutation` statements fetch from. Without tools they fail with
    /// "tool not found" and show their defaults.
    pub fn with_tools(mut self, tools: impl Tools + 'static) -> OpenUiView {
        self.tools = Some(Rc::new(tools));
        self
    }

    /// What to keep with the stored message to bring the page back as the person left it:
    /// the state they changed (never what they typed into a password input) and the query
    /// results read. [`message::KeptState::to_context`] writes it as the message's context.
    pub fn kept(&self) -> KeptState {
        let mut saved = self.runtime.saved();
        self.passwords.strip_reads(saved.values_mut(), &self.runtime);
        KeptState { state: self.changed_state(), saved }
    }

    /// Brings back what [`kept`](Self::kept) returned. A stored message's context is restored
    /// on its own when the view reads it; this is for a host that keeps it elsewhere.
    pub fn restore(&mut self, kept: KeptState, cx: &mut Context<Self>) {
        let effects = self.runtime.restore(kept);
        self.carry_out(effects, self.drawn.streaming, true, cx);
    }

    /// What the person changed, without what they typed into password inputs.
    fn changed_state(&self) -> Map {
        self.passwords.strip_state(self.runtime.store().changed(), &self.runtime)
    }

    /// Called with [`kept`](Self::kept) when the person changes state or a query result comes,
    /// not for declared defaults or a restore.
    pub fn on_state_change(mut self, f: impl Fn(&KeptState, &mut App) + 'static) -> OpenUiView {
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

    /// The next piece of the reply.
    pub fn push_chunk(&mut self, chunk: &str, cx: &mut Context<Self>) {
        self.raw.push_str(chunk);
        self.load_text(Reply::Streaming, cx);
    }

    /// The reply ended: the page is complete and its queries run.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        self.load_text(Reply::Ended, cx);
    }

    /// The reply was cut short (cancelled, or the connection dropped): the page stops streaming
    /// and stays as far as it got. Its queries never run: the reply didn't finish writing them.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.load_text(Reply::Stopped, cx);
    }

    /// The whole reply so far, e.g. from a host that keeps the text itself, and where it stands
    /// ([`Reply::Ended`] as [`finish`](Self::finish), [`Reply::Stopped`] as
    /// [`stop`](Self::stop)). Text that extends the previous text parses incrementally; anything
    /// else starts over.
    pub fn set_source(&mut self, text: &str, reply: Reply, cx: &mut Context<Self>) {
        if !text.starts_with(self.raw.as_str()) {
            self.context_restored = false;
        }
        self.raw.clear();
        self.raw.push_str(text);
        self.load_text(reply, cx);
    }

    /// Parses the program in `raw` for where the reply stands. A stopped reply keeps the last
    /// streaming parse, not a complete one: a complete parse drops what still waits on text that
    /// will never come (a `Form` before its buttons, and what the person typed in it). Its
    /// pending values draw as nothing once the view isn't streaming.
    fn load_text(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let complete = reply == Reply::Ended;
        let mut kept = None;
        let parsed = if self.raw.contains(message::PREFIX) {
            let msg = message::read(&self.raw, reply == Reply::Streaming);
            if !self.context_restored {
                kept = msg.context.as_ref().and_then(KeptState::from_context);
            }
            self.stream.set(&msg.content, complete, &self.library)
        } else {
            self.stream.set(&self.raw, complete, &self.library)
        };
        let restored = kept.is_some();
        let effects = self.runtime.set_program_with_kept(parsed, reply, kept);
        if restored {
            self.context_restored = true;
        }
        self.carry_out(effects, reply == Reply::Streaming, restored, cx);
    }

    /// Clears the page for a new reply: text, state, widget state and pending fetches.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.stream = Stream::new();
        self.runtime = Runtime::new(self.library.clone());
        self.kept_state = Map::new();
        self.raw.clear();
        self.context_restored = false;
        self.drawn = Drawn::default();
        self.passwords = Passwords::default();
        self.generation += 1;
        self.wake = None;
        cx.notify();
    }

    /// The reply text received so far.
    pub fn source(&self) -> &str {
        &self.raw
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

    /// Epoch milliseconds for saved reads, advanced on a monotonic clock so wall-clock
    /// corrections cannot move an active query's refresh deadline.
    fn now_ms(&self) -> u64 {
        self.started_at_ms + self.started.elapsed().as_millis() as u64
    }

    /// Carries out what the runtime asked for.
    pub(crate) fn apply(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        self.carry_out(effects, self.drawn.streaming, false, cx);
    }

    /// Carries out effects, `streaming` saying where the reply stands. A redraw that leaves
    /// what is drawn as it was notifies nothing, so GPUI lays out and paints nothing.
    fn carry_out(&mut self, effects: Vec<Effect>, streaming: bool, restored: bool, cx: &mut Context<Self>) {
        let mut redraw = streaming != self.drawn.streaming;
        for effect in effects {
            match effect {
                Effect::Redraw => redraw = true,
                Effect::Event(event) => cx.emit(self.passwords.strip(event, &self.runtime)),
                // A refresh or `@Run` starts a fetch without a redraw: loading may have changed.
                Effect::Fetch { id, tool, args, mutation, .. } => {
                    self.fetch(id, &tool, &args, mutation, cx);
                    redraw = true;
                }
                Effect::Wake { at_ms } => self.wake_at(at_ms, cx),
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
            self.passwords.protect_reads(&mut self.runtime);
        }
        if restored {
            self.kept_state = self.changed_state();
        } else {
            self.report_kept(false, cx);
        }
    }

    /// Tells the host what to keep when the changed state differs from what it last heard, or
    /// `read` (a query result came).
    fn report_kept(&mut self, read: bool, cx: &mut Context<Self>) {
        let state = self.changed_state();
        if state == self.kept_state && !read {
            return;
        }
        self.kept_state = state;
        if let Some(cb) = self.on_state_change.clone() {
            cb(&self.kept(), cx);
        }
    }

    fn fetch(&mut self, id: u64, tool: &str, args: &Value, mutation: bool, cx: &mut Context<Self>) {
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
                    let read = !mutation && result.is_ok();
                    let effects = view.runtime.deliver(id, result, view.now_ms());
                    // An answer for args that have since changed brings nothing.
                    let read = read && !effects.is_empty();
                    view.apply(effects, cx);
                    if read {
                        view.report_kept(true, cx);
                    }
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
