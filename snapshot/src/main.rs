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
//! At 100% the stream is finished and queries are answered by the fixture's mock tools.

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
            _ => o.fixtures.push(arg),
        }
    }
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
    if o.dark {
        cx.update(|cx| gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx));
    }
    cx.update(|cx| cx.set_http_client(Arc::new(common::UreqClient)));
    if let Some(font) = &o.font {
        cx.update(|cx| gpui_component::Theme::global_mut(cx).font_family = font.clone().into());
    }

    for fixture in &fixtures {
        for &percent in &o.at {
            let end = common::prefix_len(&fixture.source, percent);
            let complete = end == fixture.source.len();
            let tools = fixture.tools.clone();
            let window = cx.open_window(size(px(o.width), px(o.height)), |window, cx| {
                let view = cx.new(|cx| OpenUiView::new(cx).with_tools(tools));
                // Arrive the way a reply does, a chunk at a time.
                view.update(cx, |view, cx| {
                    for chunk in common::chunks(&fixture.source[..end]) {
                        view.push_chunk(chunk, cx);
                    }
                    if complete {
                        view.finish(cx);
                    }
                });
                let page = cx.new(|_| Page { view });
                cx.new(|cx| Root::new(page, window, cx))
            })?;
            cx.run_until_parked();
            // Let streamed text finish fading in (it fades on the wall clock), then redraw.
            std::thread::sleep(Duration::from_millis(400));
            cx.update_window(window.into(), |_, window, _| window.refresh())?;
            cx.run_until_parked();
            let image = cx.capture_screenshot(window.into())?;
            let path = o.out.join(format!("{}-{percent:03}{}.png", fixture.name, if o.dark { "-dark" } else { "" }));
            image.save(&path)?;
            println!("{}", path.display());
            cx.update_window(window.into(), |_, window, _| window.remove_window())?;
        }
    }
    Ok(())
}
