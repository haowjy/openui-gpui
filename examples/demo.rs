//! Offline streaming demo: replays recorded OpenUI Lang replies (`fixtures/*.oui`) into a real
//! window a few characters at a time, the way a model's reply arrives. No API key; queries are
//! answered by each fixture's mock tools (`fixtures/<name>.tools.json`).
//!
//! ```sh
//! cargo run --example demo              # starts with the dashboard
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
    ActiveTheme as _, Disableable as _, Root, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use openui_gpui::{ActionEvent, OpenUiView};

/// Time between chunks: roughly a fast model's token rate.
const CHUNK_INTERVAL: Duration = Duration::from_millis(30);

struct Demo {
    fixtures: Vec<Fixture>,
    current: usize,
    view: Entity<OpenUiView>,
    /// Feeds the current reply; dropping it stops the replay.
    player: Option<Task<()>>,
    log: Vec<SharedString>,
    _events: Subscription,
}

impl Demo {
    fn new(start: Option<String>, cx: &mut Context<Self>) -> Demo {
        let fixtures = common::fixtures();
        let current = start
            .and_then(|s| fixtures.iter().position(|f| f.name == s))
            .unwrap_or_else(|| fixtures.iter().position(|f| f.name == "dashboard").unwrap_or(0));
        let (view, events) = Self::page(&fixtures[current], cx);
        let mut demo = Demo { fixtures, current, view, player: None, log: Vec::new(), _events: events };
        demo.play(current, cx);
        demo
    }

    /// A fresh page for `fixture`, its events going to the log.
    fn page(fixture: &Fixture, cx: &mut Context<Self>) -> (Entity<OpenUiView>, Subscription) {
        let mut tools = fixture.tools.clone();
        tools.latency = Duration::from_millis(600);
        let view = cx.new(|cx| OpenUiView::new(cx).with_tools(tools));
        let events = cx.subscribe(&view, |demo, _, event: &ActionEvent, cx| {
            let detail = match event.kind.as_str() {
                "open_url" => event.params.get("url").and_then(|u| u.as_str()).unwrap_or_default().to_string(),
                _ => event.message.clone(),
            };
            demo.log.push(format!("{} · {detail}", event.kind).into());
            cx.notify();
        });
        (view, events)
    }

    /// Starts replaying fixture `ix` from the beginning.
    fn play(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.current = ix;
        let (view, events) = Self::page(&self.fixtures[ix], cx);
        self.view = view.clone();
        self._events = events;
        self.log.clear();
        let chunks: Vec<String> = common::chunks(&self.fixtures[ix].source).into_iter().map(str::to_string).collect();
        self.player = Some(cx.spawn(async move |this, cx| {
            for chunk in chunks {
                cx.background_executor().timer(CHUNK_INTERVAL).await;
                view.update(cx, |view, cx| view.push_chunk(&chunk, cx));
            }
            view.update(cx, |view, cx| view.finish(cx));
            this.update(cx, |_, cx| cx.notify()).ok();
        }));
        cx.notify();
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let streaming = self.view.read(cx).is_streaming();
        let sidebar = v_flex()
            .w(px(220.))
            .h_full()
            .flex_none()
            .p_3()
            .gap_1()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(div().px_2().pb_2().text_xs().font_semibold().text_color(theme.muted_foreground).child("REPLIES"))
            .children(self.fixtures.iter().enumerate().map(|(ix, fixture)| {
                Button::new(("fixture", ix))
                    .label(fixture.name.clone())
                    .small()
                    .w_full()
                    .justify_start()
                    .map(|b| if ix == self.current { b.primary() } else { b.ghost() })
                    .on_click(cx.listener(move |demo, _, _, cx| demo.play(ix, cx)))
            }));
        let toolbar = h_flex()
            .px_6()
            .py_3()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .child(div().font_semibold().child(self.fixtures[self.current].name.clone()))
            .child(div().text_sm().text_color(theme.muted_foreground).child(if streaming {
                "streaming…"
            } else {
                "complete"
            }))
            .child(div().flex_1())
            .child(
                Button::new("restart")
                    .label("Replay")
                    .small()
                    .outline()
                    .disabled(streaming)
                    .on_click(cx.listener(|demo, _, _, cx| demo.play(demo.current, cx))),
            );
        let log = v_flex()
            .px_6()
            .py_2()
            .gap_1()
            .min_h(px(64.))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .text_xs()
            .font_family(theme.mono_font_family.clone())
            .text_color(theme.muted_foreground)
            .child("events from the page (button actions):")
            .children(
                self.log.iter().rev().take(3).cloned().map(|line| div().text_color(theme.foreground).child(line)),
            );
        h_flex().size_full().bg(theme.background).text_color(theme.foreground).child(sidebar).child(
            v_flex()
                .flex_1()
                .h_full()
                .min_w_0()
                .child(toolbar)
                .child(div().id("page").flex_1().min_h_0().overflow_y_scroll().p_6().child(self.view.clone()))
                .child(log),
        )
    }
}

fn main() {
    let start = std::env::args().nth(1);
    gpui_platform::application().with_assets(openui_gpui::Assets).run(move |cx: &mut App| {
        gpui_component::init(cx);
        cx.set_http_client(std::sync::Arc::new(common::UreqClient));
        let bounds = gpui::Bounds::centered(None, size(px(1200.), px(900.)), cx);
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
