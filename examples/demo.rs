//! Offline streaming demo: replays recorded OpenUI Lang replies (`fixtures/*.oui`) into a real
//! window a few characters at a time, the way a model's reply arrives. No API key; queries are
//! answered by each fixture's mock tools (`fixtures/<name>.tools.json`).
//!
//! ```sh
//! cargo run --example demo                   # starts with the agent-control dashboard
//! cargo run --example demo -- release-notes
//! ```

#[path = "common/mod.rs"]
mod common;

use std::time::Duration;

use common::Fixture;
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, TaskExt as _, Window, WindowBounds,
    WindowOptions, div, prelude::FluentBuilder as _, px, size,
};
use gpui_component::{
    ActiveTheme as _, IconName, Root, Selectable as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonGroup, ButtonVariants as _},
    h_flex,
    progress::Progress,
    spinner::Spinner,
    v_flex,
};
use openui_gpui::{ActionEvent, OpenUiView, Reply};

/// The reply the demo opens with and lists first.
const FLAGSHIP: &str = "agent-control";

/// Replay speeds: time between chunks of 4–12 characters. Normal is roughly a fast model.
const SPEEDS: [(&str, Duration); 3] =
    [("Slow", Duration::from_millis(90)), ("Normal", Duration::from_millis(30)), ("Fast", Duration::from_millis(8))];

/// Events and problems kept for the inspector.
const LOG_LEN: usize = 50;

struct Demo {
    fixtures: Vec<Fixture>,
    current: usize,
    view: Entity<OpenUiView>,
    /// Feeds the current reply; dropping it stops the replay.
    player: Option<Task<()>>,
    speed: usize,
    /// How much of the current reply has been fed, in bytes.
    fed: usize,
    /// What the page's actions raised, newest last.
    events: Vec<SharedString>,
    /// The page's parse, evaluation and fetch problems, as of its last change.
    problems: Vec<SharedString>,
    inspector_open: bool,
    _page: [Subscription; 2],
}

impl Demo {
    fn new(start: Option<String>, cx: &mut Context<Self>) -> Demo {
        let mut fixtures = common::fixtures();
        // The flagship first; the rest stay sorted by name.
        fixtures.sort_by_key(|f| f.name != FLAGSHIP);
        let current = start.and_then(|s| fixtures.iter().position(|f| f.name == s)).unwrap_or(0);
        let (view, page) = Self::page(&fixtures[current], cx);
        let mut demo = Demo {
            fixtures,
            current,
            view,
            player: None,
            speed: 1,
            fed: 0,
            events: Vec::new(),
            problems: Vec::new(),
            inspector_open: false,
            _page: page,
        };
        demo.play(current, cx);
        demo
    }

    /// A fresh page for `fixture`: its events go to the log, its problems to the inspector.
    fn page(fixture: &Fixture, cx: &mut Context<Self>) -> (Entity<OpenUiView>, [Subscription; 2]) {
        let mut tools = fixture.tools.clone();
        tools.latency = Duration::from_millis(600);
        let view = cx.new(|cx| OpenUiView::new(cx).with_tools(tools));
        let events = cx.subscribe(&view, |demo, _, event: &ActionEvent, cx| {
            let detail = match event.kind.as_str() {
                "open_url" => event.params.get("url").and_then(|u| u.as_str()).unwrap_or_default().to_string(),
                _ => event.message.clone(),
            };
            demo.events.push(format!("{}  {detail}", event.kind).into());
            let overflow = demo.events.len().saturating_sub(LOG_LEN);
            demo.events.drain(..overflow);
            cx.notify();
        });
        let problems = cx.observe(&view, |demo, view, cx| {
            demo.problems = view
                .read(cx)
                .problems()
                .iter()
                .take(LOG_LEN)
                .map(|p| format!("{}  {}", p.code, p.message).into())
                .collect();
        });
        (view, [events, problems])
    }

    /// Replays fixture `ix` from the beginning.
    fn play(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.current = ix;
        let (view, page) = Self::page(&self.fixtures[ix], cx);
        self.view = view;
        self._page = page;
        self.events.clear();
        self.problems.clear();
        self.fed = 0;
        let chunks: Vec<String> = common::chunks(&self.fixtures[ix].source).into_iter().map(str::to_string).collect();
        self.player = Some(cx.spawn(async move |this, cx| {
            for chunk in chunks {
                // Read the speed per chunk, so changing it applies mid-reply.
                let Ok(interval) = this.update(cx, |demo, _| SPEEDS[demo.speed].1) else { return };
                cx.background_executor().timer(interval).await;
                let fed = this.update(cx, |demo, cx| {
                    demo.view.update(cx, |view, cx| view.push_chunk(&chunk, cx));
                    demo.fed += chunk.len();
                    cx.notify();
                });
                if fed.is_err() {
                    return;
                }
            }
            this.update(cx, |demo, cx| {
                demo.view.update(cx, |view, cx| view.finish(cx));
                demo.player = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Shows the rest of the reply at once.
    fn skip_to_end(&mut self, cx: &mut Context<Self>) {
        if self.player.take().is_none() {
            return;
        }
        let source = &self.fixtures[self.current].source;
        self.view.update(cx, |view, cx| view.set_source(source, Reply::Ended, cx));
        self.fed = source.len();
        cx.notify();
    }
}

/// `agent-control` → `Agent control`, `example-bar-chart` → `Bar chart`.
fn title(name: &str) -> String {
    let words = name.strip_prefix("example-").unwrap_or(name).replace('-', " ");
    let mut chars = words.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let streaming = self.player.is_some();
        let total = self.fixtures[self.current].source.len().max(1);
        let percent = self.fed as f32 * 100. / total as f32;

        let sidebar = v_flex()
            .w(px(220.))
            .h_full()
            .flex_none()
            .p_3()
            .gap_1()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(
                div()
                    .px_2()
                    .pb_2()
                    .text_xs()
                    .font_semibold()
                    .text_color(theme.muted_foreground)
                    .child("RECORDED REPLIES"),
            )
            .children(self.fixtures.iter().enumerate().map(|(ix, fixture)| {
                Button::new(("fixture", ix))
                    .label(title(&fixture.name))
                    .small()
                    .w_full()
                    .justify_start()
                    .map(|b| if ix == self.current { b.primary() } else { b.ghost() })
                    .on_click(cx.listener(move |demo, _, _, cx| demo.play(ix, cx)))
            }));

        let state = if streaming {
            h_flex()
                .gap_2()
                .child(Spinner::new().small().color(theme.primary))
                .child(format!("Streaming · {percent:.0}%"))
        } else {
            h_flex().child("Complete")
        };
        let toolbar =
            h_flex()
                .px_6()
                .py_2()
                .gap_4()
                .child(div().font_semibold().child(title(&self.fixtures[self.current].name)))
                .child(div().text_sm().text_color(theme.muted_foreground).child(state))
                .child(div().flex_1())
                .child(
                    ButtonGroup::new("speed")
                        .small()
                        .outline()
                        .children(SPEEDS.iter().enumerate().map(|(ix, (label, _))| {
                            Button::new(("speed", ix)).label(*label).selected(ix == self.speed)
                        }))
                        .on_click(cx.listener(|demo, clicked: &Vec<usize>, _, cx| {
                            if let Some(&ix) = clicked.first() {
                                demo.speed = ix;
                                cx.notify();
                            }
                        })),
                )
                .when(streaming, |toolbar| {
                    toolbar.child(
                        Button::new("skip")
                            .label("Show all")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|demo, _, _, cx| demo.skip_to_end(cx))),
                    )
                })
                .child(
                    Button::new("replay")
                        .label("Replay")
                        .icon(IconName::RefreshCw)
                        .small()
                        .outline()
                        .on_click(cx.listener(|demo, _, _, cx| demo.play(demo.current, cx))),
                );
        // The bar holds its place when the reply is complete, so the page below never shifts.
        let progress = div()
            .h(px(2.))
            .w_full()
            .when(streaming, |bar| bar.child(Progress::new("progress").value(percent).h(px(2.)).rounded_none()));

        v_flex().size_full().bg(theme.background).text_color(theme.foreground).child(
            h_flex().size_full().child(sidebar).child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .child(toolbar)
                    .child(div().border_b_1().border_color(theme.border).child(progress))
                    .child(div().id("page").flex_1().min_h_0().overflow_y_scroll().p_6().child(self.view.clone()))
                    .child(self.inspector(cx)),
            ),
        )
    }
}

impl Demo {
    /// What the page raised and what went wrong reading it: one line closed, two lists open.
    fn inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let open = self.inspector_open;
        let summary = h_flex()
            .id("inspector-toggle")
            .px_6()
            .py_1p5()
            .gap_4()
            .cursor_pointer()
            .hover(|s| s.bg(theme.secondary_hover))
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(gpui_component::Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronUp }).xsmall())
            .child(format!("Events {}", self.events.len()))
            .child(
                div()
                    .when(!self.problems.is_empty(), |d| d.text_color(theme.warning))
                    .child(format!("Problems {}", self.problems.len())),
            )
            .child(div().flex_1())
            .children(self.events.last().cloned().filter(|_| !open))
            .on_click(cx.listener(|demo, _, _, cx| {
                demo.inspector_open = !demo.inspector_open;
                cx.notify();
            }));
        let list = |id: &'static str, heading: &'static str, lines: &[SharedString], empty: &'static str| {
            v_flex()
                .id(id)
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .gap_1()
                .child(div().font_semibold().text_color(theme.muted_foreground).child(heading))
                .when(lines.is_empty(), |l| l.child(div().text_color(theme.muted_foreground).child(empty)))
                .children(lines.iter().rev().cloned().map(|line| div().child(line)))
        };
        v_flex().border_t_1().border_color(theme.border).bg(theme.muted).child(summary).when(open, |inspector| {
            inspector.child(
                h_flex()
                    .h(px(160.))
                    .px_6()
                    .pb_3()
                    .gap_6()
                    .items_start()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .child(list(
                        "events",
                        "Events (button actions)",
                        &self.events,
                        "None yet. Click a button on the page.",
                    ))
                    .child(list("problems", "Problems", &self.problems, "None.")),
            )
        })
    }
}

fn main() {
    let start = std::env::args().nth(1);
    gpui_platform::application().with_assets(openui_gpui::Assets).run(move |cx: &mut App| {
        gpui_component::init(cx);
        cx.set_http_client(std::sync::Arc::new(common::UreqClient));
        let bounds = gpui::Bounds::centered(None, size(px(1280.), px(900.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("openui-gpui · streaming demo".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let demo = cx.new(|cx| Demo::new(start, cx));
                cx.new(|cx| Root::new(demo, window, cx))
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
