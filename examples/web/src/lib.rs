#![cfg(target_family = "wasm")]

#[path = "../../common/mod.rs"]
mod common;

use std::{
    borrow::Cow,
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gpui::{
    AnyWindowHandle, App, AppContext as _, Application, AssetSource, AsyncApp, Context, Entity, Hitbox, HitboxBehavior,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString, Styled as _, Window,
    WindowOptions, canvas, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Root, Theme, ThemeMode, bubble::Bubble, h_flex, message::MessageAlignment, v_flex,
};
use gpui_web::{WebBackendPreference, WebPlatform};
use js_sys::{Array, Function, Uint8Array};
use openui_gpui::{OpenUiView, theme::apply_openui_theme};
use wasm_bindgen::prelude::*;

const FIXTURES: &[(&str, &str, &str)] = include!(concat!(env!("OUT_DIR"), "/fixtures.rs"));

thread_local! {
    static APP: OnceCell<(AsyncApp, AnyWindowHandle, Entity<Transcript>)> = const { OnceCell::new() };
}

/// Starts GPUI in a canvas. `fonts` holds the font files the page also loads for its own text,
/// so the canvas and the HTML around it set type in the same faces. `layout` is called with
/// the transcript's laid-out height whenever it changes: the page sizes its scroll area by it.
#[wasm_bindgen]
pub fn launch(
    backend: &str,
    icons: &str,
    fonts: Array,
    dark: bool,
    layout: Function,
    ready: Function,
    failed: Function,
) -> Result<(), JsValue> {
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
        // Before the fonts: with fonts installed, `init` probes for the platform's default monospace
        // family (DejaVu Sans Mono here), and resolving a family the web build lacks panics. With
        // none installed it skips the probe, and `apply_theme` then names the fonts added below.
        gpui_component::init(cx);
        let fonts = fonts.iter().map(|font| Cow::Owned(font.unchecked_into::<Uint8Array>().to_vec())).collect();
        if let Err(error) = cx.text_system().add_fonts(fonts) {
            let _ = failed.call1(&JsValue::UNDEFINED, &error.to_string().into());
            return;
        }
        apply_theme(dark, cx);
        cx.set_http_client(client);
        let transcript = cx.new(|_| Transcript {
            turns: Vec::new(),
            serial: 0,
            offset: px(0.),
            height: Rc::new(Cell::new(px(0.))),
            layout: Rc::new(layout),
            area: Rc::new(RefCell::new(None)),
        });
        let root = transcript.clone();
        let window =
            cx.open_window(WindowOptions::default(), move |window, cx| cx.new(|cx| Root::new(root, window, cx)));
        cx.spawn(async move |cx| match window.await {
            Ok(window) => {
                APP.with(|app| assert!(app.set((cx.clone(), window.into(), transcript)).is_ok()));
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
        let (cx, _, transcript) = app.get().expect("GPUI window is ready");
        cx.update(|cx| transcript.update(cx, f))
    })
}

/// Shows the transcript scrolled down by `top` CSS pixels: the page's scroll position.
#[wasm_bindgen]
pub fn scroll_to(top: f32) {
    update(|transcript, cx| {
        if transcript.offset != px(top) {
            transcript.offset = px(top);
            cx.notify();
        }
    });
}

/// Whether something in the canvas holds keyboard focus.
#[wasm_bindgen]
pub fn canvas_focused() -> bool {
    APP.with(|app| {
        let (cx, window, _) = app.get().expect("GPUI window is ready");
        window.update(&mut cx.clone(), |_, window, cx| window.focused(cx).is_some()).unwrap_or(false)
    })
}

/// Whether a wheel turned at the pointer should scroll the page. It shouldn't when something
/// GPUI drew over the transcript (a dialog, a menu, a dropdown list) is under the pointer.
#[wasm_bindgen]
pub fn wheel_scrolls_page() -> bool {
    APP.with(|app| {
        let (cx, window, transcript) = app.get().expect("GPUI window is ready");
        let area = transcript.read_with(cx, |transcript, _| transcript.area.clone());
        let mut cx = cx.clone();
        window
            .update(&mut cx, |_, window, _| {
                area.borrow().as_ref().is_some_and(|area| area.should_handle_scroll(window))
            })
            .unwrap_or(true)
    })
}

#[wasm_bindgen]
pub fn set_dark(dark: bool) {
    update(|_, cx| {
        apply_theme(dark, cx);
        cx.refresh_windows();
    });
}

fn apply_theme(dark: bool, cx: &mut App) {
    apply_openui_theme(if dark { ThemeMode::Dark } else { ThemeMode::Light }, cx);
    // Through `update`, which also refreshes the typography tokens components read fonts from.
    Theme::update(cx, |theme| {
        theme.font_family = "Inter".into();
        theme.mono_font_family = "JetBrains Mono".into();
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
        cx.notify();
    });
}

#[wasm_bindgen]
pub fn push(chunk: &str) {
    update(|transcript, cx| {
        let Some(turn) = transcript.turns.last() else { return };
        turn.view.update(cx, |view, cx| view.push_chunk(chunk, cx));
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

/// The conversation. The page scrolls it: the canvas stays put in a native scroll area sized to
/// the transcript's height, and the scroll position comes back as `offset`.
struct Transcript {
    turns: Vec<Turn>,
    serial: usize,
    offset: Pixels,
    /// The laid-out height last reported to the page.
    height: Rc<Cell<Pixels>>,
    layout: Rc<Function>,
    /// The visible transcript area, for telling whether something drawn over it is under the pointer.
    area: Rc<RefCell<Option<Hitbox>>>,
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let gutter = px(if window.viewport_size().width < px(600.) { 16. } else { 32. });
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (height, layout, area) = (self.height.clone(), self.layout.clone(), self.area.clone());
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .on_children_prepainted(move |bounds, _, _| {
                // Calls into the page during the frame; the page's handler must not call back in.
                let laid_out = bounds[0].size.height;
                if height.replace(laid_out) != laid_out {
                    let _ = layout.call1(&JsValue::UNDEFINED, &f32::from(laid_out).into());
                }
            })
            .child(
                v_flex()
                    .relative()
                    .top(-self.offset)
                    .w_full()
                    .max_w(px(860.))
                    .mx_auto()
                    .px(gutter)
                    .pt_6()
                    .pb_10()
                    .gap_10()
                    .children(self.turns.iter().map(|turn| {
                        v_flex()
                            .id(("turn", turn.serial))
                            .gap_4()
                            .child(
                                h_flex().justify_end().child(
                                    Bubble::new()
                                        .alignment(MessageAlignment::End)
                                        .max_w(px(520.))
                                        .child(turn.asked.clone()),
                                ),
                            )
                            .child(turn.view.clone())
                            .when(turn.stopped, |turn| {
                                turn.child(
                                    div().text_xs().text_color(muted).child("Stopped before the reply finished."),
                                )
                            })
                    })),
            )
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |_, hitbox, _, _| *area.borrow_mut() = Some(hitbox),
                )
                .absolute()
                .inset_0(),
            )
    }
}
