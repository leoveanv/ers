mod detect;
mod highlight;
mod layout;

use crate::document::layout::FontStyle;

pub use detect::resolve_language;
pub use layout::render_code_block;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodeLanguage {
    R,
    Stan,
    Python,
    Rust,
    JavaScript,
    TypeScript,
    C,
    Cpp,
    Go,
    Java,
    Julia,
    Sql,
    Shell,
    Json,
    Yaml,
    Toml,
    Html,
    Css,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Keyword,
    Type,
    String,
    Number,
    Comment,
    Function,
    Operator,
}

impl TokenKind {
    pub(crate) fn font_style(self) -> FontStyle {
        match self {
            Self::Keyword => FontStyle::CodeKeyword,
            Self::Type => FontStyle::CodeType,
            Self::String => FontStyle::CodeString,
            Self::Number => FontStyle::CodeNumber,
            Self::Comment => FontStyle::CodeComment,
            Self::Function => FontStyle::CodeFunction,
            Self::Operator => FontStyle::CodeOperator,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeStyleSpan {
    pub line: usize,
    pub col_chars: usize,
    pub len_chars: usize,
    pub style: FontStyle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedCodeBlock {
    pub lines: Vec<String>,
    pub styles: Vec<CodeStyleSpan>,
    pub prefix_bytes: usize,
    pub language: Option<CodeLanguage>,
}

fn normalize_code_chars(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    let mut column = 0;
    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                normalized.push('\n');
                column = 0;
            }
            '\n' => {
                normalized.push('\n');
                column = 0;
            }
            '\t' => {
                let spaces = 4 - column % 4;
                normalized.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            }
            '\u{000b}' | '\u{000c}' => {
                normalized.push(' ');
                column += 1;
            }
            _ => {
                normalized.push(character);
                column += 1;
            }
        }
    }
    normalized
}

/// Normalize raw preformatted/code text: unify CRLF/CR to LF, expand tabs to 4 spaces,
/// and strip at most one leading and one trailing wrapper newline.
pub(crate) fn normalize_code_text(value: &str) -> String {
    let normalized = normalize_code_chars(value);
    let trimmed = normalized.strip_prefix('\n').unwrap_or(&normalized);
    let trimmed = trimmed.strip_suffix('\n').unwrap_or(trimmed);
    trimmed.to_owned()
}

/// Map a raw character column inside a code paragraph to its normalized offset.
pub(crate) fn normalized_code_prefix_len(raw: &str, raw_char_col: usize, text_len: usize) -> usize {
    let prefix: String = raw.chars().take(raw_char_col).collect();
    let normalized = normalize_code_chars(&prefix);
    let trimmed = normalized.strip_prefix('\n').unwrap_or(&normalized);
    trimmed.chars().count().min(text_len)
}
