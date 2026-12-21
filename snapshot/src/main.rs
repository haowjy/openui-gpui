//! Renders fixtures at points in their stream to PNGs, on the GPU, without opening a window:
//! how to see what the renderer draws mid-stream.
//!
//! ```sh
//! cargo run -p snapshot                      # every fixture
//! cargo run -p snapshot -- dashboard --at 10,50,100 --font "Fira Sans"
//! ```
//!
//! Writes `snapshots/out/<fixture>-<percent>.png`. Options: `--at` (stream percentages,
//! default 25,50,75,100), `--width`/`--height` (logical px, default 900×1100), `--out` (dir), `--font`
//! (UI font family: the headless text system can't pick weights from a variable font, so a
//! static family such as `Fira Sans` shows bold where the system font wouldn't), `--dark` (the dark
//! theme; files get a `-dark` suffix).
//! Each fixture streams through one window, shot at each percentage in order, so widget state
//! carries between shots as it does live. At 100% the stream is finished and queries are
//! answered by the fixture's mock tools.

#[path = "../../examples/common/mod.rs"]
mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use gpui::{
    AppContext as _, Context, Entity, HeadlessAppContext, IntoElement, ParentElement as _, Render, Styled as _, Window,
    div, px, size,
};
use gpui_component::{ActiveTheme as _, Root};
use openui_gpui::OpenUiView;

struct Page {
    view: Entity<OpenUiView>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .p_6()
            .child(self.view.clone())
    }
}

struct Options {
    fixtures: Vec<String>,
    at: Vec<u32>,
    width: f32,
    height: f32,
    out: PathBuf,
    font: Option<String>,
    dark: bool,
    openui_theme: bool,
}

fn options() -> Result<Options> {
    let mut o = Options {
        fixtures: Vec::new(),
        at: vec![25, 50, 75, 100],
        width: 900.,
        height: 1100.,
        out: common::repo_root().join("snapshots/out"),
        font: None,
        dark: false,
        openui_theme: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--at" => o.at = value()?.split(',').map(str::parse).collect::<Result<_, _>>()?,
            "--width" => o.width = value()?.parse()?,
            "--height" => o.height = value()?.parse()?,
            "--out" => o.out = value()?.into(),
            "--font" => o.font = Some(value()?),
            "--dark" => o.dark = true,
            "--openui-theme" => o.openui_theme = true,
            _ => o.fixtures.push(arg),
        }
    }
    o.at.sort_unstable();
    o.at.dedup();
    Ok(o)
}

fn main() -> Result<()> {
    let o = options()?;
    let fixtures = if o.fixtures.is_empty() {
        common::fixtures()
    } else {
        o.fixtures.iter().map(|f| common::fixture(f)).collect()
    };
    std::fs::create_dir_all(&o.out)?;

    let text_system = Arc::new(gpui_wgpu::CosmicTextSystem::new("IBM Plex Sans"));
    let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(openui_gpui::Assets), || {
        gpui_platform::current_headless_renderer()
    });
    cx.update(gpui_component::init);
    if o.openui_theme {
        let mode = if o.dark { gpui_component::ThemeMode::Dark } else { gpui_component::ThemeMode::Light };
        cx.update(|cx| openui_gpui::theme::apply_openui_theme(mode, cx));
    } else if o.dark {
        cx.update(|cx| gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx));
    }
    cx.update(|cx| cx.set_http_client(Arc::new(common::UreqClient)));
    if let Some(font) = &o.font {
        cx.update(|cx| gpui_component::Theme::global_mut(cx).font_family = font.clone().into());
    }

    for fixture in &fixtures {
        // One window per fixture, streamed through the percentages in order, so widget state
        // (an open tab, a typed field) carries from one shot to the next as it does live.
        let tools = fixture.tools.clone();
        let mut view = None;
        let window = cx.open_window(size(px(o.width), px(o.height)), |window, cx| {
            let v = cx.new(|cx| OpenUiView::new(cx).with_tools(tools));
            view = Some(v.clone());
            let page = cx.new(|_| Page { view: v });
            cx.new(|cx| Root::new(page, window, cx))
        })?;
        let view = view.context("open_window built the page")?;
        let mut pushed = 0;
        for &percent in &o.at {
            let end = common::prefix_len(&fixture.source, percent).max(pushed);
            let complete = end == fixture.source.len();
            // Arrive the way a reply does, a chunk at a time.
            cx.update(|cx| {
                view.update(cx, |view, cx| {
                    for chunk in common::chunks(&fixture.source[pushed..end]) {
                        view.push_chunk(chunk, cx);
                    }
                    if complete {
                        view.finish(cx);
                    }
                })
            });
            pushed = end;
            cx.run_until_parked();
            // Streamed text fades in on the wall clock; gpui-component animations (a tab indicator
            // sliding to its tab) run on the executor's simulated clock. Both advance only when a
            // frame is drawn, so step both clocks and draw until they settle.
            for _ in 0..8 {
                std::thread::sleep(Duration::from_millis(100));
                cx.advance_clock(Duration::from_millis(100));
                cx.update_window(window.into(), |_, window, _| window.refresh())?;
                cx.run_until_parked();
            }
            let image = cx.capture_screenshot(window.into())?;
            let suffix = match (o.openui_theme, o.dark) {
                (true, true) => "-openui-dark",
                (true, false) => "-openui",
                (false, true) => "-dark",
                (false, false) => "",
            };
            let path = o.out.join(format!("{}-{percent:03}{suffix}.png", fixture.name));
            image.save(&path)?;
            println!("{}", path.display());
            if complete {
                break;
            }
        }
        cx.update_window(window.into(), |_, window, _| window.remove_window())?;
    }
    Ok(())
}
