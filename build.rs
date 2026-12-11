use quick_xml::events::Event;
use quick_xml::reader::Reader;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=i18n");
    println!("cargo:rerun-if-changed=ui");
    generate_strings();
    slint_build::compile_with_config(
        "ui/main.slint",
        slint_build::CompilerConfiguration::new()
            .with_style("material".into())
            .with_edition((1, 19)),
    )
    .expect("Slint build failed");
}

/// Parses all Android `values*/strings.xml` files below `i18n/` and generates
/// a Rust source file with static lookup tables for every locale.
fn generate_strings() {
    let out_dir = std::env::var("OUT_DIR").unwrap();
    let mut locales: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut arrays: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut dirs: Vec<_> = std::fs::read_dir("i18n").unwrap().flatten().collect();
    dirs.sort_by_key(|d| d.file_name());
    for dir in dirs {
        let name = dir.file_name().to_string_lossy().to_string();
        let Some(locale) = locale_of(&name) else {
            continue;
        };
        let mut strings = BTreeMap::new();
        for file in ["strings.xml", "values.xml", "desktop.xml"] {
            let path = dir.path().join(file);
            if path.exists() {
                parse_file(
                    &path,
                    &mut strings,
                    if locale.is_empty() {
                        Some(&mut arrays)
                    } else {
                        None
                    },
                );
            }
        }
        locales.insert(locale, strings);
    }

    let mut out = String::new();
    out.push_str("pub static LOCALES: &[(&str, &[(&str, &str)])] = &[\n");
    for (locale, strings) in &locales {
        let _ = writeln!(out, "  ({locale:?}, &[");
        for (k, v) in strings {
            let _ = writeln!(out, "    ({k:?}, {v:?}),");
        }
        out.push_str("  ]),\n");
    }
    out.push_str("];\n");
    out.push_str("pub static ARRAYS: &[(&str, &[&str])] = &[\n");
    for (k, items) in &arrays {
        let _ = writeln!(out, "  ({k:?}, &{items:?}),");
    }
    out.push_str("];\n");
    std::fs::write(Path::new(&out_dir).join("strings.rs"), out).unwrap();
}

/// `values` -> "", `values-de` -> "de", `values-pt-rBR` -> "pt-BR"
fn locale_of(dir: &str) -> Option<String> {
    if dir == "values" {
        return Some(String::new());
    }
    let rest = dir.strip_prefix("values-")?;
    if rest == "night" {
        return None;
    }
    Some(rest.replace("-r", "-"))
}

fn parse_file(
    path: &Path,
    strings: &mut BTreeMap<String, String>,
    mut arrays: Option<&mut BTreeMap<String, Vec<String>>>,
) {
    let xml = std::fs::read_to_string(path).unwrap();
    let mut reader = Reader::from_str(&xml);
    let mut current: Option<(String, String, u32)> = None; // name, raw text, nesting depth
    let mut array: Option<(String, Vec<String>)> = None;
    let mut item: Option<String> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if let Some((_, text, depth)) = current.as_mut() {
                    text.push('<');
                    text.push_str(&String::from_utf8_lossy(&e));
                    text.push('>');
                    *depth += 1;
                    continue;
                }
                let name = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.as_ref() == b"name")
                    .map(|a| String::from_utf8_lossy(&a.value).to_string());
                match tag.as_str() {
                    "string" => current = name.map(|n| (n, String::new(), 0)),
                    "string-array" => array = name.map(|n| (n, Vec::new())),
                    "item" if array.is_some() => item = Some(String::new()),
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                if let Some((_, text, _)) = current.as_mut() {
                    text.push('<');
                    text.push_str(&String::from_utf8_lossy(&e));
                    text.push_str("/>");
                }
            }
            Ok(Event::End(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if let Some((name, text, depth)) = current.as_mut() {
                    if *depth > 0 {
                        text.push_str("</");
                        text.push_str(&tag);
                        text.push('>');
                        *depth -= 1;
                        continue;
                    }
                    strings.insert(name.clone(), android_unescape(text));
                    current = None;
                    continue;
                }
                match tag.as_str() {
                    "item" => {
                        if let (Some(i), Some((_, items))) = (item.take(), array.as_mut()) {
                            items.push(android_unescape(&i));
                        }
                    }
                    "string-array" => {
                        if let (Some((n, items)), Some(arrays)) = (array.take(), arrays.as_mut()) {
                            arrays.insert(n, items);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                let raw = String::from_utf8_lossy(&t).to_string();
                let s = quick_xml::escape::unescape(&raw)
                    .map(|c| c.to_string())
                    .unwrap_or(raw);
                if let Some((_, text, _)) = current.as_mut() {
                    text.push_str(&s);
                } else if let Some(i) = item.as_mut() {
                    i.push_str(&s);
                }
            }
            Ok(Event::GeneralRef(r)) => {
                let name = String::from_utf8_lossy(&r).to_string();
                let s = match name.as_str() {
                    "amp" => "&".to_string(),
                    "lt" => "<".to_string(),
                    "gt" => ">".to_string(),
                    "quot" => "\"".to_string(),
                    "apos" => "'".to_string(),
                    n if n.starts_with("#x") => u32::from_str_radix(&n[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(String::from)
                        .unwrap_or_default(),
                    n if n.starts_with('#') => n[1..]
                        .parse()
                        .ok()
                        .and_then(char::from_u32)
                        .map(String::from)
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                if let Some((_, text, _)) = current.as_mut() {
                    text.push_str(&s);
                } else if let Some(i) = item.as_mut() {
                    i.push_str(&s);
                }
            }
            Ok(Event::CData(t)) => {
                if let Some((_, text, _)) = current.as_mut() {
                    text.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => panic!("Error parsing {}: {e}", path.display()),
            _ => {}
        }
    }
}

/// Applies Android resource string rules: whitespace collapsing outside of
/// double quotes, removal of unescaped double quotes and backslash escapes.
fn android_unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.trim().chars().peekable();
    let mut quoted = false;
    let mut last_space = false;
    let mut in_tag = false;
    while let Some(c) = chars.next() {
        // Keep HTML tags (e.g. <a href="...">) verbatim, including their quotes
        if in_tag {
            out.push(c);
            if c == '>' {
                in_tag = false;
            }
            continue;
        }
        if c == '<'
            && chars
                .peek()
                .is_some_and(|n| n.is_ascii_alphabetic() || *n == '/')
        {
            in_tag = true;
            out.push(c);
            last_space = false;
            continue;
        }
        match c {
            '\\' => {
                last_space = false;
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('u') => {
                        let hex: String = (0..4).filter_map(|_| chars.next()).collect();
                        if let Some(ch) =
                            u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                        {
                            out.push(ch);
                        }
                    }
                    Some(other) => out.push(other),
                    None => {}
                }
            }
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !last_space {
                    out.push(' ');
                    last_space = true;
                }
            }
            c => {
                out.push(c);
                last_space = false;
            }
        }
    }
    out.trim().to_string()
}
