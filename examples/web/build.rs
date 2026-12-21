use std::{env, fs, path::PathBuf};

fn main() {
    let fixtures = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../fixtures");
    println!("cargo:rerun-if-changed={}", fixtures.display());
    let mut paths: Vec<_> = fs::read_dir(fixtures)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "oui"))
        .collect();
    paths.sort();
    let mut output = String::from("&[\n");
    for path in paths {
        let name = path.file_stem().unwrap().to_str().unwrap();
        let tools = path.with_extension("tools.json");
        let answers = if tools.is_file() { format!("include_str!({tools:?})") } else { "\"{}\"".into() };
        output.push_str(&format!("({name:?}, include_str!({path:?}), {answers}),\n"));
    }
    output.push_str("]\n");
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("fixtures.rs"), output).unwrap();
}
