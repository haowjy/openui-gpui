//! Drives a form in a real window the way a person would, while the reply is still streaming:
//! focuses the first field, types into it as more of the reply arrives, then leaves a field
//! invalid and submits. Prints what it checked and fails on the first check that does not hold.
//!
//! It opens a window on the desktop, so it is ignored by default:
//!
//! ```sh
//! cargo test --test drive_form -- --ignored --nocapture
//! ```
//!
//! The headless harness can't type; this is how input handling, focus and validation are
//! exercised on the real platform window.

#[path = "../examples/common/mod.rs"]
mod common;

use std::cell::RefCell;
use std::io::Write as _;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, AsyncApp, Context, Entity, FocusHandle, IntoElement, KeyUpEvent, Keystroke,
    ParentElement as _, PlatformInput, Render, Styled as _, Window, WindowBounds, WindowHandle, WindowOptions, div, px,
    size,
};
use gpui_component::Root;
use openui_gpui::{ActionEvent, OpenUiView, Value};

struct Page {
    view: Entity<OpenUiView>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p_6().child(self.view.clone())
    }
}

const SUBMIT_FORM: &str = r#"root = Stack([form])
form = Form("signup", btns, [emailField])
emailField = FormControl("Email", Input("email", "you@example.com", "email", { required: true, email: true }))
btns = Buttons([Button("Sign up")])
"#;

/// Steps between chunks or keystrokes, so frames render in between.
const TICK: Duration = Duration::from_millis(15);

/// Presses one named key (`enter`, `down`, `shift-tab`).
async fn press(window: WindowHandle<Root>, key: &'static str, cx: &mut AsyncApp) {
    let keystroke = Keystroke::parse(key).unwrap();
    draw(window, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_keystroke(keystroke.clone(), cx);
        // Buttons click on key up.
        window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
    })
    .unwrap();
    for _ in 0..4 {
        tick(cx).await;
    }
}

/// Moves focus on with Tab, as a person would, and lets the next frame register it.
async fn press_tab(window: WindowHandle<Root>, cx: &mut AsyncApp) {
    press(window, "tab", cx).await;
}

fn check(ok: bool, what: &str) {
    if ok {
        println!("ok   {what}");
    } else {
        // Exits rather than panics: a panic unwinds through the platform's event loop and dies
        // on a segfault. Written to stderr directly, which the test harness does not capture.
        let _ = writeln!(std::io::stderr(), "FAIL {what}");
        std::process::exit(1);
    }
}

async fn tick(cx: &AsyncApp) {
    cx.background_executor().timer(TICK).await;
}

/// Lays out and paints a frame now. The window opens on a workspace nobody is looking at, where
/// the compositor may never ask for frames; without one, elements that streamed in since the
/// last frame have no tab stop or key context to reach.
fn draw(window: WindowHandle<Root>, cx: &mut AsyncApp) {
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
}

async fn type_text(window: WindowHandle<Root>, text: &str, cx: &mut AsyncApp) {
    for ch in text.chars() {
        let key = if ch == ' ' { "space".to_string() } else { ch.to_string() };
        let keystroke = Keystroke { key, key_char: Some(ch.to_string()), ..Keystroke::parse("a").unwrap() };
        draw(window, cx);
        cx.update_window(window.into(), |_, window, cx| window.dispatch_keystroke(keystroke, cx)).unwrap();
        tick(cx).await;
    }
}

fn focused(window: WindowHandle<Root>, cx: &mut AsyncApp) -> Option<FocusHandle> {
    cx.update_window(window.into(), |_, window, cx| window.focused(cx)).unwrap()
}

fn field(view: &Entity<OpenUiView>, name: &str, cx: &mut AsyncApp) -> Value {
    view.read_with(cx, |v, _| v.runtime().field(Some("contact"), name))
}

async fn script(
    window: WindowHandle<Root>,
    view: Entity<OpenUiView>,
    events: Rc<RefCell<Vec<String>>>,
    mut cx: AsyncApp,
) {
    let source = common::fixture("example-form").source;
    let chunks: Vec<String> = common::chunks(&source).into_iter().map(str::to_string).collect();
    // Stream until the name field and part of the email field are on the page.
    let split = source.find("countryField = ").expect("the form fixture has a country field");
    let mut sent = 0;
    let mut rest = chunks.into_iter().peekable();
    while sent < split {
        let chunk = rest.next().unwrap();
        sent += chunk.len();
        view.update(&mut cx, |v, cx| v.push_chunk(&chunk, cx));
        tick(&cx).await;
    }

    press_tab(window, &mut cx).await;
    let name_focus = focused(window, &mut cx);
    check(name_focus.is_some(), "Tab focuses the first field while the reply streams");

    // Type one character per chunk, the rest of the reply streaming around the input.
    let typed = "Ada Lovelace";
    let mut keys = typed.chars();
    for chunk in rest {
        view.update(&mut cx, |v, cx| v.push_chunk(&chunk, cx));
        if let Some(ch) = keys.next() {
            type_text(window, &ch.to_string(), &mut cx).await;
        } else {
            tick(&cx).await;
        }
    }
    type_text(window, &keys.collect::<String>(), &mut cx).await;
    check(focused(window, &mut cx) == name_focus, "the field kept focus while the reply streamed around it");
    check(field(&view, "name", &mut cx) == Value::Str(typed.into()), "every keystroke reached the form's state");

    view.update(&mut cx, |v, cx| v.finish(cx));
    tick(&cx).await;
    check(focused(window, &mut cx) == name_focus, "finishing the reply keeps the field focused");
    check(field(&view, "name", &mut cx) == Value::Str(typed.into()), "the name survives the final parse");

    // The email field: an invalid address, then leave it.
    press_tab(window, &mut cx).await;
    type_text(window, "ada@", &mut cx).await;
    check(field(&view, "email", &mut cx) == Value::Str("ada@".into()), "the email field writes to the form's state");
    press_tab(window, &mut cx).await;

    // Submitting: a second reply with one required email field. Enter on Submit with a bad
    // address must send nothing; with a good one it must reach the assistant.
    view.update(&mut cx, |v, cx| {
        v.reset(cx);
        v.push_chunk(SUBMIT_FORM, cx);
        v.finish(cx);
    });
    let field = |view: &Entity<OpenUiView>, cx: &mut AsyncApp| {
        view.read_with(cx, |v, _| v.runtime().field(Some("signup"), "email"))
    };
    press_tab(window, &mut cx).await;
    type_text(window, "ada@", &mut cx).await;
    press_tab(window, &mut cx).await;
    press(window, "enter", &mut cx).await;
    check(events.borrow().is_empty(), "with an invalid email, Submit sends nothing to the assistant");
    press(window, "shift-tab", &mut cx).await;
    press(window, "end", &mut cx).await;
    type_text(window, "lovelace.dev", &mut cx).await;
    check(
        field(&view, &mut cx) == Value::Str("ada@lovelace.dev".into()),
        "the email field took the rest of the address",
    );
    press_tab(window, &mut cx).await;
    press(window, "enter", &mut cx).await;
    check(events.borrow().as_slice() == ["Sign up"], "with the email valid, the same Enter reaches the assistant");

    cx.update_window(window.into(), |_, window, _| window.remove_window()).unwrap();
    cx.update(|cx| cx.quit());
}

#[test]
#[ignore = "opens a real window"]
fn drive_a_form_in_a_real_window() {
    gpui_platform::application().with_assets(openui_gpui::Assets).run(|cx: &mut App| {
        gpui_component::init(cx);
        let events = Rc::new(RefCell::new(Vec::new()));
        let view = cx.new(OpenUiView::new);
        let log = events.clone();
        cx.subscribe(&view, move |_, event: &ActionEvent, _| log.borrow_mut().push(event.message.clone())).detach();
        let bounds = gpui::Bounds::centered(None, size(px(900.), px(900.)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        let page_view = view.clone();
        let window = cx.open_window(options, move |window, cx| {
            let page = cx.new(|_| Page { view: page_view });
            cx.new(|cx| Root::new(page, window, cx))
        });
        cx.activate(true);
        cx.spawn(async move |cx| {
            let window = window.await.expect("a window opens");
            script(window, view, events, cx.clone()).await
        })
        .detach();
    });
}
