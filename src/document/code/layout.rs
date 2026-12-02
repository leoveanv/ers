use unicode_segmentation::UnicodeSegmentation;

use super::detect::resolve_language;
use super::highlight::{HighlightToken, LexState, highlight_line};
use super::{CodeStyleSpan, RenderedCodeBlock};
use crate::document::layout::FontStyle;
use crate::document::text::cell_width;

const ACCENT_PREFIX: &str = "│ ";
const ACCENT_PREFIX_CELLS: usize = 2;
const ACCENT_PREFIX_CHARS: usize = 2;

struct WrappedSegment<'a> {
    text: &'a str,
    char_start: usize,
    char_end: usize,
}

/// Lay out a code block with a left accent bar, indentation-preserving wrapping,
/// and optional syntax highlighting (explicit language hint or auto-detection).
pub fn render_code_block(
    text: &str,
    language_hint: Option<&str>,
    width: usize,
) -> RenderedCodeBlock {
    let width = width.max(1);
    let language = resolve_language(language_hint, text);
    let use_prefix = width >= ACCENT_PREFIX_CELLS + 2;
    let (prefix, prefix_bytes, prefix_chars, inner_width) = if use_prefix {
        (
            ACCENT_PREFIX,
            ACCENT_PREFIX.len(),
            ACCENT_PREFIX_CHARS,
            width - ACCENT_PREFIX_CELLS,
        )
    } else {
        ("", 0, 0, width)
    };

    let mut lines = Vec::new();
    let mut styles = Vec::new();
    let mut lex_state = LexState::default();

    for logical_line in split_code_lines(text) {
        let tokens = language
            .map(|lang| highlight_line(logical_line, lang, &mut lex_state))
            .unwrap_or_default();
        let segments = wrap_code_line(logical_line, inner_width);
        for segment in segments {
            let line_index = lines.len();
            lines.push(format!("{prefix}{}", segment.text));
            if use_prefix {
                styles.push(CodeStyleSpan {
                    line: line_index,
                    col_chars: 0,
                    len_chars: 1,
                    style: FontStyle::CodeGutter,
                });
            }
            project_tokens(&tokens, &segment, line_index, prefix_chars, &mut styles);
        }
    }

    RenderedCodeBlock {
        lines,
        styles,
        prefix_bytes,
        language,
    }
}

fn split_code_lines(value: &str) -> Vec<&str> {
    if value.is_empty() {
        return vec![""];
    }
    value
        .split([
            '\n', '\u{001c}', '\u{001d}', '\u{001e}', '\u{0085}', '\u{2028}', '\u{2029}',
        ])
        .collect()
}

fn wrap_code_line(line: &str, max_width: usize) -> Vec<WrappedSegment<'_>> {
    if line.is_empty() {
        return vec![WrappedSegment {
            text: "",
            char_start: 0,
            char_end: 0,
        }];
    }
    let mut segments = Vec::new();
    let mut byte_offset = 0;
    let mut char_offset = 0;

    while byte_offset < line.len() {
        let remaining = &line[byte_offset..];
        let (take_bytes, take_chars) = take_code_segment(remaining, max_width);
        let segment_text = &remaining[..take_bytes];
        segments.push(WrappedSegment {
            text: segment_text,
            char_start: char_offset,
            char_end: char_offset + take_chars,
        });
        byte_offset += take_bytes;
        char_offset += take_chars;
    }

    segments
}

/// Choose the longest prefix of `remaining` that fits within `max_width` display cells,
/// preferring to break after whitespace or code delimiters when a break is needed.
fn take_code_segment(remaining: &str, max_width: usize) -> (usize, usize) {
    let mut occupied = 0;
    let mut fit_bytes = 0;
    let mut fit_chars = 0;
    let mut best_break: Option<(usize, usize)> = None;
    let mut exceeded = false;

    for (index, cluster) in remaining.grapheme_indices(true) {
        let cluster_width = cell_width(cluster);
        if occupied + cluster_width > max_width {
            if fit_bytes == 0 {
                // Always make forward progress by at least one grapheme.
                fit_bytes = index + cluster.len();
                fit_chars = cluster.chars().count();
            }
            exceeded = true;
            break;
        }
        occupied += cluster_width;
        fit_bytes = index + cluster.len();
        fit_chars += cluster.chars().count();

        if is_preferred_break_after(cluster) && occupied >= max_width / 3 {
            best_break = Some((fit_bytes, fit_chars));
        }
    }

    if !exceeded {
        return (fit_bytes, fit_chars);
    }

    if let Some((break_bytes, break_chars)) = best_break
        && break_bytes < fit_bytes
    {
        return (break_bytes, break_chars);
    }

    (fit_bytes, fit_chars)
}

fn is_preferred_break_after(cluster: &str) -> bool {
    matches!(
        cluster,
        " " | "," | ";" | "(" | "[" | "{" | "+" | "-" | "*" | "/" | "=" | "|"
    )
}

fn project_tokens(
    tokens: &[HighlightToken],
    segment: &WrappedSegment<'_>,
    line_index: usize,
    prefix_chars: usize,
    styles: &mut Vec<CodeStyleSpan>,
) {
    for token in tokens {
        let token_start = token.char_start;
        let token_end = token.char_start + token.char_len;
        if token_end <= segment.char_start || token_start >= segment.char_end {
            continue;
        }
        let clipped_start = token_start.max(segment.char_start);
        let clipped_end = token_end.min(segment.char_end);
        let len = clipped_end.saturating_sub(clipped_start);
        if len == 0 {
            continue;
        }
        styles.push(CodeStyleSpan {
            line: line_index,
            col_chars: prefix_chars + (clipped_start - segment.char_start),
            len_chars: len,
            style: token.kind.font_style(),
        });
    }
}
