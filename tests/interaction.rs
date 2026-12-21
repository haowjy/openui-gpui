//! Pointer and keyboard paths through a drawn page, aimed at the bounds the page was laid out
//! with (gpui-component's test-support registry), never at guessed coordinates.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext as _, Context, ElementId, Entity, IntoElement, Modifiers, ParentElement as _, Pixels, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, div,
};
use gpui_base::test_support::{ElementSnapshot, find_all};
use gpui_component::Root;
use openui_gpui::{ActionEvent, OpenUiView, Reply, Value};

struct Page {
    view: Entity<OpenUiView>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p_6().child(self.view.clone())
    }
}

/// A window showing `source` as a finished reply, and the events its actions raise.
fn open<'a>(
    source: &str,
    cx: &'a mut TestAppContext,
) -> (&'a mut VisualTestContext, Entity<OpenUiView>, Rc<RefCell<Vec<ActionEvent>>>) {
    cx.update(gpui_component::init);
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut view = None;
    let window = cx.add_window(|window, cx| {
        let v = cx.new(OpenUiView::new);
        let log = events.clone();
        cx.subscribe(&v, move |_, _, event: &ActionEvent, _| log.borrow_mut().push(event.clone())).detach();
        view = Some(v.clone());
        let page = cx.new(|_| Page { view: v });
        Root::new(page, window, cx)
    });
    let view = view.unwrap();
    cx.update(|cx| view.update(cx, |v, cx| v.set_source(source, Reply::Ended, cx)));
    let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
    draw(cx);
    (cx, view, events)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

/// Every element registered as `id` in the last frame, top to bottom, then left to right.
fn all(cx: &mut VisualTestContext, id: &str) -> Vec<ElementSnapshot> {
    let id = ElementId::from(id.to_string());
    cx.update(|window, _| find_all(window, &[], &id))
}

fn click(cx: &mut VisualTestContext, at: gpui::Point<Pixels>) {
    cx.simulate_click(at, Modifiers::none());
    draw(cx);
}

fn keys(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    draw(cx);
}

/// The role of each row, as the table's Save Changes sends them.
fn saved_roles(event: &ActionEvent) -> Vec<String> {
    let Value::Map(form) = &event.form_state else { panic!("no form state: {event:?}") };
    let Some(Value::Map(field)) = form.get("roster").and_then(|f| match f {
        Value::Map(f) => f.get("roster"),
        _ => None,
    }) else {
        panic!("no roster field: {form:?}")
    };
    let Some(Value::List(rows)) = field.get("value") else { panic!("no rows: {field:?}") };
    rows.iter()
        .map(|row| match row {
            Value::Map(row) => match row.get("values") {
                Some(Value::List(values)) => values.get(1).and_then(Value::as_str).unwrap_or_default().to_string(),
                _ => String::new(),
            },
            _ => String::new(),
        })
        .collect()
}

/// A select cell opens from anywhere in the cell, not only over its label, and from the grid's
/// keyboard; picking or Escape hands the keys back to the grid with that cell selected.
#[gpui::test]
fn editable_table_select_cell_opens_by_click_and_keyboard(cx: &mut TestAppContext) {
    let source =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/example-editable-table.oui")).unwrap();
    let (cx, _view, events) = open(&source, cx);
    let save = |cx: &mut VisualTestContext| all(cx, "0:editTable/save").first().map(|s| s.bounds());
    let roles = all(cx, "input");
    assert_eq!(roles.len(), 2, "one select per row");

    // The middle of the cell, well right of "Engineering": picks Design with the menu's keys.
    click(cx, roles[0].bounds().center());
    keys(cx, "down enter");
    assert!(save(cx).is_some(), "the click opened the menu and the pick changed the cell");

    // The grid has the keys back on that cell: Enter reopens it, and Engineering is picked again.
    keys(cx, "enter up enter");
    assert!(save(cx).is_none(), "Enter reopened the menu on the same cell");

    // Space opens, Escape closes; the grid moves to the next row, whose menu Enter opens.
    keys(cx, "space escape down enter up enter");
    let at = save(cx).expect("the second row's role changed");
    click(cx, at.center());
    let events = events.borrow();
    assert_eq!(events.len(), 1);
    assert_eq!(saved_roles(&events[0]), ["eng", "eng"]);
}

/// A click anywhere inside a password field focuses it (the eye beside it only shows the text);
/// a Submit with required fields empty sends nothing, and the one that sends leaves out what was
/// typed into password fields.
#[gpui::test]
fn password_field_takes_clicks_and_never_reaches_the_assistant(cx: &mut TestAppContext) {
    const SIGN_IN: &str = r#"root = Stack([form])
form = Form("login", btns, [userField, pwField])
userField = FormControl("Username", Input("user", "Your username", "text", { required: true }))
pwField = FormControl("Password", Input("pw", "••••••••", "password", { required: true }))
btns = Buttons([Button("Submit", @ToAssistant("Sign in"), "primary")])
"#;
    let (cx, view, events) = open(SIGN_IN, cx);
    let field =
        |cx: &mut VisualTestContext, name: &str| cx.update(|_, cx| view.read(cx).runtime().field(Some("login"), name));
    let submit = all(cx, "0:btns.buttons.0")[0].bounds();
    click(cx, submit.center());
    assert!(events.borrow().is_empty(), "empty required fields send nothing");

    // Input `i`'s frame (the identified element around its text), as last laid out: an error
    // note that comes or goes moves the fields below it.
    let frame = |cx: &mut VisualTestContext, i: usize| {
        let path = all(cx, "input-state")[i].path().to_vec();
        let frame = path[path.len() - 3].clone();
        cx.update(|window, _| gpui_base::test_support::find(window, &[], &frame)).expect("input frame").bounds()
    };
    let user = frame(cx, 0);
    click(cx, user.center());
    cx.simulate_input("ada");
    draw(cx);
    let eye = all(cx, "toggle-mask")[0].bounds();
    click(cx, eye.center());
    cx.simulate_input("x");
    assert_eq!(field(cx, "pw"), Value::Null, "the eye takes no typing");
    // The middle of the field, then (from the other field) its padding before the text.
    let pw = frame(cx, 1);
    click(cx, pw.center());
    cx.simulate_input("q7");
    assert_eq!(field(cx, "pw"), Value::Str("q7".into()), "a click in the middle focuses the field");
    let user = frame(cx, 0);
    click(cx, user.center());
    click(cx, gpui::point(pw.left() + gpui::px(3.), pw.center().y));
    cx.simulate_input("z9");
    let typed = field(cx, "pw");
    assert!(typed.as_str().is_some_and(|t| t.contains("z9")), "a click at the edge focuses it: {typed:?}");
    draw(cx);

    let submit = all(cx, "0:btns.buttons.0")[0].bounds();
    click(cx, submit.center());
    let events = events.borrow();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "continue_conversation");
    let sent = format!("{:?}", events[0].form_state);
    assert!(sent.contains("ada") && !sent.contains("q7") && !sent.contains("z9"), "{sent}");
}
