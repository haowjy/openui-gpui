//! Live chat: type a request, and a real model's OpenUI Lang reply streams into an
//! [`OpenUiView`] as it arrives. Buttons on a page that talk to the assistant (`@ToAssistant`,
//! or a button with no action) send the next turn with the form's values; `@OpenUrl` opens the
//! browser.
//!
//! ```sh
//! THESYS_API_KEY=sk-th-… cargo run --example chat     # OpenUI Gateway, free Gemini model
//! OPENAI_API_KEY=sk-… cargo run --example chat        # OpenAI
//! OPENAI_BASE_URL=http://localhost:11434/v1 OPENUI_MODEL=qwen3 cargo run --example chat
//! ```
//!
//! `OPENUI_MODEL` picks the model. With no key the window explains the setup; the offline demo
//! (`cargo run --example demo`) needs none.

#[path = "../common/mod.rs"]
mod common;
mod llm;

use std::time::{Duration, Instant};

use futures::{
    StreamExt as _,
    future::{self, Either},
};
use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, TaskExt as _,
    Window, WindowBounds, WindowOptions, div, prelude::FluentBuilder as _, px, size,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, IconName, Root, Sizable as _, StyledExt as _,
    bubble::{Bubble, BubbleVariant},
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    message::MessageAlignment,
    spinner::Spinner,
    text::TextView,
    v_flex,
};
use llm::{Delta, Endpoint, Role};
use openui_gpui::{ActionEvent, OpenUiView, Reply};
use openui_gpui_lang::{merge::merge, message};

/// How long a streaming reply may go without text before the status says so. The reply keeps
/// going: a slow local model can take minutes before its first token and pause mid-stream, so
/// only the person, with Stop, decides that a silent server is stuck.
const QUIET: Duration = Duration::from_secs(15);

/// Requests to start from, on an empty chat.
const SUGGESTIONS: [&str; 4] = [
    "Compare the three cheapest EU cloud regions for a small Postgres database",
    "A dashboard for my coding agents: status, recent runs, token use",
    "Plan a 3-day trip to Kyoto with a day-by-day itinerary",
    "A form to book a meeting room, then confirm the booking",
];

struct Chat {
    /// `None`: no key or endpoint configured; the window shows the setup instead.
    endpoint: Option<Endpoint>,
    tools: common::MockTools,
    input: Entity<TextareaState>,
    turns: Vec<Turn>,
    /// Reads the streaming reply for `turn`; dropping it stops the reply.
    reading: Option<Reading>,
    scroll: ScrollHandle,
    _input_events: Subscription,
}

struct Reading {
    turn: usize,
    _task: Task<()>,
}

/// One request and the page that answers it.
struct Turn {
    /// The request as the person sees it.
    asked: SharedString,
    /// The user message sent to the model: for a button, its label with the form's values.
    sent: String,
    /// The reply as the model wrote it.
    reply: String,
    /// When the request went out or text last arrived, to show a reply that has gone quiet.
    last_text: Instant,
    shape: Shape,
    state: TurnState,
    view: Entity<OpenUiView>,
    _events: Subscription,
}

/// What the reply is, known from its first statement.
enum Shape {
    /// No statement has arrived yet.
    Unknown,
    /// A whole page (it starts with `root = …`).
    Page,
    /// Only changed statements: applied to the previous page with `openui_gpui_lang::merge`.
    Edit { base: String },
}

enum TurnState {
    Streaming,
    Done { cut_off: bool },
    Stopped,
    Failed(SharedString),
}

impl Chat {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Chat {
        let endpoint = Endpoint::from_env();
        // Enter sends; Shift+Enter breaks the line. One line tall when empty, up to six, then it scrolls.
        let input = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(1, 6).submit_on_enter(true).placeholder("Ask for a page…")
        });
        let input_events = cx.subscribe_in(&input, window, |chat, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => chat.submit(window, cx),
            // Send's enabled state follows the text, and the card's border follows focus.
            _ => cx.notify(),
        });
        if endpoint.is_some() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        Chat {
            endpoint,
            tools: common::all_tools(),
            input,
            turns: Vec::new(),
            reading: None,
            scroll: ScrollHandle::new(),
            _input_events: input_events,
        }
    }

    fn is_streaming(&self) -> bool {
        self.reading.is_some()
    }

    /// The composer's text, if there is any to send.
    fn draft(&self, cx: &App) -> Option<String> {
        let text = self.input.read(cx).value().trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    /// Sends what the composer holds and clears it; while a reply streams, the text waits.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.endpoint.is_none() || self.is_streaming() {
            return;
        }
        if let Some(text) = self.draft(cx) {
            self.input.update(cx, |input, cx| input.set_value("", window, cx));
            self.send(text.clone(), text, cx);
        }
    }

    /// A fresh streaming turn for `asked` / `sent` with the chat's tools and action handler wired.
    fn new_turn(&self, asked: String, sent: String, cx: &mut Context<Self>) -> Turn {
        let tools = self.tools.clone();
        let view = cx.new(|cx| OpenUiView::new(cx).with_tools(tools));
        let events = cx.subscribe(&view, |chat, _, event: &ActionEvent, cx| chat.on_action(event, cx));
        Turn {
            asked: asked.into(),
            sent,
            reply: String::new(),
            last_text: Instant::now(),
            shape: Shape::Unknown,
            state: TurnState::Streaming,
            view,
            _events: events,
        }
    }

    /// Sends a new user turn (`sent` to the model, `asked` on screen) and streams the reply.
    fn send(&mut self, asked: String, sent: String, cx: &mut Context<Self>) {
        if self.endpoint.is_none() {
            return;
        }
        self.stop(cx);
        let ix = self.turns.len();
        self.turns.push(self.new_turn(asked, sent, cx));
        self.scroll.scroll_to_bottom();
        self.stream_turn(ix, cx);
    }

    /// Streams the model's reply into `self.turns[ix]`, sending finished turns before `ix` as history.
    fn stream_turn(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(endpoint) = self.endpoint.clone() else { return };
        // The conversation before this turn: finished turns only, so a failed request isn't repeated.
        let mut history: Vec<(Role, String)> = Vec::new();
        for turn in self.turns[..ix].iter().filter(|t| matches!(t.state, TurnState::Done { .. })) {
            history.push((Role::User, turn.sent.clone()));
            history.push((Role::Assistant, turn.reply.clone()));
        }
        history.push((Role::User, self.turns[ix].sent.clone()));

        let mut deltas = llm::stream_reply(&endpoint, history);
        let task = cx.spawn(async move |this, cx| {
            loop {
                // Wake every second as well, so the quiet time under the reply counts up.
                let tick = cx.background_executor().timer(Duration::from_secs(1));
                let delta = match future::select(deltas.next(), tick).await {
                    Either::Left((Some(delta), _)) => delta,
                    Either::Left((None, _)) => break,
                    Either::Right(_) => {
                        let quiet = |chat: &mut Chat, cx: &mut Context<Chat>| {
                            if chat.turns.get(ix).is_some_and(|t| t.last_text.elapsed() >= QUIET) {
                                cx.notify();
                            }
                        };
                        if this.update(cx, quiet).is_err() {
                            return;
                        }
                        continue;
                    }
                };
                let ended = !matches!(delta, Delta::Text(_));
                let alive = this.update(cx, |chat, cx| chat.receive(ix, delta, cx)).is_ok();
                if ended || !alive {
                    return;
                }
            }
            // The worker exited without sending Done or Failed (e.g. panicked): clear Streaming.
            this.update(cx, |chat, cx| chat.receive(ix, Delta::Failed("The reply ended unexpectedly.".into()), cx))
                .ok();
        });
        self.reading = Some(Reading { turn: ix, _task: task });
        cx.notify();
    }

    fn receive(&mut self, ix: usize, delta: Delta, cx: &mut Context<Self>) {
        // Follow the reply down while the person is at the bottom of the latest turn.
        let at_end = ix + 1 == self.turns.len();
        let following = at_end && self.scroll.offset().y <= -self.scroll.max_offset().y + px(48.);
        let Some(turn) = self.turns.get_mut(ix) else { return };
        match delta {
            Delta::Text(text) => {
                turn.reply.push_str(&text);
                turn.last_text = Instant::now();
            }
            Delta::Done { cut_off } => turn.state = TurnState::Done { cut_off },
            Delta::Failed(message) => turn.state = TurnState::Failed(message.into()),
        }
        // Only a reply whose shape is still open can turn out to edit the previous page.
        let base = match turn.shape {
            Shape::Unknown => self.turns[..ix].iter().rev().find_map(Turn::page_source),
            _ => None,
        };
        let turn = &mut self.turns[ix];
        turn.show(base, cx);
        if !matches!(turn.state, TurnState::Streaming) && self.reading.as_ref().is_some_and(|r| r.turn == ix) {
            self.reading = None;
        }
        if following {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    /// Stops the reply that is streaming, keeping what arrived.
    fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(reading) = self.reading.take() else { return };
        if let Some(turn) = self.turns.get_mut(reading.turn) {
            turn.state = TurnState::Stopped;
            turn.show(None, cx);
        }
        cx.notify();
    }

    fn on_action(&mut self, event: &ActionEvent, cx: &mut Context<Self>) {
        match event.kind.as_str() {
            "continue_conversation" => {
                let asked =
                    if event.message.is_empty() { "Submitted the form".to_string() } else { event.message.clone() };
                self.send(asked, action_message(event), cx);
            }
            "open_url" => {
                if let Some(url) = event
                    .params
                    .get("url")
                    .and_then(|u| u.as_str())
                    .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                {
                    cx.open_url(url);
                }
            }
            _ => {}
        }
    }

    /// Sends a failed, stopped or length-cut turn's request again, keeping its place in the chat.
    fn retry(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(turn) = self.turns.get(ix) else { return };
        if self.endpoint.is_none()
            || !matches!(turn.state, TurnState::Failed(_) | TurnState::Stopped | TurnState::Done { cut_off: true })
        {
            return;
        }
        let (asked, sent) = (turn.asked.to_string(), turn.sent.clone());
        self.stop(cx);
        self.turns[ix] = self.new_turn(asked, sent, cx);
        self.stream_turn(ix, cx);
    }

    fn new_chat(&mut self, cx: &mut Context<Self>) {
        self.stop(cx);
        self.turns.clear();
        cx.notify();
    }
}

impl Turn {
    /// The page this turn shows, for a later reply that edits it.
    fn page_source(&self) -> Option<String> {
        let source = self.reply_content(false);
        (matches!(self.state, TurnState::Done { .. }) && !source.is_empty()).then(|| match &self.shape {
            Shape::Edit { base } => merge(base, &source),
            _ => source,
        })
    }

    /// The reply without the marker lines a stored OpenUI message may carry.
    fn reply_content(&self, streaming: bool) -> String {
        message::read(&self.reply, streaming).content
    }

    /// Hands the reply so far to the view. `base`: the previous page, should this reply edit it.
    fn show(&mut self, base: Option<String>, cx: &mut App) {
        let streaming = matches!(self.state, TurnState::Streaming);
        // A failed, cancelled or length-limited reply stops the page where it got to; its
        // queries never run: the model didn't finish writing them.
        let reply = match self.state {
            TurnState::Streaming => Reply::Streaming,
            TurnState::Done { cut_off: false } => Reply::Ended,
            TurnState::Done { cut_off: true } | TurnState::Failed(_) | TurnState::Stopped => Reply::Stopped,
        };
        let content = self.reply_content(streaming);
        if let Shape::Unknown = self.shape
            && let Some(first) = first_statement(&content)
        {
            self.shape = match base {
                Some(base) if first != "root" => Shape::Edit { base },
                _ => Shape::Page,
            };
        }
        let complete_edit = matches!(self.state, TurnState::Done { cut_off: false });
        let source = match &self.shape {
            // An unfinished line could be an open string that swallows the statements after it
            // in the merged page; merge only whole lines until the reply finishes cleanly.
            Shape::Edit { base } if !complete_edit => merge(base, &content[..content.rfind('\n').unwrap_or(0)]),
            Shape::Edit { base } => merge(base, &content),
            _ => content,
        };
        self.view.update(cx, |view, cx| view.set_source(&source, reply, cx));
    }

    /// The reply ended without a single statement: the model wrote prose.
    fn is_prose(&self, cx: &App) -> bool {
        matches!(self.state, TurnState::Done { .. })
            && !self.reply.trim().is_empty()
            && self.view.read(cx).runtime().parsed().statements.is_empty()
    }
}

/// The name of the reply's first statement (`root` in `root = Stack(…)`), once it has arrived.
fn first_statement(text: &str) -> Option<&str> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("```") && !l.starts_with("//"))?;
    let end = line.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).unwrap_or(line.len());
    let rest = line[end..].trim_start();
    (end > 0 && rest.starts_with('=') && !rest.starts_with("==")).then(|| &line[..end])
}

/// The user turn for a button that talks to the assistant, as OpenUI's React chat writes it:
/// the label, then a context block with what was clicked and the form's values.
fn action_message(event: &ActionEvent) -> String {
    let mut context = vec![serde_json::Value::from(format!("User clicked: {}", event.message))];
    let action_context = event.params.get("context");
    let has_form = matches!(&event.form_state, openui_gpui::Value::Map(m) if !m.is_empty());
    if has_form || action_context.is_some() {
        context.push(event.form_state.to_json());
    }
    if let Some(extra) = action_context {
        context.push(extra.to_json());
    }
    let written = message::write(&event.message, Some(&context.into()), &Default::default(), false);
    if event.message.is_empty() {
        // No label: the message is the context block alone.
        written.split_once('\n').map_or(written.clone(), |(_, rest)| rest.to_string())
    } else {
        written
    }
}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match (&self.endpoint, self.turns.is_empty()) {
            (None, _) => setup(cx).into_any_element(),
            (Some(_), true) => self.suggestions(cx).into_any_element(),
            (Some(_), false) => v_flex()
                .w_full()
                .max_w(px(960.))
                .mx_auto()
                .px_6()
                .py_6()
                .gap_8()
                .children(self.turns.iter().enumerate().map(|(ix, turn)| turn.render(ix, cx)))
                .into_any_element(),
        };

        let theme = cx.theme();
        let header = h_flex()
            .px_4()
            .py_2()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .child(div().font_semibold().child("OpenUI chat"))
            .child(div().flex_1())
            .when(!self.turns.is_empty(), |header| {
                header.child(
                    Button::new("new-chat")
                        .label("New chat")
                        .icon(IconName::Plus)
                        .small()
                        .ghost()
                        .on_click(cx.listener(|chat, _, _, cx| chat.new_chat(cx))),
                )
            });

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(header)
            .child(div().id("transcript").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(body))
            .child(self.composer(window, cx))
    }
}

impl Chat {
    /// A card floating over the bottom of the window: the text, then a row with where the
    /// request goes and the one button, Send or, while a reply streams, Stop.
    fn composer(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let info = match &self.endpoint {
            Some(e) => format!("{} · {}", e.model, e.host()),
            None => "No endpoint set".to_string(),
        };
        let button = if self.is_streaming() {
            // A filled square, as in a media player: the reply stops where it got to.
            Button::new("stop")
                .primary()
                .rounded(px(16.))
                .tooltip("Stop")
                .child(div().size(px(10.)).rounded(px(2.)).bg(theme.primary_foreground))
                .on_click(cx.listener(|chat, _, _, cx| chat.stop(cx)))
        } else {
            Button::new("send")
                .primary()
                .rounded(px(8.))
                .icon(IconName::ArrowUp)
                .tooltip("Send")
                .disabled(self.endpoint.is_none() || self.draft(cx).is_none())
                .on_click(cx.listener(|chat, _, window, cx| chat.submit(window, cx)))
        };
        div().w_full().max_w(px(960.)).mx_auto().px_6().pt_2().pb_5().child(
            v_flex()
                .px_3()
                .py_2()
                .gap_1()
                .rounded_xl()
                .border_1()
                .border_color(if focused { theme.ring } else { theme.border })
                // White on a light page; on a dark one, a step lighter than the page.
                .bg(if theme.mode.is_dark() { theme.secondary } else { theme.background })
                .shadow_xs()
                .child(Textarea::new(&self.input).appearance(false).disabled(self.endpoint.is_none()))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                // Lines up with the text above: the textarea's own inset.
                                .pl(px(10.))
                                .gap_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(div().truncate().child(info))
                                .when(self.endpoint.is_some(), |row| {
                                    row.child(
                                        div()
                                            .truncate()
                                            .text_color(theme.muted_foreground.opacity(0.7))
                                            .child("Enter to send · Shift+Enter for newline"),
                                    )
                                }),
                        )
                        .child(button),
                ),
        )
    }

    fn suggestions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .max_w(px(640.))
            .mx_auto()
            .pt(px(96.))
            .px_6()
            .gap_2()
            .child(div().pb_4().text_xl().font_semibold().child("What should the page show?"))
            .children(SUGGESTIONS.iter().enumerate().map(|(ix, text)| {
                Button::new(("suggestion", ix))
                    .label(*text)
                    .outline()
                    .w_full()
                    .justify_start()
                    .on_click(cx.listener(move |chat, _, _, cx| chat.send(text.to_string(), text.to_string(), cx)))
            }))
    }
}

impl Turn {
    fn render(&self, ix: usize, cx: &mut Context<Chat>) -> gpui::AnyElement {
        let status = match &self.state {
            TurnState::Streaming => {
                let quiet = self.last_text.elapsed();
                let text = if quiet < QUIET {
                    "Writing…".to_string()
                } else {
                    format!("No text from the model for {} s", quiet.as_secs())
                };
                h_flex().gap_2().child(Spinner::new().small()).child(text).into_any_element()
            }
            TurnState::Failed(message) => {
                retry_notice(ix, IconName::CircleAlert, cx.theme().danger, message.clone(), cx)
            }
            TurnState::Stopped => retry_notice(
                ix,
                IconName::TriangleAlert,
                cx.theme().warning,
                "Stopped before the reply finished.".into(),
                cx,
            ),
            TurnState::Done { cut_off: true } => retry_notice(
                ix,
                IconName::TriangleAlert,
                cx.theme().warning,
                "The reply hit the model's length limit and is cut off.".into(),
                cx,
            ),
            TurnState::Done { cut_off: false } => {
                let problems = self.view.read(cx).problems();
                if problems.is_empty() {
                    div().into_any_element()
                } else {
                    // Problems are for whoever tunes the prompt, not for the reader of the page:
                    // a count and the first few, small and muted under it.
                    let mono = cx.theme().mono_font_family.clone();
                    let s = if problems.len() == 1 { "" } else { "s" };
                    v_flex()
                        .gap_0p5()
                        .child(format!("{} problem{s} in the reply", problems.len()))
                        .children(
                            problems
                                .iter()
                                .take(3)
                                .map(|p| div().font_family(mono.clone()).child(format!("{}: {}", p.code, p.message))),
                        )
                        .into_any_element()
                }
            }
        };
        let theme = cx.theme();
        let page = if self.is_prose(cx) {
            v_flex()
                .gap_2()
                .child(notice(
                    IconName::TriangleAlert,
                    theme.warning,
                    "The model answered in prose instead of OpenUI Lang:".into(),
                    cx,
                ))
                .child(TextView::markdown(("prose", ix), self.reply.clone()).selectable(true))
                .into_any_element()
        } else {
            self.view.clone().into_any_element()
        };
        v_flex()
            .id(("turn", ix))
            .gap_3()
            .child(
                h_flex().justify_end().child(
                    Bubble::new()
                        .alignment(MessageAlignment::End)
                        .with_variant(BubbleVariant::Secondary)
                        .max_w(px(560.))
                        .child(self.asked.clone()),
                ),
            )
            .child(page)
            .child(div().text_xs().text_color(theme.muted_foreground).child(status))
            .into_any_element()
    }
}

/// A status line with a Retry button for turns that failed, were stopped or hit the length limit.
fn retry_notice(
    ix: usize,
    icon: IconName,
    color: gpui::Hsla,
    text: SharedString,
    cx: &mut Context<Chat>,
) -> gpui::AnyElement {
    h_flex()
        .gap_3()
        .child(notice(icon, color, text, cx))
        .child(
            Button::new(("retry", ix))
                .label("Retry")
                .icon(IconName::RefreshCw)
                .xsmall()
                .outline()
                .on_click(cx.listener(move |chat, _, _, cx| chat.retry(ix, cx))),
        )
        .into_any_element()
}

/// A status line under a page: a coloured icon says how serious, the text stays readable.
fn notice(icon: IconName, color: gpui::Hsla, text: SharedString, cx: &App) -> gpui::Div {
    h_flex()
        .gap_1p5()
        .text_sm()
        .text_color(cx.theme().foreground)
        .child(gpui_component::Icon::new(icon).small().text_color(color))
        .child(text)
}

/// No endpoint configured: what to set, and the demo that needs nothing.
fn setup(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let code = |text: &'static str| {
        div()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(theme.muted)
            .font_family(theme.mono_font_family.clone())
            .text_sm()
            .child(text)
    };
    v_flex()
        .w_full()
        .max_w(px(760.))
        .mx_auto()
        .pt(px(96.))
        .px_6()
        .gap_3()
        .child(div().text_xl().font_semibold().child("Set an API key to chat"))
        .child("OpenUI Gateway, with its free Gemini model (key from console.thesys.dev/keys):")
        .child(code("THESYS_API_KEY=sk-th-… cargo run --example chat"))
        .child("Or any OpenAI-compatible endpoint:")
        .child(code("OPENAI_API_KEY=sk-… OPENUI_MODEL=gpt-5-mini cargo run --example chat"))
        .child(code("OPENAI_BASE_URL=http://localhost:11434/v1 OPENUI_MODEL=qwen3 cargo run --example chat"))
        .child(
            div()
                .pt_2()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("No key? cargo run --example demo replays recorded replies offline."),
        )
}

fn main() {
    gpui_platform::application().with_assets(openui_gpui::Assets).run(|cx: &mut App| {
        gpui_component::init(cx);
        // Models write `Image`/`ImageBlock` URLs; GPUI's default HTTP client refuses them all.
        cx.set_http_client(std::sync::Arc::new(common::UreqClient));
        let bounds = gpui::Bounds::centered(None, size(px(1100.), px(900.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("openui-gpui · live chat".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let chat = cx.new(|cx| Chat::new(window, cx));
                cx.new(|cx| Root::new(chat, window, cx))
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
