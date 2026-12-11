//! Converts notification text into the Markdown subset understood by Slint's `StyledText`
//! (paragraphs, emphasis, strong, strikethrough, inline code, links, lists).
//!
//! - Plain text messages are escaped and URLs are auto-linked (like Android's Linkify).
//! - Markdown messages (`text/markdown`) are parsed with full CommonMark + GFM and unsupported
//!   constructs (headings, quotes, code blocks, tables, images, HTML) are mapped onto the subset.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::sync::LazyLock;

static URL_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b(?:https?://|www\.)[^\s<>"'`]+[^\s<>"'`.,;:!?)\]}]"#).unwrap()
});

/// Escapes text so that it renders literally.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for line in s.split('\n') {
        if !out.is_empty() || s.starts_with('\n') {
            out.push('\n');
        }
        // Leading spaces would turn into code blocks; use non-breaking spaces instead
        let trimmed = line.trim_start_matches(' ');
        for _ in 0..(line.len() - trimmed.len()) {
            out.push('\u{00A0}');
        }
        for c in trimmed.chars() {
            if c.is_ascii_punctuation() {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}

fn escape_url(url: &str) -> String {
    url.replace('\\', "%5C")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace(' ', "%20")
        .replace('<', "%3C")
        .replace('>', "%3E")
}

/// Plain text with clickable URLs.
pub fn linkify(text: &str) -> String {
    let mut out = String::new();
    let mut last = 0;
    for m in URL_RE.find_iter(text) {
        out.push_str(&escape(&text[last..m.start()]));
        let url = m.as_str();
        let target = if url.to_lowercase().starts_with("www.") {
            format!("https://{url}")
        } else {
            url.to_string()
        };
        out.push_str(&format!("[{}]({})", escape(url), escape_url(&target)));
        last = m.end();
    }
    out.push_str(&escape(&text[last..]));
    // Paragraph separation: StyledText treats single and double newlines alike
    out.replace('\n', "  \n")
}

/// Converts full CommonMark/GFM into the StyledText subset.
pub fn convert(markdown: &str) -> String {
    let parser = Parser::new_ext(
        markdown,
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS,
    );
    let mut out = String::new();
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut in_code_block = false;
    let mut in_image = false;
    let mut link_stack: Vec<String> = Vec::new();
    let mut quote_depth = 0usize;
    let mut table_cell = 0usize;
    let mut at_line_start = true;

    let newline = |out: &mut String| {
        while out.ends_with(' ') {
            out.pop();
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
    };
    let blank_line = |out: &mut String| {
        while out.ends_with(' ') {
            out.pop();
        }
        if out.is_empty() {
            return;
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
    };

    for event in parser {
        // Prefix for quoted lines
        let line_prefix = |out: &mut String, at_line_start: &mut bool| {
            if *at_line_start && quote_depth > 0 {
                out.push_str(&"┃\u{00A0}".repeat(quote_depth));
            }
            *at_line_start = false;
        };
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    if list_stack.is_empty() {
                        blank_line(&mut out);
                    }
                    at_line_start = true;
                }
                Tag::Heading { level, .. } => {
                    blank_line(&mut out);
                    at_line_start = true;
                    line_prefix(&mut out, &mut at_line_start);
                    out.push_str("**");
                    if level == HeadingLevel::H1 {
                        // Visual emphasis for top level headings (no font sizes in StyledText)
                    }
                }
                Tag::BlockQuote(_) => {
                    blank_line(&mut out);
                    quote_depth += 1;
                    at_line_start = true;
                }
                Tag::CodeBlock(kind) => {
                    blank_line(&mut out);
                    in_code_block = true;
                    let _ = matches!(kind, CodeBlockKind::Fenced(_));
                    at_line_start = true;
                }
                Tag::List(start) => {
                    if list_stack.is_empty() {
                        blank_line(&mut out);
                    } else {
                        newline(&mut out);
                    }
                    list_stack.push(start);
                }
                Tag::Item => {
                    newline(&mut out);
                    let indent = "   ".repeat(list_stack.len().saturating_sub(1));
                    out.push_str(&indent);
                    match list_stack.last_mut() {
                        Some(Some(n)) => {
                            out.push_str(&format!("{n}. "));
                            *n += 1;
                        }
                        _ => out.push_str("- "),
                    }
                    at_line_start = false;
                }
                Tag::Emphasis => out.push('*'),
                Tag::Strong => out.push_str("**"),
                Tag::Strikethrough => out.push_str("~~"),
                Tag::Link { dest_url, .. } => {
                    line_prefix(&mut out, &mut at_line_start);
                    out.push('[');
                    link_stack.push(dest_url.to_string());
                }
                Tag::Image { dest_url, .. } => {
                    line_prefix(&mut out, &mut at_line_start);
                    in_image = true;
                    out.push_str("🖼\u{00A0}[");
                    link_stack.push(dest_url.to_string());
                }
                Tag::Table(_) => blank_line(&mut out),
                Tag::TableHead | Tag::TableRow => {
                    newline(&mut out);
                    table_cell = 0;
                }
                Tag::TableCell => {
                    if table_cell > 0 {
                        out.push_str(" \\| ");
                    }
                    table_cell += 1;
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    if list_stack.is_empty() {
                        newline(&mut out);
                    }
                    at_line_start = true;
                }
                TagEnd::Heading(_) => {
                    while out.ends_with(' ') {
                        out.pop();
                    }
                    if out.ends_with("**") {
                        out.truncate(out.len() - 2);
                    } else {
                        out.push_str("**");
                    }
                    newline(&mut out);
                    at_line_start = true;
                }
                TagEnd::BlockQuote(_) => {
                    quote_depth = quote_depth.saturating_sub(1);
                    newline(&mut out);
                    at_line_start = true;
                }
                TagEnd::CodeBlock => {
                    in_code_block = false;
                    newline(&mut out);
                    at_line_start = true;
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                    newline(&mut out);
                }
                TagEnd::Item => newline(&mut out),
                TagEnd::Emphasis => out.push('*'),
                TagEnd::Strong => out.push_str("**"),
                TagEnd::Strikethrough => out.push_str("~~"),
                TagEnd::Link | TagEnd::Image => {
                    let url = link_stack.pop().unwrap_or_default();
                    if out.ends_with('[') {
                        out.push_str(&escape(&url));
                    }
                    out.push_str(&format!("]({})", escape_url(&url)));
                    in_image = false;
                }
                TagEnd::TableHead | TagEnd::TableRow => newline(&mut out),
                TagEnd::Table => newline(&mut out),
                _ => {}
            },
            Event::Text(text) => {
                if in_code_block {
                    for (i, line) in text.split('\n').enumerate() {
                        if i > 0 {
                            newline(&mut out);
                            at_line_start = true;
                        }
                        if line.is_empty() {
                            continue;
                        }
                        line_prefix(&mut out, &mut at_line_start);
                        out.push_str(&inline_code(line));
                    }
                } else {
                    line_prefix(&mut out, &mut at_line_start);
                    if link_stack.is_empty() && !in_image {
                        out.push_str(&linkify_inline(&text));
                    } else {
                        out.push_str(&escape(&text));
                    }
                }
            }
            Event::Code(code) => {
                line_prefix(&mut out, &mut at_line_start);
                out.push_str(&inline_code(&code));
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                line_prefix(&mut out, &mut at_line_start);
                let t = html.trim_end_matches('\n');
                if t.eq_ignore_ascii_case("<br>")
                    || t.eq_ignore_ascii_case("<br/>")
                    || t.eq_ignore_ascii_case("<br />")
                {
                    newline(&mut out);
                    at_line_start = true;
                } else {
                    out.push_str(&escape(t));
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                newline(&mut out);
                at_line_start = true;
            }
            Event::Rule => {
                blank_line(&mut out);
                out.push_str("────────────\n");
                at_line_start = true;
            }
            Event::TaskListMarker(done) => out.push_str(if done { "☑ " } else { "☐ " }),
            Event::FootnoteReference(r) => out.push_str(&format!("\\[{}\\]", escape(&r))),
            _ => {}
        }
    }
    let out = out.trim_end().to_string();
    // A newline right after a block element must be a paragraph break for StyledText
    out.replace("\n\n", "\n")
}

fn linkify_inline(text: &str) -> String {
    let mut out = String::new();
    let mut last = 0;
    for m in URL_RE.find_iter(text) {
        out.push_str(&escape(&text[last..m.start()]));
        let url = m.as_str();
        let target = if url.to_lowercase().starts_with("www.") {
            format!("https://{url}")
        } else {
            url.to_string()
        };
        out.push_str(&format!("[{}]({})", escape(url), escape_url(&target)));
        last = m.end();
    }
    out.push_str(&escape(&text[last..]));
    out
}

fn inline_code(s: &str) -> String {
    let s = s.replace(' ', "\u{00A0}");
    let ticks = if s.contains('`') { "`` " } else { "`" };
    let close = if s.contains('`') { " ``" } else { "`" };
    format!("{ticks}{s}{close}")
}

/// Plain-text rendering of Markdown, for desktop notification popups.
pub fn to_plain_text(markdown: &str) -> String {
    let parser = Parser::new_ext(
        markdown,
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES,
    );
    let mut out = String::new();
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    for event in parser {
        match event {
            Event::Text(t) | Event::Code(t) => out.push_str(&t),
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            Event::Start(Tag::List(s)) => list_stack.push(s),
            Event::End(TagEnd::List(_)) => {
                list_stack.pop();
            }
            Event::Start(Tag::Item) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                match list_stack.last_mut() {
                    Some(Some(n)) => {
                        out.push_str(&format!("{n}. "));
                        *n += 1;
                    }
                    _ => out.push_str("• "),
                }
            }
            Event::End(
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::BlockQuote(_),
            ) => out.push('\n'),
            Event::End(TagEnd::TableCell) => out.push(' '),
            Event::End(TagEnd::TableRow | TagEnd::TableHead) => out.push('\n'),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// Parses Markdown that is already in the StyledText subset (e.g. converted string resources).
pub fn styled_text_raw(md: &str) -> slint::StyledText {
    slint::StyledText::from_markdown(md).unwrap_or_else(|_| slint::StyledText::from_plain_text(md))
}

/// Builds a Slint StyledText for a message.
pub fn styled_text(text: &str, is_markdown: bool) -> slint::StyledText {
    let md = if is_markdown {
        convert(text)
    } else {
        linkify(text)
    };
    match slint::StyledText::from_markdown(&md) {
        Ok(t) => t,
        Err(e) => {
            log::debug!("StyledText conversion failed ({e}), falling back to plain text");
            slint::StyledText::from_markdown(&linkify(&if is_markdown {
                to_plain_text(text)
            } else {
                text.to_string()
            }))
            .unwrap_or_else(|_| slint::StyledText::from_plain_text(text))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(md: &str) {
        let converted = convert(md);
        assert!(
            slint::StyledText::from_markdown(&converted).is_ok(),
            "failed: {md:?} -> {converted:?}"
        );
    }

    #[test]
    fn plain() {
        for s in [
            "Hello *world* <b>x</b> 1. 2.",
            "    indented\n# not a heading",
            "see https://ntfy.sh/docs, ok?",
            "a_b_c [x](y)",
            "100% & more | ~~",
            "",
        ] {
            let l = linkify(s);
            assert!(
                slint::StyledText::from_markdown(&l).is_ok(),
                "failed: {s:?} -> {l:?}"
            );
        }
        assert!(linkify("go to https://ntfy.sh.").contains("](https://ntfy.sh)"));
    }

    #[test]
    fn markdown() {
        ok(
            "# Title\n\nSome **bold** and *italic* and `code`.\n\n> quote\n> more\n\n```\nfn main() {}\n```\n\n- a\n- b\n  1. c\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![img](https://x/y.png) [link](https://x) <span>html</span>\n\n---\n\ndone",
        );
        ok("Line 1\nLine 2  \nLine 3");
        ok("- [x] done\n- [ ] todo");
        ok("**unterminated");
    }

    #[test]
    fn plain_text() {
        assert_eq!(
            to_plain_text("# Hi\n\n**bold** text\n\n- a\n- b"),
            "Hi\nbold text\n• a\n• b"
        );
    }
}
