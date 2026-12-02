use ers::document::code::{CodeLanguage, render_code_block, resolve_language};
use ers::document::layout::{FontStyle, LayoutOptions, layout_document};
use ers::document::text::{ParagraphRole, cell_width, parse_document};

#[test]
fn auto_detects_common_languages_and_skips_console_output() {
    let r_code = r#"expt <- function(n_players=26, p=0.5) {
  shots <- rbinom(100, 1, p)
  mean(shots)
}"#;
    assert_eq!(resolve_language(None, r_code), Some(CodeLanguage::R));

    let stan_code = r#"data {
  int N;
  vector[N] y;
}
parameters {
  real theta;
  real<lower=0> sigma;
}
model {
  y ~ normal(theta, sigma);
}"#;
    assert_eq!(resolve_language(None, stan_code), Some(CodeLanguage::Stan));

    let py_code = r#"from pathlib import Path

def load_items(path):
    return [p.name for p in Path(path).iterdir() if p.is_file()]"#;
    assert_eq!(resolve_language(None, py_code), Some(CodeLanguage::Python));

    let rust_code = r#"pub fn sum(values: &[i32]) -> i32 {
    let mut total = 0;
    for value in values {
        total += value;
    }
    total
}"#;
    assert_eq!(resolve_language(None, rust_code), Some(CodeLanguage::Rust));

    let warning = "Warning: 1580 of 4000 (40.0%) transitions ended with a divergence.\nSee https://mc-stan.org/misc/warnings for details.";
    assert_eq!(resolve_language(None, warning), None);

    let plain_override = resolve_language(Some("plaintext"), rust_code);
    assert_eq!(plain_override, None);

    let explicit = resolve_language(
        Some("language-sql"),
        "SELECT id FROM users WHERE active = 1",
    );
    assert_eq!(explicit, Some(CodeLanguage::Sql));
}

#[test]
fn parses_bare_pre_pre_code_inline_code_and_list_nested_code() {
    let html = r#"
<p>Call <code>loo_compare(a, b)</code> before inspecting the model.</p>
<pre>
vector[N] log_lik;
for (n in 1:N) {
  log_lik[n] = normal_lpdf(y[n] | mu, sigma);
}
</pre>
<ul>
  <li>
    <p>Consider the following Stan program:</p>
    <pre><code class="language-stan">
parameters {
  real x;
}
model {
  x ~ normal(0, 1);
}
    </code></pre>
  </li>
</ul>
"#;
    let parsed = parse_document("chapter.xhtml", html).unwrap();
    let code_paragraphs: Vec<_> = parsed
        .paragraphs
        .iter()
        .filter(|paragraph| paragraph.role == ParagraphRole::Code)
        .collect();
    assert_eq!(code_paragraphs.len(), 2);
    assert!(code_paragraphs[0].text.starts_with("vector[N] log_lik;"));
    assert!(!code_paragraphs[0].text.starts_with('\n'));
    assert!(!code_paragraphs[0].text.ends_with('\n'));
    assert_eq!(code_paragraphs[1].code_language.as_deref(), Some("stan"));
    assert!(code_paragraphs[1].text.contains("  real x;"));

    let layout = layout_document(&parsed, LayoutOptions::reader(60, false));
    assert!(
        layout
            .formatting
            .iter()
            .any(|span| span.style == FontStyle::Code),
        "inline <code> must emit FontStyle::Code"
    );
    assert!(
        !layout.code_rows.is_empty(),
        "code blocks must record code_rows for background tinting"
    );
    for &row in &layout.code_rows {
        assert!(
            layout.text_lines[row].starts_with("│ "),
            "code row {row} must start with left accent bar: {:?}",
            layout.text_lines[row]
        );
        assert!(
            layout.formatting.iter().any(|span| span.row == row
                && span.col == 0
                && span.style == FontStyle::CodeGutter),
            "code row {row} must style its left accent bar"
        );
    }
    assert!(
        layout
            .formatting
            .iter()
            .any(|span| span.style == FontStyle::CodeKeyword),
        "Stan code block must receive keyword syntax highlighting"
    );
}

#[test]
fn hidden_pagebreak_inside_pre_does_not_leak_into_code_and_preserves_page_reference() {
    let html = r#"<pre><code id="code10_1">
for (j in 1:n_players) {
shots &#x003C;- rbinom(n_shots, 1, p)
<span id="p184" aria-labelledby="xp184" epub:type="pagebreak" role="doc-pagebreak"><span id="xp184" hidden="hidden">184</span></span>shots_before &#x003C;- shots[1:3]
}
</code></pre>"#;
    let parsed = parse_document("ch10.xhtml", html).unwrap();
    let code = parsed
        .paragraphs
        .iter()
        .find(|paragraph| paragraph.role == ParagraphRole::Code)
        .expect("code paragraph must exist");
    assert!(
        !code.text.contains("184"),
        "hidden pagebreak number leaked into code: {:?}",
        code.text
    );
    assert!(code.text.contains("shots_before <- shots[1:3]"));
    assert!(
        parsed
            .references
            .pages
            .iter()
            .any(|page| page.label.as_deref() == Some("184")),
        "pagebreak reference label must still be recorded: {:?}",
        parsed.references.pages
    );
}

#[test]
fn links_inside_pre_keep_exact_canonical_offsets_and_labels() {
    let html = r#"<pre><code id="code12_5">
Warning: 1580 transitions ended with a divergence.
See <a href="https://mc-stan.org/misc/warnings">https://mc-stan.org/misc/warnings</a> for details.
</code></pre>"#;
    let parsed = parse_document("ch12.xhtml", html).unwrap();
    assert_eq!(parsed.semantics.links.len(), 1);
    let link = &parsed.semantics.links[0];
    assert_eq!(link.href, "https://mc-stan.org/misc/warnings");
    assert_eq!(link.label, "https://mc-stan.org/misc/warnings");
    let slice: String = parsed
        .source
        .text
        .chars()
        .skip(link.start)
        .take(link.end - link.start)
        .collect();
    assert_eq!(slice, "https://mc-stan.org/misc/warnings");

    let layout = layout_document(&parsed, LayoutOptions::reader(60, false));
    assert!(
        layout
            .source_cells
            .iter()
            .any(|cell| cell.start == link.start && cell.text == "h"),
        "source cells inside code must align with link offsets"
    );
}

#[test]
fn code_block_wrapping_preserves_indentation_blank_lines_and_bounds() {
    let source = "fn demo() {\n    let value = \"hello\";\n\n    very_long_function_call(alpha, beta, gamma, delta);\n}";
    for width in [4, 8, 16, 32, 80] {
        let rendered = render_code_block(source, Some("rust"), width);
        assert!(
            rendered.lines.len() >= 5,
            "blank line and all logical lines must survive at width {width}"
        );
        for line in &rendered.lines {
            assert!(
                cell_width(line) <= width,
                "width={width} exceeded by {line:?}"
            );
        }
    }
    let wide = render_code_block(source, Some("rust"), 80);
    assert_eq!(wide.lines[0], "│ fn demo() {");
    assert_eq!(wide.lines[1], "│     let value = \"hello\";");
    assert_eq!(wide.lines[2], "│ ");
    assert_eq!(wide.language, Some(CodeLanguage::Rust));
    assert!(
        wide.styles
            .iter()
            .any(|span| span.line == 1 && span.style == FontStyle::CodeString)
    );
}

#[test]
fn code_rows_remap_after_inline_image_slots() {
    let html = r#"<img src="fig.png" alt="fig"><pre><code class="language-r">x <- 1
y <- 2</code></pre>"#;
    let parsed = parse_document("ch.xhtml", html).unwrap();
    let layout = layout_document(&parsed, LayoutOptions::reader(40, true));
    let image_height = layout.text_lines.image_layout().height();
    assert!(image_height > 1);
    assert_eq!(layout.code_rows.len(), 2);
    for &row in &layout.code_rows {
        assert!(
            row >= image_height,
            "code row {row} must be shifted below inline image slot height {image_height}"
        );
        assert!(layout.text_lines[row].starts_with("│ "));
    }
}

#[test]
#[ignore]
fn audit_gelman_bayesian_workflow_epub() {
    use std::collections::BTreeMap;
    use std::path::Path;
    let path = Path::new(
        "/Users/futurisold/Zotero/storage/F3XV96GV/Gelman et al. - 2026 - Bayesian Workflow First Edition.epub",
    );
    let mut book = ers::book::Book::open(path.to_path_buf()).expect("open Gelman EPUB");
    let contents: Vec<String> = book.contents().to_vec();
    let mut total_code_blocks = 0usize;
    let mut total_inline_code = 0usize;
    let mut lang_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut leaked_pagebreaks = 0usize;

    for content_id in &contents {
        let html = book.raw_text(content_id).expect("read chapter");
        let parsed = parse_document(content_id, &html).expect("parse chapter");
        for paragraph in &parsed.paragraphs {
            if paragraph.role == ParagraphRole::Code {
                total_code_blocks += 1;
                if paragraph.text.contains("184shots_before")
                    || paragraph.text.contains("203variable")
                {
                    leaked_pagebreaks += 1;
                }
                let detected =
                    resolve_language(paragraph.code_language.as_deref(), &paragraph.text);
                let key = detected.map_or_else(|| "Plain".into(), |lang| format!("{lang:?}"));
                *lang_counts.entry(key).or_default() += 1;
            }
        }
        for width in [40usize, 80] {
            let layout = layout_document(&parsed, LayoutOptions::reader(width, false));
            total_inline_code += layout
                .formatting
                .iter()
                .filter(|span| span.style == FontStyle::Code)
                .count();
            for (row, line) in layout.text_lines.iter().enumerate() {
                assert!(
                    cell_width(line) <= width,
                    "{content_id} width={width} row={row} overflowed: {line:?}"
                );
            }
        }
    }
    println!("total_code_blocks={total_code_blocks}");
    println!("leaked_pagebreaks={leaked_pagebreaks}");
    println!("inline_code_spans_across_widths={total_inline_code}");
    println!("detected_languages={lang_counts:?}");
    assert_eq!(total_code_blocks, 298);
    assert_eq!(leaked_pagebreaks, 0);
}
