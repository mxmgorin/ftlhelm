//! The crate's lower layers, checked on the sources: each reaches only the modules LOWER
//! allows it. Test code is exempt.

use std::fs;
use std::path::Path;

/// Each lower layer and the modules it may reach besides itself.
const LOWER: [(&str, &[&str]); 3] = [("sys", &[]), ("game", &["sys"]), ("config", &["sys", "game"])];
const TEST_ATTR: &str = "#[cfg(test)]";
const CRATE: &str = "crate::";
const SUPER: &str = "super::";

/// The crate's modules: the directories under src.
fn modules() -> Vec<String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let entries = fs::read_dir(src).expect("the source directory");
    let dirs = entries.map(|e| e.expect("a directory entry")).filter(|e| e.path().is_dir());
    dirs.map(|e| e.file_name().to_string_lossy().into_owned()).collect()
}

/// The modules `mod_rs` declares under cfg(test).
fn test_modules(mod_rs: &str) -> Vec<String> {
    fn declared(line: &str) -> Option<&str> {
        line.strip_prefix("pub ").unwrap_or(line).strip_prefix("mod ")?.strip_suffix(';')
    }
    let lines: Vec<&str> = mod_rs.lines().map(str::trim).collect();
    lines.windows(2).filter(|w| w[0] == TEST_ATTR).filter_map(|w| declared(w[1]).map(str::to_string)).collect()
}

/// Each source file under `dir`, at `depth` modules below the crate, with its path and depth;
/// modules declared under cfg(test) left out.
fn sources(dir: &Path, depth: usize, out: &mut Vec<(String, usize, String)>) {
    let skipped = fs::read_to_string(dir.join("mod.rs")).map(|m| test_modules(&m)).unwrap_or_default();
    for entry in fs::read_dir(dir).expect("a module directory") {
        let path = entry.expect("a directory entry").path();
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if skipped.contains(&stem) {
            continue;
        }
        if path.is_dir() {
            sources(&path, depth + 1, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let file_depth = if path.ends_with("mod.rs") { depth } else { depth + 1 };
            let text = fs::read_to_string(&path).expect("a readable source");
            out.push((path.display().to_string(), file_depth, text));
        }
    }
}

/// `text` without its cfg(test) items; an item spans to the line closing it at its indent.
fn without_tests(text: &str) -> String {
    let mut lines = text.lines();
    let mut kept = Vec::new();
    while let Some(line) = lines.next() {
        if line.trim() != TEST_ATTR {
            kept.push(line);
            continue;
        }
        let Some(item) = lines.by_ref().find(|l| !l.trim_start().starts_with("#[")) else {
            break;
        };
        if !item.trim_end().ends_with(';') {
            let close = format!("{}}}", &item[..item.len() - item.trim_start().len()]);
            assert!(lines.by_ref().any(|l| l == close), "a cfg(test) item closes at its indent: {item}");
        }
    }
    kept.join("\n")
}

/// The identifier `text` starts with.
fn ident(text: &str) -> &str {
    let end = text.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(text.len());
    &text[..end]
}

/// The modules each path from the crate root names first, in a file `depth` modules below it:
/// `crate::` paths, groups under them, and `super::` runs that climb to the root.
fn reached(text: &str, depth: usize) -> Vec<String> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices(CRATE).chain(text.match_indices(SUPER)) {
        let before = text[..at].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':') {
            continue;
        }
        let mut rest = &text[at..];
        if let Some(path) = rest.strip_prefix(CRATE) {
            rest = path;
        } else {
            let mut climbs = 0;
            while let Some(path) = rest.strip_prefix(SUPER) {
                rest = path;
                climbs += 1;
            }
            if climbs < depth {
                continue;
            }
        }
        let Some(group) = rest.strip_prefix('{') else {
            found.push(ident(rest).to_string());
            continue;
        };
        let mut nesting = 0;
        let end = group
            .find(|c| {
                nesting += match c {
                    '{' => 1,
                    '}' => -1,
                    _ => 0,
                };
                nesting < 0
            })
            .unwrap_or(group.len());
        let mut item_start = 0;
        nesting = 0;
        for (i, c) in group[..end].char_indices().chain([(end, ',')]) {
            match c {
                '{' => nesting += 1,
                '}' => nesting -= 1,
                ',' if nesting == 0 => {
                    found.push(ident(group[item_start..i].trim_start()).to_string());
                    item_start = i + 1;
                }
                _ => {}
            }
        }
    }
    found.retain(|m| !m.is_empty() && m != "self");
    found
}

#[test]
fn lower_layers_reach_no_module_above_them() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let modules = modules();
    for (layer, allowed) in LOWER {
        assert!(modules.iter().any(|m| m == layer), "layer {layer} is a module");
        let mut files = Vec::new();
        sources(&src.join(layer), 1, &mut files);
        for (file, depth, text) in files {
            for module in reached(&without_tests(&text), depth) {
                let above = modules.contains(&module) && module != layer && !allowed.contains(&module.as_str());
                assert!(!above, "{file} reaches {module}");
            }
        }
    }
}

#[test]
fn the_check_sees_groups_climbs_and_whole_modules_outside_test_code() {
    assert_eq!(reached("use crate::{sys::util::log, ui::{hud, zoom}};", 2), ["sys", "ui"]);
    assert_eq!(reached("use super::super::input::zones;", 2), ["input"]);
    assert_eq!(reached("use super::offsets::SIZE;", 2), Vec::<String>::new());
    assert_eq!(reached("use super::app::layer;", 1), ["app"]);
    assert_eq!(reached("use crate::ui;\nui::draw();", 2), ["ui"]);
    assert_eq!(reached("$crate::sys::util::log(x)", 2), ["sys"]);
    let text =
        "#[cfg(test)]\npub mod fake;\npub use crate::ui::hud;\n#[cfg(test)]\nmod tests {\n    use crate::app;\n}";
    assert_eq!(reached(&without_tests(text), 1), ["ui"]);
    assert_eq!(test_modules(text), ["fake"]);
}
