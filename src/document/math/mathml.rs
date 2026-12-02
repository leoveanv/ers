#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MathMlAttrs {
    pub mathvariant: Option<String>,
    pub displaystyle: bool,
    pub linethickness_zero: bool,
    pub open: Option<String>,
    pub close: Option<String>,
    pub separators: Option<String>,
    pub columnalign: Option<String>,
    pub notation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MathMlNode {
    Element {
        tag: String,
        attrs: MathMlAttrs,
        children: Vec<MathMlNode>,
    },
    Text(String),
}

#[derive(Default)]
pub(crate) struct MathMlBuilder {
    stack: Vec<MathMlNode>,
    root: Option<MathMlNode>,
}

impl MathMlBuilder {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn start_element(&mut self, raw_tag: &str, attrs: MathMlAttrs, self_closing: bool) {
        let node = MathMlNode::Element {
            tag: local_name(raw_tag).to_ascii_lowercase(),
            attrs,
            children: Vec::new(),
        };
        if self_closing {
            self.attach_node(node);
        } else {
            self.stack.push(node);
        }
    }

    pub(crate) fn push_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(MathMlNode::Element { children, .. }) = self.stack.last_mut() {
            if let Some(MathMlNode::Text(existing)) = children.last_mut() {
                existing.push_str(text);
            } else {
                children.push(MathMlNode::Text(text.to_owned()));
            }
        }
    }

    pub(crate) fn end_element(&mut self) {
        if let Some(node) = self.stack.pop() {
            self.attach_node(node);
        }
    }

    pub(crate) fn into_latex(mut self) -> Option<String> {
        while let Some(node) = self.stack.pop() {
            self.attach_node(node);
        }
        let root = self.root?;
        let rendered = render_node(&root);
        let trimmed = rendered.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    }

    fn attach_node(&mut self, node: MathMlNode) {
        if let Some(MathMlNode::Element { children, .. }) = self.stack.last_mut() {
            children.push(node);
        } else {
            self.root = Some(node);
        }
    }
}

fn local_name(tag: &str) -> &str {
    tag.rsplit_once(':').map_or(tag, |(_, local)| local)
}

fn render_node(node: &MathMlNode) -> String {
    match node {
        MathMlNode::Text(text) => render_math_text(text),
        MathMlNode::Element {
            tag,
            attrs,
            children,
        } => render_element(tag, attrs, children),
    }
}

fn render_element(tag: &str, attrs: &MathMlAttrs, children: &[MathMlNode]) -> String {
    match tag {
        "math" | "mrow" | "mpadded" | "merror" => render_sequence(children),
        "mstyle" => render_style(attrs, children),
        "semantics" => element_children(children)
            .first()
            .map_or_else(String::new, |child| render_node(child)),
        "annotation" | "annotation-xml" | "mphantom" | "none" => String::new(),
        "mi" => render_identifier(attrs, children),
        "mn" => render_number(attrs, children),
        "mo" => render_operator(children),
        "mtext" => render_mtext(attrs, children),
        "mspace" => r"\,".to_owned(),
        "msub" => render_binary_script(children, "_"),
        "msup" => render_binary_script(children, "^"),
        "msubsup" => render_msubsup(children),
        "mfrac" => render_fraction(attrs, children),
        "msqrt" => format!(r"\sqrt{{{}}}", render_sequence(children)),
        "mroot" => render_root(children),
        "mover" => render_mover(children),
        "munder" => render_munder(children),
        "munderover" => render_munderover(children),
        "mfenced" => render_fenced(attrs, children),
        "menclose" => render_enclose(attrs, children),
        "mtable" => render_table(attrs, children),
        "mtr" | "mlabeledtr" | "mtd" => render_sequence(children),
        "mmultiscripts" => render_multiscripts(children),
        _ => render_sequence(children),
    }
}

fn element_children(children: &[MathMlNode]) -> Vec<&MathMlNode> {
    children
        .iter()
        .filter(|child| match child {
            MathMlNode::Element { .. } => true,
            MathMlNode::Text(text) => !text.trim().is_empty(),
        })
        .collect()
}

fn render_sequence(children: &[MathMlNode]) -> String {
    let parts = element_children(children);
    let mut out = String::new();
    let mut i = 0;
    while i < parts.len() {
        if let Some((rendered, consumed)) = try_render_fenced_table(&parts[i..]) {
            if !rendered.is_empty() {
                append_with_command_boundary(&mut out, &rendered);
            }
            i += consumed;
            continue;
        }
        let piece = render_node(parts[i]);
        if !piece.is_empty() {
            append_with_command_boundary(&mut out, &piece);
        }
        i += 1;
    }
    out
}

fn operator_text(node: &MathMlNode) -> Option<String> {
    if let MathMlNode::Element { tag, children, .. } = node
        && tag == "mo"
    {
        let raw = collect_raw_text(children);
        let trimmed = raw.trim_matches(|ch: char| {
            ch.is_whitespace() || matches!(ch, '\u{00a0}' | '\u{2061}' | '\u{200b}')
        });
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    None
}

fn unwrap_table(node: &MathMlNode) -> Option<(&MathMlAttrs, &[MathMlNode])> {
    let mut current = node;
    loop {
        match current {
            MathMlNode::Element {
                tag,
                attrs,
                children,
            } if tag == "mtable" => return Some((attrs, children)),
            MathMlNode::Element { tag, children, .. }
                if matches!(tag.as_str(), "mrow" | "mstyle" | "mpadded") =>
            {
                let parts = element_children(children);
                if parts.len() == 1 {
                    current = parts[0];
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
}

fn fenced_table_env(open: &str, close: Option<&str>) -> Option<&'static str> {
    match (open, close) {
        ("(", Some(")")) => Some("pmatrix"),
        ("[", Some("]")) => Some("bmatrix"),
        ("{", Some("}")) => Some("Bmatrix"),
        ("|", Some("|")) => Some("vmatrix"),
        ("‖" | "||", Some("‖" | "||")) => Some("Vmatrix"),
        ("{", None | Some("")) => Some("cases"),
        _ => None,
    }
}

fn try_render_fenced_table(parts: &[&MathMlNode]) -> Option<(String, usize)> {
    if parts.len() < 2 {
        return None;
    }
    let open = operator_text(parts[0])?;
    let (_, table_children) = unwrap_table(parts[1])?;
    let close = parts.get(2).and_then(|node| operator_text(node));
    if let Some(close_str) = close.as_deref()
        && let Some(env) = fenced_table_env(&open, Some(close_str))
    {
        return Some((render_table_with_env(table_children, env), 3));
    }
    if let Some(env) = fenced_table_env(&open, None) {
        return Some((render_table_with_env(table_children, env), 2));
    }
    None
}

fn append_with_command_boundary(out: &mut String, piece: &str) {
    let ends_with_command = ends_with_tex_command(out);
    let starts_with_alpha = piece
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic());
    if ends_with_command && starts_with_alpha {
        out.push(' ');
    }
    out.push_str(piece);
}

fn ends_with_tex_command(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = bytes.len();
    while i > 0 && bytes[i - 1].is_ascii_alphabetic() {
        i -= 1;
    }
    i < bytes.len() && i > 0 && bytes[i - 1] == b'\\'
}

fn render_style(attrs: &MathMlAttrs, children: &[MathMlNode]) -> String {
    let inner = render_sequence(children);
    let styled = wrap_mathvariant(attrs.mathvariant.as_deref(), inner);
    if attrs.displaystyle {
        format!(r"\displaystyle {styled}")
    } else {
        styled
    }
}

fn collect_raw_text(children: &[MathMlNode]) -> String {
    let mut out = String::new();
    for child in children {
        match child {
            MathMlNode::Text(text) => out.push_str(text),
            MathMlNode::Element { children, .. } => out.push_str(&collect_raw_text(children)),
        }
    }
    out
}

fn render_identifier(attrs: &MathMlAttrs, children: &[MathMlNode]) -> String {
    let raw = collect_raw_text(children);
    let trimmed = raw.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{00a0}');
    if trimmed.is_empty() {
        return String::new();
    }
    let body = if trimmed.len() > 1 && trimmed.chars().all(|ch| ch.is_ascii_alphabetic()) {
        if is_known_tex_function(trimmed) {
            format!(r"\{trimmed}")
        } else {
            format!(r"\mathrm{{{trimmed}}}")
        }
    } else {
        render_math_text(trimmed)
    };
    wrap_mathvariant(attrs.mathvariant.as_deref(), body)
}

fn render_number(attrs: &MathMlAttrs, children: &[MathMlNode]) -> String {
    let raw = collect_raw_text(children);
    let body = raw
        .trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{00a0}')
        .to_owned();
    wrap_mathvariant(attrs.mathvariant.as_deref(), body)
}

fn render_operator(children: &[MathMlNode]) -> String {
    let raw = collect_raw_text(children);
    let trimmed = raw.trim_matches(|ch: char| {
        ch.is_whitespace() || matches!(ch, '\u{00a0}' | '\u{2061}' | '\u{200b}')
    });
    if trimmed.is_empty() {
        return String::new();
    }
    render_math_text(trimmed)
}

fn render_mtext(attrs: &MathMlAttrs, children: &[MathMlNode]) -> String {
    let raw = collect_raw_text(children);
    let cleaned: String = raw
        .chars()
        .filter(|&ch| ch != '\u{200b}' && ch != '\u{2061}')
        .collect();
    if cleaned.is_empty() {
        return String::new();
    }
    if cleaned
        .chars()
        .all(|ch| ch.is_whitespace() || matches!(ch, '\u{2009}' | '\u{00a0}'))
    {
        return if cleaned.contains('\u{2009}') || cleaned.contains('\u{00a0}') {
            r"\,".to_owned()
        } else {
            String::new()
        };
    }
    let normalized: String = cleaned
        .chars()
        .map(|ch| {
            if matches!(ch, '\u{2009}' | '\u{00a0}') {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let escaped = escape_latex_text(&normalized);
    match attrs.mathvariant.as_deref() {
        Some("bold" | "bold-italic") => {
            let trimmed = normalized.trim();
            if !trimmed.is_empty()
                && trimmed.len() <= 4
                && trimmed.chars().all(|ch| ch.is_ascii_alphanumeric())
            {
                format!(r"\mathbf{{{trimmed}}}")
            } else {
                format!(r"\textbf{{{escaped}}}")
            }
        }
        Some("italic") => format!(r"\textit{{{escaped}}}"),
        _ => format!(r"\text{{{escaped}}}"),
    }
}

fn escape_latex_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str(r"\textbackslash "),
            '{' => out.push_str(r"\{"),
            '}' => out.push_str(r"\}"),
            '%' => out.push_str(r"\%"),
            '#' => out.push_str(r"\#"),
            '&' => out.push_str(r"\&"),
            '$' => out.push_str(r"\$"),
            '_' => out.push_str(r"\_"),
            '^' => out.push_str(r"\^{}"),
            '~' => out.push_str(r"\~{}"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_binary_script(children: &[MathMlNode], op: &str) -> String {
    let parts = element_children(children);
    let base = parts.first().map_or_else(String::new, |n| render_node(n));
    let script = parts.get(1).map_or_else(String::new, |n| render_node(n));
    if script.is_empty() {
        return base;
    }
    if op == "^" && script == "'" {
        return format!("{base}'");
    }
    format!("{}{op}{{{script}}}", group_script_base(&base))
}

fn render_msubsup(children: &[MathMlNode]) -> String {
    let parts = element_children(children);
    let base = parts.first().map_or_else(String::new, |n| render_node(n));
    let sub = parts.get(1).map_or_else(String::new, |n| render_node(n));
    let sup = parts.get(2).map_or_else(String::new, |n| render_node(n));
    let mut out = group_script_base(&base);
    if !sub.is_empty() {
        out.push_str(&format!("_{{{sub}}}"));
    }
    if !sup.is_empty() {
        if sup == "'" {
            out.push('\'');
        } else {
            out.push_str(&format!("^{{{sup}}}"));
        }
    }
    out
}

fn group_script_base(base: &str) -> String {
    let trimmed = base.trim();
    if trimmed.is_empty() {
        "{}".to_owned()
    } else if is_single_tex_atom(trimmed) {
        trimmed.to_owned()
    } else {
        format!("{{{trimmed}}}")
    }
}

fn is_single_tex_atom(s: &str) -> bool {
    if s.chars().count() == 1 {
        return true;
    }
    if let Some(rest) = s.strip_prefix('\\') {
        return !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_alphabetic());
    }
    false
}

fn render_fraction(attrs: &MathMlAttrs, children: &[MathMlNode]) -> String {
    let parts = element_children(children);
    let num = parts.first().map_or_else(String::new, |n| render_node(n));
    let den = parts.get(1).map_or_else(String::new, |n| render_node(n));
    if attrs.linethickness_zero {
        format!(r"\binom{{{num}}}{{{den}}}")
    } else {
        format!(r"\frac{{{num}}}{{{den}}}")
    }
}

fn render_root(children: &[MathMlNode]) -> String {
    let parts = element_children(children);
    let base = parts.first().map_or_else(String::new, |n| render_node(n));
    let index = parts.get(1).map_or_else(String::new, |n| render_node(n));
    if index.is_empty() {
        format!(r"\sqrt{{{base}}}")
    } else {
        format!(r"\sqrt[{index}]{{{base}}}")
    }
}

fn render_mover(children: &[MathMlNode]) -> String {
    let parts = element_children(children);
    let base = parts.first().map_or_else(String::new, |n| render_node(n));
    let over_node = parts.get(1);
    let over_raw = over_node.map_or_else(String::new, |n| match n {
        MathMlNode::Element { children, .. } => collect_raw_text(children),
        MathMlNode::Text(text) => text.clone(),
    });
    if let Some(accent) = map_over_accent(over_raw.trim()) {
        return format!(r"\{accent}{{{base}}}");
    }
    let over = over_node.map_or_else(String::new, |n| render_node(n));
    if over.is_empty() {
        base
    } else if is_large_operator(base.trim()) {
        format!("{}^{{{over}}}", base.trim())
    } else {
        format!(r"\overset{{{over}}}{{{base}}}")
    }
}

fn map_over_accent(accent: &str) -> Option<&'static str> {
    match accent {
        "→" | "\u{20d7}" => Some("vec"),
        "^" | "ˆ" | "\u{0302}" => Some("hat"),
        "·" | "." | "˙" | "⋅" | "\u{0307}" => Some("dot"),
        "¨" | "\u{0308}" => Some("ddot"),
        "-" | "−" | "¯" | "‾" | "\u{0304}" => Some("bar"),
        "˜" | "~" | "\u{0303}" => Some("tilde"),
        _ => None,
    }
}

fn render_munder(children: &[MathMlNode]) -> String {
    let parts = element_children(children);
    let base = parts.first().map_or_else(String::new, |n| render_node(n));
    let under = parts.get(1).map_or_else(String::new, |n| render_node(n));
    if under.is_empty() {
        base
    } else if is_large_operator(base.trim()) {
        format!("{}_{{{under}}}", base.trim())
    } else {
        format!(r"\underset{{{under}}}{{{base}}}")
    }
}

fn render_munderover(children: &[MathMlNode]) -> String {
    let parts = element_children(children);
    let base = parts.first().map_or_else(String::new, |n| render_node(n));
    let under = parts.get(1).map_or_else(String::new, |n| render_node(n));
    let over = parts.get(2).map_or_else(String::new, |n| render_node(n));
    if is_large_operator(base.trim()) {
        let mut out = base.trim().to_owned();
        if !under.is_empty() {
            out.push_str(&format!("_{{{under}}}"));
        }
        if !over.is_empty() {
            out.push_str(&format!("^{{{over}}}"));
        }
        out
    } else {
        format!(r"\overset{{{over}}}{{\underset{{{under}}}{{{base}}}}}")
    }
}

fn is_large_operator(s: &str) -> bool {
    matches!(
        s,
        r"\sum"
            | r"\prod"
            | r"\int"
            | r"\oint"
            | r"\lim"
            | r"\min"
            | r"\max"
            | r"\sup"
            | r"\inf"
            | r"\bigcup"
            | r"\bigcap"
    )
}

fn render_fenced(attrs: &MathMlAttrs, children: &[MathMlNode]) -> String {
    let open = attrs.open.as_deref().unwrap_or("(").trim();
    let close = attrs.close.as_deref().unwrap_or(")").trim();
    let parts = element_children(children);
    if parts.len() == 1
        && let Some((_, table_children)) = unwrap_table(parts[0])
        && let Some(env) = fenced_table_env(open, (!close.is_empty()).then_some(close))
    {
        return render_table_with_env(table_children, env);
    }
    let seps: Vec<char> = attrs
        .separators
        .as_deref()
        .unwrap_or(",")
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    let mut inner = String::new();
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 && !seps.is_empty() {
            let sep = seps[idx.min(seps.len()) - 1];
            inner.push(sep);
        }
        inner.push_str(&render_node(part));
    }
    format!(
        "{}{inner}{}",
        render_math_text(open),
        render_math_text(close)
    )
}

fn render_enclose(attrs: &MathMlAttrs, children: &[MathMlNode]) -> String {
    let inner = render_sequence(children);
    match attrs.notation.as_deref().unwrap_or("").trim() {
        "radical" => format!(r"\sqrt{{{inner}}}"),
        "box" | "roundedbox" | "circle" => format!(r"\boxed{{{inner}}}"),
        "top" => format!(r"\overline{{{inner}}}"),
        "bottom" => format!(r"\underline{{{inner}}}"),
        "updiagonalstrike" => format!(r"\cancel{{{inner}}}"),
        "downdiagonalstrike" => format!(r"\bcancel{{{inner}}}"),
        "horizontalstrike" | "verticalstrike" => format!(r"\xcancel{{{inner}}}"),
        _ => inner,
    }
}

fn render_table(attrs: &MathMlAttrs, children: &[MathMlNode]) -> String {
    let table_aligns = parse_columnalign(attrs.columnalign.as_deref());
    let mut rows = Vec::new();
    let mut col_aligns: Vec<Option<char>> = Vec::new();
    for child in element_children(children) {
        if let MathMlNode::Element {
            tag,
            attrs: row_attrs,
            children: row_children,
        } = child
            && matches!(tag.as_str(), "mtr" | "mlabeledtr")
        {
            let row_aligns = parse_columnalign(row_attrs.columnalign.as_deref());
            let mut cells = Vec::new();
            for (col_idx, cell) in element_children(row_children).into_iter().enumerate() {
                let cell_align = match cell {
                    MathMlNode::Element { attrs, .. } => {
                        parse_columnalign(attrs.columnalign.as_deref())
                            .first()
                            .copied()
                    }
                    MathMlNode::Text(_) => None,
                };
                let align = cell_align
                    .or_else(|| align_for_col(&row_aligns, col_idx))
                    .or_else(|| align_for_col(&table_aligns, col_idx));
                if col_aligns.len() <= col_idx {
                    col_aligns.resize(col_idx + 1, None);
                }
                if col_aligns[col_idx].is_none() {
                    col_aligns[col_idx] = align;
                }
                cells.push(render_node(cell));
            }
            rows.push(cells.join(" & "));
        }
    }
    if rows.is_empty() {
        return String::new();
    }
    let has_non_center = col_aligns.iter().any(|a| matches!(a, Some('l' | 'r')));
    if has_non_center {
        let spec: String = col_aligns.iter().map(|a| a.unwrap_or('c')).collect();
        format!(
            r"\begin{{array}}{{{spec}}} {} \end{{array}}",
            rows.join(r" \\ ")
        )
    } else {
        format!(r"\begin{{matrix}} {} \end{{matrix}}", rows.join(r" \\ "))
    }
}

fn render_table_with_env(children: &[MathMlNode], env: &str) -> String {
    let mut rows = Vec::new();
    for child in element_children(children) {
        if let MathMlNode::Element {
            tag,
            children: row_children,
            ..
        } = child
            && matches!(tag.as_str(), "mtr" | "mlabeledtr")
        {
            let cells: Vec<String> = element_children(row_children)
                .into_iter()
                .map(render_node)
                .collect();
            rows.push(cells.join(" & "));
        }
    }
    if rows.is_empty() {
        return String::new();
    }
    format!(r"\begin{{{env}}} {} \end{{{env}}}", rows.join(r" \\ "))
}

fn parse_columnalign(raw: Option<&str>) -> Vec<char> {
    raw.unwrap_or("")
        .split_whitespace()
        .filter_map(|token| match token.to_ascii_lowercase().as_str() {
            "left" => Some('l'),
            "right" => Some('r'),
            "center" => Some('c'),
            _ => None,
        })
        .collect()
}

fn align_for_col(aligns: &[char], col_idx: usize) -> Option<char> {
    if aligns.is_empty() {
        None
    } else {
        Some(aligns[col_idx.min(aligns.len() - 1)])
    }
}

fn render_multiscripts(children: &[MathMlNode]) -> String {
    let parts = element_children(children);
    let Some(base_node) = parts.first() else {
        return String::new();
    };
    let mut out = group_script_base(&render_node(base_node));
    let mut i = 1;
    while i < parts.len() {
        if let MathMlNode::Element { tag, .. } = parts[i]
            && tag == "mprescripts"
        {
            break;
        }
        let sub = render_node(parts[i]);
        let sup = parts
            .get(i + 1)
            .map_or_else(String::new, |n| render_node(n));
        if !sub.is_empty() {
            out.push_str(&format!("_{{{sub}}}"));
        }
        if !sup.is_empty() {
            out.push_str(&format!("^{{{sup}}}"));
        }
        i += 2;
    }
    out
}

fn wrap_mathvariant(variant: Option<&str>, body: String) -> String {
    if body.is_empty() {
        return body;
    }
    match variant {
        Some("bold" | "bold-italic") => format!(r"\mathbf{{{body}}}"),
        Some("double-struck") => format!(r"\mathbb{{{body}}}"),
        Some("script" | "bold-script") => format!(r"\mathcal{{{body}}}"),
        Some("fraktur" | "bold-fraktur") => format!(r"\mathfrak{{{body}}}"),
        Some("sans-serif" | "bold-sans-serif") => format!(r"\mathsf{{{body}}}"),
        Some("monospace") => format!(r"\mathtt{{{body}}}"),
        Some("normal") => format!(r"\mathrm{{{body}}}"),
        _ => body,
    }
}

fn is_known_tex_function(name: &str) -> bool {
    matches!(
        name,
        "sin"
            | "cos"
            | "tan"
            | "cot"
            | "sec"
            | "csc"
            | "arcsin"
            | "arccos"
            | "arctan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "log"
            | "ln"
            | "exp"
            | "lim"
            | "det"
            | "dim"
            | "gcd"
            | "hom"
            | "ker"
            | "max"
            | "min"
            | "sup"
            | "inf"
            | "arg"
            | "deg"
            | "Pr"
    )
}

fn render_math_text(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if matches!(ch, '\u{2061}' | '\u{200b}' | '\u{00a0}') {
            continue;
        }
        if let Some(cmd) = map_unicode_symbol(ch) {
            append_with_command_boundary(&mut out, cmd);
        } else if let Some(styled) = map_math_alphanumeric(ch) {
            append_with_command_boundary(&mut out, &styled);
        } else {
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf);
            append_with_command_boundary(&mut out, s);
        }
    }
    out
}

fn map_math_alphanumeric(ch: char) -> Option<String> {
    let code = ch as u32;
    let ranges: &[(u32, u32, char, &str)] = &[
        (0x1D400, 0x1D419, 'A', r"\mathbf"),
        (0x1D41A, 0x1D433, 'a', r"\mathbf"),
        (0x1D434, 0x1D44D, 'A', ""),
        (0x1D44E, 0x1D467, 'a', ""),
        (0x1D468, 0x1D481, 'A', r"\mathbf"),
        (0x1D482, 0x1D49B, 'a', r"\mathbf"),
        (0x1D49C, 0x1D4B5, 'A', r"\mathcal"),
        (0x1D4B6, 0x1D4CF, 'a', r"\mathcal"),
        (0x1D4D0, 0x1D4E9, 'A', r"\mathcal"),
        (0x1D4EA, 0x1D503, 'a', r"\mathcal"),
        (0x1D504, 0x1D51D, 'A', r"\mathfrak"),
        (0x1D51E, 0x1D537, 'a', r"\mathfrak"),
        (0x1D538, 0x1D551, 'A', r"\mathbb"),
        (0x1D552, 0x1D56B, 'a', r"\mathbb"),
        (0x1D56C, 0x1D585, 'A', r"\mathfrak"),
        (0x1D586, 0x1D59F, 'a', r"\mathfrak"),
        (0x1D5A0, 0x1D5B9, 'A', r"\mathsf"),
        (0x1D5BA, 0x1D5D3, 'a', r"\mathsf"),
        (0x1D5D4, 0x1D5ED, 'A', r"\mathsf"),
        (0x1D5EE, 0x1D607, 'a', r"\mathsf"),
        (0x1D670, 0x1D689, 'A', r"\mathtt"),
        (0x1D68A, 0x1D6A3, 'a', r"\mathtt"),
        (0x1D7CE, 0x1D7D7, '0', r"\mathbf"),
        (0x1D7D8, 0x1D7E1, '0', r"\mathbb"),
        (0x1D7E2, 0x1D7EB, '0', r"\mathsf"),
        (0x1D7EC, 0x1D7F5, '0', r"\mathsf"),
        (0x1D7F6, 0x1D7FF, '0', r"\mathtt"),
    ];
    for &(start, end, base, cmd) in ranges {
        if (start..=end).contains(&code) {
            let letter = char::from_u32(base as u32 + (code - start))?;
            return Some(if cmd.is_empty() {
                letter.to_string()
            } else {
                format!("{cmd}{{{letter}}}")
            });
        }
    }
    None
}

fn map_unicode_symbol(ch: char) -> Option<&'static str> {
    match ch {
        // Greek lowercase
        'α' => Some(r"\alpha"),
        'β' => Some(r"\beta"),
        'γ' => Some(r"\gamma"),
        'δ' => Some(r"\delta"),
        'ε' => Some(r"\varepsilon"),
        'ϵ' => Some(r"\epsilon"),
        'ζ' => Some(r"\zeta"),
        'η' => Some(r"\eta"),
        'θ' => Some(r"\theta"),
        'ϑ' => Some(r"\vartheta"),
        'ι' => Some(r"\iota"),
        'κ' => Some(r"\kappa"),
        'λ' => Some(r"\lambda"),
        'μ' => Some(r"\mu"),
        'ν' => Some(r"\nu"),
        'ξ' => Some(r"\xi"),
        'π' => Some(r"\pi"),
        'ϖ' => Some(r"\varpi"),
        'ρ' => Some(r"\rho"),
        'ϱ' => Some(r"\varrho"),
        'σ' => Some(r"\sigma"),
        'ς' => Some(r"\varsigma"),
        'τ' => Some(r"\tau"),
        'υ' => Some(r"\upsilon"),
        'φ' => Some(r"\varphi"),
        'ϕ' => Some(r"\phi"),
        'χ' => Some(r"\chi"),
        'ψ' => Some(r"\psi"),
        'ω' => Some(r"\omega"),
        // Greek uppercase
        'Α' => Some("A"),
        'Β' => Some("B"),
        'Γ' => Some(r"\Gamma"),
        'Δ' => Some(r"\Delta"),
        'Ε' => Some("E"),
        'Ζ' => Some("Z"),
        'Η' => Some("H"),
        'Θ' => Some(r"\Theta"),
        'Ι' => Some("I"),
        'Κ' => Some("K"),
        'Λ' => Some(r"\Lambda"),
        'Μ' => Some("M"),
        'Ν' => Some("N"),
        'Ξ' => Some(r"\Xi"),
        'Π' => Some(r"\Pi"),
        'Ρ' => Some("P"),
        'Σ' => Some(r"\Sigma"),
        'Τ' => Some("T"),
        'Υ' => Some(r"\Upsilon"),
        'Φ' => Some(r"\Phi"),
        'Χ' => Some("X"),
        'Ψ' => Some(r"\Psi"),
        'Ω' => Some(r"\Omega"),
        // Operators, delimiters, relations, symbols
        '−' | '–' => Some("-"),
        '±' => Some(r"\pm"),
        '∓' => Some(r"\mp"),
        '×' => Some(r"\times"),
        '÷' => Some(r"\div"),
        '⋅' | '·' => Some(r"\cdot"),
        '∗' => Some(r"\ast"),
        '•' => Some(r"\bullet"),
        '∘' => Some(r"\circ"),
        '⊗' => Some(r"\otimes"),
        '⊕' => Some(r"\oplus"),
        '†' => Some(r"\dagger"),
        '‡' => Some(r"\ddagger"),
        '′' => Some("'"),
        '″' => Some("''"),
        '∂' => Some(r"\partial"),
        '∇' => Some(r"\nabla"),
        '∞' => Some(r"\infty"),
        'ℏ' => Some(r"\hbar"),
        '∑' => Some(r"\sum"),
        '∏' => Some(r"\prod"),
        '∫' => Some(r"\int"),
        '∮' => Some(r"\oint"),
        '〈' | '⟨' => Some(r"\langle"),
        '〉' | '⟩' => Some(r"\rangle"),
        '≤' => Some(r"\le"),
        '≥' => Some(r"\ge"),
        '≠' => Some(r"\neq"),
        '≈' => Some(r"\approx"),
        '≡' => Some(r"\equiv"),
        '∼' => Some(r"\sim"),
        '≃' => Some(r"\simeq"),
        '≅' => Some(r"\cong"),
        '∝' => Some(r"\propto"),
        '∈' | '∊' => Some(r"\in"),
        '∉' => Some(r"\notin"),
        '⊂' => Some(r"\subset"),
        '⊃' => Some(r"\supset"),
        '⊆' => Some(r"\subseteq"),
        '⊇' => Some(r"\supseteq"),
        '∪' => Some(r"\cup"),
        '∩' => Some(r"\cap"),
        '∅' => Some(r"\emptyset"),
        '∀' => Some(r"\forall"),
        '∃' => Some(r"\exists"),
        '¬' => Some(r"\neg"),
        '∧' => Some(r"\wedge"),
        '∨' => Some(r"\vee"),
        '⊥' => Some(r"\perp"),
        '∥' => Some(r"\parallel"),
        '→' => Some(r"\to"),
        '←' => Some(r"\leftarrow"),
        '↔' => Some(r"\leftrightarrow"),
        '⇒' => Some(r"\Rightarrow"),
        '⇐' => Some(r"\Leftarrow"),
        '⇔' => Some(r"\Leftrightarrow"),
        '↦' => Some(r"\mapsto"),
        '…' => Some(r"\ldots"),
        '⋯' => Some(r"\cdots"),
        '⋮' => Some(r"\vdots"),
        '⋱' => Some(r"\ddots"),
        '△' => Some(r"\triangle"),
        '∠' => Some(r"\angle"),
        '□' => Some(r"\square"),
        '◇' => Some(r"\diamond"),
        '∴' => Some(r"\therefore"),
        '∵' => Some(r"\because"),
        '°' => Some(r"^{\circ}"),
        'ℂ' => Some(r"\mathbb{C}"),
        'ℍ' => Some(r"\mathbb{H}"),
        'ℕ' => Some(r"\mathbb{N}"),
        'ℙ' => Some(r"\mathbb{P}"),
        'ℚ' => Some(r"\mathbb{Q}"),
        'ℝ' => Some(r"\mathbb{R}"),
        'ℤ' => Some(r"\mathbb{Z}"),
        'ℓ' => Some(r"\ell"),
        '℘' => Some(r"\wp"),
        'ℜ' => Some(r"\Re"),
        'ℑ' => Some(r"\Im"),
        'ℵ' => Some(r"\aleph"),
        '⌊' => Some(r"\lfloor"),
        '⌋' => Some(r"\rfloor"),
        '⌈' => Some(r"\lceil"),
        '⌉' => Some(r"\rceil"),
        '‖' => Some(r"\Vert"),
        '≪' => Some(r"\ll"),
        '≫' => Some(r"\gg"),
        '≺' => Some(r"\prec"),
        '≻' => Some(r"\succ"),
        '⪯' => Some(r"\preceq"),
        '⪰' => Some(r"\succeq"),
        '⊈' => Some(r"\nsubseteq"),
        '⊉' => Some(r"\nsupseteq"),
        '∋' => Some(r"\ni"),
        '∌' => Some(r"\notni"),
        '∄' => Some(r"\nexists"),
        '⊤' => Some(r"\top"),
        '⊢' => Some(r"\vdash"),
        '⊣' => Some(r"\dashv"),
        '⊨' => Some(r"\models"),
        '≍' => Some(r"\asymp"),
        '≐' => Some(r"\doteq"),
        '≔' => Some(r"\coloneqq"),
        '≕' => Some(r"\eqqcolon"),
        '∖' => Some(r"\setminus"),
        '⊖' => Some(r"\ominus"),
        '⊘' => Some(r"\oslash"),
        '⊙' => Some(r"\odot"),
        '⋆' => Some(r"\star"),
        '∤' => Some(r"\nmid"),
        '∬' => Some(r"\iint"),
        '∭' => Some(r"\iiint"),
        '↑' => Some(r"\uparrow"),
        '↓' => Some(r"\downarrow"),
        '↕' => Some(r"\updownarrow"),
        '⇑' => Some(r"\Uparrow"),
        '⇓' => Some(r"\Downarrow"),
        '↗' => Some(r"\nearrow"),
        '↘' => Some(r"\searrow"),
        '↙' => Some(r"\swarrow"),
        '↖' => Some(r"\nwarrow"),
        '↪' => Some(r"\hookrightarrow"),
        '↩' => Some(r"\hookleftarrow"),
        '“' | '”' => Some("\""),
        '{' => Some(r"\{"),
        '}' => Some(r"\}"),
        '%' => Some(r"\%"),
        '#' => Some(r"\#"),
        '&' => Some(r"\&"),
        '$' => Some(r"\$"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::document::math::render_display_png;
    use crate::document::text::{ParagraphRole, parse_document};
    use ratex_parser::parse;

    #[test]
    fn converts_presentation_mathml_display_equations_to_valid_latex() {
        let html = r#"
        <html><body>
          <p>Spin matrix:</p>
          <math xmlns="http://www.w3.org/1998/Math/MathML" display="block">
            <mrow>
              <msub><mi>σ</mi><mi>z</mi></msub>
              <mo>=</mo>
              <mrow>
                <mo>(</mo>
                <mtable>
                  <mtr><mtd><mn>1</mn></mtd><mtd><mn>0</mn></mtd></mtr>
                  <mtr><mtd><mn>0</mn></mtd><mtd><mo>−</mo><mn>1</mn></mtd></mtr>
                </mtable>
                <mo>)</mo>
              </mrow>
            </mrow>
          </math>
        </body></html>
        "#;
        let doc = parse_document("test.xhtml", html).expect("parse document");
        let math_para = doc
            .paragraphs
            .iter()
            .find(|p| p.role == ParagraphRole::Math)
            .expect("display math paragraph");
        let latex = math_para.math_latex.as_deref().expect("math latex");
        assert!(latex.contains(r"\sigma_{z}"), "latex was: {latex}");
        assert!(latex.contains(r"\begin{pmatrix}"), "latex was: {latex}");
        parse(latex).expect("ratex_parser should accept generated LaTeX");
        let png = render_display_png(latex, true).expect("render_display_png");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn converts_accents_limits_fractions_roots_and_braket() {
        let html = r#"
        <html><body>
          <math display="block">
            <mrow>
              <mover><mi>r</mi><mo>→</mo></mover>
              <mo>=</mo>
              <munder><mo>∑</mo><mi>i</mi></munder>
              <mfrac>
                <mrow><mo>|</mo><msub><mi>ψ</mi><mi>i</mi></msub><mo>〉</mo></mrow>
                <msqrt><mn>2</mn></msqrt>
              </mfrac>
              <mo>+</mo>
              <mroot><mi>x</mi><mn>3</mn></mroot>
            </mrow>
          </math>
        </body></html>
        "#;
        let doc = parse_document("test.xhtml", html).expect("parse document");
        let math_para = doc
            .paragraphs
            .iter()
            .find(|p| p.role == ParagraphRole::Math)
            .expect("display math paragraph");
        let latex = math_para.math_latex.as_deref().expect("math latex");
        assert!(latex.contains(r"\vec{r}"), "latex was: {latex}");
        assert!(latex.contains(r"\sum_{i}"), "latex was: {latex}");
        assert!(latex.contains(r"\frac{"), "latex was: {latex}");
        assert!(latex.contains(r"\sqrt{2}"), "latex was: {latex}");
        assert!(latex.contains(r"\sqrt[3]{x}"), "latex was: {latex}");
        assert!(latex.contains(r"\rangle"), "latex was: {latex}");
        parse(latex).expect("ratex_parser should accept generated LaTeX");
    }

    #[test]
    fn converts_inline_mathml_and_namespaced_math_tags() {
        let html = r#"
        <html><body>
          <p>Energy is <m:math display="inline"><m:mi>ℏ</m:mi><m:mi>ω</m:mi></m:math> here.</p>
        </body></html>
        "#;
        let doc = parse_document("test.xhtml", html).expect("parse document");
        let body = &doc.paragraphs[0].text;
        assert!(body.contains('ℏ'), "body was: {body}");
        assert!(body.contains('ω'), "body was: {body}");
    }

    #[test]
    fn prefers_tex_annotation_and_alttext_over_mathml() {
        let html = r#"
        <html><body>
          <math display="block" alttext="a + b">
            <semantics>
              <mrow><mi>x</mi></mrow>
              <annotation encoding="application/x-tex">c + d</annotation>
            </semantics>
          </math>
          <math display="block" alttext="a + b">
            <mrow><mi>x</mi></mrow>
          </math>
        </body></html>
        "#;
        let doc = parse_document("test.xhtml", html).expect("parse document");
        let math_paras: Vec<&str> = doc
            .paragraphs
            .iter()
            .filter(|p| p.role == ParagraphRole::Math)
            .filter_map(|p| p.math_latex.as_deref())
            .collect();
        assert_eq!(math_paras, vec!["c + d", "a + b"]);
    }

    #[test]
    fn renders_html_mathml_macros_and_internal_symbols_cleanly_in_unicode() {
        use crate::document::math::render_inline_unicode;

        assert_eq!(render_inline_unicode(r"a \neq b"), "a ≠ b");
        assert_eq!(render_inline_unicode(r"x \notin S"), "x ∉ S");
        assert_eq!(render_inline_unicode(r"a \coloneqq b"), "a ≔ b");
        assert_eq!(render_inline_unicode(r"a + \cdots + b"), "a + ⋯ + b");
        assert_eq!(render_inline_unicode(r"\imath + \jmath"), "ı + ȷ");
        assert_eq!(render_inline_unicode(r"a \not< b"), "a ≮ b");
        assert!(!render_inline_unicode(r"a \neq b").contains("@not"));
    }

    #[test]
    fn converts_fenced_matrices_cases_columnalign_bold_mtext_and_unicode_alnum() {
        let html = r#"
        <html><body>
          <math display="block">
            <mrow>
              <mi>ℝ</mi><mo>∋</mo><mi>𝐱</mi><mo>=</mo>
              <mo>{</mo>
              <mtable>
                <mtr><mtd><mn>1</mn></mtd><mtd><mtext class="bold1">A</mtext></mtd></mtr>
                <mtr><mtd><mn>0</mn></mtd><mtd><mtext class="italic1">else</mtext></mtd></mtr>
              </mtable>
            </mrow>
          </math>
        </body></html>
        "#;
        let doc = parse_document("test.xhtml", html).expect("parse document");
        let math_para = doc
            .paragraphs
            .iter()
            .find(|p| p.role == ParagraphRole::Math)
            .expect("display math paragraph");
        let latex = math_para.math_latex.as_deref().expect("math latex");
        assert!(latex.contains(r"\mathbb{R}"), "latex was: {latex}");
        assert!(latex.contains(r"\mathbf{x}"), "latex was: {latex}");
        assert!(latex.contains(r"\begin{cases}"), "latex was: {latex}");
        assert!(latex.contains(r"\mathbf{A}"), "latex was: {latex}");
        assert!(latex.contains(r"\textit{else}"), "latex was: {latex}");
        parse(latex).expect("ratex_parser should accept generated LaTeX");
    }

    #[test]
    fn promotes_plain_equation_layout_tables_with_numbers_and_anchors() {
        let html = r##"
        <html><body>
          <p>See <a href="#Eq6-2">Eq. 6.2</a>:</p>
          <table>
            <tr>
              <td><p class="eqn" id="Eq6-2"><math display="block"><mrow><mrow><mo>〈</mo><msub><mi>σ</mi><mi>A</mi></msub><msub><mi>σ</mi><mi>B</mi></msub><mo>〉</mo></mrow><mo>≠</mo><mn>0.</mn></mrow></math></p></td>
              <td><p class="eqn-as1"><math display="block"><mrow><mo>(</mo><mn>6.2</mn><mo>)</mo></mrow></math></p></td>
            </tr>
          </table>
        </body></html>
        "##;
        let doc = parse_document("ch6.xhtml", html).expect("parse document");
        assert!(
            doc.paragraphs
                .iter()
                .all(|p| p.role != ParagraphRole::Table),
            "equation layout table should not become Table"
        );
        let math_para = doc
            .paragraphs
            .iter()
            .find(|p| p.role == ParagraphRole::Math)
            .expect("display math paragraph");
        let latex = math_para.math_latex.as_deref().expect("math latex");
        assert!(latex.contains(r"\neq"), "latex was: {latex}");
        assert!(latex.contains(r"\text{(6.2)}"), "latex was: {latex}");
        assert!(
            math_para.text.contains('≠') && !math_para.text.contains("@not"),
            "rendered text was: {}",
            math_para.text
        );
        assert!(
            doc.semantics.anchors.iter().any(|a| a.fragment == "Eq6-2"),
            "expected Eq6-2 anchor to be preserved: {:?}",
            doc.semantics.anchors
        );
        parse(latex).expect("ratex_parser should accept equation with label");
    }
}
