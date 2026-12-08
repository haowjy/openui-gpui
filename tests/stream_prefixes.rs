//! Streaming robustness: every fixture, fed one character at a time, lays out and paints after
//! every character without panicking, then finishes and answers its queries. A model's reply
//! can stop anywhere, so any prefix must draw.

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

#[gpui::test]
fn every_prefix_of_every_fixture_draws(cx: &mut TestAppContext) {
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
        for (at, ch) in fixture.source.char_indices() {
            let chunk = &fixture.source[at..at + ch.len_utf8()];
            cx.update(|cx| view.update(cx, |v, cx| v.push_chunk(chunk, cx)));
            draw(cx);
        }
        cx.update(|cx| view.update(cx, |v, cx| v.finish(cx)));
        cx.run_until_parked();
        draw(cx);
        let tree = cx.update(|cx| view.read(cx).runtime().tree().0);
        assert!(tree.is_some(), "{}: nothing to draw once complete", fixture.name);
    }
}
