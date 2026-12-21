//! OpenUI Lang 1.1 ([github.com/thesysdev/openui](https://github.com/thesysdev/openui)) in Rust:
//! read, checked and run without a UI, so any renderer can draw it and any host can check what a
//! model wrote.
//!
//! The parser, evaluator, runtime, edit merge and message format are a port of OpenUI's
//! `@openuidev/lang-core` (MIT, Copyright Thesys Inc.; `LICENSE-openui`), checked against its
//! conformance fixtures (`tests/fixtures/openui-1.0`).
//!
//! - [`parse::parse`] reads a whole program; [`stream::Stream`] one arriving in chunks (a valid
//!   program after every chunk, equal to a whole parse at the end).
//! - [`eval::Eval`] works a parsed tree out into plain props, bindings and action plans.
//! - [`runtime::Runtime`] runs a page: state, queries, actions, as effects for the host to carry out.
//! - [`merge::merge`] applies an edit (changed statements only) to a program.
//! - [`check::check`] lists every problem in a program, with what a host does not allow.
//! - [`message`] reads and writes a stored response's marker lines.
//! - [`rules`] checks form inputs.

pub mod builtins;
pub mod check;
pub mod eval;
pub mod js;
pub mod lex;
pub mod library;
pub mod materialize;
pub mod merge;
pub mod message;
pub mod ordered;
pub mod parse;
pub mod problem;
pub mod prompt;
pub mod rules;
pub mod runtime;
pub mod schema;
pub mod serialize;
pub mod source;
pub mod stream;
pub mod syntax;
pub mod value;

pub use eval::{Eval, Host};
pub use library::{CallBuilder, ComponentBuilder, ComponentGroup, Library, LibraryBuilder};
pub use merge::{merge, merge_with_root};
pub use parse::{Parsed, parse};
pub use problem::Problem;
pub use prompt::{PromptOptions, ToolSpec, generate_system_prompt};
pub use stream::Stream;
pub use value::{Binding, Element, Map, Node, Plan, Step, Value};
