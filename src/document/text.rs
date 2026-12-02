mod references;
mod wrapping;
use crate::document::DocumentReferences;
use references::ReferenceMetadata;

pub use wrapping::{cell_width, clip_text, graphemes, wrap_text};

use percent_encoding::percent_decode_str;

use crate::document::SourceDocument;
use crate::document::html::unescape_html;
use crate::document::html::{HtmlTag, HtmlToken, HtmlTokenizer};
use crate::document::layout::{FontStyle, ParagraphStyle};
use crate::document::links::{CharacterPosition, DocumentSemantics, LinkMetadata, TextMark};
use crate::document::math::{
    MathMlAttrs, MathMlBuilder, format_html_subscript, format_html_superscript,
    is_standalone_display_candidate, render_inline_unicode,
};
use crate::document::table::{CellAlign, TableCell, TableData, TableRow};
use crate::{Error, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParagraphRole {
    #[default]
    Body,
    Heading,
    Indented,
    Bullet,
    Code,
    Image,
    Math,
    Table,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paragraph {
    pub text: String,
    pub raw_text: String,
    pub source_start: usize,
    pub role: ParagraphRole,
    pub image_path: Option<String>,
    pub math_latex: Option<String>,
    pub table: Option<TableData>,
    pub code_language: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedDocument {
    pub source: SourceDocument,
    pub paragraphs: Vec<Paragraph>,
    pub semantics: DocumentSemantics,
    pub references: DocumentReferences,
    pub(crate) styles: Vec<ParagraphStyle>,
    pub(crate) suppressed_images: Vec<usize>,
}

#[derive(Default)]
struct ParagraphFlags {
    heading: bool,
    indented: bool,
    bullet: bool,
    code: bool,
    math: bool,
    table: bool,
}

#[derive(Default)]
struct RawParagraph {
    text: String,
    flags: ParagraphFlags,
    image_path: Option<String>,
    math_latex: Option<String>,
    table: Option<TableData>,
    code_language: Option<String>,
    has_prose: bool,
    suppress_image: bool,
}

#[derive(PartialEq, Eq)]
enum ImagePlatform {
    Epub,
    Amazon,
}

// #NOTE: Adjacent EPUB/Amazon variants of the same asset retain both source markers but share one displayed image.
struct ImageVariant {
    group: String,
    platform: ImagePlatform,
    path: String,
}

impl ImageVariant {
    fn from_tag(tag: &HtmlTag, path: &str) -> Option<Self> {
        let classes = tag
            .attributes
            .iter()
            .find(|attribute| attribute.name == "class")?
            .value
            .as_deref()?;
        classes.split_whitespace().find_map(|class| {
            let (group, platform) = if let Some(group) = class.strip_suffix("-epub") {
                (group, ImagePlatform::Epub)
            } else {
                let group = class.strip_suffix("-amzn")?;
                (group, ImagePlatform::Amazon)
            };
            Some(Self {
                group: group.into(),
                platform,
                path: path.into(),
            })
        })
    }

    fn is_alternative_to(&self, previous: &Self) -> bool {
        self.group == previous.group
            && self.path == previous.path
            && self.platform != previous.platform
    }
}

impl RawParagraph {
    fn role(&self) -> ParagraphRole {
        if self.flags.heading {
            ParagraphRole::Heading
        } else if self.flags.code {
            ParagraphRole::Code
        } else if self.flags.indented {
            ParagraphRole::Indented
        } else if self.flags.bullet {
            ParagraphRole::Bullet
        } else if self.image_path.is_some() {
            ParagraphRole::Image
        } else if self.flags.math {
            ParagraphRole::Math
        } else if self.flags.table {
            ParagraphRole::Table
        } else {
            ParagraphRole::Body
        }
    }
}

struct MathCapture {
    display: bool,
    alttext: Option<String>,
    tex_annotation: String,
    mathml_text: String,
    mathml: MathMlBuilder,
    depth: usize,
    annotation_depth: usize,
    tex_annotation_depth: usize,
}

struct CapturedTableMath {
    latex: String,
    rendered: String,
    display: bool,
}

struct CapturedCellMeta {
    math_blocks: Vec<CapturedTableMath>,
    non_math_text: String,
    anchors: Vec<String>,
}

struct ActiveTableCell {
    text: String,
    non_math_text: String,
    math_blocks: Vec<CapturedTableMath>,
    anchors: Vec<String>,
    colspan: usize,
    rowspan: usize,
    align: CellAlign,
    is_header: bool,
    is_bold: bool,
    border_top: bool,
    border_bottom: bool,
    bold_depth: usize,
}

struct ActiveTableRow {
    cells: Vec<TableCell>,
    cell_metas: Vec<CapturedCellMeta>,
    current_cell: Option<ActiveTableCell>,
    in_thead: bool,
    border_top: bool,
    border_bottom: bool,
}

struct TableCapture {
    is_ltx_tabular: bool,
    nested_depth: usize,
    in_thead: bool,
    in_caption: bool,
    caption: String,
    rows: Vec<TableRow>,
    row_metas: Vec<Vec<CapturedCellMeta>>,
    pending_anchors: Vec<String>,
    current_row: Option<ActiveTableRow>,
    hidden_depth: usize,
}

struct FinishedTable {
    data: TableData,
    row_metas: Vec<Vec<CapturedCellMeta>>,
    pending_anchors: Vec<String>,
    is_data_table: bool,
    is_equation_layout: bool,
}

impl TableCapture {
    fn new(is_ltx_tabular: bool) -> Self {
        Self {
            is_ltx_tabular,
            nested_depth: 0,
            in_thead: false,
            in_caption: false,
            caption: String::new(),
            rows: Vec::new(),
            row_metas: Vec::new(),
            pending_anchors: Vec::new(),
            current_row: None,
            hidden_depth: 0,
        }
    }

    fn record_anchor(&mut self, fragment: &str) {
        if fragment.is_empty() {
            return;
        }
        if let Some(row) = self.current_row.as_mut()
            && let Some(cell) = row.current_cell.as_mut()
        {
            cell.anchors.push(fragment.to_owned());
        } else {
            self.pending_anchors.push(fragment.to_owned());
        }
    }

    fn finish_cell(&mut self) {
        if let Some(row) = self.current_row.as_mut()
            && let Some(cell) = row.current_cell.take()
        {
            row.border_top |= cell.border_top;
            row.border_bottom |= cell.border_bottom;
            row.cells.push(TableCell {
                text: cell.text.trim().to_owned(),
                colspan: cell.colspan,
                rowspan: cell.rowspan,
                align: cell.align,
                is_header: cell.is_header,
                is_bold: cell.is_bold,
                border_top: cell.border_top,
                border_bottom: cell.border_bottom,
            });
            row.cell_metas.push(CapturedCellMeta {
                math_blocks: cell.math_blocks,
                non_math_text: cell.non_math_text.trim().to_owned(),
                anchors: cell.anchors,
            });
        }
    }

    fn finish_row(&mut self) {
        self.finish_cell();
        if let Some(row) = self.current_row.take()
            && !row.cells.is_empty()
        {
            self.rows.push(TableRow {
                cells: row.cells,
                in_thead: row.in_thead,
                border_top: row.border_top,
                border_bottom: row.border_bottom,
            });
            self.row_metas.push(row.cell_metas);
        }
    }

    fn push_text(&mut self, text: &str) {
        self.push_text_inner(text, false);
    }

    fn push_math(&mut self, latex: Option<String>, rendered: String, display: bool) {
        self.push_text_inner(&rendered, true);
        if let Some(latex) = latex
            && let Some(row) = self.current_row.as_mut()
            && let Some(cell) = row.current_cell.as_mut()
        {
            cell.math_blocks.push(CapturedTableMath {
                latex,
                rendered,
                display,
            });
        }
    }

    fn push_text_inner(&mut self, text: &str, is_math: bool) {
        if text.is_empty() {
            return;
        }
        if self.in_caption {
            self.caption.push_str(text);
            return;
        }
        if let Some(row) = self.current_row.as_mut()
            && let Some(cell) = row.current_cell.as_mut()
        {
            if cell.text.is_empty() {
                cell.text
                    .push_str(text.trim_start_matches(python_whitespace));
            } else {
                cell.text.push_str(text);
            }
            if !is_math {
                if cell.non_math_text.is_empty() {
                    cell.non_math_text
                        .push_str(text.trim_start_matches(python_whitespace));
                } else {
                    cell.non_math_text.push_str(text);
                }
            }
            if cell.bold_depth > 0 && text.chars().any(|c| !python_whitespace(c)) {
                cell.is_bold = true;
            }
        }
    }

    fn finish(mut self) -> FinishedTable {
        self.finish_row();
        let caption = self.caption.trim().to_owned();
        let data = TableData {
            caption: (!caption.is_empty()).then_some(caption),
            rows: self.rows,
        };
        let max_cols = data
            .rows
            .iter()
            .map(|row| row.cells.iter().map(|c| c.colspan.max(1)).sum::<usize>())
            .max()
            .unwrap_or(0);
        let has_header = data
            .rows
            .iter()
            .any(|row| row.in_thead || row.cells.iter().any(|c| c.is_header));
        let is_data_table = max_cols >= 2
            && (data.rows.len() >= 2
                || has_header
                || self.is_ltx_tabular
                || data.caption.is_some());
        let is_equation_layout = is_equation_layout_table(
            &self.row_metas,
            is_data_table,
            has_header,
            self.is_ltx_tabular,
            data.caption.is_some(),
        );
        FinishedTable {
            data,
            row_metas: self.row_metas,
            pending_anchors: self.pending_anchors,
            is_data_table,
            is_equation_layout,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScriptKind {
    Sup,
    Sub,
}

struct ActiveScript {
    kind: ScriptKind,
    paragraph_index: usize,
    byte_start: usize,
}

struct DocumentParser {
    paragraphs: Vec<RawParagraph>,
    flags: ParagraphFlags,
    hidden: bool,
    hidden_element_depth: usize,
    metadata: LinkMetadata,
    references: ReferenceMetadata,
    italics: Vec<TextMark>,
    bold: Vec<TextMark>,
    inline_code: Vec<TextMark>,
    image_variant: Option<ImageVariant>,
    math_container_depth: usize,
    display_container_depth: usize,
    skip_depth: usize,
    script_stack: Vec<ActiveScript>,
    ltx_note_depth: usize,
    ltx_footnotetext_depth: usize,
    ltx_note_content_depth: usize,
    math_capture: Option<MathCapture>,
    table_capture: Option<TableCapture>,
}

impl DocumentParser {
    fn new() -> Self {
        Self {
            paragraphs: vec![RawParagraph::default()],
            flags: ParagraphFlags::default(),
            hidden: false,
            hidden_element_depth: 0,
            metadata: LinkMetadata::default(),
            references: ReferenceMetadata::default(),
            italics: Vec::new(),
            bold: Vec::new(),
            inline_code: Vec::new(),
            image_variant: None,
            math_container_depth: 0,
            display_container_depth: 0,
            skip_depth: 0,
            script_stack: Vec::new(),
            ltx_note_depth: 0,
            ltx_footnotetext_depth: 0,
            ltx_note_content_depth: 0,
            math_capture: None,
            table_capture: None,
        }
    }

    fn current(&mut self) -> &mut RawParagraph {
        self.paragraphs
            .last_mut()
            .expect("The parser always retains its first paragraph")
    }

    fn blank(&mut self) {
        self.paragraphs.push(RawParagraph::default());
    }

    fn position(&self) -> CharacterPosition {
        CharacterPosition {
            row: self.paragraphs.len() - 1,
            col: self
                .paragraphs
                .last()
                .map_or(0, |paragraph| paragraph.text.chars().count()),
        }
    }

    fn start(&mut self, tag: &HtmlTag) -> Result<()> {
        let opens_scope = !tag.self_closing && !is_void_html_tag(&tag.name);
        if opens_scope {
            if self.math_container_depth > 0 {
                self.math_container_depth += 1;
            } else if is_math_container(tag) {
                self.math_container_depth = 1;
            }
            if self.display_container_depth > 0 {
                self.display_container_depth += 1;
            } else if is_display_math_container(tag) {
                self.display_container_depth = 1;
            }
        }
        if self.skip_depth > 0 {
            if opens_scope {
                self.skip_depth += 1;
            }
            return Ok(());
        }
        if self.hidden_element_depth > 0 {
            if opens_scope {
                self.hidden_element_depth += 1;
            }
            return Ok(());
        }
        if has_hidden_attr(tag) {
            if opens_scope {
                self.hidden_element_depth = 1;
            }
            return Ok(());
        }
        if self.math_container_depth > 0 && is_visual_math_duplicate(tag) {
            if opens_scope {
                self.skip_depth = 1;
            }
            return Ok(());
        }
        // #NOTE: LaTeXML footnotes duplicate the mark and label inside .ltx_note_content, and footnotetext uses a dummy 0 mark.
        if self.ltx_note_content_depth > 0 && is_ltx_note_duplicate(tag) {
            if opens_scope {
                self.skip_depth = 1;
            }
            return Ok(());
        }
        if self.ltx_footnotetext_depth > 0 && has_class(tag, "ltx_note_mark") {
            if opens_scope {
                self.skip_depth = 1;
            }
            return Ok(());
        }
        if opens_scope {
            if self.ltx_note_depth > 0 {
                self.ltx_note_depth += 1;
            } else if has_class(tag, "ltx_note") {
                self.ltx_note_depth = 1;
            }
            if self.ltx_footnotetext_depth > 0 {
                self.ltx_footnotetext_depth += 1;
            } else if has_class(tag, "ltx_role_footnotetext") {
                if !self.current().text.is_empty() {
                    self.blank();
                }
                self.ltx_footnotetext_depth = 1;
            }
            if self.ltx_note_content_depth > 0 {
                self.ltx_note_content_depth += 1;
            } else if has_class(tag, "ltx_note_content") {
                if self.ltx_footnotetext_depth == 0 {
                    if !self.current().text.is_empty() && !self.current().text.ends_with(' ') {
                        self.current().text.push(' ');
                    }
                    self.current().text.push('[');
                }
                self.ltx_note_content_depth = 1;
            }
        }
        if let Some(capture) = self.math_capture.as_mut() {
            if opens_scope {
                capture.depth += 1;
                if capture.tex_annotation_depth > 0 {
                    capture.tex_annotation_depth += 1;
                } else if is_tex_annotation_tag(tag) {
                    capture.tex_annotation_depth = 1;
                }
                if capture.annotation_depth > 0 {
                    capture.annotation_depth += 1;
                } else if matches!(local_tag_name(&tag.name), "annotation" | "annotation-xml") {
                    capture.annotation_depth = 1;
                } else {
                    capture
                        .mathml
                        .start_element(&tag.name, extract_mathml_attrs(tag), false);
                }
            } else if capture.annotation_depth == 0 {
                capture
                    .mathml
                    .start_element(&tag.name, extract_mathml_attrs(tag), true);
            }
            return Ok(());
        }
        if !self.hidden && local_tag_name(&tag.name) == "math" {
            let display = self.display_container_depth > 0
                || attr_value(tag, "display").is_some_and(|v| v.eq_ignore_ascii_case("block"));
            let alttext = attr_value(tag, "alttext")
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned);
            if opens_scope {
                let mut mathml = MathMlBuilder::new();
                mathml.start_element(&tag.name, extract_mathml_attrs(tag), false);
                self.math_capture = Some(MathCapture {
                    display,
                    alttext,
                    tex_annotation: String::new(),
                    mathml_text: String::new(),
                    mathml,
                    depth: 1,
                    annotation_depth: 0,
                    tex_annotation_depth: 0,
                });
            } else if let Some(latex) = alttext {
                self.emit_math(Some(latex), String::new(), display);
            }
            return Ok(());
        }
        if !self.hidden
            && self.script_stack.is_empty()
            && self.table_capture.is_none()
            && tag.name == "table"
            && opens_scope
            && !is_equation_table(tag)
        {
            let position = self.position();
            self.references.start(tag, position)?;
            self.metadata.start(tag, position);
            self.table_capture = Some(TableCapture::new(has_class(tag, "ltx_tabular")));
            return Ok(());
        }
        if let Some(table) = self.table_capture.as_mut() {
            if table.hidden_depth > 0 {
                if opens_scope {
                    table.hidden_depth += 1;
                }
                return Ok(());
            }
            match tag.name.as_str() {
                "script" | "style" | "head" if opens_scope => {
                    table.hidden_depth = 1;
                }
                "table" if opens_scope => {
                    table.nested_depth += 1;
                }
                "caption" if table.nested_depth == 0 && opens_scope => {
                    table.in_caption = true;
                }
                "thead" if table.nested_depth == 0 && opens_scope => {
                    table.in_thead = true;
                }
                "tbody" | "tfoot" if table.nested_depth == 0 && opens_scope => {
                    table.in_thead = false;
                }
                "tr" if table.nested_depth == 0 && opens_scope => {
                    table.finish_row();
                    table.current_row = Some(ActiveTableRow {
                        cells: Vec::new(),
                        cell_metas: Vec::new(),
                        current_cell: None,
                        in_thead: table.in_thead,
                        border_top: has_top_border(tag),
                        border_bottom: has_bottom_border(tag),
                    });
                }
                "th" | "td" if table.nested_depth == 0 && opens_scope => {
                    if table.current_row.is_none() {
                        table.current_row = Some(ActiveTableRow {
                            cells: Vec::new(),
                            cell_metas: Vec::new(),
                            current_cell: None,
                            in_thead: table.in_thead,
                            border_top: false,
                            border_bottom: false,
                        });
                    }
                    table.finish_cell();
                    if let Some(row) = table.current_row.as_mut() {
                        let is_header = tag.name == "th";
                        row.current_cell = Some(ActiveTableCell {
                            text: String::new(),
                            non_math_text: String::new(),
                            math_blocks: Vec::new(),
                            anchors: Vec::new(),
                            colspan: parse_span_attr(tag, "colspan"),
                            rowspan: parse_span_attr(tag, "rowspan"),
                            align: parse_cell_align(tag),
                            is_header,
                            is_bold: is_header || has_class(tag, "ltx_font_bold"),
                            border_top: has_top_border(tag),
                            border_bottom: has_bottom_border(tag),
                            bold_depth: 0,
                        });
                    }
                }
                "br" => table.push_text("\n"),
                "li" if opens_scope => {
                    if let Some(row) = table.current_row.as_mut()
                        && let Some(cell) = row.current_cell.as_mut()
                    {
                        if !cell.text.is_empty() && !cell.text.ends_with('\n') {
                            cell.text.push('\n');
                        }
                        cell.text.push_str("- ");
                    }
                }
                "b" | "strong" if opens_scope => {
                    if let Some(row) = table.current_row.as_mut()
                        && let Some(cell) = row.current_cell.as_mut()
                    {
                        cell.bold_depth += 1;
                    }
                }
                "span" if opens_scope && has_class(tag, "ltx_font_bold") => {
                    if let Some(row) = table.current_row.as_mut()
                        && let Some(cell) = row.current_cell.as_mut()
                    {
                        cell.bold_depth += 1;
                    }
                }
                "p" | "div" if opens_scope => {
                    if let Some(row) = table.current_row.as_mut()
                        && let Some(cell) = row.current_cell.as_mut()
                        && !cell.text.is_empty()
                        && !cell.text.ends_with([' ', '\n'])
                    {
                        cell.text.push(' ');
                    }
                }
                _ => {}
            }
            if let Some(fragment) = attr_value(tag, "id")
                .filter(|v| !v.is_empty())
                .or_else(|| attr_value(tag, "xml:id").filter(|v| !v.is_empty()))
                .or_else(|| attr_value(tag, "name").filter(|v| !v.is_empty()))
            {
                table.record_anchor(fragment);
            }
            return Ok(());
        }
        if !matches!(tag.name.as_str(), "img" | "image") {
            self.image_variant = None;
        }
        // #NOTE: Start a fresh paragraph before headings or <pre> blocks so preceding unseparated text never inherits their layout or shifts anchors, except inside inline <sup>/<sub> wrappers.
        if !self.hidden
            && self.script_stack.is_empty()
            && (is_heading(&tag.name) || tag.name == "pre")
            && !self.current().text.is_empty()
        {
            self.blank();
        }
        let position = self.position();
        if !self.hidden && !matches!(tag.name.as_str(), "head" | "script" | "style") {
            self.references.start(tag, position)?;
            self.metadata.start(tag, position);
            if tag.self_closing || tag.name == "img" {
                self.metadata.end(&tag.name, position);
            }
        }
        if tag.self_closing {
            if tag.name == "br" && self.script_stack.is_empty() {
                self.blank();
            } else if matches!(tag.name.as_str(), "img" | "image") {
                self.images(tag)?;
            }
            return Ok(());
        }
        if is_heading(&tag.name) {
            if self.script_stack.is_empty() {
                self.flags.heading = true;
            }
        } else {
            match tag.name.as_str() {
                "q" | "dt" | "dd" | "blockquote" => self.flags.indented = true,
                "pre" => {
                    self.flags.code = true;
                    if let Some(language) = extract_code_language(tag) {
                        self.current().code_language = Some(language);
                    }
                }
                "code" => {
                    if self.flags.code {
                        if self.current().code_language.is_none()
                            && let Some(language) = extract_code_language(tag)
                        {
                            self.current().code_language = Some(language);
                        }
                    } else {
                        start_style(&mut self.inline_code, position);
                    }
                }
                "li" => self.flags.bullet = true,
                "script" | "style" | "head" => self.hidden = true,
                "sup" => {
                    let paragraph_index = self.paragraphs.len() - 1;
                    let byte_start = self.current().text.len();
                    self.script_stack.push(ActiveScript {
                        kind: ScriptKind::Sup,
                        paragraph_index,
                        byte_start,
                    });
                }
                "sub" => {
                    let paragraph_index = self.paragraphs.len() - 1;
                    let byte_start = self.current().text.len();
                    self.script_stack.push(ActiveScript {
                        kind: ScriptKind::Sub,
                        paragraph_index,
                        byte_start,
                    });
                }
                "img" | "image" => self.images(tag)?,
                "i" | "em" => start_style(&mut self.italics, position),
                "b" | "strong" => start_style(&mut self.bold, position),
                _ => {}
            }
        }
        Ok(())
    }

    fn images(&mut self, tag: &HtmlTag) -> Result<()> {
        let previous = self.image_variant.take();
        for attribute in &tag.attributes {
            if (tag.name == "img" && attribute.name == "src")
                || (tag.name == "image" && attribute.name.ends_with("href"))
            {
                let source = attribute.value.as_deref().ok_or_else(|| {
                    Error::Compatibility("An image source attribute has no value.".into())
                })?;
                let path = percent_decode_str(source).decode_utf8_lossy().into_owned();
                let variant = ImageVariant::from_tag(tag, &path);
                let suppress_image = variant.as_ref().is_some_and(|variant| {
                    previous
                        .as_ref()
                        .is_some_and(|previous| variant.is_alternative_to(previous))
                });
                self.image_variant = if suppress_image { None } else { variant };
                self.paragraphs.push(RawParagraph {
                    text: "[IMAGE]".into(),
                    image_path: Some(path),
                    math_latex: None,
                    table: None,
                    code_language: None,
                    has_prose: false,
                    flags: ParagraphFlags::default(),
                    suppress_image,
                });
                // #NOTE: Always start a fresh paragraph after an image marker so HTML5 void <img> tags do not absorb following text into an unwrapped image row.
                self.blank();
            }
        }
        Ok(())
    }

    fn emit_math(&mut self, latex: Option<String>, mathml_fallback: String, display: bool) {
        self.image_variant = None;
        let canonical = latex
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let rendered = match &canonical {
            Some(tex) => render_inline_unicode(tex),
            None => collapse_whitespace(&mathml_fallback).trim().to_owned(),
        };
        if rendered.is_empty() && canonical.is_none() {
            return;
        }
        if let Some(table) = self.table_capture.as_mut() {
            table.push_math(canonical, rendered, display);
            return;
        }
        if display && let Some(tex) = canonical {
            if !self.current().text.is_empty() {
                self.blank();
            }
            self.paragraphs.push(RawParagraph {
                text: rendered,
                flags: ParagraphFlags {
                    math: true,
                    ..ParagraphFlags::default()
                },
                image_path: None,
                math_latex: Some(tex),
                table: None,
                code_language: None,
                has_prose: false,
                suppress_image: false,
            });
            self.blank();
            return;
        }
        // #NOTE: Consecutive standalone KaTeX equations inside a prose-free block become separate display math blocks.
        if let Some(tex) = canonical
            && !self.flags.heading
            && !self.flags.bullet
            && !self.flags.indented
            && !self.flags.code
            && !self.current().has_prose
            && is_standalone_display_candidate(&tex)
        {
            if self.current().math_latex.is_some() {
                self.current().flags.math = true;
                self.blank();
            }
            let paragraph = self.current();
            paragraph.text = rendered;
            paragraph.math_latex = Some(tex);
            return;
        }
        let flags = ParagraphFlags {
            heading: self.flags.heading,
            code: !self.flags.heading && self.flags.code,
            bullet: !self.flags.heading && !self.flags.code && self.flags.bullet,
            indented: !self.flags.heading
                && !self.flags.code
                && !self.flags.bullet
                && self.flags.indented,
            math: false,
            table: false,
        };
        let paragraph = self.current();
        paragraph.math_latex = None;
        paragraph.text.push_str(&rendered);
        paragraph.flags.heading |= flags.heading;
        paragraph.flags.code |= flags.code;
        paragraph.flags.bullet |= flags.bullet;
        paragraph.flags.indented |= flags.indented;
    }

    fn emit_table(&mut self, capture: TableCapture) {
        let finished = capture.finish();
        if finished.is_equation_layout {
            self.emit_equation_layout_table(finished);
            return;
        }
        let plain = table_plain_text(&finished.data);
        if !finished.is_data_table {
            let anchor_pos = self.position();
            if !plain.is_empty() {
                let paragraph = self.current();
                if !paragraph.text.is_empty() && !paragraph.text.ends_with(' ') {
                    paragraph.text.push(' ');
                }
                paragraph.text.push_str(&plain);
                paragraph.has_prose = true;
            }
            self.record_table_anchors(&finished.pending_anchors, &finished.row_metas, anchor_pos);
            self.blank();
            if !self.hidden {
                self.references.end("table", &self.paragraphs);
                self.metadata.end("table", self.position());
            }
            return;
        }
        if !self.current().text.is_empty() {
            self.blank();
        }
        let table_pos = CharacterPosition {
            row: self.paragraphs.len(),
            col: 0,
        };
        self.paragraphs.push(RawParagraph {
            text: plain,
            flags: ParagraphFlags {
                table: true,
                ..ParagraphFlags::default()
            },
            image_path: None,
            math_latex: None,
            table: Some(finished.data),
            code_language: None,
            has_prose: true,
            suppress_image: false,
        });
        self.record_table_anchors(&finished.pending_anchors, &finished.row_metas, table_pos);
        if !self.hidden {
            self.references.end("table", &self.paragraphs);
            self.metadata.end("table", self.position());
        }
        self.blank();
    }

    fn record_table_anchors(
        &mut self,
        pending: &[String],
        row_metas: &[Vec<CapturedCellMeta>],
        position: CharacterPosition,
    ) {
        if self.hidden {
            return;
        }
        for anchor in pending {
            self.metadata.record_anchor(anchor.clone(), position);
        }
        for row in row_metas {
            for cell in row {
                for anchor in &cell.anchors {
                    self.metadata.record_anchor(anchor.clone(), position);
                }
            }
        }
    }

    fn emit_equation_layout_table(&mut self, finished: FinishedTable) {
        if !self.current().text.is_empty() {
            self.blank();
        }
        let mut pending_anchors = finished.pending_anchors;
        for row in finished.row_metas {
            let mut equations: Vec<(CapturedTableMath, Vec<String>)> = Vec::new();
            let mut eq_label: Option<String> = None;
            let mut prose_parts: Vec<String> = Vec::new();
            let mut row_anchors: Vec<String> = std::mem::take(&mut pending_anchors);

            let total_math: usize = row.iter().map(|c| c.math_blocks.len()).sum();
            for cell in row {
                let non_math = cell.non_math_text.trim();
                let is_math_label = total_math >= 2
                    && non_math.is_empty()
                    && cell.math_blocks.len() == 1
                    && is_equation_number_label(&cell.math_blocks[0].rendered);
                if is_math_label && eq_label.is_none() {
                    eq_label = Some(cell.math_blocks[0].rendered.trim().to_owned());
                    row_anchors.extend(cell.anchors);
                    continue;
                }
                if cell.math_blocks.is_empty() {
                    if !non_math.is_empty() {
                        if eq_label.is_none() && is_equation_number_label(non_math) {
                            eq_label = Some(non_math.to_owned());
                        } else {
                            prose_parts.push(non_math.to_owned());
                        }
                    }
                    row_anchors.extend(cell.anchors);
                    continue;
                }
                let mut cell_anchors = cell.anchors;
                for math in cell.math_blocks {
                    equations.push((math, std::mem::take(&mut cell_anchors)));
                }
                if !non_math.is_empty() {
                    prose_parts.push(non_math.to_owned());
                }
            }

            let eq_count = equations.len();
            for (idx, (mut math, mut anchors)) in equations.into_iter().enumerate() {
                if idx + 1 == eq_count
                    && let Some(label) = eq_label.take()
                {
                    math.latex = format!(r"{} \qquad \text{{{label}}}", math.latex);
                    if math.rendered.is_empty() {
                        math.rendered = label;
                    } else {
                        math.rendered = format!("{}  {label}", math.rendered);
                    }
                }
                let pos = CharacterPosition {
                    row: self.paragraphs.len(),
                    col: 0,
                };
                self.paragraphs.push(RawParagraph {
                    text: math.rendered,
                    flags: ParagraphFlags {
                        math: true,
                        ..ParagraphFlags::default()
                    },
                    image_path: None,
                    math_latex: Some(math.latex),
                    table: None,
                    code_language: None,
                    has_prose: false,
                    suppress_image: false,
                });
                if !self.hidden {
                    if idx == 0 {
                        for anchor in std::mem::take(&mut row_anchors) {
                            self.metadata.record_anchor(anchor, pos);
                        }
                    }
                    for anchor in anchors.drain(..) {
                        self.metadata.record_anchor(anchor, pos);
                    }
                }
                self.blank();
            }

            if !prose_parts.is_empty() {
                let prose = prose_parts.join(" ");
                let pos = self.position();
                let paragraph = self.current();
                paragraph.text.push_str(&prose);
                paragraph.has_prose = true;
                if !self.hidden {
                    for anchor in std::mem::take(&mut row_anchors) {
                        self.metadata.record_anchor(anchor, pos);
                    }
                }
                self.blank();
            }
        }
        if !self.hidden {
            self.references.end("table", &self.paragraphs);
            self.metadata.end("table", self.position());
        }
    }

    fn end(&mut self, tag: &str) {
        if self.math_container_depth > 0 {
            self.math_container_depth -= 1;
        }
        if self.display_container_depth > 0 {
            self.display_container_depth -= 1;
        }
        if self.skip_depth > 0 {
            self.skip_depth -= 1;
            return;
        }
        if self.hidden_element_depth > 0 {
            self.hidden_element_depth -= 1;
            return;
        }
        if self.ltx_note_content_depth > 0 {
            self.ltx_note_content_depth -= 1;
            if self.ltx_note_content_depth == 0 && self.ltx_footnotetext_depth == 0 {
                let trimmed_len = self.current().text.trim_end().len();
                self.current().text.truncate(trimmed_len);
                self.current().text.push(']');
            }
        }
        if self.ltx_footnotetext_depth > 0 {
            self.ltx_footnotetext_depth -= 1;
            if self.ltx_footnotetext_depth == 0 && !self.current().text.is_empty() {
                self.blank();
            }
        }
        if self.ltx_note_depth > 0 {
            self.ltx_note_depth -= 1;
        }
        if let Some(capture) = self.math_capture.as_mut() {
            if capture.tex_annotation_depth > 0 {
                capture.tex_annotation_depth -= 1;
            }
            if capture.annotation_depth > 0 {
                capture.annotation_depth -= 1;
            } else {
                capture.mathml.end_element();
            }
            capture.depth -= 1;
            if capture.depth == 0 {
                let finished = self.math_capture.take().unwrap();
                let latex = if !finished.tex_annotation.trim().is_empty() {
                    Some(finished.tex_annotation)
                } else {
                    finished.alttext.or_else(|| finished.mathml.into_latex())
                };
                self.emit_math(latex, finished.mathml_text, finished.display);
            }
            return;
        }
        if let Some(table) = self.table_capture.as_mut() {
            if table.hidden_depth > 0 {
                table.hidden_depth -= 1;
                return;
            }
            match tag {
                "table" => {
                    if table.nested_depth > 0 {
                        table.nested_depth -= 1;
                    } else {
                        let finished = self.table_capture.take().unwrap();
                        self.emit_table(finished);
                    }
                }
                "caption" if table.nested_depth == 0 => table.in_caption = false,
                "thead" if table.nested_depth == 0 => table.in_thead = false,
                "tr" if table.nested_depth == 0 => table.finish_row(),
                "th" | "td" if table.nested_depth == 0 => table.finish_cell(),
                "b" | "strong" | "span" => {
                    if let Some(row) = table.current_row.as_mut()
                        && let Some(cell) = row.current_cell.as_mut()
                    {
                        cell.bold_depth = cell.bold_depth.saturating_sub(1);
                    }
                }
                _ => {}
            }
            return;
        }
        if !matches!(tag, "img" | "image") {
            self.image_variant = None;
        }
        if !self.hidden {
            self.references.end(tag, &self.paragraphs);
        }
        if is_heading(tag) {
            if self.script_stack.is_empty() {
                self.blank();
                self.blank();
                self.flags.heading = false;
            }
        } else {
            match tag {
                "p" | "div" | "table" => {
                    if self.script_stack.is_empty() {
                        self.blank();
                    }
                }
                "img" | "image" => {
                    if !self.current().text.is_empty() {
                        self.blank();
                    }
                }
                "script" | "style" | "head" => self.hidden = false,
                "q" | "dt" | "dd" | "blockquote" => {
                    if !self.current().text.is_empty() {
                        self.blank();
                    }
                    self.flags.indented = false;
                }
                "pre" => {
                    if !self.current().text.is_empty() {
                        self.blank();
                    }
                    self.flags.code = false;
                }
                "code" => {
                    if !self.flags.code {
                        let position = self.position();
                        end_style(&mut self.inline_code, position);
                    }
                }
                "li" => {
                    if !self.current().text.is_empty() {
                        self.blank();
                    }
                    self.flags.bullet = false;
                }
                "sub" | "sup" => {
                    if let Some(script) = self.script_stack.pop()
                        && script.paragraph_index == self.paragraphs.len() - 1
                        && script.byte_start <= self.current().text.len()
                    {
                        let inner = self.current().text.split_off(script.byte_start);
                        let formatted = match script.kind {
                            ScriptKind::Sup => format_html_superscript(&inner),
                            ScriptKind::Sub => format_html_subscript(&inner),
                        };
                        self.current().text.push_str(&formatted);
                    }
                }
                "i" | "em" => {
                    let position = self.position();
                    end_style(&mut self.italics, position);
                }
                "b" | "strong" => {
                    let position = self.position();
                    end_style(&mut self.bold, position);
                }
                _ => {}
            }
        }
        if !self.hidden {
            self.metadata.end(tag, self.position());
        }
    }

    fn data(&mut self, raw: &str) {
        if self.skip_depth > 0 {
            return;
        }
        if self.hidden_element_depth > 0 {
            if !self.hidden && !raw.is_empty() {
                self.references.push_hidden_text(&unescape_html(raw));
            }
            return;
        }
        if let Some(capture) = self.math_capture.as_mut() {
            let text = unescape_html(raw);
            if capture.tex_annotation_depth > 0 {
                capture.tex_annotation.push_str(&text);
            } else if capture.annotation_depth == 0 {
                capture.mathml_text.push_str(&text);
                capture.mathml.push_text(&text);
            }
            return;
        }
        if let Some(table) = self.table_capture.as_mut() {
            if table.hidden_depth == 0 && !raw.is_empty() {
                let text = unescape_html(&collapse_whitespace(raw));
                table.push_text(&text);
            }
            return;
        }
        let has_visible = raw.chars().any(|character| !python_whitespace(character));
        if has_visible {
            self.image_variant = None;
        }
        if raw.is_empty() || self.hidden {
            return;
        }
        if !has_visible && self.current().math_latex.is_some() && !self.current().has_prose {
            return;
        }
        let raw = if !self.flags.code
            && (self.current().text.is_empty()
                || (self.ltx_note_content_depth > 0 && self.current().text.ends_with('[')))
        {
            raw.trim_start_matches(python_whitespace)
        } else {
            raw
        };
        let line = if self.flags.code {
            unescape_html(raw)
        } else {
            unescape_html(&collapse_whitespace(raw))
        };
        if line.is_empty() {
            return;
        }
        let flags = ParagraphFlags {
            heading: self.flags.heading,
            code: !self.flags.heading && self.flags.code,
            bullet: !self.flags.heading && !self.flags.code && self.flags.bullet,
            indented: !self.flags.heading
                && !self.flags.code
                && !self.flags.bullet
                && self.flags.indented,
            math: false,
            table: false,
        };
        let paragraph = self.current();
        if has_visible {
            paragraph.has_prose = true;
            paragraph.math_latex = None;
        }
        paragraph.text.push_str(&line);
        paragraph.flags.heading |= flags.heading;
        paragraph.flags.code |= flags.code;
        paragraph.flags.bullet |= flags.bullet;
        paragraph.flags.indented |= flags.indented;
    }

    fn finish(self, content_id: &str) -> ParsedDocument {
        let mut source_start = 0;
        let mut suppressed_images = Vec::new();
        let paragraphs = self
            .paragraphs
            .into_iter()
            .enumerate()
            .map(|(index, mut raw)| {
                if raw.suppress_image {
                    suppressed_images.push(index);
                }
                if !raw.has_prose && raw.math_latex.is_some() {
                    raw.flags.math = true;
                }
                let role = raw.role();
                let text = if role == ParagraphRole::Code {
                    crate::document::code::normalize_code_text(&raw.text)
                } else {
                    normalize_paragraph(&raw.text)
                };
                let paragraph = Paragraph {
                    text,
                    raw_text: raw.text,
                    source_start,
                    role,
                    image_path: raw.image_path,
                    math_latex: if role == ParagraphRole::Math {
                        raw.math_latex
                    } else {
                        None
                    },
                    table: if role == ParagraphRole::Table {
                        raw.table
                    } else {
                        None
                    },
                    code_language: if role == ParagraphRole::Code {
                        raw.code_language
                    } else {
                        None
                    },
                };
                source_start += paragraph.text.chars().count() + 1;
                paragraph
            })
            .collect::<Vec<_>>();
        let text = paragraphs
            .iter()
            .map(|paragraph| paragraph.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let source = SourceDocument::new(content_id, text);
        let semantics = self.metadata.finish(&paragraphs, &source);
        let references = self.references.finish(&paragraphs);
        let mut styles = collect_styles(&paragraphs, &self.italics, FontStyle::Italic);
        styles.extend(collect_styles(&paragraphs, &self.bold, FontStyle::Bold));
        styles.extend(collect_styles(
            &paragraphs,
            &self.inline_code,
            FontStyle::Code,
        ));
        ParsedDocument {
            source,
            paragraphs,
            semantics,
            references,
            styles,
            suppressed_images,
        }
    }
}

fn start_style(marks: &mut Vec<TextMark>, position: CharacterPosition) {
    if marks.last().is_none_or(|mark| mark.is_valid()) {
        marks.push(TextMark {
            start: position,
            end: None,
        });
    }
}

fn end_style(marks: &mut [TextMark], position: CharacterPosition) {
    if let Some(mark) = marks.last_mut() {
        mark.end = Some(position);
    }
}

fn collect_styles(
    paragraphs: &[Paragraph],
    marks: &[TextMark],
    style: FontStyle,
) -> Vec<ParagraphStyle> {
    let mut spans = Vec::new();
    for mark in marks.iter().filter(|mark| mark.is_valid()) {
        let Some(end) = mark.end else {
            continue;
        };
        for (row, paragraph) in paragraphs
            .iter()
            .enumerate()
            .take(end.row + 1)
            .skip(mark.start.row)
        {
            let start = if row == mark.start.row {
                mark.start.col
            } else {
                0
            };
            let end = if row == end.row {
                end.col
            } else {
                paragraph.raw_text.chars().count()
            };
            spans.push(ParagraphStyle {
                row,
                col: start,
                n_letters: end.saturating_sub(start),
                style,
            });
        }
    }
    spans
}

fn is_heading(tag: &str) -> bool {
    tag.len() == 2
        && tag.as_bytes().first() == Some(&b'h')
        && tag
            .as_bytes()
            .get(1)
            .is_some_and(|byte| (b'1'..=b'6').contains(byte))
}

pub(crate) fn python_whitespace(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\u{001c}'..='\u{001f}')
}

fn collapse_whitespace(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut previous_whitespace = false;
    for character in value.chars() {
        let whitespace = python_whitespace(character);
        if !whitespace {
            result.push(character);
        } else if !previous_whitespace {
            result.push(' ');
        }
        previous_whitespace = whitespace;
    }
    result
}

pub fn normalize_paragraph(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut column = 0;
    for character in value.chars() {
        match character {
            '\t' => {
                let spaces = 8 - column % 8;
                result.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            }
            '\n' => {
                result.push('\n');
                column = 0;
            }
            '\r' => {
                result.push(' ');
                column = 0;
            }
            '\u{000b}' | '\u{000c}' => {
                result.push(' ');
                column += 1;
            }
            _ => {
                result.push(character);
                column += 1;
            }
        }
    }
    result
}

fn is_void_html_tag(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn attr_value<'a>(tag: &'a HtmlTag, name: &str) -> Option<&'a str> {
    tag.attributes
        .iter()
        .find(|attribute| attribute.name.eq_ignore_ascii_case(name))
        .and_then(|attribute| attribute.value.as_deref())
}

fn has_class(tag: &HtmlTag, class: &str) -> bool {
    attr_value(tag, "class").is_some_and(|classes| classes.split_whitespace().any(|c| c == class))
}

fn has_hidden_attr(tag: &HtmlTag) -> bool {
    tag.attributes.iter().any(|attribute| {
        attribute.name.eq_ignore_ascii_case("hidden")
            && attribute
                .value
                .as_deref()
                .is_none_or(|value| value.is_empty() || value.eq_ignore_ascii_case("hidden"))
    })
}

fn extract_code_language(tag: &HtmlTag) -> Option<String> {
    if let Some(classes) = attr_value(tag, "class") {
        for class in classes.split_whitespace() {
            if let Some(lang) = class
                .strip_prefix("language-")
                .or_else(|| class.strip_prefix("lang-"))
                .filter(|lang| !lang.is_empty())
            {
                return Some(lang.to_owned());
            }
        }
    }
    attr_value(tag, "data-lang")
        .or_else(|| attr_value(tag, "data-language"))
        .map(str::trim)
        .filter(|lang| !lang.is_empty())
        .map(str::to_owned)
}

fn is_math_container(tag: &HtmlTag) -> bool {
    tag.name == "mjx-container"
        || has_class(tag, "katex")
        || has_class(tag, "katex-display")
        || has_class(tag, "mwe-math-element")
}

fn is_display_math_container(tag: &HtmlTag) -> bool {
    has_class(tag, "katex-display")
        || has_class(tag, "math-display")
        || (tag.name == "mjx-container"
            && attr_value(tag, "display").is_some_and(|v| v.eq_ignore_ascii_case("true")))
}

fn is_ltx_note_duplicate(tag: &HtmlTag) -> bool {
    has_class(tag, "ltx_note_mark")
        || has_class(tag, "ltx_tag_note")
        || has_class(tag, "ltx_note_type")
}

fn is_visual_math_duplicate(tag: &HtmlTag) -> bool {
    has_class(tag, "katex-html")
        || tag.name == "mjx-math"
        || attr_value(tag, "aria-hidden").is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

fn table_plain_text(data: &TableData) -> String {
    let mut parts = Vec::new();
    if let Some(caption) = data.caption.as_deref()
        && !caption.is_empty()
    {
        parts.push(caption.to_owned());
    }
    for row in &data.rows {
        let row_text = row
            .cells
            .iter()
            .map(|cell| cell.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if !row_text.is_empty() {
            parts.push(row_text);
        }
    }
    parts.join(" ")
}

fn is_equation_table(tag: &HtmlTag) -> bool {
    has_class(tag, "ltx_eqn_table")
        || has_class(tag, "ltx_equation")
        || has_class(tag, "ltx_equationgroup")
}

fn parse_span_attr(tag: &HtmlTag, name: &str) -> usize {
    attr_value(tag, name)
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|&value| value > 0)
        .unwrap_or(1)
}

fn parse_cell_align(tag: &HtmlTag) -> CellAlign {
    if let Some(align) = attr_value(tag, "align") {
        if align.eq_ignore_ascii_case("center") {
            return CellAlign::Center;
        }
        if align.eq_ignore_ascii_case("right") {
            return CellAlign::Right;
        }
        if align.eq_ignore_ascii_case("left") {
            return CellAlign::Left;
        }
    }
    if let Some(style) = attr_value(tag, "style") {
        let lower = style.to_ascii_lowercase();
        if let Some((_, rest)) = lower.split_once("text-align:") {
            let value = rest.split(';').next().unwrap_or("").trim();
            match value {
                "center" => return CellAlign::Center,
                "right" => return CellAlign::Right,
                "left" => return CellAlign::Left,
                _ => {}
            }
        }
    }
    if has_class(tag, "ltx_align_center") || has_class(tag, "text-center") {
        return CellAlign::Center;
    }
    if has_class(tag, "ltx_align_right") || has_class(tag, "text-right") {
        return CellAlign::Right;
    }
    CellAlign::Left
}

fn has_top_border(tag: &HtmlTag) -> bool {
    has_class(tag, "ltx_border_t") || has_class(tag, "ltx_border_tt")
}

fn has_bottom_border(tag: &HtmlTag) -> bool {
    has_class(tag, "ltx_border_b") || has_class(tag, "ltx_border_bb")
}

fn local_tag_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

fn extract_mathml_attrs(tag: &HtmlTag) -> MathMlAttrs {
    let mathvariant = attr_value(tag, "mathvariant")
        .map(str::to_owned)
        .or_else(|| infer_mathvariant_from_class(attr_value(tag, "class")));
    MathMlAttrs {
        mathvariant,
        displaystyle: attr_value(tag, "displaystyle")
            .is_some_and(|v| v.eq_ignore_ascii_case("true")),
        linethickness_zero: attr_value(tag, "linethickness")
            .is_some_and(|v| matches!(v.trim(), "0" | "0px" | "0em" | "0pt")),
        open: attr_value(tag, "open").map(str::to_owned),
        close: attr_value(tag, "close").map(str::to_owned),
        separators: attr_value(tag, "separators").map(str::to_owned),
        columnalign: attr_value(tag, "columnalign").map(str::to_owned),
        notation: attr_value(tag, "notation").map(str::to_owned),
    }
}

fn infer_mathvariant_from_class(class_attr: Option<&str>) -> Option<String> {
    let classes = class_attr?;
    let mut bold = false;
    let mut italic = false;
    for token in classes.split_whitespace() {
        let lower = token.to_ascii_lowercase();
        if lower.contains("bold") || lower == "mathbf" {
            bold = true;
        }
        if lower.contains("italic") {
            italic = true;
        }
    }
    match (bold, italic) {
        (true, true) => Some("bold-italic".to_owned()),
        (true, false) => Some("bold".to_owned()),
        (false, true) => Some("italic".to_owned()),
        (false, false) => None,
    }
}

fn is_equation_number_label(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.len() < 3 || trimmed.len() > 24 {
        return false;
    }
    let inner = if let Some(rest) = trimmed.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        rest
    } else if let Some(rest) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        rest
    } else {
        return false;
    };
    let inner = inner.trim();
    !inner.is_empty()
        && inner.chars().any(|ch| ch.is_ascii_digit())
        && inner.chars().all(|ch| {
            ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | ':' | ',' | '\'' | '*' | ' ')
        })
}

fn is_equation_layout_table(
    row_metas: &[Vec<CapturedCellMeta>],
    is_data_table: bool,
    has_header: bool,
    is_ltx_tabular: bool,
    has_caption: bool,
) -> bool {
    if is_ltx_tabular || has_header || has_caption {
        return false;
    }
    let has_equation_math = row_metas.iter().flatten().any(|cell| {
        cell.math_blocks
            .iter()
            .any(|m| m.display || is_standalone_display_candidate(&m.latex))
    });
    if !has_equation_math {
        return false;
    }
    if !is_data_table {
        return true;
    }
    // #NOTE: Multi-row headerless tables are equation layouts only if every non-empty row is a display equation plus optional equation number.
    row_metas.iter().all(|row| {
        let non_empty_cells: Vec<&CapturedCellMeta> = row
            .iter()
            .filter(|c| !c.math_blocks.is_empty() || !c.non_math_text.trim().is_empty())
            .collect();
        if non_empty_cells.is_empty() {
            return true;
        }
        let row_has_display = non_empty_cells
            .iter()
            .any(|c| c.math_blocks.iter().any(|m| m.display));
        let non_math_cells_ok = non_empty_cells
            .iter()
            .all(|c| !c.math_blocks.is_empty() || is_equation_number_label(&c.non_math_text));
        row_has_display && non_math_cells_ok
    })
}

fn is_tex_annotation_tag(tag: &HtmlTag) -> bool {
    local_tag_name(&tag.name) == "annotation"
        && attr_value(tag, "encoding").is_some_and(|encoding| {
            let lower = encoding.to_ascii_lowercase();
            lower.contains("tex") || lower.contains("latex")
        })
}

// #NOTE: Canonical anchors retain tokenizer events, duplicate attributes, CR preservation, and the reader's second entity-decoding pass.
pub fn parse_document(content_id: &str, html: &str) -> Result<ParsedDocument> {
    let mut parser = DocumentParser::new();
    for token in HtmlTokenizer::new(html) {
        match token {
            HtmlToken::Start(tag) => parser.start(&tag)?,
            HtmlToken::End(tag) => parser.end(&tag),
            HtmlToken::Data(data) => parser.data(&data),
        }
    }
    Ok(parser.finish(content_id))
}
