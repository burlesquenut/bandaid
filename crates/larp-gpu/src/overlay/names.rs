//! Names of the title's programs for the panels, by the 16 hex digits the
//! layer prints for a program: from a names file (`LARP_PANEL_SHADER_NAMES`,
//! else `shader-names.tsv` beside the executable; lines of tab-separated
//! id, stage, name and what it does, or of id and name), and from the
//! first line of the layer's replacement programs' sources (`// <id>
//! (<Name>): ...`, the `.hlsl` files of `LARP_PANEL_SHADER_SOURCES`, else
//! of `shaders\replace` of the build tree the executable is in). The file's
//! name is taken where both name a program. Read once, at the first look.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(PathBuf::from)
}

fn load() -> HashMap<String, String> {
    let mut names = HashMap::new();
    let sources = std::env::var_os("LARP_PANEL_SHADER_SOURCES")
        .map(PathBuf::from)
        .or_else(|| exe_dir().map(|d| d.join("..").join("..").join("shaders").join("replace")));
    if let Some(entries) = sources.and_then(|d| std::fs::read_dir(d).ok()) {
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("hlsl") {
                continue;
            }
            let Some(id) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.split('.').next()).map(str::to_owned)
            else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let first = text.lines().next().unwrap_or("");
            // "// <id> (<Name>): ..."
            if let Some(rest) = first.trim_start_matches('/').trim().strip_prefix(id.as_str())
                && let Some(open) = rest.trim_start().strip_prefix('(')
                && let Some(name) = open.split(')').next()
                && !name.is_empty()
            {
                names.insert(id, name.to_owned());
            }
        }
    }
    let file = std::env::var_os("LARP_PANEL_SHADER_NAMES")
        .map(PathBuf::from)
        .or_else(|| exe_dir().map(|d| d.join("shader-names.tsv")));
    if let Some(text) = file.and_then(|f| std::fs::read_to_string(f).ok()) {
        for line in text.lines() {
            let columns: Vec<&str> = line.split('\t').collect();
            let (id, name) = match columns.as_slice() {
                [id, name] => (*id, *name),
                [id, _stage, name, ..] => (*id, *name),
                _ => continue,
            };
            let id = id.trim().to_ascii_lowercase();
            if id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()) && !name.trim().is_empty() {
                names.insert(id, name.trim().to_owned());
            }
        }
    }
    tracing::info!(names = names.len(), "overlay panels: program names read");
    names
}

/// The name of the program `id` (16 hex digits), if one is known.
pub(super) fn name(id: &str) -> Option<&'static str> {
    static NAMES: OnceLock<HashMap<String, String>> = OnceLock::new();
    NAMES.get_or_init(load).get(id).map(String::as_str)
}

/// A program in a mark's name (`crate::cardzones::program`): "<stage>
/// <id>", or "<name> [<stage> <id>]" with the layer's names file. Its
/// stage's short form and its id (or the whole text if there is none).
pub(super) fn program(text: &str) -> (&'static str, String) {
    let text = text.trim();
    let inner = match (text.rfind('['), text.ends_with(']')) {
        (Some(open), true) => &text[open + 1..text.len() - 1],
        _ => text,
    };
    let (stage, id) = inner.split_once(' ').unwrap_or(("", inner));
    let short = match stage {
        "vertex" => "vs",
        "pixel" => "ps",
        "compute" => "cs",
        "mesh" => "ms",
        "amplification" => "as",
        "geometry" => "gs",
        "hull" => "hs",
        "domain" => "ds",
        _ => "",
    };
    (short, id.to_owned())
}

/// What a program is shown as: its name, else its id.
pub(super) fn shown(id: &str) -> String {
    name(id).map_or_else(|| id.to_owned(), str::to_owned)
}
