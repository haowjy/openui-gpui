#![cfg(target_family = "wasm")]

#[path = "../../common/mod.rs"]
mod common;

use std::{borrow::Cow, cell::OnceCell, collections::HashMap, rc::Rc, sync::Arc, time::Duration};

use gpui::{
    AppContext as _, Application, AssetSource, AsyncApp, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, WindowOptions, div,
};
use gpui_component::{ActiveTheme as _, Root, Theme, ThemeMode};
use gpui_web::{WebBackendPreference, WebPlatform};
use js_sys::Function;
use openui_gpui::OpenUiView;
use wasm_bindgen::prelude::*;

const FIXTURES: &[(&str, &str, &str)] = include!(concat!(env!("OUT_DIR"), "/fixtures.rs"));

thread_local! {
    static APP: OnceCell<(AsyncApp, Entity<Replay>)> = const { OnceCell::new() };
}

#[wasm_bindgen]
pub fn fixture_names() -> Vec<String> {
    FIXTURES.iter().map(|(name, _, _)| (*name).into()).collect()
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
        let replay = cx.new(|cx| Replay { view: cx.new(OpenUiView::new), generation: 0 });
        let root = replay.clone();
        let window =
            cx.open_window(WindowOptions::default(), move |window, cx| cx.new(|cx| Root::new(root, window, cx)));
        cx.spawn(async move |cx| match window.await {
            Ok(_) => {
                APP.with(|app| assert!(app.set((cx.clone(), replay)).is_ok()));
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

fn update<T>(f: impl FnOnce(&mut Replay, &mut Context<Replay>) -> T) -> T {
    APP.with(|app| {
        let (cx, replay) = app.get().expect("GPUI window is ready");
        cx.update(|cx| replay.update(cx, f))
    })
}

#[wasm_bindgen]
pub fn set_dark(dark: bool) {
    update(|_, cx| {
        Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
        Theme::global_mut(cx).font_family = "DejaVu Sans".into();
        cx.refresh_windows();
    });
}

#[wasm_bindgen]
pub fn begin(index: usize) -> Option<Vec<String>> {
    let (_, source, answers) = *FIXTURES.get(index)?;
    update(|replay, cx| {
        let tools = common::MockTools {
            answers: common::tool_answers(answers).expect("valid fixture tool answers"),
            latency: Duration::from_millis(300),
        };
        replay.view = cx.new(|cx| OpenUiView::new(cx).with_tools(tools));
        replay.generation += 1;
        cx.notify();
    });
    Some(common::chunks(source).into_iter().map(str::to_owned).collect())
}

#[wasm_bindgen]
pub fn push(chunk: &str) {
    update(|replay, cx| replay.view.update(cx, |view, cx| view.push_chunk(chunk, cx)));
}

#[wasm_bindgen]
pub fn finish() {
    update(|replay, cx| replay.view.update(cx, |view, cx| view.finish(cx)));
}

struct Replay {
    view: Entity<OpenUiView>,
    generation: usize,
}

impl Render for Replay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id(("replay", self.generation))
            .size_full()
            .overflow_y_scroll()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .p_4()
            .child(self.view.clone())
    }
}
