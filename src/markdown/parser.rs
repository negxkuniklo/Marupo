use crate::markdown::frontmatter::{extract_frontmatter, FrontmatterData};
use crate::markdown::math::{parse_latex_math, MathNode};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    pub fn default_title(&self) -> &'static str {
        match self {
            Self::Note => "NOTE / 補足",
            Self::Tip => "TIP / ヒント",
            Self::Important => "IMPORTANT / 重要",
            Self::Warning => "WARNING / 注意",
            Self::Caution => "CAUTION / 警告",
        }
    }

    pub fn colors(&self) -> ([u8; 3], [u8; 3], [u8; 3]) {
        // Returns (accent_border_color, background_tint, title_text_color)
        match self {
            Self::Note => ([37, 99, 235], [239, 246, 255], [29, 78, 216]),
            Self::Tip => ([22, 163, 74], [240, 253, 244], [21, 128, 61]),
            Self::Important => ([147, 51, 234], [250, 245, 255], [126, 34, 206]),
            Self::Warning => ([217, 119, 6], [255, 251, 235], [180, 83, 9]),
            Self::Caution => ([220, 38, 38], [254, 242, 242], [185, 28, 28]),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InlineFlags {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub highlight: bool,
    pub link_url: Option<String>,
}

#[derive(Debug, Clone)]
pub enum InlineSpan {
    Text { text: String, flags: InlineFlags },
    InlineCode { code: String, flags: InlineFlags },
    InlineMath(MathNode),
    FootnoteRef { label: String, number: usize },
    SoftBreak,
    HardBreak,
}

impl InlineSpan {
    pub fn plain_text(&self) -> String {
        match self {
            Self::Text { text, .. } => text.clone(),
            Self::InlineCode { code, .. } => code.clone(),
            Self::InlineMath(_) => "[数式]".to_string(),
            Self::FootnoteRef { number, .. } => format!("[{}]", number),
            Self::SoftBreak | Self::HardBreak => " ".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ListItem {
    pub checked: Option<bool>,
    pub spans: Vec<InlineSpan>,
    pub sub_blocks: Vec<DocBlock>,
}

#[derive(Debug, Clone)]
pub enum DocBlock {
    Heading {
        level: u8,
        spans: Vec<InlineSpan>,
        plain_text: String,
    },
    Paragraph(Vec<InlineSpan>),
    CodeBlock {
        lang: Option<String>,
        code: String,
    },
    BlockQuote(Vec<DocBlock>),
    Callout {
        kind: CalloutKind,
        title: String,
        blocks: Vec<DocBlock>,
    },
    List {
        ordered: Option<u64>,
        items: Vec<ListItem>,
    },
    Table {
        alignments: Vec<ColumnAlign>,
        headers: Vec<Vec<InlineSpan>>,
        rows: Vec<Vec<Vec<InlineSpan>>>,
    },
    DisplayMath(MathNode),
    HorizontalRule,
    PageBreak,
    TocPlaceholder,
}

#[derive(Debug, Clone)]
pub struct FootnoteDef {
    pub label: String,
    pub number: usize,
    pub spans: Vec<InlineSpan>,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedDocument {
    pub frontmatter: FrontmatterData,
    pub blocks: Vec<DocBlock>,
    pub footnotes: Vec<FootnoteDef>,
}

pub fn parse_markdown(input: &str) -> ParsedDocument {
    let (frontmatter, body) = extract_frontmatter(input);
    let pb_preprocessed = preprocess_page_break_html(body);
    let (indent_preprocessed, indent_sentinel) = preprocess_line_indent(&pb_preprocessed);
    let (preprocessed, emphasis_sentinel) = preprocess_cjk_emphasis(&indent_preprocessed);

    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_MATH);

    let parser = Parser::new_ext(&preprocessed, opts);
    let events: Vec<Event> = parser.collect();

    let mut builder = AstBuilder::new(emphasis_sentinel, indent_sentinel);
    builder.process_events(&events);

    ParsedDocument {
        frontmatter,
        blocks: builder.root_blocks,
        footnotes: builder.footnotes,
    }
}

enum Container {
    Root,
    Heading { level: u8, spans: Vec<InlineSpan> },
    Paragraph { spans: Vec<InlineSpan> },
    CodeBlock { lang: Option<String>, code: String },
    HtmlBlock { raw: String },
    BlockQuote { blocks: Vec<DocBlock> },
    List { ordered: Option<u64>, items: Vec<ListItem> },
    Item {
        checked: Option<bool>,
        spans: Vec<InlineSpan>,
        sub_blocks: Vec<DocBlock>,
    },
    Table {
        alignments: Vec<ColumnAlign>,
        headers: Vec<Vec<InlineSpan>>,
        rows: Vec<Vec<Vec<InlineSpan>>>,
        in_head: bool,
        current_row: Vec<Vec<InlineSpan>>,
    },
    TableCell { spans: Vec<InlineSpan> },
    FootnoteDefinition { label: String, spans: Vec<InlineSpan> },
}

struct AstBuilder {
    root_blocks: Vec<DocBlock>,
    stack: Vec<Container>,
    flags: InlineFlags,
    footnote_numbers: HashMap<String, usize>,
    footnotes: Vec<FootnoteDef>,
    emphasis_sentinel: Option<char>,
    indent_sentinel: Option<char>,
}

impl AstBuilder {
    fn new(emphasis_sentinel: Option<char>, indent_sentinel: Option<char>) -> Self {
        Self {
            root_blocks: Vec::new(),
            stack: vec![Container::Root],
            flags: InlineFlags::default(),
            footnote_numbers: HashMap::new(),
            footnotes: Vec::new(),
            emphasis_sentinel,
            indent_sentinel,
        }
    }

    fn strip_sentinels(&self, raw: &str) -> String {
        let mut s = raw.to_string();
        if let Some(es) = self.emphasis_sentinel {
            if s.contains(es) {
                s = s.replace(es, "");
            }
        }
        if let Some(is) = self.indent_sentinel {
            if s.contains(is) {
                s = s.replace(is, "");
            }
        }
        s
    }

    fn get_or_assign_footnote(&mut self, label: &str) -> usize {
        if let Some(&num) = self.footnote_numbers.get(label) {
            num
        } else {
            let next = self.footnote_numbers.len() + 1;
            self.footnote_numbers.insert(label.to_string(), next);
            next
        }
    }

    fn process_events(&mut self, events: &[Event]) {
        for ev in events {
            match ev {
                Event::Start(tag) => self.start_tag(tag),
                Event::End(tag_end) => self.end_tag(tag_end),
                Event::Text(text) => self.push_text_with_highlights(text),
                Event::Code(code) => {
                    let span = InlineSpan::InlineCode {
                        code: self.strip_sentinels(code),
                        flags: self.flags.clone(),
                    };
                    self.push_inline(span);
                }
                Event::InlineMath(math_str) => {
                    let node = parse_latex_math(math_str);
                    self.push_inline(InlineSpan::InlineMath(node));
                }
                Event::DisplayMath(math_str) => {
                    let node = parse_latex_math(math_str);
                    self.push_block(DocBlock::DisplayMath(node));
                }
                Event::SoftBreak => self.push_inline(InlineSpan::SoftBreak),
                Event::HardBreak => self.push_inline(InlineSpan::HardBreak),
                Event::Rule => self.push_block(DocBlock::HorizontalRule),
                Event::Html(html) => {
                    if let Some(Container::HtmlBlock { raw }) = self.stack.last_mut() {
                        raw.push_str(html);
                    } else {
                        self.handle_html_fragment(html);
                    }
                }
                Event::InlineHtml(html) => self.handle_inline_html(html),
                Event::FootnoteReference(label) => {
                    let num = self.get_or_assign_footnote(label);
                    self.push_inline(InlineSpan::FootnoteRef {
                        label: label.to_string(),
                        number: num,
                    });
                }
                Event::TaskListMarker(checked) => {
                    for cont in self.stack.iter_mut().rev() {
                        if let Container::Item {
                            checked: item_checked,
                            ..
                        } = cont
                        {
                            *item_checked = Some(*checked);
                            break;
                        }
                    }
                }
            }
        }
    }

    fn start_tag(&mut self, tag: &Tag) {
        match tag {
            Tag::Paragraph => {
                self.stack.push(Container::Paragraph { spans: Vec::new() });
            }
            Tag::Heading { level, .. } => {
                let lvl = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                self.stack.push(Container::Heading {
                    level: lvl,
                    spans: Vec::new(),
                });
            }
            Tag::BlockQuote(_) => {
                self.stack
                    .push(Container::BlockQuote { blocks: Vec::new() });
            }
            Tag::CodeBlock(kind) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => {
                        let t = l.trim();
                        if t.is_empty() {
                            None
                        } else {
                            Some(t.to_string())
                        }
                    }
                    CodeBlockKind::Indented => None,
                };
                self.stack.push(Container::CodeBlock {
                    lang,
                    code: String::new(),
                });
            }
            Tag::HtmlBlock => {
                self.stack.push(Container::HtmlBlock { raw: String::new() });
            }
            Tag::List(ordered) => {
                self.stack.push(Container::List {
                    ordered: *ordered,
                    items: Vec::new(),
                });
            }
            Tag::Item => {
                self.stack.push(Container::Item {
                    checked: None,
                    spans: Vec::new(),
                    sub_blocks: Vec::new(),
                });
            }
            Tag::Table(aligns) => {
                let alignments = aligns
                    .iter()
                    .map(|a| match a {
                        Alignment::None | Alignment::Left => ColumnAlign::Left,
                        Alignment::Center => ColumnAlign::Center,
                        Alignment::Right => ColumnAlign::Right,
                    })
                    .collect();
                self.stack.push(Container::Table {
                    alignments,
                    headers: Vec::new(),
                    rows: Vec::new(),
                    in_head: false,
                    current_row: Vec::new(),
                });
            }
            Tag::TableHead => {
                if let Some(Container::Table {
                    in_head,
                    current_row,
                    ..
                }) = self.stack.last_mut()
                {
                    *in_head = true;
                    current_row.clear();
                }
            }
            Tag::TableRow => {
                if let Some(Container::Table { current_row, .. }) = self.stack.last_mut() {
                    current_row.clear();
                }
            }
            Tag::TableCell => {
                self.stack.push(Container::TableCell { spans: Vec::new() });
            }
            Tag::FootnoteDefinition(label) => {
                self.stack.push(Container::FootnoteDefinition {
                    label: label.to_string(),
                    spans: Vec::new(),
                });
            }
            Tag::Strong => self.flags.bold = true,
            Tag::Emphasis => self.flags.italic = true,
            Tag::Strikethrough => self.flags.strikethrough = true,
            Tag::Link { dest_url, .. } => {
                let url = self.strip_sentinels(dest_url);
                self.flags.link_url = Some(url);
            }
            _ => {}
        }
    }

    fn end_tag(&mut self, tag_end: &TagEnd) {
        match tag_end {
            TagEnd::Strong => self.flags.bold = false,
            TagEnd::Emphasis => self.flags.italic = false,
            TagEnd::Strikethrough => self.flags.strikethrough = false,
            TagEnd::Link => self.flags.link_url = None,
            TagEnd::Paragraph => {
                if let Some(Container::Paragraph { spans }) = self.stack.pop() {
                    let spans = resolve_highlights(spans);
                    if spans.is_empty() {
                        return;
                    }
                    let joined: String = spans.iter().map(|s| s.plain_text()).collect();
                    let trimmed = joined.trim();
                    if trimmed.is_empty() {
                        return;
                    }
                    if trimmed.eq_ignore_ascii_case("[toc]")
                        || trimmed.eq_ignore_ascii_case("[[toc]]")
                    {
                        self.push_block(DocBlock::TocPlaceholder);
                    } else if let Some(math_inner) = trimmed
                        .strip_prefix("$$")
                        .and_then(|s| s.strip_suffix("$$"))
                    {
                        self.push_block(DocBlock::DisplayMath(parse_latex_math(math_inner)));
                    } else {
                        // If inside an Item or FootnoteDefinition and item.spans is empty, merge into item.spans
                        match self.stack.last_mut() {
                            Some(Container::Item {
                                spans: item_spans,
                                sub_blocks,
                                ..
                            }) => {
                                if item_spans.is_empty() && sub_blocks.is_empty() {
                                    *item_spans = spans;
                                } else {
                                    sub_blocks.push(DocBlock::Paragraph(spans));
                                }
                            }
                            Some(Container::FootnoteDefinition {
                                spans: fn_spans, ..
                            }) => {
                                if !fn_spans.is_empty() {
                                    fn_spans.push(InlineSpan::SoftBreak);
                                }
                                fn_spans.extend(spans);
                            }
                            _ => {
                                self.push_block(DocBlock::Paragraph(spans));
                            }
                        }
                    }
                }
            }
            TagEnd::Heading(_) => {
                if let Some(Container::Heading { level, spans }) = self.stack.pop() {
                    let spans = resolve_highlights(spans);
                    let plain_text: String = spans.iter().map(|s| s.plain_text()).collect();
                    self.push_block(DocBlock::Heading {
                        level,
                        spans,
                        plain_text: plain_text.trim().to_string(),
                    });
                }
            }
            TagEnd::CodeBlock => {
                if let Some(Container::CodeBlock { lang, code }) = self.stack.pop() {
                    if lang.as_deref() == Some("math") || lang.as_deref() == Some("latex") {
                        self.push_block(DocBlock::DisplayMath(parse_latex_math(&code)));
                    } else {
                        self.push_block(DocBlock::CodeBlock {
                            lang,
                            code: code.trim_end_matches(&['\r', '\n'][..]).to_string(),
                        });
                    }
                }
            }
            TagEnd::HtmlBlock => {
                if let Some(Container::HtmlBlock { raw }) = self.stack.pop() {
                    self.handle_html_fragment(&raw);
                }
            }
            TagEnd::BlockQuote(_) => {
                if let Some(Container::BlockQuote { blocks }) = self.stack.pop() {
                    let block = convert_blockquote_or_callout(blocks);
                    self.push_block(block);
                }
            }
            TagEnd::Item => {
                if let Some(Container::Item {
                    checked,
                    spans,
                    sub_blocks,
                }) = self.stack.pop()
                {
                    let spans = resolve_highlights(spans);
                    if let Some(Container::List { items, .. }) = self.stack.last_mut() {
                        items.push(ListItem {
                            checked,
                            spans,
                            sub_blocks,
                        });
                    }
                }
            }
            TagEnd::List(_) => {
                if let Some(Container::List { ordered, items }) = self.stack.pop() {
                    self.push_block(DocBlock::List { ordered, items });
                }
            }
            TagEnd::TableCell => {
                if let Some(Container::TableCell { spans }) = self.stack.pop() {
                    let spans = resolve_highlights(spans);
                    if let Some(Container::Table { current_row, .. }) = self.stack.last_mut() {
                        current_row.push(spans);
                    }
                }
            }
            TagEnd::TableHead => {
                if let Some(Container::Table {
                    headers,
                    in_head,
                    current_row,
                    ..
                }) = self.stack.last_mut()
                {
                    *headers = std::mem::take(current_row);
                    *in_head = false;
                }
            }
            TagEnd::TableRow => {
                if let Some(Container::Table {
                    rows,
                    in_head,
                    current_row,
                    ..
                }) = self.stack.last_mut()
                {
                    if !*in_head {
                        rows.push(std::mem::take(current_row));
                    }
                }
            }
            TagEnd::Table => {
                if let Some(Container::Table {
                    alignments,
                    headers,
                    rows,
                    ..
                }) = self.stack.pop()
                {
                    self.push_block(DocBlock::Table {
                        alignments,
                        headers,
                        rows,
                    });
                }
            }
            TagEnd::FootnoteDefinition => {
                if let Some(Container::FootnoteDefinition { label, spans }) = self.stack.pop() {
                    let spans = resolve_highlights(spans);
                    let number = self.get_or_assign_footnote(&label);
                    self.footnotes.push(FootnoteDef {
                        label,
                        number,
                        spans,
                    });
                }
            }
            _ => {}
        }
    }

    fn push_text_with_highlights(&mut self, raw_text: &str) {
        let cleaned = self.strip_sentinels(raw_text);
        if let Some(Container::CodeBlock { code, .. }) = self.stack.last_mut() {
            code.push_str(&cleaned);
            return;
        }

        if cleaned.is_empty() {
            return;
        }

        self.push_inline(InlineSpan::Text {
            text: cleaned,
            flags: self.flags.clone(),
        });
    }

    fn handle_html_fragment(&mut self, raw: &str) {
        let info = parse_html_page_break(raw);
        if !info.before && !info.after {
            return;
        }

        let inner_text = self.strip_sentinels(&extract_html_inner_text(raw));
        let has_inner = !inner_text.is_empty();

        if info.before {
            self.push_block(DocBlock::PageBreak);
        }
        if has_inner {
            self.push_block(DocBlock::Paragraph(vec![InlineSpan::Text {
                text: inner_text,
                flags: InlineFlags::default(),
            }]));
        }
        if info.after && (has_inner || !info.before) {
            self.push_block(DocBlock::PageBreak);
        }
    }

    fn handle_inline_html(&mut self, html: &str) {
        let info = parse_html_page_break(html);
        if !info.before && !info.after {
            return;
        }

        if matches!(self.stack.last(), Some(Container::Paragraph { .. })) {
            if let Some(Container::Paragraph { spans }) = self.stack.pop() {
                let spans = resolve_highlights(spans);
                let has_content = spans
                    .iter()
                    .any(|s| !s.plain_text().trim().is_empty());
                if has_content {
                    match self.stack.last_mut() {
                        Some(Container::Item {
                            spans: item_spans,
                            sub_blocks,
                            ..
                        }) => {
                            if item_spans.is_empty() && sub_blocks.is_empty() {
                                *item_spans = spans;
                            } else {
                                sub_blocks.push(DocBlock::Paragraph(spans));
                            }
                        }
                        Some(Container::FootnoteDefinition {
                            spans: fn_spans, ..
                        }) => {
                            if !fn_spans.is_empty() {
                                fn_spans.push(InlineSpan::SoftBreak);
                            }
                            fn_spans.extend(spans);
                        }
                        _ => {
                            self.push_block(DocBlock::Paragraph(spans));
                        }
                    }
                }
                self.push_block(DocBlock::PageBreak);
                self.stack.push(Container::Paragraph { spans: Vec::new() });
            }
        } else {
            self.push_block(DocBlock::PageBreak);
        }
    }

    fn push_inline(&mut self, span: InlineSpan) {
        match self.stack.last_mut() {
            Some(Container::Paragraph { spans })
            | Some(Container::Heading { spans, .. })
            | Some(Container::TableCell { spans })
            | Some(Container::FootnoteDefinition { spans, .. }) => {
                spans.push(span);
            }
            Some(Container::Item { spans, .. }) => {
                spans.push(span);
            }
            _ => {}
        }
    }

    fn push_block(&mut self, block: DocBlock) {
        match self.stack.last_mut() {
            Some(Container::Root) => self.root_blocks.push(block),
            Some(Container::BlockQuote { blocks }) => blocks.push(block),
            Some(Container::Item { sub_blocks, .. }) => sub_blocks.push(block),
            _ => self.root_blocks.push(block),
        }
    }
}

fn resolve_highlights(spans: Vec<InlineSpan>) -> Vec<InlineSpan> {
    enum Token {
        Span(InlineSpan),
        Delim(InlineFlags),
    }

    let mut tokens: Vec<Token> = Vec::with_capacity(spans.len());
    let mut delim_count = 0usize;

    for span in spans {
        match span {
            InlineSpan::Text { text, flags } if text.contains("==") => {
                let mut rest = text.as_str();
                while let Some(idx) = rest.find("==") {
                    if idx > 0 {
                        tokens.push(Token::Span(InlineSpan::Text {
                            text: rest[..idx].to_string(),
                            flags: flags.clone(),
                        }));
                    }
                    tokens.push(Token::Delim(flags.clone()));
                    delim_count += 1;
                    rest = &rest[idx + 2..];
                }
                if !rest.is_empty() {
                    tokens.push(Token::Span(InlineSpan::Text {
                        text: rest.to_string(),
                        flags,
                    }));
                }
            }
            other => tokens.push(Token::Span(other)),
        }
    }

    if delim_count < 2 {
        let mut out = Vec::with_capacity(tokens.len());
        for tok in tokens {
            match tok {
                Token::Span(s) => out.push(s),
                Token::Delim(flags) => out.push(InlineSpan::Text {
                    text: "==".to_string(),
                    flags,
                }),
            }
        }
        return out;
    }

    let mut remaining_delims = delim_count;
    let mut in_highlight = false;
    let mut out: Vec<InlineSpan> = Vec::with_capacity(tokens.len());

    for tok in tokens {
        match tok {
            Token::Delim(flags) => {
                remaining_delims -= 1;
                if in_highlight {
                    in_highlight = false;
                } else if remaining_delims >= 1 {
                    in_highlight = true;
                } else {
                    out.push(InlineSpan::Text {
                        text: "==".to_string(),
                        flags,
                    });
                }
            }
            Token::Span(mut span) => {
                if in_highlight {
                    match &mut span {
                        InlineSpan::Text { flags, .. } | InlineSpan::InlineCode { flags, .. } => {
                            flags.highlight = true;
                        }
                        _ => {}
                    }
                }
                out.push(span);
            }
        }
    }

    out
}

fn convert_blockquote_or_callout(mut blocks: Vec<DocBlock>) -> DocBlock {
    if let Some(DocBlock::Paragraph(spans)) = blocks.first_mut() {
        if let Some(InlineSpan::Text { text, .. }) = spans.first_mut() {
            let trimmed = text.trim_start();
            let markers = [
                ("[!NOTE]", CalloutKind::Note),
                ("[!TIP]", CalloutKind::Tip),
                ("[!IMPORTANT]", CalloutKind::Important),
                ("[!WARNING]", CalloutKind::Warning),
                ("[!CAUTION]", CalloutKind::Caution),
            ];

            for (marker, kind) in markers {
                if trimmed
                    .get(..marker.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(marker))
                {
                    let after_marker = trimmed[marker.len()..].trim_start_matches(' ');
                    // Extract custom title if on the same line before a SoftBreak/HardBreak
                    let mut title = kind.default_title().to_string();
                    if !after_marker.is_empty() {
                        title = after_marker.to_string();
                        spans.remove(0);
                        // Also remove leading SoftBreak/HardBreak if present
                        if matches!(
                            spans.first(),
                            Some(InlineSpan::SoftBreak | InlineSpan::HardBreak)
                        ) {
                            spans.remove(0);
                        }
                    } else {
                        spans.remove(0);
                        if matches!(
                            spans.first(),
                            Some(InlineSpan::SoftBreak | InlineSpan::HardBreak)
                        ) {
                            spans.remove(0);
                        }
                    }

                    if spans.is_empty() {
                        blocks.remove(0);
                    }
                    return DocBlock::Callout {
                        kind,
                        title,
                        blocks,
                    };
                }
            }
        }
    }

    DocBlock::BlockQuote(blocks)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct HtmlPageBreakInfo {
    before: bool,
    after: bool,
}

fn is_page_break_css_value(raw_val: &str) -> bool {
    let mut v = raw_val.trim().to_ascii_lowercase();
    if let Some(stripped) = v.strip_suffix("!important") {
        v = stripped.trim().to_string();
    }
    matches!(
        v.as_str(),
        "always" | "page" | "left" | "right" | "recto" | "verso"
    )
}

fn parse_open_tag(s: &str) -> Option<(&str, &str, usize, bool)> {
    let bytes = s.as_bytes();
    if bytes.len() < 3 || bytes[0] != b'<' {
        return None;
    }
    if !bytes[1].is_ascii_alphabetic() {
        return None;
    }

    let mut i = 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
        i += 1;
    }
    let tag_name = &s[1..i];
    if i < bytes.len()
        && !bytes[i].is_ascii_whitespace()
        && bytes[i] != b'>'
        && bytes[i] != b'/'
    {
        return None;
    }

    let attrs_start = i;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            let raw_attrs = &s[attrs_start..i];
            let trimmed_attrs = raw_attrs.trim_end();
            let (attrs, self_closing) = if let Some(without_slash) = trimmed_attrs.strip_suffix('/')
            {
                (without_slash, true)
            } else {
                (trimmed_attrs, false)
            };
            return Some((tag_name, attrs, i + 1, self_closing));
        }
        i += 1;
    }
    None
}

fn extract_html_attr(attrs: &str, target_name: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        let name_start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'/' {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let attr_name = &attrs[name_start..i];
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }

        let value = if i < len && bytes[i] == b'=' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < len && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let val_start = i;
                while i < len && bytes[i] != q {
                    i += 1;
                }
                let v = &attrs[val_start..i];
                if i < len {
                    i += 1;
                }
                Some(v)
            } else {
                let val_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                Some(&attrs[val_start..i])
            }
        } else {
            None
        };

        if attr_name.eq_ignore_ascii_case(target_name) {
            return value.map(|v| v.to_string());
        }
    }
    None
}

fn parse_html_page_break(raw: &str) -> HtmlPageBreakInfo {
    let trimmed = raw.trim_start();
    let Some((_, attrs, _, _)) = parse_open_tag(trimmed) else {
        return HtmlPageBreakInfo::default();
    };

    let mut info = HtmlPageBreakInfo::default();
    let mut saw_explicit_break_style = false;

    if let Some(style) = extract_html_attr(attrs, "style") {
        for decl in style.split(';') {
            let Some((prop, val)) = decl.split_once(':') else {
                continue;
            };
            match prop.trim().to_ascii_lowercase().as_str() {
                "page-break-before" | "break-before" => {
                    saw_explicit_break_style = true;
                    if is_page_break_css_value(val) {
                        info.before = true;
                    }
                }
                "page-break-after" | "break-after" => {
                    saw_explicit_break_style = true;
                    if is_page_break_css_value(val) {
                        info.after = true;
                    }
                }
                _ => {}
            }
        }
    }

    if !saw_explicit_break_style {
        if let Some(class_val) = extract_html_attr(attrs, "class") {
            let has_pb_class = class_val.split_ascii_whitespace().any(|tok| {
                tok.eq_ignore_ascii_case("page-break") || tok.eq_ignore_ascii_case("pagebreak")
            });
            if has_pb_class {
                info.before = true;
            }
        }
    }

    info
}

fn extract_html_inner_text(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some((tag_name, _, open_end, self_closing)) = parse_open_tag(trimmed) else {
        return String::new();
    };
    if self_closing
        || tag_name.eq_ignore_ascii_case("br")
        || tag_name.eq_ignore_ascii_case("hr")
    {
        return String::new();
    }

    let rest = &trimmed[open_end..];
    // Strip matching closing tag at the end if present
    let inner = if let Some(close_pos) = rest.rfind("</") {
        let tail = rest[close_pos + 2..].trim();
        if tail
            .strip_suffix('>')
            .is_some_and(|t| t.trim().eq_ignore_ascii_case(tag_name))
        {
            &rest[..close_pos]
        } else {
            rest
        }
    } else {
        rest
    };

    // Strip any nested HTML tags and normalize whitespace
    let mut plain = String::with_capacity(inner.len());
    let mut in_tag = false;
    for ch in inner.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => plain.push(ch),
            _ => {}
        }
    }
    plain.trim().to_string()
}

fn is_matching_close_tag_line(trimmed: &str, tag_name: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("</") else {
        return false;
    };
    let Some(inner) = rest.strip_suffix('>') else {
        return false;
    };
    inner.trim().eq_ignore_ascii_case(tag_name)
}

enum StandalonePbLine<'a> {
    Complete,
    OpenOnly(&'a str),
}

fn classify_standalone_page_break_line(trimmed: &str) -> Option<StandalonePbLine<'_>> {
    let (tag_name, _, open_end, self_closing) = parse_open_tag(trimmed)?;
    let info = parse_html_page_break(trimmed);
    if !info.before && !info.after {
        return None;
    }

    let rest = trimmed[open_end..].trim();
    if self_closing
        || tag_name.eq_ignore_ascii_case("br")
        || tag_name.eq_ignore_ascii_case("hr")
    {
        if rest.is_empty() {
            return Some(StandalonePbLine::Complete);
        }
        return None;
    }

    if rest.is_empty() {
        return Some(StandalonePbLine::OpenOnly(tag_name));
    }
    if is_matching_close_tag_line(rest, tag_name) {
        return Some(StandalonePbLine::Complete);
    }
    None
}

fn detect_fence_open(line: &str) -> Option<(char, usize)> {
    let bytes = line.as_bytes();
    let mut spaces = 0;
    while spaces < bytes.len() && bytes[spaces] == b' ' {
        spaces += 1;
    }
    if spaces > 3 || spaces >= bytes.len() {
        return None;
    }
    let ch = bytes[spaces] as char;
    if ch != '`' && ch != '~' {
        return None;
    }
    let mut count = 0;
    while spaces + count < bytes.len() && bytes[spaces + count] as char == ch {
        count += 1;
    }
    if count < 3 {
        return None;
    }
    if ch == '`' && line[spaces + count..].contains('`') {
        return None;
    }
    Some((ch, count))
}

fn is_fence_close(line: &str, ch: char, min_len: usize) -> bool {
    let bytes = line.as_bytes();
    let mut spaces = 0;
    while spaces < bytes.len() && bytes[spaces] == b' ' {
        spaces += 1;
    }
    if spaces > 3 || spaces >= bytes.len() {
        return false;
    }
    let mut count = 0;
    while spaces + count < bytes.len() && bytes[spaces + count] as char == ch {
        count += 1;
    }
    count >= min_len && line[spaces + count..].trim().is_empty()
}

fn is_indented_code_line(line: &str) -> bool {
    line.starts_with('\t') || line.starts_with("    ")
}

/// Ensures standalone HTML page-break tags are surrounded by blank lines so CommonMark's
/// Type 6 HTML block rule does not swallow subsequent Markdown lines (such as headings or paragraphs).
fn preprocess_page_break_html(body: &str) -> String {
    let lines: Vec<&str> = body
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut out = String::with_capacity(body.len() + 32);
    let mut fence: Option<(char, usize)> = None;
    let mut prev_was_blank = true;

    let mut idx = 0;
    while idx < lines.len() {
        let line = lines[idx];

        if let Some((fch, flen)) = fence {
            out.push_str(line);
            out.push('\n');
            if is_fence_close(line, fch, flen) {
                fence = None;
            }
            prev_was_blank = false;
            idx += 1;
            continue;
        }

        if let Some(f) = detect_fence_open(line) {
            fence = Some(f);
            out.push_str(line);
            out.push('\n');
            prev_was_blank = false;
            idx += 1;
            continue;
        }

        if !is_indented_code_line(line) {
            let trimmed = line.trim();
            match classify_standalone_page_break_line(trimmed) {
                Some(StandalonePbLine::Complete) => {
                    if !prev_was_blank {
                        out.push('\n');
                    }
                    out.push_str(line);
                    out.push('\n');
                    if idx + 1 < lines.len() && !lines[idx + 1].trim().is_empty() {
                        out.push('\n');
                        prev_was_blank = true;
                    } else {
                        prev_was_blank = false;
                    }
                    idx += 1;
                    continue;
                }
                Some(StandalonePbLine::OpenOnly(tag_name))
                    if idx + 1 < lines.len()
                        && is_matching_close_tag_line(lines[idx + 1].trim(), tag_name) =>
                {
                    if !prev_was_blank {
                        out.push('\n');
                    }
                    out.push_str(line);
                    out.push('\n');
                    out.push_str(lines[idx + 1]);
                    out.push('\n');
                    if idx + 2 < lines.len() && !lines[idx + 2].trim().is_empty() {
                        out.push('\n');
                        prev_was_blank = true;
                    } else {
                        prev_was_blank = false;
                    }
                    idx += 2;
                    continue;
                }
                _ => {}
            }
        }

        out.push_str(line);
        out.push('\n');
        prev_was_blank = line.trim().is_empty();
        idx += 1;
    }

    out
}

fn split_leading_ws(s: &str) -> (&str, &str) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    (&s[..i], &s[i..])
}

fn measure_indent_cols(ws: &str) -> usize {
    let mut cols = 0;
    for b in ws.bytes() {
        match b {
            b' ' => cols += 1,
            b'\t' => cols += 4 - (cols % 4),
            _ => {}
        }
    }
    cols
}

fn split_blockquote_prefix(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    let mut pos = 0;
    let mut matched = false;

    loop {
        let mut spaces = 0;
        while pos + spaces < bytes.len() && bytes[pos + spaces] == b' ' && spaces < 3 {
            spaces += 1;
        }
        if pos + spaces < bytes.len() && bytes[pos + spaces] == b'>' {
            matched = true;
            pos += spaces + 1;
            if pos < bytes.len() && bytes[pos] == b' ' {
                pos += 1;
            }
        } else {
            break;
        }
    }

    if matched {
        Some((&line[..pos], &line[pos..]))
    } else {
        None
    }
}

fn is_thematic_break(after_ws: &str) -> bool {
    let bytes = after_ws.as_bytes();
    let mut marker: Option<u8> = None;
    let mut count = 0usize;
    for &b in bytes {
        if b == b' ' || b == b'\t' {
            continue;
        }
        if matches!(b, b'-' | b'*' | b'_') {
            if let Some(m) = marker {
                if m != b {
                    return false;
                }
            } else {
                marker = Some(b);
            }
            count += 1;
        } else {
            return false;
        }
    }
    count >= 3
}

fn is_atx_heading(after_ws: &str) -> bool {
    let bytes = after_ws.as_bytes();
    let mut hashes = 0;
    while hashes < bytes.len() && bytes[hashes] == b'#' {
        hashes += 1;
    }
    (1..=6).contains(&hashes)
        && (hashes == bytes.len() || bytes[hashes] == b' ' || bytes[hashes] == b'\t')
}

fn is_setext_equals(after_ws: &str) -> bool {
    let t = after_ws.trim();
    !t.is_empty() && t.bytes().all(|b| b == b'=')
}

fn parse_list_marker_width(after_ws: &str) -> Option<usize> {
    if is_thematic_break(after_ws) {
        return None;
    }
    let bytes = after_ws.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    if matches!(bytes[0], b'-' | b'*' | b'+') {
        if bytes.len() == 1 {
            return Some(1);
        }
        if bytes[1] == b' ' || bytes[1] == b'\t' {
            return Some(2);
        }
        return None;
    }
    let mut digits = 0;
    while digits < bytes.len() && digits < 9 && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits > 0 && digits < bytes.len() && matches!(bytes[digits], b'.' | b')') {
        let end = digits + 1;
        if end == bytes.len() {
            return Some(end);
        }
        if bytes[end] == b' ' || bytes[end] == b'\t' {
            return Some(end + 1);
        }
    }
    None
}

fn is_non_list_block_start(after_ws: &str) -> bool {
    is_atx_heading(after_ws)
        || is_thematic_break(after_ws)
        || is_setext_equals(after_ws)
        || after_ws.starts_with('>')
        || detect_fence_open(after_ws).is_some()
        || after_ws.starts_with("$$")
        || after_ws.starts_with('|')
        || (after_ws.starts_with("[^") && after_ws.contains("]:"))
        || classify_standalone_page_break_line(after_ws.trim()).is_some()
}

fn is_block_start_line(after_ws: &str) -> bool {
    parse_list_marker_width(after_ws).is_some() || is_non_list_block_start(after_ws)
}

/// Preserves leading tabs/spaces on paragraph & blockquote continuation lines so CommonMark
/// does not strip user-entered indentation when soft line breaks are rendered as line breaks.
fn preprocess_line_indent(input: &str) -> (String, Option<char>) {
    const CANDIDATES: [char; 4] = ['\u{E000}', '\u{E001}', '\u{E002}', '\u{F000}'];
    let Some(sentinel) = CANDIDATES.into_iter().find(|&c| !input.contains(c)) else {
        return (input.to_string(), None);
    };

    let mut out = String::with_capacity(input.len() + 32);
    let mut inserted = false;
    let mut fence: Option<(char, usize)> = None;
    let mut in_display_math = false;
    let mut in_indented_code = false;
    let mut prev_allows_continuation = false;
    let mut prev_was_blockquote = false;
    let mut list_content_col: Option<usize> = None;

    for (line_idx, raw_line) in input.split('\n').enumerate() {
        if line_idx > 0 {
            out.push('\n');
        }
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        if let Some((fch, flen)) = fence {
            out.push_str(line);
            if is_fence_close(line, fch, flen) {
                fence = None;
            }
            prev_allows_continuation = false;
            prev_was_blockquote = false;
            in_indented_code = false;
            list_content_col = None;
            continue;
        }

        if let Some(f) = detect_fence_open(line) {
            fence = Some(f);
            out.push_str(line);
            prev_allows_continuation = false;
            prev_was_blockquote = false;
            in_indented_code = false;
            list_content_col = None;
            continue;
        }

        if line.trim() == "$$" {
            in_display_math = !in_display_math;
            out.push_str(line);
            prev_allows_continuation = false;
            prev_was_blockquote = false;
            in_indented_code = false;
            list_content_col = None;
            continue;
        }

        if in_display_math {
            out.push_str(line);
            prev_allows_continuation = false;
            continue;
        }

        if line.trim().is_empty() {
            out.push_str(line);
            prev_allows_continuation = false;
            prev_was_blockquote = false;
            in_indented_code = false;
            list_content_col = None;
            continue;
        }

        if let Some((quote_prefix, rest)) = split_blockquote_prefix(line) {
            in_indented_code = false;
            list_content_col = None;
            if rest.trim().is_empty() {
                out.push_str(line);
                prev_allows_continuation = false;
                prev_was_blockquote = true;
                continue;
            }
            let (ws, after_ws) = split_leading_ws(rest);
            if prev_was_blockquote
                && prev_allows_continuation
                && !ws.is_empty()
                && !is_block_start_line(after_ws)
            {
                out.push_str(quote_prefix);
                out.push(sentinel);
                out.push_str(rest);
                inserted = true;
                prev_allows_continuation = true;
            } else {
                out.push_str(line);
                prev_allows_continuation = !is_non_list_block_start(after_ws);
            }
            prev_was_blockquote = true;
            continue;
        }

        prev_was_blockquote = false;
        let (ws, after_ws) = split_leading_ws(line);

        if in_indented_code && is_indented_code_line(line) {
            out.push_str(line);
            continue;
        }

        if !prev_allows_continuation && is_indented_code_line(line) {
            out.push_str(line);
            in_indented_code = true;
            prev_allows_continuation = false;
            list_content_col = None;
            continue;
        }

        in_indented_code = false;

        if prev_allows_continuation && !ws.is_empty() {
            if let Some(marker_w) = parse_list_marker_width(after_ws) {
                out.push_str(line);
                let indent_cols = measure_indent_cols(ws);
                list_content_col = Some(indent_cols + marker_w);
                prev_allows_continuation = !after_ws[marker_w..].trim().is_empty();
            } else if is_non_list_block_start(after_ws) {
                out.push_str(line);
                prev_allows_continuation = false;
                list_content_col = None;
            } else {
                // Continuation line with indentation
                if let Some(req_col) = list_content_col {
                    if ws.contains('\t') {
                        out.push(sentinel);
                        out.push_str(line);
                        inserted = true;
                    } else if ws.len() > req_col {
                        out.push_str(&ws[..req_col]);
                        out.push(sentinel);
                        out.push_str(&ws[req_col..]);
                        out.push_str(after_ws);
                        inserted = true;
                    } else {
                        // Standard list hanging alignment spaces (<= marker width)
                        out.push_str(line);
                    }
                } else {
                    out.push(sentinel);
                    out.push_str(line);
                    inserted = true;
                }
                prev_allows_continuation = true;
            }
            continue;
        }

        out.push_str(line);
        if let Some(marker_w) = parse_list_marker_width(after_ws) {
            let indent_cols = measure_indent_cols(ws);
            list_content_col = Some(indent_cols + marker_w);
            prev_allows_continuation = !after_ws[marker_w..].trim().is_empty();
        } else if is_non_list_block_start(after_ws) {
            prev_allows_continuation = false;
            list_content_col = None;
        } else {
            prev_allows_continuation = true;
            list_content_col = None;
        }
    }

    if inserted {
        (out, Some(sentinel))
    } else {
        (input.to_string(), None)
    }
}

fn is_commonmark_punct_or_symbol(c: char) -> bool {
    if c.is_ascii_punctuation() {
        return true;
    }
    let u = c as u32;
    matches!(
        u,
        // Latin-1 punctuation & symbols
        0x00A1..=0x00BF
        // General punctuation (excluding space/format controls below 0x2010)
        | 0x2010..=0x206F
        // Currency, arrows, math, technical, geometric, dingbats, misc symbols
        | 0x20A0..=0x20CF
        | 0x2190..=0x27BF
        | 0x2900..=0x2BFF
        // CJK symbols and punctuation (excluding U+3000 space and U+3005..=U+3007 letters/numbers)
        | 0x3001..=0x3004
        | 0x3008..=0x3020
        | 0x3030
        | 0x3036..=0x3037
        | 0x303D..=0x303F
        // Katakana punctuation (゠ and ・)
        | 0x30A0
        | 0x30FB
        // Vertical forms & CJK compatibility forms
        | 0xFE10..=0xFE1F
        | 0xFE30..=0xFE6F
        // Halfwidth and fullwidth punctuation/symbols
        | 0xFF01..=0xFF0F
        | 0xFF1A..=0xFF20
        | 0xFF3B..=0xFF40
        | 0xFF5B..=0xFF65
        | 0xFFE0..=0xFFEE
        // Emoji & pictographs
        | 0x1F300..=0x1FAFF
    )
}

/// Inserts a temporary Unicode Zs sentinel space around `*`/`~~` emphasis delimiters when
/// non-whitespace non-punctuation characters (such as Japanese text) directly touch
/// punctuation-bounded emphasis like `あと**【】**が` or `**【重要】**です`.
/// The sentinel is stripped again when AST text nodes are constructed.
fn preprocess_cjk_emphasis(input: &str) -> (String, Option<char>) {
    const CANDIDATES: [char; 5] = ['\u{2006}', '\u{2005}', '\u{2004}', '\u{200A}', '\u{205F}'];
    let Some(sentinel) = CANDIDATES.into_iter().find(|&c| !input.contains(c)) else {
        return (input.to_string(), None);
    };

    let mut out = String::with_capacity(input.len() + 16);
    let mut inserted = false;
    let mut fence: Option<(char, usize)> = None;
    let mut in_display_math = false;

    for (line_idx, raw_line) in input.split('\n').enumerate() {
        if line_idx > 0 {
            out.push('\n');
        }
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();

        if let Some((fch, flen)) = fence {
            out.push_str(line);
            if is_fence_close(line, fch, flen) {
                fence = None;
            }
            continue;
        }
        if let Some(f) = detect_fence_open(line) {
            fence = Some(f);
            out.push_str(line);
            continue;
        }
        if trimmed == "$$" {
            in_display_math = !in_display_math;
            out.push_str(line);
            continue;
        }
        if in_display_math || is_indented_code_line(line) {
            out.push_str(line);
            continue;
        }

        if preprocess_cjk_emphasis_line(line, sentinel, &mut out) {
            inserted = true;
        }
    }

    if inserted {
        (out, Some(sentinel))
    } else {
        (input.to_string(), None)
    }
}

fn preprocess_cjk_emphasis_line(line: &str, sentinel: char, out: &mut String) -> bool {
    struct DelimRun {
        ch: char,
        start: usize,
        len: usize,
        rem: usize,
        nat_open: bool,
        nat_close: bool,
        needs_open_fix: bool,
        needs_close_fix: bool,
        used_as_open: bool,
        used_as_close: bool,
    }

    let chars: Vec<char> = line.chars().collect();
    let len = chars.len();
    let mut runs: Vec<DelimRun> = Vec::new();
    let mut i = 0;

    // Pass 1: Collect candidate emphasis delimiter runs while skipping escapes, code, math, HTML, and link destinations
    while i < len {
        let ch = chars[i];

        if ch == '\\' && i + 1 < len {
            i += 2;
            continue;
        }

        if ch == '`' {
            let mut ticks = 0;
            while i + ticks < len && chars[i + ticks] == '`' {
                ticks += 1;
            }
            if let Some(close_pos) = find_closing_ticks(&chars, i + ticks, ticks) {
                i = close_pos + ticks;
                continue;
            }
            i += ticks;
            continue;
        }

        if ch == '$' {
            let delim_len = if i + 1 < len && chars[i + 1] == '$' {
                2
            } else {
                1
            };
            if let Some(close_pos) = find_closing_dollars(&chars, i + delim_len, delim_len) {
                i = close_pos + delim_len;
                continue;
            }
            i += delim_len;
            continue;
        }

        if ch == '<'
            && i + 1 < len
            && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '/' || chars[i + 1] == '!')
        {
            if let Some(end_gt) = find_html_tag_end(&chars, i) {
                i = end_gt + 1;
                continue;
            }
        }

        if ch == ']' && i + 1 < len && chars[i + 1] == '(' {
            if let Some(close_paren) = find_closing_paren(&chars, i + 2) {
                i = close_paren + 1;
                continue;
            }
        }

        if ch == '*' || ch == '~' {
            let mut run = 0;
            while i + run < len && chars[i + run] == ch {
                run += 1;
            }
            let valid_delim = (ch == '*' && (1..=3).contains(&run)) || (ch == '~' && run == 2);
            if valid_delim {
                let prev = if i > 0 { Some(chars[i - 1]) } else { None };
                let next = if i + run < len {
                    Some(chars[i + run])
                } else {
                    None
                };

                let prev_is_ws = prev.map_or(true, |p| p.is_whitespace());
                let next_is_ws = next.map_or(true, |n| n.is_whitespace());
                let prev_is_punct =
                    prev.is_some_and(|p| p != ch && is_commonmark_punct_or_symbol(p));
                let next_is_punct =
                    next.is_some_and(|n| n != ch && is_commonmark_punct_or_symbol(n));
                let prev_is_word = !prev_is_ws && !prev_is_punct && prev != Some(ch);
                let next_is_word = !next_is_ws && !next_is_punct && next != Some(ch);

                let nat_open = !next_is_ws && (!next_is_punct || prev_is_ws || prev_is_punct);
                let nat_close = !prev_is_ws && (!prev_is_punct || next_is_ws || next_is_punct);
                let needs_open_fix = !next_is_ws && next_is_punct && prev_is_word;
                let needs_close_fix = !prev_is_ws && prev_is_punct && next_is_word;

                if nat_open || nat_close || needs_open_fix || needs_close_fix {
                    runs.push(DelimRun {
                        ch,
                        start: i,
                        len: run,
                        rem: run,
                        nat_open,
                        nat_close,
                        needs_open_fix,
                        needs_close_fix,
                        used_as_open: false,
                        used_as_close: false,
                    });
                }
            }
            i += run;
            continue;
        }

        i += 1;
    }

    if runs.is_empty() {
        out.push_str(line);
        return false;
    }

    // Pass 2: Pair delimiters with a CommonMark-compatible stack to determine actual opener/closer roles
    let mut open_stack: Vec<usize> = Vec::new();
    for idx in 0..runs.len() {
        let can_close = runs[idx].nat_close || runs[idx].needs_close_fix;
        if can_close {
            while runs[idx].rem > 0 {
                let closer_ch = runs[idx].ch;
                let closer_len = runs[idx].len;
                let closer_both = (runs[idx].nat_open || runs[idx].needs_open_fix) && can_close;

                let pos = open_stack.iter().rposition(|&oi| {
                    let opener = &runs[oi];
                    if opener.ch != closer_ch || opener.rem == 0 {
                        return false;
                    }
                    if closer_ch == '~' && opener.len != closer_len {
                        return false;
                    }
                    let opener_both = (opener.nat_open || opener.needs_open_fix)
                        && (opener.nat_close || opener.needs_close_fix);
                    if (opener_both || closer_both)
                        && (opener.len + closer_len) % 3 == 0
                        && !(opener.len % 3 == 0 && closer_len % 3 == 0)
                    {
                        return false;
                    }
                    true
                });

                let Some(stack_pos) = pos else {
                    break;
                };
                let oi = open_stack[stack_pos];
                let consume = if runs[oi].rem >= 2 && runs[idx].rem >= 2 {
                    2
                } else {
                    1
                };
                runs[oi].rem -= consume;
                runs[oi].used_as_open = true;
                runs[idx].rem -= consume;
                runs[idx].used_as_close = true;

                open_stack.truncate(stack_pos + 1);
                if runs[oi].rem == 0 {
                    open_stack.pop();
                }
            }
        }

        let can_open = runs[idx].nat_open || runs[idx].needs_open_fix;
        if runs[idx].rem > 0 && can_open {
            open_stack.push(idx);
        }
    }

    // Pass 3: Emit line, inserting sentinel ONLY where a matched opener/closer actually needs flanking help
    let mut inserted = false;
    let mut cursor = 0usize;
    for r in &runs {
        let insert_before = r.used_as_open && !r.used_as_close && r.needs_open_fix;
        let insert_after = r.used_as_close && !r.used_as_open && r.needs_close_fix;
        if !insert_before && !insert_after {
            continue;
        }
        for &c in &chars[cursor..r.start] {
            out.push(c);
        }
        if insert_before {
            out.push(sentinel);
            inserted = true;
        }
        for &c in &chars[r.start..r.start + r.len] {
            out.push(c);
        }
        if insert_after {
            out.push(sentinel);
            inserted = true;
        }
        cursor = r.start + r.len;
    }

    if !inserted {
        out.push_str(line);
        return false;
    }
    for &c in &chars[cursor..] {
        out.push(c);
    }
    true
}

fn find_closing_ticks(chars: &[char], start: usize, ticks: usize) -> Option<usize> {
    let mut i = start;
    while i < chars.len() {
        if chars[i] == '`' {
            let mut run = 0;
            while i + run < chars.len() && chars[i + run] == '`' {
                run += 1;
            }
            if run == ticks {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

fn find_closing_dollars(chars: &[char], start: usize, delim_len: usize) -> Option<usize> {
    let mut i = start;
    while i < chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if chars[i] == '$' {
            if delim_len == 2 {
                if i + 1 < chars.len() && chars[i + 1] == '$' {
                    return Some(i);
                }
            } else {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn find_html_tag_end(chars: &[char], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c == '>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_closing_paren(chars: &[char], start: usize) -> Option<usize> {
    let mut i = start;
    let mut depth = 1usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                i += 2;
                continue;
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_bold_texts(spans: &[InlineSpan]) -> Vec<String> {
        spans
            .iter()
            .filter_map(|s| match s {
                InlineSpan::Text { text, flags } if flags.bold => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn collect_all_text(spans: &[InlineSpan]) -> String {
        spans.iter().map(|s| s.plain_text()).collect()
    }

    #[test]
    fn test_html_page_break_basic_and_variants() {
        let md = "1ページ目\n\n<div style=\"page-break-before:always\"></div>\n\n2ページ目";
        let doc = parse_markdown(md);
        assert_eq!(doc.blocks.len(), 3);
        assert!(matches!(doc.blocks[0], DocBlock::Paragraph(_)));
        assert!(matches!(doc.blocks[1], DocBlock::PageBreak));
        assert!(matches!(doc.blocks[2], DocBlock::Paragraph(_)));

        // Without blank lines around the div tag (must not swallow following heading/paragraph)
        let md_no_blank = "1ページ目\n<div style=\"page-break-before: always;\"></div>\n# 2ページ目の見出し\n本文";
        let doc_no_blank = parse_markdown(md_no_blank);
        assert_eq!(doc_no_blank.blocks.len(), 4);
        assert!(matches!(doc_no_blank.blocks[0], DocBlock::Paragraph(_)));
        assert!(matches!(doc_no_blank.blocks[1], DocBlock::PageBreak));
        assert!(matches!(
            doc_no_blank.blocks[2],
            DocBlock::Heading { level: 1, .. }
        ));
        assert!(matches!(doc_no_blank.blocks[3], DocBlock::Paragraph(_)));

        // Multiline div, page-break-after, break-before: page, self-closing, single quotes
        let md_variants = concat!(
            "A\n",
            "<div style='break-before: page;'>\n",
            "</div>\n",
            "B\n",
            "<div style=\"page-break-after: always !important;\" />\n",
            "C\n",
            "<div style=\"page-break-before: avoid;\"></div>\n",
            "D\n"
        );
        let doc_v = parse_markdown(md_variants);
        let pb_count = doc_v
            .blocks
            .iter()
            .filter(|b| matches!(b, DocBlock::PageBreak))
            .count();
        assert_eq!(pb_count, 2);
    }

    #[test]
    fn test_html_page_break_inline_and_code_safety() {
        // Inline HTML inside paragraph splits into paragraph + page break + paragraph
        let md_inline = "前の文<div style=\"page-break-before:always\"></div>後の文";
        let doc_inline = parse_markdown(md_inline);
        assert_eq!(doc_inline.blocks.len(), 3);
        assert!(matches!(doc_inline.blocks[1], DocBlock::PageBreak));

        // Must NOT trigger inside fenced code block or inline code
        let md_code = "改ページは `<div style=\"page-break-before:always\"></div>` です。\n\n```html\n<div style=\"page-break-before:always\"></div>\n```\n";
        let doc_code = parse_markdown(md_code);
        assert!(!doc_code
            .blocks
            .iter()
            .any(|b| matches!(b, DocBlock::PageBreak)));
    }

    #[test]
    fn test_cjk_punctuation_emphasis_bold_brackets() {
        // Exact reported case
        let doc = parse_markdown("あと**【】**が装飾されずそのまま表示されてる");
        assert_eq!(doc.blocks.len(), 1);
        let DocBlock::Paragraph(spans) = &doc.blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(collect_bold_texts(spans), vec!["【】"]);
        assert_eq!(
            collect_all_text(spans),
            "あと【】が装飾されずそのまま表示されてる"
        );

        // Standalone **【】**
        let doc_solo = parse_markdown("**【】**");
        let DocBlock::Paragraph(spans_solo) = &doc_solo.blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(collect_bold_texts(spans_solo), vec!["【】"]);

        // Multiple bracketed bold phrases on the same line (prevents CommonMark inverted-bold bug)
        let doc_multi =
            parse_markdown("これは**【重要】**です。また**【注意】**も確認してください。");
        let DocBlock::Paragraph(spans_multi) = &doc_multi.blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(collect_bold_texts(spans_multi), vec!["【重要】", "【注意】"]);
        assert_eq!(
            collect_all_text(spans_multi),
            "これは【重要】です。また【注意】も確認してください。"
        );

        // Bold+italic, italic, strikethrough with Japanese brackets
        let doc_mix =
            parse_markdown("あと***【超重要】***と*（補足）*と~~「旧仕様」~~です");
        let DocBlock::Paragraph(spans_mix) = &doc_mix.blocks[0] else {
            panic!("expected paragraph");
        };
        assert!(spans_mix.iter().any(|s| matches!(
            s,
            InlineSpan::Text { text, flags } if text == "【超重要】" && flags.bold && flags.italic
        )));
        assert!(spans_mix.iter().any(|s| matches!(
            s,
            InlineSpan::Text { text, flags } if text == "（補足）" && !flags.bold && flags.italic
        )));
        assert!(spans_mix.iter().any(|s| matches!(
            s,
            InlineSpan::Text { text, flags } if text == "「旧仕様」" && flags.strikethrough
        )));

        // Escaped asterisks and inline code must stay literal
        let doc_esc = parse_markdown(r"あと\*\*【】\*\*と `あと**【】**が` です");
        let DocBlock::Paragraph(spans_esc) = &doc_esc.blocks[0] else {
            panic!("expected paragraph");
        };
        assert!(collect_bold_texts(spans_esc).is_empty());
        assert!(collect_all_text(spans_esc).contains("あと**【】**と"));

        // Additional CJK punctuation/context edge cases (々, ・, nested quotes, headings, lists)
        let doc_edge = parse_markdown("人々**【重要】**とテスト**・項目・**ですと「**【二重】**」");
        let DocBlock::Paragraph(spans_edge) = &doc_edge.blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(
            collect_bold_texts(spans_edge),
            vec!["【重要】", "・項目・", "【二重】"]
        );
    }

    #[test]
    fn test_continuation_tab_indent_preservation() {
        // Plain text continuation with single & double tabs
        let md = "1行目の文章\n\tタブ1つの平文\n\t\tタブ2つの平文";
        let doc = parse_markdown(md);
        assert_eq!(doc.blocks.len(), 1);
        let DocBlock::Paragraph(spans) = &doc.blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(
            collect_all_text(spans),
            "1行目の文章 \tタブ1つの平文 \t\tタブ2つの平文"
        );

        // Indented code block after blank line must remain CodeBlock
        let md_code = "前の段落\n\n\tコードブロックの行\n\t\t2段目インデント";
        let doc_code = parse_markdown(md_code);
        assert_eq!(doc_code.blocks.len(), 2);
        assert!(matches!(doc_code.blocks[0], DocBlock::Paragraph(_)));
        let DocBlock::CodeBlock { code, .. } = &doc_code.blocks[1] else {
            panic!("expected code block after blank line");
        };
        assert_eq!(code, "コードブロックの行\n\t2段目インデント");

        // Nested list with tab must stay nested list, and continuation tab in plain text works
        let md_list = "- 親項目\n\t- 子項目\n\n通常文\n\t字下げ文";
        let doc_list = parse_markdown(md_list);
        assert_eq!(doc_list.blocks.len(), 2);
        let DocBlock::List { items, .. } = &doc_list.blocks[0] else {
            panic!("expected list");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].sub_blocks.len(), 1);
        let DocBlock::Paragraph(p_spans) = &doc_list.blocks[1] else {
            panic!("expected paragraph");
        };
        assert_eq!(collect_all_text(p_spans), "通常文 \t字下げ文");

        // List hanging alignment spaces (2 spaces) must NOT add extra indentation
        let md_list_hang = "- 長い項目の1行目\n  2行目の揃え";
        let doc_hang = parse_markdown(md_list_hang);
        let DocBlock::List { items, .. } = &doc_hang.blocks[0] else {
            panic!("expected list");
        };
        assert_eq!(collect_all_text(&items[0].spans), "長い項目の1行目 2行目の揃え");

        // Blockquote continuation with tab
        let md_quote = "> 引用1行目\n> \t引用内のタブ行";
        let doc_quote = parse_markdown(md_quote);
        let DocBlock::BlockQuote(q_blocks) = &doc_quote.blocks[0] else {
            panic!("expected blockquote");
        };
        let DocBlock::Paragraph(q_spans) = &q_blocks[0] else {
            panic!("expected paragraph inside blockquote");
        };
        assert_eq!(collect_all_text(q_spans), "引用1行目 \t引用内のタブ行");
    }

    #[test]
    fn test_japanese_comma_adjacent_emphasis_and_cross_span_highlight() {
        // Exact reported cases from DEFAULT_SAMPLE_MD
        let doc1 = parse_markdown("依存せず、**100%純粋なRustコード**のみで");
        let DocBlock::Paragraph(s1) = &doc1.blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(collect_bold_texts(s1), vec!["100%純粋なRustコード"]);
        assert_eq!(collect_all_text(s1), "依存せず、100%純粋なRustコードのみで");

        let doc2 = parse_markdown(
            "左側の設定パネルから、**システム内フォントの切り替え**や**太字強調の色・サイズ倍率**、*斜体スタイル*、さらに ==ハイライト（マーカー）の色と大きさ== をリアルタイムに変更できます。",
        );
        let DocBlock::Paragraph(s2) = &doc2.blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(
            collect_bold_texts(s2),
            vec!["システム内フォントの切り替え", "太字強調の色・サイズ倍率"]
        );
        let italics: Vec<String> = s2
            .iter()
            .filter_map(|s| match s {
                InlineSpan::Text { text, flags } if flags.italic && !flags.bold => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(italics, vec!["斜体スタイル"]);
        let all2 = collect_all_text(s2);
        assert!(!all2.contains('*'));
        assert!(!all2.contains("=="));

        // Highlight wrapping inline code (`- ==ハイライト (`==Highlight==`)==: ...`)
        let doc3 = parse_markdown("- ==ハイライト (`==Highlight==`)==: 蛍光ペン風の背景マーカー");
        let DocBlock::List { items, .. } = &doc3.blocks[0] else {
            panic!("expected list");
        };
        let spans3 = &items[0].spans;
        assert!(spans3.iter().any(|s| matches!(
            s,
            InlineSpan::Text { text, flags } if text == "ハイライト (" && flags.highlight
        )));
        assert!(spans3.iter().any(|s| matches!(
            s,
            InlineSpan::InlineCode { code, flags } if code == "==Highlight==" && flags.highlight
        )));
        assert!(spans3.iter().any(|s| matches!(
            s,
            InlineSpan::Text { text, flags } if text == ")" && flags.highlight
        )));
        assert!(spans3.iter().any(|s| matches!(
            s,
            InlineSpan::Text { text, flags } if text == ": 蛍光ペン風の背景マーカー" && !flags.highlight
        )));

        // Highlight wrapping bold text
        let doc4 = parse_markdown("前==**強調**と通常==後");
        let DocBlock::Paragraph(s4) = &doc4.blocks[0] else {
            panic!("expected paragraph");
        };
        assert!(s4.iter().any(|s| matches!(
            s,
            InlineSpan::Text { text, flags } if text == "強調" && flags.bold && flags.highlight
        )));
        assert!(s4.iter().any(|s| matches!(
            s,
            InlineSpan::Text { text, flags } if text == "と通常" && !flags.bold && flags.highlight
        )));
        assert_eq!(collect_all_text(s4), "前強調と通常後");

        // Unclosed `==` must stay literal
        let doc5 = parse_markdown("x == y の比較");
        let DocBlock::Paragraph(s5) = &doc5.blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(collect_all_text(s5), "x == y の比較");
    }
}
