mod rows;
use rows::ImageSource;
pub use rows::{ImageLayout, ImageSlotPosition, TextLines};

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::document::links::{DisplayParagraph, project_paragraph};
use crate::document::text::{
    Paragraph, ParagraphRole, ParsedDocument, cell_width, clip_text, graphemes, python_whitespace,
    wrap_text,
};

#[derive(Clone, Copy, Debug)]
pub struct LayoutOptions {
    pub width: usize,
    pub starting_row: usize,
    pub image_rows: usize,
}

impl LayoutOptions {
    pub fn reader(width: usize, inline_images: bool) -> Self {
        // #NOTE: Match the reference reader's width-based inline slots without making image decoding affect reflow.
        let image_rows = if inline_images {
            (width / 4).clamp(3, 24)
        } else {
            1
        };
        Self {
            width,
            starting_row: 0,
            image_rows,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FontStyle {
    Normal,
    Bold,
    Italic,
    Code,
    CodeGutter,
    CodeKeyword,
    CodeType,
    CodeString,
    CodeNumber,
    CodeComment,
    CodeFunction,
    CodeOperator,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCell {
    pub content_id: String,
    pub start: usize,
    pub end: usize,
    pub row: usize,
    pub col: usize,
    pub width: usize,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleSpan {
    pub row: usize,
    pub col: usize,
    pub n_letters: usize,
    pub style: FontStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ParagraphStyle {
    pub row: usize,
    pub col: usize,
    pub n_letters: usize,
    pub style: FontStyle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MathSlot {
    pub row: usize,
    pub rows: usize,
    pub latex: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextLayout {
    pub content_id: String,
    pub text_lines: TextLines,
    pub source_cells: Vec<SourceCell>,
    pub formatting: Vec<StyleSpan>,
    pub image_maps: BTreeMap<usize, String>,
    pub math_slots: Vec<MathSlot>,
    pub code_rows: BTreeSet<usize>,
}

impl TextLayout {
    pub fn is_code_row(&self, row: usize) -> bool {
        self.code_rows.contains(&row)
    }

    pub fn cells_on_row(&self, row: usize) -> &[SourceCell] {
        let start = self.source_cells.partition_point(|cell| cell.row < row);
        let end = self.source_cells.partition_point(|cell| cell.row <= row);
        &self.source_cells[start..end]
    }

    pub fn row_for_offset(&self, offset: usize) -> usize {
        let index = self.source_cells.partition_point(|cell| cell.end <= offset);
        let text = self.source_cells.get(index);
        self.text_lines
            .image_layout()
            .source_row_before(offset, text.map(|cell| cell.start))
            .unwrap_or_else(|| {
                text.or_else(|| self.source_cells.last())
                    .map_or(0, |cell| cell.row)
            })
    }

    pub fn first_cell_from_row(&self, row: usize) -> Option<&SourceCell> {
        self.source_cells
            .get(self.source_cells.partition_point(|cell| cell.row < row))
    }
}

// #NOTE: Measure control-containing lines per grapheme so a stray control character cannot collapse width to zero and over-pad centered rows.
fn display_width(value: &str) -> usize {
    if value
        .chars()
        .any(|character| matches!(character, '\u{01}'..='\u{1f}' | '\u{7f}'..='\u{9f}'))
    {
        graphemes(value).into_iter().map(cell_width).sum()
    } else {
        cell_width(value)
    }
}

fn center(value: &str, width: usize) -> String {
    let fitted = if display_width(value) > width {
        clip_text(value, width)
    } else {
        value.into()
    };
    let margin = width.saturating_sub(display_width(&fitted));
    let left = margin / 2 + (margin & width & 1);
    format!("{}{fitted}{}", " ".repeat(left), " ".repeat(margin - left))
}

struct RenderedParagraph {
    lines: Vec<String>,
    prefix_width: usize,
}

fn centered_heading_lines(text: &str, width: usize) -> Vec<String> {
    let wrapped = wrap_text(text, width);
    if wrapped.is_empty() {
        return vec![" ".repeat(width / 2)];
    }
    wrapped
        .into_iter()
        .map(|line| {
            let leading = width.saturating_sub(display_width(&line)) / 2;
            format!("{}{line}", " ".repeat(leading))
        })
        .collect()
}

fn fits_prefixed_wrap(text: &str, inner_width: usize) -> bool {
    inner_width >= 2 || (inner_width == 1 && text.is_ascii())
}

fn indented_lines(text: &str, width: usize) -> RenderedParagraph {
    let inner_width = width.saturating_sub(3);
    if !fits_prefixed_wrap(text, inner_width) {
        return RenderedParagraph {
            lines: wrap_text(text, width),
            prefix_width: 0,
        };
    }
    RenderedParagraph {
        lines: wrap_text(text, inner_width)
            .into_iter()
            .map(|line| format!("   {line}"))
            .collect(),
        prefix_width: 3,
    }
}

fn bullet_lines(text: &str, width: usize) -> RenderedParagraph {
    let inner_width = width.saturating_sub(3);
    if !fits_prefixed_wrap(text, inner_width) {
        return RenderedParagraph {
            lines: wrap_text(text, width),
            prefix_width: 0,
        };
    }
    let wrapped = wrap_text(text, inner_width);
    RenderedParagraph {
        lines: wrapped
            .iter()
            .map(|line| {
                format!(
                    "{}{line}",
                    if Some(line) == wrapped.first() {
                        " - "
                    } else {
                        "   "
                    }
                )
            })
            .collect(),
        prefix_width: 3,
    }
}

fn paragraph_lines(
    paragraph: &Paragraph,
    text: &str,
    width: usize,
    inline_images: bool,
) -> RenderedParagraph {
    let mut rendered = match paragraph.role {
        ParagraphRole::Heading => RenderedParagraph {
            lines: centered_heading_lines(text, width),
            prefix_width: 0,
        },
        ParagraphRole::Indented => indented_lines(text, width),
        ParagraphRole::Bullet => bullet_lines(text, width),
        ParagraphRole::Code => {
            let block = crate::document::code::render_code_block(
                text,
                paragraph.code_language.as_deref(),
                width,
            );
            RenderedParagraph {
                lines: block.lines,
                prefix_width: block.prefix_bytes,
            }
        }
        ParagraphRole::Image => RenderedParagraph {
            lines: vec![center(text, width)],
            prefix_width: 0,
        },
        ParagraphRole::Math => math_lines(paragraph, text, width, inline_images),
        ParagraphRole::Table => RenderedParagraph {
            lines: paragraph.table.as_ref().map_or_else(
                || wrap_text(text, width),
                |table| crate::document::table::render_table(table, width).lines,
            ),
            prefix_width: 0,
        },
        ParagraphRole::Body => RenderedParagraph {
            lines: wrap_text(text, width),
            prefix_width: 0,
        },
    };
    rendered.lines.push(String::new());
    rendered
}

fn math_lines(
    paragraph: &Paragraph,
    text: &str,
    width: usize,
    inline_images: bool,
) -> RenderedParagraph {
    let raw = match paragraph.math_latex.as_deref() {
        Some(latex) => crate::document::math::render_display_unicode(latex, width),
        None => wrap_text(text, width),
    };
    let mut lines: Vec<String> = raw.into_iter().map(|line| center(&line, width)).collect();
    if lines.is_empty() {
        lines.push(String::new());
    }
    if inline_images {
        let target_rows = lines.len().clamp(3, 8);
        if lines.len() < target_rows {
            let pad = target_rows - lines.len();
            let top = pad / 2;
            let bottom = pad - top;
            let mut padded = Vec::with_capacity(target_rows);
            padded.resize(top, String::new());
            padded.extend(lines);
            padded.resize(target_rows, String::new());
            let _ = bottom;
            lines = padded;
        }
    }
    RenderedParagraph {
        lines,
        prefix_width: 0,
    }
}

struct CellMapping<'a> {
    content_id: &'a str,
    projection: &'a DisplayParagraph,
    rendered: &'a [String],
    starting_row: usize,
    indentation: usize,
}

fn map_cells(mapping: CellMapping<'_>) -> Vec<SourceCell> {
    let mut cells = Vec::new();
    let mut cursor = 0;
    for (row_index, line) in mapping.rendered.iter().enumerate() {
        let after_indent = line.get(mapping.indentation..).unwrap_or_default();
        let fragment = after_indent.trim_matches(python_whitespace);
        if fragment.is_empty() {
            continue;
        }
        let Some(location) = mapping.projection.text[cursor..]
            .find(fragment)
            .map(|index| cursor + index)
        else {
            continue;
        };
        let fragment_col = after_indent
            .find(fragment)
            .map_or(mapping.indentation, |offset| mapping.indentation + offset);
        let mut col = cell_width(&line[..fragment_col]);
        let mut position = mapping.projection.text[..location].chars().count();
        for cluster in graphemes(fragment) {
            let count = cluster.chars().count();
            let width = cell_width(cluster);
            let first = &mapping.projection.ranges[position];
            let last = &mapping.projection.ranges[position + count - 1];
            cells.push(SourceCell {
                content_id: mapping.content_id.into(),
                start: first.start,
                end: last.end,
                row: mapping.starting_row + row_index,
                col,
                width,
                text: cluster.into(),
            });
            position += count;
            col += width;
        }
        cursor = location + fragment.len();
    }
    cells
}

fn wrapped_styles(
    lines: &[String],
    span: ParagraphStyle,
    starting_row: usize,
    left: usize,
) -> Vec<StyleSpan> {
    let start = span.col;
    let end = start + span.n_letters;
    let mut previous = 0;
    let mut result = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let length = line.chars().count() + 1;
        let current = previous + length;
        let contains_start = (previous..current).contains(&start);
        let contains_end = (previous..current).contains(&end);
        let values = if contains_start && contains_end {
            Some((start - previous + left, span.n_letters))
        } else if contains_start {
            Some((start - previous + left, current - start - 1))
        } else if contains_end {
            Some((left, end - previous + 1))
        } else if (start..end).contains(&previous) && (start..end).contains(&current) {
            Some((left, length - 1))
        } else {
            None
        };
        if let Some((col, n_letters)) = values {
            result.push(StyleSpan {
                row: starting_row + index,
                col,
                n_letters,
                style: span.style,
            });
        }
        if previous > end {
            break;
        }
        previous = current;
    }
    result
}

struct LayoutDraft {
    content_id: String,
    text_lines: Vec<String>,
    source_cells: Vec<SourceCell>,
    formatting: Vec<StyleSpan>,
    image_maps: BTreeMap<usize, String>,
    image_sources: Vec<ImageSource>,
    math_slots: Vec<MathSlot>,
    code_rows: BTreeSet<usize>,
}

impl LayoutDraft {
    fn finish(mut self, options: LayoutOptions) -> TextLayout {
        let images = ImageLayout::new(self.image_sources, options.image_rows);
        for cell in &mut self.source_cells {
            cell.row = images.display_row(cell.row);
        }
        for span in &mut self.formatting {
            span.row = images.display_row(span.row);
        }
        let image_maps = self
            .image_maps
            .into_iter()
            .map(|(row, path)| (images.display_row(row), path))
            .collect();
        for slot in &mut self.math_slots {
            slot.row = images.display_row(slot.row);
        }
        let code_rows = self
            .code_rows
            .into_iter()
            .map(|row| images.display_row(row))
            .collect();
        TextLayout {
            content_id: self.content_id,
            text_lines: TextLines::new(self.text_lines, images, options.starting_row),
            source_cells: self.source_cells,
            formatting: self.formatting,
            image_maps,
            math_slots: self.math_slots,
            code_rows,
        }
    }
}

struct BlockStyle {
    line: usize,
    col_chars: usize,
    len_chars: usize,
    style: FontStyle,
}

pub fn layout_document(document: &ParsedDocument, options: LayoutOptions) -> TextLayout {
    let mut layout = LayoutDraft {
        content_id: document.source.content_id.clone(),
        text_lines: Vec::new(),
        source_cells: Vec::new(),
        formatting: Vec::new(),
        image_maps: BTreeMap::new(),
        image_sources: Vec::new(),
        math_slots: Vec::new(),
        code_rows: BTreeSet::new(),
    };
    let inline_images = options.image_rows > 1;
    for (index, paragraph) in document.paragraphs.iter().enumerate() {
        if document.suppressed_images.binary_search(&index).is_ok() {
            continue;
        }
        let projection = project_paragraph(
            &paragraph.text,
            paragraph.source_start,
            &document.semantics.citations,
        );
        let (lines, prefix_width, block_styles, code_line_count) = if paragraph.role
            == ParagraphRole::Table
            && let Some(table) = paragraph.table.as_ref()
        {
            let mut rendered = crate::document::table::render_table(table, options.width);
            let styles = rendered
                .styles
                .into_iter()
                .map(|span| BlockStyle {
                    line: span.line,
                    col_chars: span.col_chars,
                    len_chars: span.len_chars,
                    style: span.style,
                })
                .collect();
            rendered.lines.push(String::new());
            (rendered.lines, 0, styles, 0)
        } else if paragraph.role == ParagraphRole::Code {
            let mut rendered = crate::document::code::render_code_block(
                &projection.text,
                paragraph.code_language.as_deref(),
                options.width,
            );
            let code_line_count = rendered.lines.len();
            let styles = rendered
                .styles
                .into_iter()
                .map(|span| BlockStyle {
                    line: span.line,
                    col_chars: span.col_chars,
                    len_chars: span.len_chars,
                    style: span.style,
                })
                .collect();
            rendered.lines.push(String::new());
            (
                rendered.lines,
                rendered.prefix_bytes,
                styles,
                code_line_count,
            )
        } else {
            let rendered =
                paragraph_lines(paragraph, &projection.text, options.width, inline_images);
            (rendered.lines, rendered.prefix_width, Vec::new(), 0)
        };
        let first_row = options.starting_row + layout.text_lines.len();
        if paragraph.role == ParagraphRole::Heading {
            layout
                .formatting
                .extend(lines.iter().enumerate().map(|(row, line)| StyleSpan {
                    row: first_row + row,
                    col: 0,
                    n_letters: line.chars().count(),
                    style: FontStyle::Bold,
                }));
        } else if paragraph.role == ParagraphRole::Image {
            if let Some(path) = &paragraph.image_path {
                layout.image_maps.insert(first_row, path.clone());
                layout.image_sources.push(ImageSource {
                    start: paragraph.source_start,
                    end: paragraph.source_start + paragraph.text.chars().count(),
                    original_row: first_row,
                });
            }
            layout.formatting.push(StyleSpan {
                row: first_row,
                col: 0,
                n_letters: lines[0].chars().count(),
                style: FontStyle::Bold,
            });
        } else if paragraph.role == ParagraphRole::Math
            && let Some(latex) = &paragraph.math_latex
        {
            // Exclude the trailing paragraph separator blank line from the math image slot.
            let slot_rows = lines.len().saturating_sub(1).max(1);
            layout.math_slots.push(MathSlot {
                row: first_row,
                rows: slot_rows,
                latex: latex.clone(),
            });
        } else if matches!(paragraph.role, ParagraphRole::Table | ParagraphRole::Code) {
            if paragraph.role == ParagraphRole::Code {
                layout
                    .code_rows
                    .extend(first_row..first_row + code_line_count);
            }
            layout
                .formatting
                .extend(block_styles.into_iter().map(|span| StyleSpan {
                    row: first_row + span.line,
                    col: span.col_chars,
                    n_letters: span.len_chars,
                    style: span.style,
                }));
        }
        if !matches!(
            paragraph.role,
            ParagraphRole::Image | ParagraphRole::Math | ParagraphRole::Table
        ) {
            layout.source_cells.extend(map_cells(CellMapping {
                content_id: &document.source.content_id,
                projection: &projection,
                rendered: &lines,
                starting_row: first_row,
                indentation: prefix_width,
            }));
        }
        if paragraph.role != ParagraphRole::Code {
            for span in document.styles.iter().filter(|span| span.row == index) {
                let start = projection.display_offset(paragraph.source_start + span.col);
                let end =
                    projection.display_offset(paragraph.source_start + span.col + span.n_letters);
                layout.formatting.extend(wrapped_styles(
                    &lines,
                    ParagraphStyle {
                        row: index,
                        col: start,
                        n_letters: end.saturating_sub(start),
                        style: span.style,
                    },
                    first_row,
                    prefix_width,
                ));
            }
        }
        layout.text_lines.extend(lines);
    }
    layout.text_lines.push(center("***", options.width));
    layout.finish(options)
}
