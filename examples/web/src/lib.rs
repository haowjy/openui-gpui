#![cfg(target_family = "wasm")]

#[path = "../../common/mod.rs"]
mod common;

use std::{borrow::Cow, cell::OnceCell, collections::HashMap, rc::Rc, sync::Arc, time::Duration};

use gpui::{
    AppContext as _, Application, AssetSource, AsyncApp, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, WindowOptions, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Root, Theme, ThemeMode, bubble::Bubble, h_flex, message::MessageAlignment, v_flex,
};
use gpui_web::{WebBackendPreference, WebPlatform};
use js_sys::Function;
use openui_gpui::{OpenUiView, theme::apply_openui_theme};
use wasm_bindgen::prelude::*;

const FIXTURES: &[(&str, &str, &str)] = include!(concat!(env!("OUT_DIR"), "/fixtures.rs"));

thread_local! {
    static APP: OnceCell<(AsyncApp, Entity<Transcript>)> = const { OnceCell::new() };
}

#[wasm_bindgen]
pub fn launch(backend: &str, icons: &str, ready: Function, failed: Function) -> Result<(), JsValue> {
    let assets = Icons(serde_json::from_str(icons).map_err(|error| JsValue::from_str(&error.to_string()))?);
    gpui_web::init_logging();
    let preference = match backend {
        "webgpu" => WebBackendPreference::WebGpu,
        "webgl2" => WebBackendPreference::WebGl,
        "auto" => WebBackendPreference::Auto,
        _ => WebBackendPreference::WebGl,
    };
    let platform = Rc::new(WebPlatform::new_with_backend(false, preference));
    let client = Arc::new(platform.fetch_http_client());
    Application::with_platform(platform).with_assets(assets).run(move |cx| {
        let fonts: &[&[u8]] = &[
            include_bytes!("../fonts/DejaVuSans.ttf"),
            include_bytes!("../fonts/DejaVuSans-Bold.ttf"),
            include_bytes!("../fonts/DejaVuSans-Oblique.ttf"),
            include_bytes!("../fonts/DejaVuSansMono.ttf"),
        ];
        if let Err(error) = cx.text_system().add_fonts(fonts.iter().copied().map(Cow::Borrowed).collect()) {
            let _ = failed.call1(&JsValue::UNDEFINED, &error.to_string().into());
            return;
        }
        gpui_component::init(cx);
        cx.set_http_client(client);
        let transcript =
            cx.new(|_| Transcript { turns: Vec::new(), scroll: ScrollHandle::new(), follow: true, serial: 0 });
        let root = transcript.clone();
        let window =
            cx.open_window(WindowOptions::default(), move |window, cx| cx.new(|cx| Root::new(root, window, cx)));
        cx.spawn(async move |cx| match window.await {
            Ok(_) => {
                APP.with(|app| assert!(app.set((cx.clone(), transcript)).is_ok()));
                let _ = ready.call0(&JsValue::UNDEFINED);
            }
            Err(error) => {
                let _ = failed.call1(&JsValue::UNDEFINED, &error.to_string().into());
            }
        })
        .detach();
    });
    Ok(())
}

// The renderer probes icon names synchronously (including aliases and fallbacks).
// The upstream browser asset source treats an uncached name as a miss and starts a fetch.
struct Icons(HashMap<String, String>);

impl AssetSource for Icons {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(self.0.get(path).map(|svg| Cow::Owned(svg.as_bytes().to_vec())))
    }

    fn list(&self, prefix: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(self.0.keys().filter(|path| path.starts_with(prefix)).cloned().map(Into::into).collect())
    }
}

fn update<T>(f: impl FnOnce(&mut Transcript, &mut Context<Transcript>) -> T) -> T {
    APP.with(|app| {
        let (cx, transcript) = app.get().expect("GPUI window is ready");
        cx.update(|cx| transcript.update(cx, f))
    })
}

#[wasm_bindgen]
pub fn set_dark(dark: bool) {
    update(|_, cx| {
        apply_openui_theme(if dark { ThemeMode::Dark } else { ThemeMode::Light }, cx);
        let theme = Theme::global_mut(cx);
        theme.font_family = "DejaVu Sans".into();
        theme.mono_font_family = "DejaVu Sans Mono".into();
        cx.refresh_windows();
    });
}

/// Appends a turn asking `question` and returns the recorded reply to `fixture` in chunks,
/// or nothing when there is no such fixture.
#[wasm_bindgen]
pub fn ask(fixture: &str, question: &str) -> Option<Vec<String>> {
    let index = FIXTURES.iter().position(|(name, _, _)| *name == fixture)?;
    update(|transcript, cx| {
        let turn = Turn::new(question.to_owned().into(), index, transcript.next_serial(), cx);
        transcript.turns.push(turn);
        transcript.follow = true;
        transcript.scroll.scroll_to_bottom();
        cx.notify();
    });
    Some(common::chunks(FIXTURES[index].1).into_iter().map(str::to_owned).collect())
}

/// Clears the latest turn's reply so it can stream again.
#[wasm_bindgen]
pub fn restart() {
    update(|transcript, cx| {
        let serial = transcript.next_serial();
        let Some(turn) = transcript.turns.last_mut() else { return };
        *turn = Turn::new(turn.asked.clone(), turn.fixture, serial, cx);
        transcript.follow = true;
        cx.notify();
    });
}

#[wasm_bindgen]
pub fn push(chunk: &str) {
    update(|transcript, cx| {
        // Follow the reply down until the reader scrolls up; reaching the bottom again resumes it.
        // Kept as state, not read off the offset alone: the canvas resizes with the page.
        let scroll = &transcript.scroll;
        transcript.follow |= scroll.offset().y <= -scroll.max_offset().y + px(48.);
        let Some(turn) = transcript.turns.last() else { return };
        turn.view.update(cx, |view, cx| view.push_chunk(chunk, cx));
        if transcript.follow {
            transcript.scroll.scroll_to_bottom();
        }
    });
}

#[wasm_bindgen]
pub fn finish() {
    end(|view, cx| view.finish(cx), false);
}

/// Ends the latest reply where it is, keeping what arrived.
#[wasm_bindgen]
pub fn stop() {
    end(|view, cx| view.stop(cx), true);
}

fn end(f: impl FnOnce(&mut OpenUiView, &mut Context<OpenUiView>), stopped: bool) {
    update(|transcript, cx| {
        let Some(turn) = transcript.turns.last_mut() else { return };
        turn.stopped = stopped;
        turn.view.update(cx, f);
        cx.notify();
    });
}

struct Transcript {
    turns: Vec<Turn>,
    scroll: ScrollHandle,
    follow: bool,
    serial: usize,
}

impl Transcript {
    fn next_serial(&mut self) -> usize {
        self.serial += 1;
        self.serial
    }
}

struct Turn {
    asked: SharedString,
    fixture: usize,
    view: Entity<OpenUiView>,
    stopped: bool,
    // Keys the turn's elements, so a replayed reply doesn't inherit the widget state of the one it replaced.
    serial: usize,
}

impl Turn {
    fn new(asked: SharedString, fixture: usize, serial: usize, cx: &mut Context<Transcript>) -> Turn {
        let tools = common::MockTools {
            answers: common::tool_answers(FIXTURES[fixture].2).expect("valid fixture tool answers"),
            latency: Duration::from_millis(300),
        };
        let view = cx.new(|cx| OpenUiView::new(cx).with_tools(tools));
        Turn { asked, fixture, view, stopped: false, serial }
    }
}

impl Render for Transcript {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        div()
            .id("transcript")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|transcript, event: &ScrollEvent, window, _| {
                if event.delta.pixel_delta(window.line_height()).y > px(0.) {
                    transcript.follow = false;
                }
            }))
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .child(v_flex().w_full().max_w(px(820.)).mx_auto().px_4().pt_6().pb_10().gap_10().children(
                self.turns.iter().map(|turn| {
                    v_flex()
                        .id(("turn", turn.serial))
                        .gap_4()
                        .child(h_flex().justify_end().child(
                            Bubble::new().alignment(MessageAlignment::End).max_w(px(520.)).child(turn.asked.clone()),
                        ))
                        .child(turn.view.clone())
                        .when(turn.stopped, |turn| {
                            turn.child(div().text_xs().text_color(muted).child("Stopped before the reply finished."))
                        })
                }),
            ))
    }
}
