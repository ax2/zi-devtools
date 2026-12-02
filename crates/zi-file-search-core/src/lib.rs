//! Literal, case-sensitive search over approved UTF-8 snapshots.

use memchr::{memchr, memchr_iter, memmem::Finder, memrchr};

pub const MAX_FILES: usize = 2;
pub const MAX_BYTES: usize = 128 * 1024;
pub const MAX_QUERY_BYTES: usize = 128;
pub const MAX_MATCHES: usize = 32;
const EXCERPT_BYTES: usize = 192;

#[derive(Debug, PartialEq, Eq)]
pub enum SearchError {
    InvalidFileCount,
    TooLarge,
    InvalidQuery,
    InvalidUtf8,
    ContainsNul,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Match<'a> {
    pub file: usize,
    pub line: usize,
    pub excerpt: &'a str,
    pub omitted_before: bool,
    pub omitted_after: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SearchResult<'a> {
    pub matches: Vec<Match<'a>>,
    pub truncated: bool,
}

pub fn search<'a>(files: &[&'a [u8]], query: &str) -> Result<SearchResult<'a>, SearchError> {
    if !(1..=MAX_FILES).contains(&files.len()) {
        return Err(SearchError::InvalidFileCount);
    }
    if files.iter().map(|file| file.len()).sum::<usize>() > MAX_BYTES {
        return Err(SearchError::TooLarge);
    }
    if query.len() > MAX_QUERY_BYTES
        || query.trim().is_empty()
        || query.contains(['\r', '\n', '\0'])
    {
        return Err(SearchError::InvalidQuery);
    }

    let mut texts = Vec::with_capacity(files.len());
    for bytes in files {
        let text = std::str::from_utf8(bytes).map_err(|_| SearchError::InvalidUtf8)?;
        if text.contains('\0') {
            return Err(SearchError::ContainsNul);
        }
        texts.push(text.strip_prefix('\u{feff}').unwrap_or(text));
    }

    let finder = Finder::new(query.as_bytes());
    let mut result = SearchResult::default();
    for (file_index, text) in texts.into_iter().enumerate() {
        let bytes = text.as_bytes();
        let mut offset = 0;
        let mut number = 1;
        while let Some(relative) = finder.find(&bytes[offset..]) {
            if result.matches.len() == MAX_MATCHES {
                result.truncated = true;
                return Ok(result);
            }
            let position = offset + relative;
            let before = &bytes[offset..position];
            number += memchr_iter(b'\n', before).count();
            let start = memrchr(b'\n', before).map_or(offset, |index| offset + index + 1);
            let end =
                memchr(b'\n', &bytes[position..]).map_or(bytes.len(), |index| position + index);
            let line = &text[start..end];
            let line = if end < bytes.len() {
                line.strip_suffix('\r').unwrap_or(line)
            } else {
                line
            };
            let (excerpt_start, excerpt_end) = excerpt_bounds(line, position - start);
            result.matches.push(Match {
                file: file_index + 1,
                line: number,
                excerpt: &line[excerpt_start..excerpt_end],
                omitted_before: excerpt_start > 0,
                omitted_after: excerpt_end < line.len(),
            });
            if end == bytes.len() {
                break;
            }
            offset = end + 1;
            number += 1;
        }
    }
    Ok(result)
}

fn excerpt_bounds(line: &str, position: usize) -> (usize, usize) {
    if line.len() <= EXCERPT_BYTES {
        return (0, line.len());
    }
    let mut start = position.saturating_sub(32);
    while !line.is_char_boundary(start) {
        start += 1;
    }
    let mut end = (start + EXCERPT_BYTES).min(line.len());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_file_order_line_numbers_and_literal_case() {
        let first = "\u{feff}标题\r\n你好 ZiCode\r\n你好 ZiCode ZiCode";
        let second = "你好 zicode\n\n你好 ZiCode";
        let report = search(&[first.as_bytes(), second.as_bytes()], "ZiCode").unwrap();
        assert_eq!(report.matches.len(), 3);
        assert_eq!(
            report
                .matches
                .iter()
                .map(|hit| (hit.file, hit.line, hit.excerpt))
                .collect::<Vec<_>>(),
            [
                (1, 2, "你好 ZiCode"),
                (1, 3, "你好 ZiCode ZiCode"),
                (2, 3, "你好 ZiCode")
            ]
        );
        assert_eq!(
            search(&[first.as_bytes()], ".*").unwrap(),
            SearchResult::default()
        );
        assert_eq!(
            search(&[first.as_bytes()], "你好").unwrap().matches.len(),
            2
        );
    }

    #[test]
    fn keeps_the_full_match_in_a_unicode_safe_excerpt() {
        let query = format!("{}测试", "a".repeat(MAX_QUERY_BYTES - 6));
        let source = format!("{}{}{}", "🧪".repeat(100), query, "星".repeat(100));
        let result = search(&[source.as_bytes()], &query).unwrap();
        let hit = &result.matches[0];
        assert!(hit.omitted_before && hit.omitted_after);
        assert!(hit.excerpt.len() <= EXCERPT_BYTES);
        assert!(hit.excerpt.contains(&query));
    }

    #[test]
    fn reports_additional_lines_without_an_unbounded_count() {
        let source = "a\n".repeat(MAX_MATCHES + 2);
        let result = search(&[source.as_bytes()], "a").unwrap();
        assert!(result.truncated);
        assert_eq!(result.matches.len(), MAX_MATCHES);
        assert_eq!(result.matches.last().unwrap().line, MAX_MATCHES);
        assert_eq!(
            search(&[source.as_bytes(), b"\xff"], "a"),
            Err(SearchError::InvalidUtf8)
        );
    }

    #[test]
    fn enforces_total_bytes_and_validates_every_input() {
        let first = vec![b'x'; MAX_BYTES];
        assert!(search(&[&first, b""], "x").is_ok());
        assert_eq!(search(&[&first, b"a"], "x"), Err(SearchError::TooLarge));
        assert_eq!(search(&[b"x\ny\0"], "x"), Err(SearchError::ContainsNul));
        assert_eq!(search(&[b"x"], "x\ny"), Err(SearchError::InvalidQuery));
        assert_eq!(search(&[b"x"], " \t"), Err(SearchError::InvalidQuery));
        assert_eq!(
            search(&[b"x"], &"a".repeat(MAX_QUERY_BYTES + 1)),
            Err(SearchError::InvalidQuery)
        );
        assert_eq!(search(&[], "x"), Err(SearchError::InvalidFileCount));
    }
}
