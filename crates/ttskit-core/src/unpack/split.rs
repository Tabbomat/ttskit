//! Splitting luabundle-style bundles into the root script and module files
//! (`save unpack --split-modules`), the reverse of bundling a `modules/`
//! directory on pack.
//!
//! All text handled here uses LF; the caller converts the result.

use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::pack::bundle::segments;

/// A bundle split into files.
#[derive(Debug)]
pub(crate) struct Split {
    /// The body of `__root`.
    pub root: String,
    /// Path relative to `modules/` without extension (`/`-separated) and
    /// text: the registered modules in bundle order, then the extra entries
    /// of `LuaProject.Files`.
    pub modules: Vec<(String, String)>,
}

/// A `__bundle_register("NAME", function(...)` block.
struct Block {
    name: String,
    body: String,
}

const RETURN_ROOT: &str = "return __bundle_require(\"__root\")";

/// The module name of a line `__bundle_register("NAME", function(ARGS)`,
/// or `None` if the line is not one. NAME may hold `\\` and `\"` escapes.
fn register_line(line: &str) -> Option<String> {
    let rest = line.strip_prefix("__bundle_register(\"")?;
    let mut name = String::new();
    let mut chars = rest.char_indices();
    let after = loop {
        let (i, c) = chars.next()?;
        match c {
            '\\' => {
                let (_, e) = chars.next()?;
                if e != '\\' && e != '"' {
                    return None;
                }
                name.push(e);
            }
            '"' => break &rest[i + 1..],
            _ => name.push(c),
        }
    };
    let args = after
        .trim_start()
        .strip_prefix(',')?
        .trim_start()
        .strip_prefix("function")?
        .trim_start()
        .strip_prefix('(')?;
    let close = args.find(')')?;
    let plain = args[..close]
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ',' | '.') || c.is_whitespace());
    (plain && args[close + 1..].trim().is_empty()).then_some(name)
}

/// The register blocks of `text` (LF). The prelude (everything before the
/// first line starting with `__bundle_register(`) is dropped.
fn parse(text: &str) -> Result<Vec<Block>, String> {
    // (start offset, line without the newline)
    let mut lines: Vec<(usize, &str)> = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        lines.push((at, line));
        at += line.len() + 1;
    }
    let offset = |i: usize| lines.get(i).map_or(text.len(), |l| l.0.min(text.len()));
    let mut i = lines
        .iter()
        .position(|(_, l)| l.starts_with("__bundle_register("))
        .ok_or("no line starts with `__bundle_register(`")?;
    let mut blocks = Vec::new();
    loop {
        let name = register_line(lines[i].1).ok_or_else(|| {
            format!(
                "line {} is not a `__bundle_register(\"NAME\", function(...)` line",
                i + 1
            )
        })?;
        let mut end = None;
        for j in i + 1..lines.len() {
            if lines[j].1.trim_end() != "end)" {
                continue;
            }
            let Some(&(_, next)) = lines.get(j + 1) else {
                continue;
            };
            if register_line(next).is_some() {
                end = Some((j, false));
                break;
            }
            if next.trim() == RETURN_ROOT && lines[j + 2..].iter().all(|(_, l)| l.trim().is_empty())
            {
                end = Some((j, true));
                break;
            }
        }
        let (j, last) =
            end.ok_or_else(|| format!("module \"{name}\" has no closing `end)` line"))?;
        let body = &text[offset(i + 1).min(offset(j))..offset(j)];
        let body = body.strip_suffix('\n').unwrap_or(body);
        blocks.push(Block {
            name,
            body: body.to_owned(),
        });
        if last {
            return Ok(blocks);
        }
        i = j + 1;
    }
}

/// `OTHER` when `body` is exactly `return require("OTHER")` (whitespace,
/// quotes and parentheses tolerated).
fn alias_target(body: &str) -> Option<&str> {
    let rest = body.trim().strip_prefix("return")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start().strip_prefix("require")?.trim_start();
    let (rest, paren) = match rest.strip_prefix('(') {
        Some(r) => (r.trim_start(), true),
        None => (rest, false),
    };
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let inner = &rest[1..];
    let close = inner.find(quote)?;
    let name = &inner[..close];
    if name.contains('\\') {
        return None;
    }
    let mut tail = inner[close + 1..].trim();
    if paren {
        tail = tail.strip_prefix(')')?.trim();
    }
    tail.is_empty().then_some(name)
}

/// Paths that name the same file on a case-insensitive file system.
fn same_path(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Splits the bundle `text` (LF). `files` is `LuaProject.Files` of a
/// Default-format script. The error says why the bundle cannot be split.
pub(crate) fn split(text: &str, files: Option<&Map<String, Value>>) -> Result<Split, String> {
    let blocks = parse(text)?;
    let names: HashSet<&str> = blocks.iter().map(|b| b.name.as_str()).collect();
    let mut root = None;
    let mut modules: Vec<(String, String)> = Vec::new();
    // path -> module name
    let mut paths: Vec<(String, String)> = Vec::new();
    for block in &blocks {
        if block.name == "__root" {
            if root.is_some() {
                return Err("`__root` is registered twice".to_owned());
            }
            root = Some(block.body.clone());
            continue;
        }
        let path = segments(&block.name, true)
            .ok_or_else(|| format!("module name \"{}\" is not a valid module path", block.name))?
            .join("/");
        if let Some(other) = alias_target(&block.body)
            && other != block.name
            && names.contains(other)
            && segments(other, true).map(|p| p.join("/")).as_deref() == Some(path.as_str())
        {
            continue;
        }
        if let Some((_, first)) = paths.iter().find(|(p, _)| same_path(p, &path)) {
            return Err(format!(
                "modules \"{first}\" and \"{}\" both map to modules/{path}.lua",
                block.name
            ));
        }
        paths.push((path.clone(), block.name.clone()));
        modules.push((path, block.body.clone()));
    }
    let root = root.ok_or("the bundle has no `__root` module")?;
    for (key, value) in files.into_iter().flatten() {
        let Value::String(source) = value else {
            return Err(format!("LuaProject.Files entry \"{key}\" is not a string"));
        };
        let path = segments(key, false)
            .ok_or_else(|| format!("LuaProject.Files entry \"{key}\" is not a valid path"))?
            .join("/");
        if paths.iter().any(|(p, _)| same_path(p, &path)) {
            continue;
        }
        paths.push((path.clone(), key.clone()));
        modules.push((path, source.replace("\r\n", "\n")));
    }
    Ok(Split { root, modules })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_lines() {
        assert_eq!(
            register_line(
                "__bundle_register(\"a.b\", function(require, _LOADED, __bundle_register, __bundle_modules)"
            )
            .as_deref(),
            Some("a.b")
        );
        assert_eq!(
            register_line("__bundle_register(\"x\\\"y\\\\\",function(...) ").as_deref(),
            Some("x\"y\\")
        );
        assert_eq!(
            register_line("__bundle_register(\"x\\n\", function()"),
            None
        );
        assert_eq!(
            register_line("__bundle_register(\"x\", function() end)"),
            None
        );
        assert_eq!(register_line("__bundle_register(x, function()"), None);
    }

    #[test]
    fn aliases() {
        assert_eq!(alias_target("return require(\"a.b\")"), Some("a.b"));
        assert_eq!(alias_target("  return  require 'a.b'  \n"), Some("a.b"));
        assert_eq!(alias_target("return require(\"a\") .. x"), None);
        assert_eq!(alias_target("returnrequire(\"a\")"), None);
        assert_eq!(alias_target("local x = 1\nreturn require(\"a\")"), None);
    }

    #[test]
    fn paths_differing_only_in_case_collide() {
        let text = "__bundle_register(\"Lib.A\", function()\nreturn 1\nend)\n__bundle_register(\"lib.a\", function()\nreturn 2\nend)\n__bundle_register(\"__root\", function()\nend)\nreturn __bundle_require(\"__root\")\n";
        let e = split(text, None).unwrap_err();
        assert!(e.contains("both map to"), "{e}");
    }

    #[test]
    fn empty_and_trailing_newline_bodies() {
        let text = "prelude\n__bundle_register(\"a\", function()\n\nend)\n__bundle_register(\"b\", function()\nend)\n__bundle_register(\"__root\", function()\nx\n\nend)\nreturn __bundle_require(\"__root\")";
        let s = split(text, None).unwrap();
        assert_eq!(s.root, "x\n");
        assert_eq!(
            s.modules,
            [
                ("a".to_owned(), String::new()),
                ("b".to_owned(), String::new())
            ]
        );
    }
}
