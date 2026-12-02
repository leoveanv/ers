use super::CodeLanguage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LanguageHint {
    Known(CodeLanguage),
    PlainText,
    Auto,
}

/// Resolve the language for a code block from an optional HTML/Markdown hint
/// and conservative content-based auto-detection.
pub fn resolve_language(explicit_hint: Option<&str>, source: &str) -> Option<CodeLanguage> {
    match explicit_hint.map(parse_hint) {
        Some(LanguageHint::Known(language)) => Some(language),
        Some(LanguageHint::PlainText) => None,
        Some(LanguageHint::Auto) | None => detect_from_content(source),
    }
}

fn parse_hint(raw: &str) -> LanguageHint {
    let cleaned = raw.trim().to_ascii_lowercase();
    let token = cleaned
        .strip_prefix("language-")
        .or_else(|| cleaned.strip_prefix("lang-"))
        .unwrap_or(&cleaned);
    match token {
        "" | "auto" => LanguageHint::Auto,
        "text" | "txt" | "plain" | "plaintext" | "none" | "nohighlight" | "output" => {
            LanguageHint::PlainText
        }
        "r" | "rlang" | "rscript" => LanguageHint::Known(CodeLanguage::R),
        "stan" => LanguageHint::Known(CodeLanguage::Stan),
        "py" | "python" | "python3" => LanguageHint::Known(CodeLanguage::Python),
        "rs" | "rust" => LanguageHint::Known(CodeLanguage::Rust),
        "js" | "javascript" | "jsx" | "mjs" | "cjs" => {
            LanguageHint::Known(CodeLanguage::JavaScript)
        }
        "ts" | "typescript" | "tsx" | "mts" => LanguageHint::Known(CodeLanguage::TypeScript),
        "c" | "h" => LanguageHint::Known(CodeLanguage::C),
        "cpp" | "c++" | "cc" | "cxx" | "hpp" => LanguageHint::Known(CodeLanguage::Cpp),
        "go" | "golang" => LanguageHint::Known(CodeLanguage::Go),
        "java" => LanguageHint::Known(CodeLanguage::Java),
        "jl" | "julia" => LanguageHint::Known(CodeLanguage::Julia),
        "sql" | "postgres" | "postgresql" | "sqlite" | "mysql" => {
            LanguageHint::Known(CodeLanguage::Sql)
        }
        "sh" | "bash" | "zsh" | "shell" | "console" => LanguageHint::Known(CodeLanguage::Shell),
        "json" | "jsonc" => LanguageHint::Known(CodeLanguage::Json),
        "yaml" | "yml" => LanguageHint::Known(CodeLanguage::Yaml),
        "toml" => LanguageHint::Known(CodeLanguage::Toml),
        "html" | "htm" | "xml" | "xhtml" | "svg" => LanguageHint::Known(CodeLanguage::Html),
        "css" | "scss" => LanguageHint::Known(CodeLanguage::Css),
        _ => LanguageHint::Auto,
    }
}

fn detect_from_content(source: &str) -> Option<CodeLanguage> {
    let trimmed = source.trim();
    if trimmed.is_empty() || looks_like_console_message(trimmed) {
        return None;
    }
    if let Some(shebang) = detect_shebang(trimmed) {
        return Some(shebang);
    }
    if looks_like_json(trimmed) {
        return Some(CodeLanguage::Json);
    }

    let scores = [
        (CodeLanguage::Stan, score_stan(trimmed)),
        (CodeLanguage::R, score_r(trimmed)),
        (CodeLanguage::Python, score_python(trimmed)),
        (CodeLanguage::Rust, score_rust(trimmed)),
        (CodeLanguage::TypeScript, score_typescript(trimmed)),
        (CodeLanguage::JavaScript, score_javascript(trimmed)),
        (CodeLanguage::Cpp, score_cpp(trimmed)),
        (CodeLanguage::C, score_c(trimmed)),
        (CodeLanguage::Go, score_go(trimmed)),
        (CodeLanguage::Java, score_java(trimmed)),
        (CodeLanguage::Julia, score_julia(trimmed)),
        (CodeLanguage::Sql, score_sql(trimmed)),
        (CodeLanguage::Shell, score_shell(trimmed)),
        (CodeLanguage::Html, score_html(trimmed)),
        (CodeLanguage::Css, score_css(trimmed)),
        (CodeLanguage::Toml, score_toml(trimmed)),
    ];

    let mut best: Option<(CodeLanguage, u32)> = None;
    let mut second = 0u32;
    for (lang, score) in scores {
        if score == 0 {
            continue;
        }
        match best {
            Some((_, best_score)) if score > best_score => {
                second = best_score;
                best = Some((lang, score));
            }
            Some((_, _)) => {
                second = second.max(score);
            }
            None => {
                best = Some((lang, score));
            }
        }
    }

    let (lang, best_score) = best?;
    // #NOTE: Require clear evidence so short console output or prose stays unhighlighted.
    if best_score >= 4 && best_score >= second + 2 {
        Some(lang)
    } else {
        None
    }
}

fn detect_shebang(trimmed: &str) -> Option<CodeLanguage> {
    let first_line = trimmed.lines().next()?;
    let rest = first_line.strip_prefix("#!")?;
    if rest.contains("python") {
        Some(CodeLanguage::Python)
    } else if rest.contains("Rscript") {
        Some(CodeLanguage::R)
    } else if rest.contains("bash") || rest.contains("zsh") || rest.ends_with("/sh") {
        Some(CodeLanguage::Shell)
    } else if rest.contains("node") {
        Some(CodeLanguage::JavaScript)
    } else {
        None
    }
}

fn looks_like_console_message(trimmed: &str) -> bool {
    let first = trimmed.lines().next().unwrap_or_default().trim_start();
    first.starts_with("Warning:")
        || first.starts_with("Error:")
        || first.starts_with("Informational Message:")
        || first.starts_with("Exception:")
        || first.starts_with("Chain ")
}

fn looks_like_json(trimmed: &str) -> bool {
    let starts_container = (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'));
    starts_container
        && trimmed.contains(':')
        && serde_json::from_str::<serde_json::Value>(trimmed).is_ok()
}

fn contains_word(haystack: &str, word: &str) -> bool {
    let bytes = haystack.as_bytes();
    let word_bytes = word.as_bytes();
    if word_bytes.is_empty() || word_bytes.len() > bytes.len() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(word) {
        let abs = start + pos;
        let left_ok = abs == 0 || !is_ident_byte(bytes[abs - 1]);
        let right_idx = abs + word_bytes.len();
        let right_ok = right_idx == bytes.len() || !is_ident_byte(bytes[right_idx]);
        if left_ok && right_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn score_stan(source: &str) -> u32 {
    let mut score = 0;
    for block in [
        "data {",
        "transformed data {",
        "parameters {",
        "transformed parameters {",
        "model {",
        "generated quantities {",
        "functions {",
    ] {
        if source.contains(block) {
            score += 5;
        }
    }
    if source.contains("target +=") {
        score += 5;
    }
    for suffix in [
        "_lpdf(",
        "_lpmf(",
        "_lccdf(",
        "_lcdf(",
        "_rng(",
        "inv_logit(",
    ] {
        if source.contains(suffix) {
            score += 4;
        }
    }
    for constraint in [
        "<lower=", "<upper=", "vector[", "matrix[", "array[", "simplex[",
    ] {
        if source.contains(constraint) {
            score += 3;
        }
    }
    if source.contains(" ~ ") && source.contains(';') {
        score += 3;
    }
    if contains_word(source, "real") && source.contains(';') {
        score += 2;
    }
    score
}

fn score_r(source: &str) -> u32 {
    let mut score = 0;
    if source.contains("<-") {
        score += 5;
    }
    if source.contains("%>%") || source.contains("|>") {
        score += 4;
    }
    if source.contains("function(") {
        score += 3;
    }
    for call in [
        "library(",
        "rnorm(",
        "rbinom(",
        "rpois(",
        "runif(",
        "data.frame(",
        "ggplot(",
        "brm(",
        "stan_glm(",
        "loo_compare(",
        "add_criterion(",
        "rep(",
        "c(",
    ] {
        if source.contains(call) {
            score += 3;
        }
    }
    if source
        .lines()
        .any(|line| line.trim_start().starts_with("> "))
    {
        score += 2;
    }
    if contains_word(source, "TRUE")
        || contains_word(source, "FALSE")
        || contains_word(source, "NA")
    {
        score += 2;
    }
    if source.contains(" ~ ") && !source.contains(';') {
        score += 2;
    }
    score
}

fn score_python(source: &str) -> u32 {
    let mut score = 0;
    if source.lines().any(|line| {
        let trimmed = line.trim_start();
        (trimmed.starts_with("def ") || trimmed.starts_with("async def ")) && trimmed.ends_with(':')
    }) {
        score += 5;
    }
    if source.lines().any(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with("from ") && trimmed.contains(" import ")
    }) {
        score += 5;
    }
    if source
        .lines()
        .any(|line| line.trim_start().starts_with("import "))
        && !source.contains(';')
    {
        score += 3;
    }
    if contains_word(source, "elif") || source.contains("self.") || source.contains("__init__") {
        score += 4;
    }
    if contains_word(source, "None")
        || contains_word(source, "True")
        || contains_word(source, "False")
    {
        score += 2;
    }
    score
}

fn score_rust(source: &str) -> u32 {
    let mut score = 0;
    if source.contains("fn ") && (source.contains("->") || source.contains("()")) {
        score += 5;
    }
    if source.contains("let mut ") || source.contains("pub fn ") || source.contains("impl ") {
        score += 5;
    }
    if source.contains("println!(") || source.contains("vec![") || source.contains("format!(") {
        score += 4;
    }
    if source.contains("::") && (source.contains("let ") || source.contains("match ")) {
        score += 3;
    }
    if contains_word(source, "Option")
        || contains_word(source, "Result")
        || contains_word(source, "usize")
    {
        score += 2;
    }
    score
}

fn score_typescript(source: &str) -> u32 {
    let mut score = 0;
    if source.contains("interface ")
        || source.contains("export type ")
        || source.contains("type ") && source.contains(" = ")
    {
        score += 4;
    }
    if source.contains(": string") || source.contains(": number") || source.contains(": boolean") {
        score += 5;
    }
    if source.contains("const ") || source.contains("=>") {
        score += 2;
    }
    score
}

fn score_javascript(source: &str) -> u32 {
    let mut score = 0;
    if source.contains("console.log(") || source.contains("document.querySelector") {
        score += 5;
    }
    if source.contains("const ") && source.contains("=>") {
        score += 4;
    }
    if source.contains("function ") && source.contains('{') {
        score += 3;
    }
    if source.contains("===") || source.contains("!==") {
        score += 3;
    }
    if source.contains("export default ") || source.contains("module.exports") {
        score += 4;
    }
    score
}

fn score_cpp(source: &str) -> u32 {
    let mut score = 0;
    if source.contains("std::")
        || source.contains("#include <iostream>")
        || source.contains("#include <vector>")
    {
        score += 6;
    }
    if contains_word(source, "nullptr")
        || contains_word(source, "template")
        || source.contains("cout <<")
    {
        score += 4;
    }
    score
}

fn score_c(source: &str) -> u32 {
    let mut score = 0;
    if source.contains("#include <stdio.h>") || source.contains("#include <stdlib.h>") {
        score += 6;
    }
    if source.contains("printf(") || source.contains("malloc(") || source.contains("int main(") {
        score += 4;
    }
    if source.contains("#include ") && !source.contains("std::") {
        score += 2;
    }
    score
}

fn score_go(source: &str) -> u32 {
    let mut score = 0;
    if source
        .lines()
        .any(|line| line.trim_start().starts_with("package "))
    {
        score += 4;
    }
    if source.contains("func ") && (source.contains(":=") || source.contains("fmt.")) {
        score += 5;
    }
    if source.contains("defer ") || source.contains("go func(") {
        score += 4;
    }
    score
}

fn score_java(source: &str) -> u32 {
    let mut score = 0;
    if source.contains("public static void main") || source.contains("System.out.print") {
        score += 6;
    }
    if source.contains("public class ") || source.contains("private final ") {
        score += 4;
    }
    score
}

fn score_julia(source: &str) -> u32 {
    let mut score = 0;
    if source.contains("function ") && contains_word(source, "end") && !source.contains('{') {
        score += 5;
    }
    if source.contains("::Float64")
        || source.contains("::Int64")
        || source.contains("println(") && contains_word(source, "end")
    {
        score += 4;
    }
    score
}

fn score_sql(source: &str) -> u32 {
    let upper = source.to_ascii_uppercase();
    let mut score = 0;
    if contains_word(&upper, "SELECT") && contains_word(&upper, "FROM") {
        score += 5;
    }
    if contains_word(&upper, "CREATE") && contains_word(&upper, "TABLE") {
        score += 5;
    }
    if contains_word(&upper, "WHERE")
        || contains_word(&upper, "JOIN")
        || contains_word(&upper, "GROUP")
    {
        score += 2;
    }
    score
}

fn score_shell(source: &str) -> u32 {
    let mut score = 0;
    let lines: Vec<&str> = source.lines().map(str::trim_start).collect();
    if lines.iter().any(|l| l.starts_with("$ ")) {
        score += 4;
    }
    if lines.iter().any(|l| {
        l.starts_with("export ")
            || l.starts_with("echo ")
            || l.starts_with("curl ")
            || l.starts_with("git ")
            || l.starts_with("cargo ")
    }) {
        score += 4;
    }
    if lines.iter().any(|l| *l == "fi" || *l == "done") {
        score += 3;
    }
    score
}

fn score_html(source: &str) -> u32 {
    if (source.starts_with('<') && source.contains("</") && source.ends_with('>'))
        || source.starts_with("<!DOCTYPE")
    {
        5
    } else {
        0
    }
}

fn score_css(source: &str) -> u32 {
    if source.contains('{')
        && source.contains('}')
        && (source.contains("font-size:")
            || source.contains("margin:")
            || source.contains("display:")
            || source.contains("background:"))
    {
        5
    } else {
        0
    }
}

fn score_toml(source: &str) -> u32 {
    let has_section = source.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.contains(' ')
    });
    let has_kv = source.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.starts_with('#') && trimmed.contains(" = ") && !trimmed.ends_with(';')
    });
    if has_section && has_kv { 4 } else { 0 }
}
