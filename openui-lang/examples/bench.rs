//! Streaming cost per reply: each fixture streamed in 8-character chunks, the page rebuilt and
//! its tree evaluated after every chunk, as a renderer does. Prints the median milliseconds per
//! stream, split into `Stream::push` (parse) and `set_program` + `tree()` (evaluate).
//!
//! `cargo run -p openui-lang --release --example bench [-- fixture …]`
//!
//! The fixtures and library are the renderer's (`fixtures/*.oui`, `assets/openui-library.json`
//! at the repository root); the library is read as given, without the renderer's overrides.

use std::sync::Arc;
use std::time::{Duration, Instant};

use openui_lang::runtime::{Reply, Runtime};
use openui_lang::{Library, Stream};

const LIBRARY: &str = include_str!("../../assets/openui-library.json");
const FIXTURES: &[&str] = &["agent-control", "example-form", "sales-review", "dashboard"];
const CHUNK: usize = 8;
const WARMUP: usize = 5;
const TIMED: usize = 7;

fn main() {
    let lib = Arc::new(Library::from_text(LIBRARY).expect("library JSON"));
    let names: Vec<String> = std::env::args().skip(1).collect();
    let names: Vec<&str> =
        if names.is_empty() { FIXTURES.to_vec() } else { names.iter().map(String::as_str).collect() };
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixtures");
    println!("{:<16} {:>9} {:>9} {:>9}", "fixture", "push ms", "tree ms", "total ms");
    for name in names {
        let source = std::fs::read_to_string(format!("{dir}/{name}.oui")).expect("fixture");
        let chunks = chunks(&source);
        for _ in 0..WARMUP {
            stream(&chunks, &lib);
        }
        let mut runs: Vec<(Duration, Duration)> = (0..TIMED).map(|_| stream(&chunks, &lib)).collect();
        runs.sort_by_key(|(p, t)| *p + *t);
        let (push, tree) = runs[TIMED / 2];
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        println!("{name:<16} {:>9.2} {:>9.2} {:>9.2}", ms(push), ms(tree), ms(push + tree));
    }
}

/// `source` cut every `CHUNK` characters.
fn chunks(source: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    for (n, (at, _)) in source.char_indices().enumerate() {
        if n > 0 && n % CHUNK == 0 {
            out.push(&source[start..at]);
            start = at;
        }
    }
    out.push(&source[start..]);
    out
}

/// One reply streamed: time in `push`, and in `set_program` + `tree()`.
fn stream(chunks: &[&str], lib: &Arc<Library>) -> (Duration, Duration) {
    let mut stream = Stream::new();
    let mut page = Runtime::new(lib.clone());
    let (mut push, mut tree) = (Duration::ZERO, Duration::ZERO);
    for (i, chunk) in chunks.iter().enumerate() {
        let last = i + 1 == chunks.len();
        let t = Instant::now();
        let parsed = stream.push(chunk, last, lib);
        push += t.elapsed();
        let t = Instant::now();
        page.set_program(parsed, if last { Reply::Ended } else { Reply::Streaming });
        if last {
            page.stream_ended();
        }
        std::hint::black_box(page.tree());
        tree += t.elapsed();
    }
    (push, tree)
}
