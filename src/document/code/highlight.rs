use super::{CodeLanguage, TokenKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HighlightToken {
    pub char_start: usize,
    pub char_len: usize,
    pub kind: TokenKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LexState {
    #[default]
    Normal,
    BlockComment,
    TripleString(char),
}

struct LanguageSpec {
    hash_comment: bool,
    slash_comment: bool,
    block_comment: bool,
    dash_comment: bool,
    single_quote_string: bool,
    triple_quote_string: bool,
    backtick_string: bool,
    case_insensitive_keywords: bool,
    keywords: &'static [&'static str],
    types: &'static [&'static str],
    operators: &'static [&'static str],
}

pub(crate) fn highlight_line(
    line: &str,
    language: CodeLanguage,
    state: &mut LexState,
) -> Vec<HighlightToken> {
    let spec = language_spec(language);
    let chars: Vec<char> = line.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;

    while index < chars.len() {
        match *state {
            LexState::BlockComment => {
                let start = index;
                index = scan_block_comment_end(&chars, index, state);
                tokens.push(HighlightToken {
                    char_start: start,
                    char_len: index - start,
                    kind: TokenKind::Comment,
                });
            }
            LexState::TripleString(quote) => {
                let start = index;
                index = scan_triple_string_end(&chars, index, quote, state);
                tokens.push(HighlightToken {
                    char_start: start,
                    char_len: index - start,
                    kind: TokenKind::String,
                });
            }
            LexState::Normal => {
                if let Some((next, token)) = next_normal_token(&chars, index, &spec, state) {
                    if let Some(token) = token {
                        tokens.push(token);
                    }
                    index = next;
                } else {
                    index += 1;
                }
            }
        }
    }

    tokens
}

fn next_normal_token(
    chars: &[char],
    index: usize,
    spec: &LanguageSpec,
    state: &mut LexState,
) -> Option<(usize, Option<HighlightToken>)> {
    let ch = chars[index];
    if ch.is_whitespace() {
        return Some((index + 1, None));
    }

    if (spec.hash_comment && ch == '#')
        || (spec.slash_comment && ch == '/' && chars.get(index + 1) == Some(&'/'))
        || (spec.dash_comment && ch == '-' && chars.get(index + 1) == Some(&'-'))
    {
        return Some((
            chars.len(),
            Some(HighlightToken {
                char_start: index,
                char_len: chars.len() - index,
                kind: TokenKind::Comment,
            }),
        ));
    }

    if spec.block_comment && ch == '/' && chars.get(index + 1) == Some(&'*') {
        *state = LexState::BlockComment;
        let end = scan_block_comment_end(chars, index + 2, state);
        return Some((
            end,
            Some(HighlightToken {
                char_start: index,
                char_len: end - index,
                kind: TokenKind::Comment,
            }),
        ));
    }

    if spec.triple_quote_string
        && (ch == '"' || ch == '\'')
        && chars.get(index + 1) == Some(&ch)
        && chars.get(index + 2) == Some(&ch)
    {
        *state = LexState::TripleString(ch);
        let end = scan_triple_string_end(chars, index + 3, ch, state);
        return Some((
            end,
            Some(HighlightToken {
                char_start: index,
                char_len: end - index,
                kind: TokenKind::String,
            }),
        ));
    }

    if (ch == '"'
        || (spec.single_quote_string && ch == '\'')
        || (spec.backtick_string && ch == '`'))
        && let Some(end) = scan_quoted_string(chars, index, ch)
    {
        return Some((
            end,
            Some(HighlightToken {
                char_start: index,
                char_len: end - index,
                kind: TokenKind::String,
            }),
        ));
    }

    if ch.is_ascii_digit() || (ch == '.' && chars.get(index + 1).is_some_and(char::is_ascii_digit))
    {
        let prev_ident = index > 0 && is_ident_continue(chars[index - 1]);
        if !prev_ident {
            let end = scan_number(chars, index);
            return Some((
                end,
                Some(HighlightToken {
                    char_start: index,
                    char_len: end - index,
                    kind: TokenKind::Number,
                }),
            ));
        }
    }

    if is_ident_start(ch) {
        let end = scan_identifier(chars, index);
        let word: String = chars[index..end].iter().collect();
        let kind = classify_identifier(&word, chars.get(end).copied(), spec);
        return Some((
            end,
            kind.map(|kind| HighlightToken {
                char_start: index,
                char_len: end - index,
                kind,
            }),
        ));
    }

    if let Some(len) = match_operator(chars, index, spec.operators) {
        return Some((
            index + len,
            Some(HighlightToken {
                char_start: index,
                char_len: len,
                kind: TokenKind::Operator,
            }),
        ));
    }

    None
}

fn scan_block_comment_end(chars: &[char], mut index: usize, state: &mut LexState) -> usize {
    while index < chars.len() {
        if chars[index] == '*' && chars.get(index + 1) == Some(&'/') {
            *state = LexState::Normal;
            return index + 2;
        }
        index += 1;
    }
    chars.len()
}

fn scan_triple_string_end(
    chars: &[char],
    mut index: usize,
    quote: char,
    state: &mut LexState,
) -> usize {
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == quote
            && chars.get(index + 1) == Some(&quote)
            && chars.get(index + 2) == Some(&quote)
        {
            *state = LexState::Normal;
            return index + 3;
        }
        index += 1;
    }
    chars.len()
}

fn scan_quoted_string(chars: &[char], start: usize, quote: char) -> Option<usize> {
    let mut index = start + 1;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' {
            index += 2;
            continue;
        }
        if ch == quote {
            return Some(index + 1);
        }
        index += 1;
    }
    if quote == '\'' {
        None
    } else {
        Some(chars.len())
    }
}

fn scan_number(chars: &[char], start: usize) -> usize {
    let mut index = start;
    if chars[index] == '0'
        && matches!(
            chars.get(index + 1),
            Some('x' | 'X' | 'b' | 'B' | 'o' | 'O')
        )
    {
        index += 2;
        while index < chars.len() && (chars[index].is_ascii_hexdigit() || chars[index] == '_') {
            index += 1;
        }
        return index;
    }
    while index < chars.len() && (chars[index].is_ascii_digit() || chars[index] == '_') {
        index += 1;
    }
    if chars.get(index) == Some(&'.') && chars.get(index + 1).is_some_and(char::is_ascii_digit) {
        index += 1;
        while index < chars.len() && (chars[index].is_ascii_digit() || chars[index] == '_') {
            index += 1;
        }
    }
    if matches!(chars.get(index), Some('e' | 'E')) {
        let mut exp = index + 1;
        if matches!(chars.get(exp), Some('+' | '-')) {
            exp += 1;
        }
        if chars.get(exp).is_some_and(char::is_ascii_digit) {
            index = exp + 1;
            while index < chars.len() && (chars[index].is_ascii_digit() || chars[index] == '_') {
                index += 1;
            }
        }
    }
    index
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

fn is_ident_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn scan_identifier(chars: &[char], start: usize) -> usize {
    let mut index = start + 1;
    while index < chars.len() && is_ident_continue(chars[index]) {
        index += 1;
    }
    index
}

fn classify_identifier(
    word: &str,
    next_char: Option<char>,
    spec: &LanguageSpec,
) -> Option<TokenKind> {
    if matches_list(word, spec.keywords, spec.case_insensitive_keywords) {
        return Some(TokenKind::Keyword);
    }
    if matches_list(word, spec.types, spec.case_insensitive_keywords) {
        return Some(TokenKind::Type);
    }
    if next_char == Some('(') {
        return Some(TokenKind::Function);
    }
    None
}

fn matches_list(word: &str, list: &[&str], case_insensitive: bool) -> bool {
    if case_insensitive {
        list.iter().any(|item| item.eq_ignore_ascii_case(word))
    } else {
        list.contains(&word)
    }
}

fn match_operator(chars: &[char], index: usize, operators: &[&str]) -> Option<usize> {
    for op in operators {
        let op_chars: Vec<char> = op.chars().collect();
        if index + op_chars.len() <= chars.len()
            && chars[index..index + op_chars.len()] == op_chars[..]
        {
            return Some(op_chars.len());
        }
    }
    None
}

fn language_spec(language: CodeLanguage) -> LanguageSpec {
    match language {
        CodeLanguage::R => LanguageSpec {
            hash_comment: true,
            slash_comment: false,
            block_comment: false,
            dash_comment: false,
            single_quote_string: true,
            triple_quote_string: false,
            backtick_string: false,
            case_insensitive_keywords: false,
            keywords: &[
                "function", "if", "else", "for", "in", "while", "repeat", "next", "break",
                "return", "TRUE", "FALSE", "NULL", "NA", "NaN", "Inf",
            ],
            types: &[],
            operators: &["%>%", "<-", "->", "|>", "~", "==", "!=", "<=", ">="],
        },
        CodeLanguage::Stan => LanguageSpec {
            hash_comment: true,
            slash_comment: true,
            block_comment: true,
            dash_comment: false,
            single_quote_string: false,
            triple_quote_string: false,
            backtick_string: false,
            case_insensitive_keywords: false,
            keywords: &[
                "functions",
                "data",
                "transformed",
                "parameters",
                "model",
                "generated",
                "quantities",
                "for",
                "in",
                "if",
                "else",
                "while",
                "return",
                "break",
                "continue",
                "target",
                "lower",
                "upper",
                "offset",
                "multiplier",
                "profile",
                "reject",
                "print",
            ],
            types: &[
                "int",
                "real",
                "complex",
                "vector",
                "row_vector",
                "matrix",
                "array",
                "simplex",
                "unit_vector",
                "ordered",
                "positive_ordered",
                "corr_matrix",
                "cov_matrix",
                "cholesky_factor_corr",
                "cholesky_factor_cov",
                "void",
            ],
            operators: &["+=", "-=", "*=", "/=", "~", "|", "==", "!=", "<=", ">="],
        },
        CodeLanguage::Python => LanguageSpec {
            hash_comment: true,
            slash_comment: false,
            block_comment: false,
            dash_comment: false,
            single_quote_string: true,
            triple_quote_string: true,
            backtick_string: false,
            case_insensitive_keywords: false,
            keywords: &[
                "def", "class", "if", "elif", "else", "for", "while", "in", "return", "yield",
                "import", "from", "as", "with", "try", "except", "finally", "raise", "pass",
                "break", "continue", "lambda", "and", "or", "not", "is", "async", "await", "True",
                "False", "None", "self", "match", "case",
            ],
            types: &[
                "int", "float", "str", "bool", "list", "dict", "set", "tuple", "bytes",
            ],
            operators: &["->", ":=", "==", "!=", "<=", ">="],
        },
        CodeLanguage::Rust => LanguageSpec {
            hash_comment: false,
            slash_comment: true,
            block_comment: true,
            dash_comment: false,
            single_quote_string: true,
            triple_quote_string: false,
            backtick_string: false,
            case_insensitive_keywords: false,
            keywords: &[
                "fn", "let", "mut", "const", "static", "pub", "struct", "enum", "impl", "trait",
                "for", "in", "while", "loop", "if", "else", "match", "return", "break", "continue",
                "use", "mod", "crate", "super", "self", "Self", "where", "async", "await", "move",
                "ref", "type", "as", "unsafe", "true", "false",
            ],
            types: &[
                "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16",
                "i32", "i64", "i128", "isize", "f32", "f64", "String", "Vec", "Option", "Result",
                "Box", "Arc", "Rc",
            ],
            operators: &["::", "->", "=>", "..=", "..", "==", "!=", "<=", ">="],
        },
        CodeLanguage::JavaScript | CodeLanguage::TypeScript => LanguageSpec {
            hash_comment: false,
            slash_comment: true,
            block_comment: true,
            dash_comment: false,
            single_quote_string: true,
            triple_quote_string: false,
            backtick_string: true,
            case_insensitive_keywords: false,
            keywords: &[
                "const",
                "let",
                "var",
                "function",
                "return",
                "if",
                "else",
                "for",
                "while",
                "do",
                "switch",
                "case",
                "break",
                "continue",
                "class",
                "extends",
                "new",
                "this",
                "import",
                "export",
                "default",
                "from",
                "async",
                "await",
                "try",
                "catch",
                "finally",
                "throw",
                "typeof",
                "instanceof",
                "interface",
                "type",
                "enum",
                "readonly",
                "public",
                "private",
                "true",
                "false",
                "null",
                "undefined",
            ],
            types: &[
                "string", "number", "boolean", "void", "any", "unknown", "never", "object",
                "Promise", "Array", "Record", "Map", "Set",
            ],
            operators: &["===", "!==", "=>", "?.", "??", "==", "!=", "<=", ">="],
        },
        CodeLanguage::C | CodeLanguage::Cpp => LanguageSpec {
            hash_comment: false,
            slash_comment: true,
            block_comment: true,
            dash_comment: false,
            single_quote_string: true,
            triple_quote_string: false,
            backtick_string: false,
            case_insensitive_keywords: false,
            keywords: &[
                "if",
                "else",
                "for",
                "while",
                "do",
                "switch",
                "case",
                "break",
                "continue",
                "return",
                "struct",
                "union",
                "enum",
                "typedef",
                "static",
                "extern",
                "const",
                "volatile",
                "sizeof",
                "class",
                "namespace",
                "template",
                "typename",
                "public",
                "private",
                "protected",
                "virtual",
                "override",
                "using",
                "auto",
                "new",
                "delete",
                "nullptr",
                "true",
                "false",
                "NULL",
            ],
            types: &[
                "void", "char", "short", "int", "long", "float", "double", "signed", "unsigned",
                "bool", "size_t", "uint8_t", "uint32_t", "uint64_t", "int32_t", "int64_t", "std",
            ],
            operators: &["::", "->", "<<", ">>", "==", "!=", "<=", ">="],
        },
        CodeLanguage::Go => LanguageSpec {
            hash_comment: false,
            slash_comment: true,
            block_comment: true,
            dash_comment: false,
            single_quote_string: true,
            triple_quote_string: false,
            backtick_string: true,
            case_insensitive_keywords: false,
            keywords: &[
                "package",
                "import",
                "func",
                "var",
                "const",
                "type",
                "struct",
                "interface",
                "map",
                "chan",
                "if",
                "else",
                "for",
                "range",
                "switch",
                "case",
                "default",
                "return",
                "go",
                "defer",
                "select",
                "break",
                "continue",
                "true",
                "false",
                "nil",
            ],
            types: &[
                "bool", "string", "byte", "rune", "int", "int32", "int64", "uint", "float32",
                "float64", "error", "any",
            ],
            operators: &[":=", "<-", "==", "!=", "<=", ">="],
        },
        CodeLanguage::Java => LanguageSpec {
            hash_comment: false,
            slash_comment: true,
            block_comment: true,
            dash_comment: false,
            single_quote_string: true,
            triple_quote_string: false,
            backtick_string: false,
            case_insensitive_keywords: false,
            keywords: &[
                "package",
                "import",
                "public",
                "private",
                "protected",
                "class",
                "interface",
                "extends",
                "implements",
                "static",
                "final",
                "abstract",
                "new",
                "return",
                "if",
                "else",
                "for",
                "while",
                "switch",
                "case",
                "break",
                "continue",
                "try",
                "catch",
                "finally",
                "throw",
                "throws",
                "this",
                "super",
                "true",
                "false",
                "null",
            ],
            types: &[
                "void", "boolean", "byte", "char", "short", "int", "long", "float", "double",
                "String", "List", "Map",
            ],
            operators: &["->", "::", "==", "!=", "<=", ">="],
        },
        CodeLanguage::Julia => LanguageSpec {
            hash_comment: true,
            slash_comment: false,
            block_comment: false,
            dash_comment: false,
            single_quote_string: false,
            triple_quote_string: true,
            backtick_string: true,
            case_insensitive_keywords: false,
            keywords: &[
                "function", "end", "if", "elseif", "else", "for", "while", "in", "return",
                "struct", "mutable", "module", "using", "import", "export", "let", "begin", "try",
                "catch", "finally", "true", "false", "nothing",
            ],
            types: &[
                "Int", "Int64", "Float64", "String", "Bool", "Vector", "Matrix", "Any",
            ],
            operators: &["::", "=>", "|>", "==", "!=", "<=", ">="],
        },
        CodeLanguage::Sql => LanguageSpec {
            hash_comment: false,
            slash_comment: false,
            block_comment: true,
            dash_comment: true,
            single_quote_string: true,
            triple_quote_string: false,
            backtick_string: false,
            case_insensitive_keywords: true,
            keywords: &[
                "SELECT", "FROM", "WHERE", "JOIN", "LEFT", "RIGHT", "INNER", "OUTER", "ON", "AS",
                "GROUP", "BY", "ORDER", "HAVING", "LIMIT", "OFFSET", "INSERT", "INTO", "VALUES",
                "UPDATE", "SET", "DELETE", "CREATE", "TABLE", "INDEX", "VIEW", "DROP", "ALTER",
                "AND", "OR", "NOT", "IN", "IS", "NULL", "DISTINCT", "CASE", "WHEN", "THEN", "ELSE",
                "END", "UNION", "ALL", "PRIMARY", "KEY",
            ],
            types: &[
                "INT",
                "INTEGER",
                "BIGINT",
                "TEXT",
                "VARCHAR",
                "BOOLEAN",
                "FLOAT",
                "REAL",
                "TIMESTAMP",
                "DATE",
            ],
            operators: &["<>", "!=", "<=", ">=", "||"],
        },
        CodeLanguage::Shell => LanguageSpec {
            hash_comment: true,
            slash_comment: false,
            block_comment: false,
            dash_comment: false,
            single_quote_string: true,
            triple_quote_string: false,
            backtick_string: true,
            case_insensitive_keywords: false,
            keywords: &[
                "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "case",
                "esac", "function", "export", "local", "return", "exit", "echo", "cd", "set",
            ],
            types: &[],
            operators: &["&&", "||", "|", ">>", ">", "<"],
        },
        CodeLanguage::Json | CodeLanguage::Yaml | CodeLanguage::Toml => LanguageSpec {
            hash_comment: language != CodeLanguage::Json,
            slash_comment: false,
            block_comment: false,
            dash_comment: false,
            single_quote_string: language != CodeLanguage::Json,
            triple_quote_string: false,
            backtick_string: false,
            case_insensitive_keywords: false,
            keywords: &["true", "false", "null"],
            types: &[],
            operators: &[":", "="],
        },
        CodeLanguage::Html | CodeLanguage::Css => LanguageSpec {
            hash_comment: false,
            slash_comment: false,
            block_comment: language == CodeLanguage::Css,
            dash_comment: false,
            single_quote_string: true,
            triple_quote_string: false,
            backtick_string: false,
            case_insensitive_keywords: false,
            keywords: &[
                "important",
                "none",
                "auto",
                "block",
                "flex",
                "grid",
                "solid",
            ],
            types: &[],
            operators: &[":", "=", "</", "/>"],
        },
    }
}
