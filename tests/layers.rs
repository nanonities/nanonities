//! The layers of `src/`: a module uses its own layer and the ones further in.

use std::fs;
use std::path::{Path, PathBuf};

/// From the inside out. Each is `src/<layer>.rs` and the folder `src/<layer>/`;
/// `cli` is the command line, which may use them all.
const LAYERS: [&str; 6] = ["domain", "store", "harness", "app", "ui", "cli"];

fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(sources(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
    found.sort();
    found
}

/// What is wrong with the paths `text` names, for a file of `layer`. Its unit
/// tests, at the end of the file, may use any layer to set up what they need.
fn wrong_uses(layer: &str, text: &str) -> Vec<String> {
    let depth = |name: &str| LAYERS.iter().position(|l| *l == name);
    let mut wrong = Vec::new();
    let shipped = text.split("\n#[cfg(test)]\nmod ").next().unwrap();
    for (i, line) in shipped.lines().enumerate() {
        let code = line.trim_start();
        if code.starts_with("//") {
            continue;
        }
        // Forms that would hide which layer is meant.
        if code.contains("super::super") || code.contains("crate::{") || code.contains("use crate as ") {
            wrong.push(format!("{}: name the layer after `crate::`: {code}", i + 1));
        }
        for path in code.split("crate::").skip(1) {
            let name: String = path.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            if depth(&name) > depth(layer) {
                wrong.push(format!("{}: `{layer}` uses `{name}`: {code}", i + 1));
            }
        }
    }
    wrong
}

#[test]
fn no_layer_uses_one_further_out() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut wrong = Vec::new();
    for path in sources(&src) {
        let name = path.strip_prefix(&src).unwrap().with_extension("");
        let layer = name.iter().next().unwrap().to_str().unwrap();
        if layer == "lib" || layer == "main" {
            continue;
        }
        if !LAYERS.contains(&layer) {
            wrong.push(format!("{}: in no layer", path.display()));
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        wrong.extend(
            wrong_uses(layer, &text)
                .iter()
                .map(|w| format!("{}:{w}", path.display())),
        );
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn a_use_of_an_outer_layer_is_found() {
    assert_eq!(wrong_uses("domain", "use crate::store::Store;").len(), 1);
    assert_eq!(
        wrong_uses("app", "    crate::app::run::open(crate::ui::pane::run);").len(),
        1
    );
    assert_eq!(wrong_uses("store", "use crate::{app, domain};").len(), 1);
    assert!(
        wrong_uses(
            "domain",
            "fn a() {}\n\n#[cfg(test)]\nmod tests {\n    use crate::store;\n}"
        )
        .is_empty()
    );
    assert!(wrong_uses("app", "use crate::domain::clock;\n// crate::ui\nuse crate::app::run;").is_empty());
}
