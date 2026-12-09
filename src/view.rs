//! [`OpenUiView`]: the entity a host drops into its window. It owns the stream and the
//! runtime, re-parses on every chunk, carries out what the runtime asks (fetch, wake, emit,
//! redraw) and renders the evaluated tree through the [`Registry`].

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, Context, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Task, Window};
use gpui_component::v_flex;
use openui_lang::runtime::{Effect, Event, Reply, Runtime, ToolError};
use openui_lang::{Element, Library, Parsed, Problem, Stream, Value};

use crate::render::{Registry, RenderCx, RuntimeHandle, placeholder};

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
    stream: Stream,
    runtime: Runtime,
    /// The evaluated tree, worked out when the runtime changes rather than on every frame
    /// (animations re-render the view each frame).
    tree: Option<Element>,
    streaming: bool,
    /// Bumped by [`reset`](Self::reset): widget state and late tool answers from an earlier
    /// reply never reach the new one.
    generation: u64,
    started: Instant,
    wake: Option<Task<()>>,
}

impl EventEmitter<Event> for OpenUiView {}

impl OpenUiView {
    /// An empty page for OpenUI's standard library.
    pub fn new(_cx: &mut Context<Self>) -> OpenUiView {
        OpenUiView::with_library(crate::standard_library(), Registry::standard())
    }

    /// An empty page for a custom library and the renderers that draw it.
    pub fn with_library(library: Arc<Library>, registry: Registry) -> OpenUiView {
        OpenUiView {
            runtime: Runtime::new(library.clone()),
            library,
            registry: Rc::new(registry),
            tools: None,
            stream: Stream::new(),
            tree: None,
            streaming: false,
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

    /// The renderers, to add or override components.
    pub fn registry_mut(&mut self) -> &mut Registry {
        Rc::make_mut(&mut self.registry)
    }

    /// The next piece of the reply.
    pub fn push_chunk(&mut self, chunk: &str, cx: &mut Context<Self>) {
        let parsed = self.stream.push(chunk, false, &self.library);
        self.load(parsed, Reply::Streaming, cx);
    }

    /// The reply ended: the page is complete and its queries run.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        let parsed = self.stream.push("", true, &self.library);
        self.load(parsed, Reply::Ended, cx);
    }

    /// The reply was cut short (cancelled, or the connection dropped): the page stops streaming
    /// and stays as far as it got. Its queries never run: the reply didn't finish writing them.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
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
        let parsed = self.stream.set(text, reply == Reply::Ended, &self.library);
        self.load(parsed, reply, cx);
    }

    /// Clears the page for a new reply: text, state, widget state and pending fetches.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.stream = Stream::new();
        self.runtime = Runtime::new(self.library.clone());
        self.tree = None;
        self.streaming = false;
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
        self.streaming
    }

    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    /// The parser's, evaluator's and failed fetches' problems, for a host to log or show.
    pub fn problems(&self) -> Vec<Problem> {
        self.runtime.problems()
    }

    pub(crate) fn runtime_mut(&mut self) -> &mut Runtime {
        &mut self.runtime
    }

    fn load(&mut self, parsed: Parsed, reply: Reply, cx: &mut Context<Self>) {
        self.streaming = reply == Reply::Streaming;
        let effects = self.runtime.set_program(parsed, reply);
        self.apply(effects, cx);
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// Carries out what the runtime asked for.
    pub(crate) fn apply(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        let mut redraw = false;
        for effect in effects {
            match effect {
                Effect::Redraw => redraw = true,
                Effect::Event(event) => cx.emit(event),
                Effect::Fetch { id, tool, args, .. } => self.fetch(id, &tool, &args, cx),
                Effect::Wake { at_ms } => self.wake_at(at_ms, cx),
            }
        }
        if redraw {
            self.tree = self.runtime.tree().0;
            cx.notify();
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
        let mut rcx = RenderCx::new(window, cx, &self.runtime, &self.registry, handle, self.streaming, self.generation);
        // What the page refers to but hasn't arrived yet holds its place inside its container
        // (`RenderCx::children`); before there is a page at all, one skeleton shows the reply
        // has started.
        let page = match &self.tree {
            Some(root) => rcx.render(root, "root"),
            None if self.streaming => placeholder().into_any_element(),
            None => gpui::Empty.into_any_element(),
        };
        v_flex().w_full().gap_3().child(page)
    }
}
