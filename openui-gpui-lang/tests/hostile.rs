//! Programs from models can be hostile. Each shape here, at the 256 KB program cap,
//! must finish quickly on a 2 MB test thread, without a panic, and report what was cut.

use std::time::{Duration, Instant};

use openui_gpui_lang::check::{Profile, check};
use openui_gpui_lang::library::Library;
use openui_gpui_lang::message;
use openui_gpui_lang::stream::Stream;

const CAP: usize = 256 * 1024;

fn library() -> Library {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/openui-1.0/library.json");
    Library::from_text(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// 5 s in an optimised build, the one that matters (CI runs these with `--release` too); a debug
/// build on a small CI machine is several times slower, and a runaway case would take minutes.
fn budget() -> Duration {
    if cfg!(debug_assertions) { Duration::from_secs(30) } else { Duration::from_secs(5) }
}

fn codes(text: &str) -> Vec<&'static str> {
    assert!(text.len() <= CAP + 64, "{} bytes", text.len());
    let start = Instant::now();
    let (_, problems) = check(text, &library(), &Profile::conformance());
    assert!(start.elapsed() < budget(), "took {:?}", start.elapsed());
    problems.iter().map(|p| p.code).collect()
}

fn fill(head: &str, unit: &str, tail_unit: &str) -> String {
    let n = (CAP - head.len()) / (unit.len() + tail_unit.len());
    format!("{head}{}x{}", unit.repeat(n), tail_unit.repeat(n))
}

#[test]
fn deep_brackets() {
    let text = fill("root = Stack(", "[", "]") + ")";
    assert!(codes(&text).contains(&"too-deep"));
}

#[test]
fn long_operator_chains() {
    let n = CAP / 4;
    assert!(codes(&format!("root = Stack([Text(\"\" + 1{})])", "+1".repeat(n))).contains(&"too-deep"));
    assert!(codes(&format!("root = Stack([Text({}x)])", "!".repeat(CAP - 40))).contains(&"too-deep"));
    assert!(codes(&format!("root = Stack([Text(x{})])\nx = {{}}", ".b".repeat(n))).contains(&"too-deep"));
}

#[test]
fn long_reference_chains() {
    let mut text = String::from("root = Stack([s0])\n");
    let mut i = 0;
    while text.len() < CAP - 40 {
        text.push_str(&format!("s{i} = Stack([s{}])\n", i + 1));
        i += 1;
    }
    text.push_str(&format!("s{i} = Text(\"end\")"));
    assert!(codes(&text).contains(&"too-deep"));
}

#[test]
fn doubling_references() {
    let mut text = String::from("root = Stack([s0])\n");
    for i in 0..60 {
        text.push_str(&format!("s{i} = Stack([s{0}, s{0}])\n", i + 1));
    }
    text.push_str("s60 = Text(\"leaf\")");
    assert!(codes(&text).contains(&"too-large"));
}

#[test]
fn fan_out() {
    let items = (0..1000).map(|i| i.to_string()).collect::<Vec<_>>().join(", ");
    let text = format!(
        "root = Stack(@Each(xs, \"a\", Stack(@Each(xs, \"b\", Stack(@Each(xs, \"c\", Text(\"x\")))))))\nxs = [{items}]"
    );
    assert!(codes(&text).contains(&"too-large"));
}

#[test]
fn streaming_a_deep_program() {
    let text = fill("root = Stack(", "[", "]") + ")";
    let lib = library();
    let mut s = Stream::new();
    for chunk in text.as_bytes().chunks(8192) {
        s.push(std::str::from_utf8(chunk).unwrap(), false, &lib);
    }
    s.push("", true, &lib);
}

#[test]
fn a_marker_cut_after_a_wide_character() {
    let m = message::read("root = Stack([])\né]]>openui:con", true);
    assert_eq!(m.content, "root = Stack([])\né");
}
