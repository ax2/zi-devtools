//! Inventory Obsidian wikilinks without resolving or opening their targets.

use memchr::{memchr_iter, memmem};
use pulldown_cmark::{Event, Options, Parser, Tag};

pub const MAX_BYTES: usize = 32 * 1024;
pub const MAX_LINKS: usize = 24;
const MAX_LINK_BYTES: usize = 256;
const MAX_MARKDOWN_MARKS: usize = 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    TooLarge,
    MarkdownComplexity,
    InvalidUtf8,
    ContainsNul,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Link<'a> {
    pub line: usize,
    pub embed: bool,
    pub target: &'a str,
    pub anchor: Option<&'a str>,
    pub alias: Option<&'a str>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Inventory<'a> {
    pub links: Vec<Link<'a>>,
    pub truncated: bool,
}

pub fn inventory(bytes: &[u8]) -> Result<Inventory<'_>, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::InvalidUtf8)?;
    if bytes.contains(&0) {
        return Err(Error::ContainsNul);
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bytes = text.as_bytes();
    if memmem::find(bytes, b"[[").is_none() {
        return Ok(Inventory::default());
    }
    // Shield Obsidian brackets from CommonMark's link parser while retaining byte offsets.
    // The original text is used to interpret every destination, anchor and alias.
    let markdown = text.replace("[[", "xx").replace("]]", "xx");
    let markup = markdown.bytes().filter(|byte| {
        matches!(
            byte,
            b'\n' | b'\t' | b'`' | b'~' | b'*' | b'_' | b'[' | b']' | b'<' | b'>'
        )
    });
    if markup.take(MAX_MARKDOWN_MARKS + 1).count() > MAX_MARKDOWN_MARKS {
        return Err(Error::MarkdownComplexity);
    }
    let mut ignored = Parser::new_ext(&markdown, Options::ENABLE_YAML_STYLE_METADATA_BLOCKS)
        .into_offset_iter()
        .filter_map(|(event, range)| match event {
            Event::Code(_)
            | Event::Html(_)
            | Event::InlineHtml(_)
            | Event::Start(Tag::CodeBlock(_) | Tag::MetadataBlock(_)) => Some(range),
            _ => None,
        })
        .peekable();
    let mut result = Inventory::default();
    let mut index = 0;
    let mut last_match = 0;
    let mut line = 1;
    while index + 1 < bytes.len() {
        while ignored.peek().is_some_and(|range| range.end <= index) {
            ignored.next();
        }
        if let Some(range) = ignored.peek().filter(|range| range.start <= index) {
            index = range.end;
            continue;
        }
        let next = &bytes[index..index + 2];
        if next == b"%%" && !escaped(bytes, index) {
            let Some(end) = memmem::find(&bytes[index + 2..], b"%%") else {
                break;
            };
            index += end + 4;
            continue;
        }
        if next != b"[[" || escaped(bytes, index) {
            index += 1;
            continue;
        }
        let body_start = index + 2;
        let boundary = ignored.peek().map_or(bytes.len(), |range| range.start);
        let end = boundary.min(body_start + MAX_LINK_BYTES + 2);
        let Some(body) = bytes.get(body_start..end).and_then(link_body) else {
            index += 1;
            continue;
        };
        let source = &text[body_start..body_start + body];
        if source.chars().any(char::is_control) {
            index = body_start + body + 2;
            continue;
        }
        let (destination, alias) = source
            .split_once('|')
            .map_or((source, None), |(target, alias)| {
                (target.strip_suffix('\\').unwrap_or(target), nonempty(alias))
            });
        let (target, anchor) = destination
            .split_once('#')
            .map_or((destination, None), |(target, anchor)| {
                (target, nonempty(anchor))
            });
        let target = target.trim();
        if !target.is_empty() || anchor.is_some() {
            if result.links.len() == MAX_LINKS {
                result.truncated = true;
                break;
            }
            line += memchr_iter(b'\n', &bytes[last_match..index]).count();
            last_match = index;
            let embed = index > 0 && bytes[index - 1] == b'!' && !escaped(bytes, index - 1);
            result.links.push(Link {
                line,
                embed,
                target,
                anchor,
                alias,
            });
        }
        index = body_start + body + 2;
    }
    Ok(result)
}

fn link_body(tail: &[u8]) -> Option<usize> {
    let end = tail
        .iter()
        .position(|byte| matches!(byte, b'[' | b']' | b'\r' | b'\n'))?;
    tail[end..].starts_with(b"]]").then_some(end)
}

fn nonempty(text: &str) -> Option<&str> {
    let text = text.trim();
    (!text.is_empty()).then_some(text)
}

fn escaped(bytes: &[u8], at: usize) -> bool {
    bytes[..at]
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count()
        % 2
        != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_links_anchors_embeds_and_aliases_in_source_order() {
        let text =
            "\u{feff}[[目录/计划#下周|别名]]\r\n![[图像.png]] [[#^current]]\n[[名称\\|表格别名]]";
        let report = inventory(text.as_bytes()).unwrap();
        assert_eq!(
            report.links,
            [
                Link {
                    line: 1,
                    embed: false,
                    target: "目录/计划",
                    anchor: Some("下周"),
                    alias: Some("别名")
                },
                Link {
                    line: 2,
                    embed: true,
                    target: "图像.png",
                    anchor: None,
                    alias: None
                },
                Link {
                    line: 2,
                    embed: false,
                    target: "",
                    anchor: Some("^current"),
                    alias: None
                },
                Link {
                    line: 3,
                    embed: false,
                    target: "名称",
                    anchor: None,
                    alias: Some("表格别名")
                },
            ]
        );
    }

    #[test]
    fn skips_code_yaml_comments_and_escaped_source() {
        let text = "---\nvalue: '[[fake]]'\n---\n`[[inline]]` \\[[escaped]]\n\n~~~md\n[[fenced]]\n~~~\n\n    [[indented]]\n\n%% [[comment]] %% [[real]]\n";
        let report = inventory(text.as_bytes()).unwrap();
        assert_eq!(report.links.len(), 1);
        assert_eq!((report.links[0].line, report.links[0].target), (12, "real"));
    }

    #[test]
    fn preserves_limit_signal_and_validates_the_whole_file() {
        let source = "[[x]] ".repeat(MAX_LINKS + 1);
        let report = inventory(source.as_bytes()).unwrap();
        assert_eq!(report.links.len(), MAX_LINKS);
        assert!(report.truncated);
        assert_eq!(inventory(b"[[x]]\xff"), Err(Error::InvalidUtf8));
        assert_eq!(inventory(b"[[x]]\0"), Err(Error::ContainsNul));
        assert_eq!(inventory(&vec![b'x'; MAX_BYTES + 1]), Err(Error::TooLarge));
    }

    #[test]
    fn bounds_markdown_structure_parsing_separately_from_text_length() {
        let at_limit = format!("{}[[x]]", "# title\n".repeat(MAX_MARKDOWN_MARKS));
        let report = inventory(at_limit.as_bytes()).unwrap();
        assert_eq!(report.links[0].line, MAX_MARKDOWN_MARKS + 1);
        let over = format!("\n{at_limit}");
        assert_eq!(inventory(over.as_bytes()), Err(Error::MarkdownComplexity));
    }
}
