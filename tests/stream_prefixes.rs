//! Streaming robustness: every fixture, streamed in, lays out and paints after each prefix
//! without panicking, then finishes and answers its queries. A model's reply can stop anywhere,
//! so any prefix must draw.

#[path = "../examples/common/mod.rs"]
mod common;

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, Window, div,
};
use gpui_component::Root;
use openui_gpui::OpenUiView;

struct Page {
    view: Entity<OpenUiView>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}

/// Every `STRIDE`th character of each fixture, plus both sides of every line break (where a
/// statement ends and the next begins), keeps a debug `cargo test` well under a minute. The
/// full one-character sweep is `every_prefix_of_every_fixture_draws`, ignored by default.
const STRIDE: usize = 16;

#[gpui::test]
fn sampled_prefixes_of_every_fixture_draw(cx: &mut TestAppContext) {
    stream_every_fixture(cx, |source, at| {
        at % STRIDE == 0 || source[at..].starts_with('\n') || source[..at].ends_with('\n')
    });
}

/// Every prefix, one character at a time (~4 minutes in debug, ~30 s with `--release`):
/// `cargo test --release --test stream_prefixes -- --ignored`.
#[gpui::test]
#[ignore]
fn every_prefix_of_every_fixture_draws(cx: &mut TestAppContext) {
    stream_every_fixture(cx, |_, _| true);
}

/// Streams each fixture, drawing after each prefix `source[..at]` that `cut(source, at)` picks,
/// then finishes it and checks there is a page.
fn stream_every_fixture(cx: &mut TestAppContext, cut: impl Fn(&str, usize) -> bool) {
    cx.update(gpui_component::init);
    let fixtures = common::fixtures();
    assert!(!fixtures.is_empty(), "no fixtures in {}", common::fixtures_dir().display());
    for fixture in fixtures {
        let tools = fixture.tools.clone();
        let mut view = None;
        let window = cx.add_window(|window, cx| {
            let v = cx.new(|cx| OpenUiView::new(cx).with_tools(tools));
            view = Some(v.clone());
            let page = cx.new(|_| Page { view: v });
            Root::new(page, window, cx)
        });
        let view = view.unwrap();
        let draw = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .unwrap();
        };
        let source = fixture.source.as_str();
        let mut sent = 0;
        for (at, ch) in source.char_indices() {
            let end = at + ch.len_utf8();
            if end == source.len() || cut(source, end) {
                let chunk = &source[sent..end];
                cx.update(|cx| view.update(cx, |v, cx| v.push_chunk(chunk, cx)));
                sent = end;
                draw(cx);
            }
        }
        cx.update(|cx| view.update(cx, |v, cx| v.finish(cx)));
        cx.run_until_parked();
        draw(cx);
        let tree = cx.update(|cx| view.read(cx).runtime().tree().0);
        assert!(tree.is_some(), "{}: nothing to draw once complete", fixture.name);
    }
}

/// A finished statement's schema problem reaches `OpenUiView::problems()` (and fires its observer,
/// as the demo's inspector uses) while a later statement is still streaming.
#[gpui::test]
fn finished_statement_problem_reaches_view_while_streaming(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Vec<&'static str>>::new()));
    let observed_ref = observed.clone();
    let view = cx.new(OpenUiView::new);
    let _sub = cx.update(|cx| {
        cx.observe(&view, move |view, cx| {
            let codes = view.read(cx).problems().iter().map(|p| p.code).collect();
            observed_ref.borrow_mut().push(codes);
        })
    });
    // `bad` has an invalid Tag variant ("purple"), followed by an unfinished `tail` statement.
    cx.update(|cx| {
        view.update(cx, |v, cx| {
            v.push_chunk(
                "root = Stack([bad, tail])\nbad = Tag(\"x\", null, \"sm\", \"purple\")\ntail = TextContent(\"hel",
                cx,
            );
        });
    });
    cx.run_until_parked();
    let codes: Vec<&'static str> = cx.update(|cx| view.read(cx).problems().iter().map(|p| p.code).collect());
    assert_eq!(codes, vec!["type-mismatch"], "problem should appear before finish");
    assert!(observed.borrow().iter().any(|c| c == &vec!["type-mismatch"]), "observer should see it mid-stream");
}
