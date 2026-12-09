use crate::renderer::fonts::{FontSystem, LoadedFontId, PathCmd};
use crate::renderer::layout::{DocumentLayout, LayoutPrimitive, LinkTarget, PageLayout};
use miniz_oxide::deflate::compress_to_vec_zlib;
use pdf_writer::types::{
    ActionType, AnnotationType, BorderType, CidFontType, FontFlags, LineCapStyle, LineJoinStyle,
    ProcSet, SystemInfo, TextRenderingMode, UnicodeCmap,
};
use pdf_writer::{Content, Filter, Name, Pdf, Rect as PdfRect, Ref, Str, TextStr};
use std::collections::HashMap;

struct TextFontTable {
    cid_map: HashMap<(char, u16), u16>,
    entries: Vec<(char, u16)>,
}

impl TextFontTable {
    fn from_layout(layout: &DocumentLayout) -> Self {
        let mut cid_map: HashMap<(char, u16), u16> = HashMap::new();
        let mut entries: Vec<(char, u16)> = Vec::new();

        for page in &layout.pages {
            for line in &page.text_lines {
                for g in &line.glyphs {
                    let w_1000 = quantize_width_1000(g.width_pt, g.size_pt);
                    if !cid_map.contains_key(&(g.ch, w_1000)) && entries.len() < 65534 {
                        let cid = (entries.len() + 1) as u16;
                        cid_map.insert((g.ch, w_1000), cid);
                        entries.push((g.ch, w_1000));
                    }
                }
            }
        }

        Self { cid_map, entries }
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn cid_for(&self, ch: char, width_pt: f32, size_pt: f32) -> Option<(u16, u16)> {
        let w_1000 = quantize_width_1000(width_pt, size_pt);
        self.cid_map.get(&(ch, w_1000)).map(|&cid| (cid, w_1000))
    }
}

fn quantize_width_1000(width_pt: f32, size_pt: f32) -> u16 {
    ((width_pt / size_pt.max(0.1)) * 1000.0)
        .round()
        .clamp(1.0, 65000.0) as u16
}

pub fn export_pdf_bytes(layout: &DocumentLayout, fonts: &FontSystem) -> Vec<u8> {
    let mut pdf = Pdf::new();

    let catalog_id = Ref::new(1);
    let page_tree_id = Ref::new(2);
    let mut next_id = 3i32;
    let mut alloc_ref = || {
        let r = Ref::new(next_id);
        next_id += 1;
        r
    };

    let mut page_ids: Vec<Ref> = Vec::with_capacity(layout.pages.len());
    let mut content_ids: Vec<Ref> = Vec::with_capacity(layout.pages.len());
    let mut page_annot_ids: Vec<Vec<Ref>> = Vec::with_capacity(layout.pages.len());

    for page in &layout.pages {
        page_ids.push(alloc_ref());
        content_ids.push(alloc_ref());
        let mut a_ids = Vec::with_capacity(page.links.len());
        for _ in &page.links {
            a_ids.push(alloc_ref());
        }
        page_annot_ids.push(a_ids);
    }

    // Optional PDF Outline (Bookmarks) if headings exist
    let outline_root_id = if !layout.headings.is_empty() {
        Some(alloc_ref())
    } else {
        None
    };
    let outline_item_ids: Vec<Ref> = layout.headings.iter().map(|_| alloc_ref()).collect();

    // Invisible searchable/selectable text layer font objects (Type0 + CIDFontType2 + ToUnicode CMap)
    let text_table = TextFontTable::from_layout(layout);
    let text_font_ids = if !text_table.is_empty() {
        Some((
            alloc_ref(), // type0_font_id
            alloc_ref(), // cid_font_id
            alloc_ref(), // font_desc_id
            alloc_ref(), // font_file_id
            alloc_ref(), // cid_to_gid_id
            alloc_ref(), // to_unicode_id
        ))
    } else {
        None
    };

    // 1. Catalog
    {
        let mut cat = pdf.catalog(catalog_id);
        cat.pages(page_tree_id);
        if let Some(out_id) = outline_root_id {
            cat.outlines(out_id);
        }
    }

    // 2. Page Tree
    {
        let mut pages = pdf.pages(page_tree_id);
        pages.kids(page_ids.iter().copied());
        pages.count(page_ids.len() as i32);
    }

    // 3. Outlines (Bookmarks)
    if let Some(out_root) = outline_root_id {
        let count = outline_item_ids.len();
        {
            let mut outlines = pdf.outline(out_root);
            outlines.first(outline_item_ids[0]);
            outlines.last(outline_item_ids[count - 1]);
            outlines.count(count as i32);
        }
        for (i, h) in layout.headings.iter().enumerate() {
            let item_id = outline_item_ids[i];
            let page_id = page_ids
                .get(h.page_index)
                .copied()
                .unwrap_or(page_ids[0]);
            let page_h = layout
                .pages
                .get(h.page_index)
                .map(|p| p.height_pt)
                .unwrap_or(841.89);

            let mut item = pdf.outline_item(item_id);
            item.title(TextStr(&h.title));
            item.parent(out_root);
            if i > 0 {
                item.prev(outline_item_ids[i - 1]);
            }
            if i + 1 < count {
                item.next(outline_item_ids[i + 1]);
            }
            item.dest()
                .page(page_id)
                .xyz(0.0, (page_h - h.y_pt).max(0.0), None);
        }
    }

    // 3.5 Write invisible searchable Type0 CIDFont objects
    if let Some((type0_id, cid_id, desc_id, file_id, c2g_id, tounicode_id)) = text_font_ids {
        write_invisible_text_font(
            &mut pdf,
            &text_table,
            type0_id,
            cid_id,
            desc_id,
            file_id,
            c2g_id,
            tounicode_id,
        );
    }

    let mut glyph_cache: HashMap<(LoadedFontId, u16), Vec<PathCmd>> = HashMap::new();
    let text_font_ref = text_font_ids.map(|(type0_id, ..)| type0_id);

    // 4. Pages, Content Streams, and Link Annotations
    for (idx, page) in layout.pages.iter().enumerate() {
        let page_id = page_ids[idx];
        let content_id = content_ids[idx];
        let annot_ids = &page_annot_ids[idx];

        let content_bytes = build_page_content_stream(
            page,
            fonts,
            &mut glyph_cache,
            if text_font_ref.is_some() {
                Some(&text_table)
            } else {
                None
            },
        );
        let compressed = compress_to_vec_zlib(&content_bytes, 6);

        {
            let mut stream = pdf.stream(content_id, &compressed);
            stream.filter(Filter::FlateDecode);
        }

        // Link annotations (external URLs & internal TOC/heading GoTo links)
        for (l_idx, link) in page.links.iter().enumerate() {
            let aid = annot_ids[l_idx];
            let y1 = page.height_pt - (link.y + link.h);
            let y2 = page.height_pt - link.y;
            let mut annot = pdf.annotation(aid);
            annot.subtype(AnnotationType::Link);
            annot.rect(PdfRect::new(link.x, y1, link.x + link.w, y2));
            annot.border(0.0, 0.0, 0.0, None);
            annot.border_style().width(0.0).style(BorderType::Solid);
            match &link.target {
                LinkTarget::Url(url) => {
                    annot
                        .action()
                        .action_type(ActionType::Uri)
                        .uri(Str(url.as_bytes()));
                }
                LinkTarget::Internal { page_index, y_pt } => {
                    let target_page_id = page_ids
                        .get(*page_index)
                        .copied()
                        .unwrap_or(page_ids[0]);
                    let target_page_h = layout
                        .pages
                        .get(*page_index)
                        .map(|p| p.height_pt)
                        .unwrap_or(page.height_pt);
                    let dest_y =
                        (target_page_h - (*y_pt - 12.0).max(0.0)).clamp(0.0, target_page_h);
                    annot
                        .action()
                        .action_type(ActionType::GoTo)
                        .destination()
                        .page(target_page_id)
                        .xyz(0.0, dest_y, None);
                }
            }
        }

        {
            let mut pdf_page = pdf.page(page_id);
            pdf_page.parent(page_tree_id);
            pdf_page.media_box(PdfRect::new(0.0, 0.0, page.width_pt, page.height_pt));
            pdf_page.contents(content_id);
            if !annot_ids.is_empty() {
                pdf_page.annotations(annot_ids.iter().copied());
            }
            let mut resources = pdf_page.resources();
            resources.proc_sets([ProcSet::Pdf, ProcSet::Text]);
            if let Some(f0_ref) = text_font_ref {
                resources.fonts().pair(Name(b"F0"), f0_ref);
            }
        }
    }

    pdf.finish()
}

#[allow(clippy::too_many_arguments)]
fn write_invisible_text_font(
    pdf: &mut Pdf,
    text_table: &TextFontTable,
    type0_id: Ref,
    cid_id: Ref,
    desc_id: Ref,
    file_id: Ref,
    c2g_id: Ref,
    tounicode_id: Ref,
) {
    let base_name = Name(b"MarupoText");
    let sys_info = SystemInfo {
        registry: Str(b"Adobe"),
        ordering: Str(b"Identity"),
        supplement: 0,
    };

    // Type0 composite font
    {
        let mut f = pdf.type0_font(type0_id);
        f.base_font(base_name);
        f.encoding_predefined(Name(b"Identity-H"));
        f.descendant_font(cid_id);
        f.to_unicode(tounicode_id);
    }

    // Descendant CIDFontType2 with exact per-CID widths
    {
        let mut cid = pdf.cid_font(cid_id);
        cid.subtype(CidFontType::Type2);
        cid.base_font(base_name);
        cid.system_info(sys_info);
        cid.font_descriptor(desc_id);
        cid.default_width(1000.0);
        cid.cid_to_gid_map_stream(c2g_id);

        let widths_iter = text_table.entries.iter().map(|&(_, w)| f32::from(w));
        cid.widths().consecutive(1, widths_iter);
    }

    // FontDescriptor matching layout.rs ascent (0.82) & descent (-0.22)
    {
        let mut fd = pdf.font_descriptor(desc_id);
        fd.name(base_name);
        fd.flags(FontFlags::SYMBOLIC);
        fd.bbox(PdfRect::new(0.0, -220.0, 1000.0, 820.0));
        fd.italic_angle(0.0);
        fd.ascent(820.0);
        fd.descent(-220.0);
        fd.cap_height(720.0);
        fd.stem_v(80.0);
        fd.font_file2(file_id);
    }

    // Embedded minimal glyphless TrueType font (valid SFNT with 2 empty glyphs)
    let raw_ttf = build_glyphless_ttf();
    let compressed_ttf = compress_to_vec_zlib(&raw_ttf, 6);
    {
        let mut stream = pdf.stream(file_id, &compressed_ttf);
        stream.filter(Filter::FlateDecode);
        stream.pair(Name(b"Length1"), raw_ttf.len() as i32);
    }

    // CIDToGIDMap stream: CID 0 -> GID 0, CID 1..=N -> GID 1
    let mut c2g_raw = Vec::with_capacity((text_table.entries.len() + 1) * 2);
    c2g_raw.extend_from_slice(&0u16.to_be_bytes());
    for _ in 0..text_table.entries.len() {
        c2g_raw.extend_from_slice(&1u16.to_be_bytes());
    }
    let compressed_c2g = compress_to_vec_zlib(&c2g_raw, 6);
    {
        let mut stream = pdf.stream(c2g_id, &compressed_c2g);
        stream.filter(Filter::FlateDecode);
    }

    // ToUnicode CMap mapping every 2-byte CID back to exact UTF-16BE Unicode
    let mut cmap = UnicodeCmap::<u16>::new(
        Name(b"MarupoText-ToUnicode"),
        SystemInfo {
            registry: Str(b"Adobe"),
            ordering: Str(b"UCS"),
            supplement: 0,
        },
    );
    for (idx, &(ch, _)) in text_table.entries.iter().enumerate() {
        cmap.pair((idx + 1) as u16, ch);
    }
    let cmap_bytes = cmap.finish();
    let compressed_cmap = compress_to_vec_zlib(&cmap_bytes, 6);
    {
        let mut stream = pdf.stream(tounicode_id, &compressed_cmap);
        stream.filter(Filter::FlateDecode);
    }
}

fn build_page_content_stream(
    page: &PageLayout,
    fonts: &FontSystem,
    glyph_cache: &mut HashMap<(LoadedFontId, u16), Vec<PathCmd>>,
    text_table: Option<&TextFontTable>,
) -> Vec<u8> {
    let mut content = Content::new();
    let page_h = page.height_pt;

    content.set_line_join(LineJoinStyle::RoundJoin);
    content.set_line_cap(LineCapStyle::RoundCap);

    // Fill page background if non-white or always for consistency
    let bg = to_rgb_f32(page.background);
    content.set_fill_rgb(bg.0, bg.1, bg.2);
    content.rect(0.0, 0.0, page.width_pt, page.height_pt);
    content.fill_nonzero();

    let mut cur_fill: Option<[u8; 3]> = Some(page.background);
    let mut cur_stroke: Option<[u8; 3]> = None;
    let mut cur_line_w: f32 = -1.0;

    for prim in &page.primitives {
        match prim {
            LayoutPrimitive::Rect {
                x,
                y,
                w,
                h,
                fill,
                stroke,
            } => {
                let pdf_y = page_h - (*y + *h);
                match (fill, stroke) {
                    (Some(fc), Some((sc, sw))) => {
                        if cur_fill != Some(*fc) {
                            let (r, g, b) = to_rgb_f32(*fc);
                            content.set_fill_rgb(r, g, b);
                            cur_fill = Some(*fc);
                        }
                        if cur_stroke != Some(*sc) {
                            let (r, g, b) = to_rgb_f32(*sc);
                            content.set_stroke_rgb(r, g, b);
                            cur_stroke = Some(*sc);
                        }
                        if (cur_line_w - *sw).abs() > 0.005 {
                            content.set_line_width(*sw);
                            cur_line_w = *sw;
                        }
                        content.rect(*x, pdf_y, *w, *h);
                        content.fill_nonzero_and_stroke();
                    }
                    (Some(fc), None) => {
                        if cur_fill != Some(*fc) {
                            let (r, g, b) = to_rgb_f32(*fc);
                            content.set_fill_rgb(r, g, b);
                            cur_fill = Some(*fc);
                        }
                        content.rect(*x, pdf_y, *w, *h);
                        content.fill_nonzero();
                    }
                    (None, Some((sc, sw))) => {
                        if cur_stroke != Some(*sc) {
                            let (r, g, b) = to_rgb_f32(*sc);
                            content.set_stroke_rgb(r, g, b);
                            cur_stroke = Some(*sc);
                        }
                        if (cur_line_w - *sw).abs() > 0.005 {
                            content.set_line_width(*sw);
                            cur_line_w = *sw;
                        }
                        content.rect(*x, pdf_y, *w, *h);
                        content.stroke();
                    }
                    (None, None) => {}
                }
            }
            LayoutPrimitive::Line {
                x1,
                y1,
                x2,
                y2,
                color,
                width,
            } => {
                if cur_stroke != Some(*color) {
                    let (r, g, b) = to_rgb_f32(*color);
                    content.set_stroke_rgb(r, g, b);
                    cur_stroke = Some(*color);
                }
                if (cur_line_w - *width).abs() > 0.005 {
                    content.set_line_width(*width);
                    cur_line_w = *width;
                }
                content.move_to(*x1, page_h - *y1);
                content.line_to(*x2, page_h - *y2);
                content.stroke();
            }
            LayoutPrimitive::Glyph {
                font_id,
                glyph_id,
                x,
                baseline_y,
                size_pt,
                color,
                stroke_boost,
                slant,
            } => {
                let cmds = glyph_cache
                    .entry((*font_id, *glyph_id))
                    .or_insert_with(|| fonts.outline_glyph_em(*font_id, *glyph_id));
                if cmds.is_empty() {
                    continue;
                }

                if cur_fill != Some(*color) {
                    let (r, g, b) = to_rgb_f32(*color);
                    content.set_fill_rgb(r, g, b);
                    cur_fill = Some(*color);
                }

                let use_stroke = *stroke_boost > 0.01;
                if use_stroke {
                    if cur_stroke != Some(*color) {
                        let (r, g, b) = to_rgb_f32(*color);
                        content.set_stroke_rgb(r, g, b);
                        cur_stroke = Some(*color);
                    }
                    let sw = (*size_pt * 0.048 * *stroke_boost).max(0.15);
                    if (cur_line_w - sw).abs() > 0.005 {
                        content.set_line_width(sw);
                        cur_line_w = sw;
                    }
                }

                let pdf_base_y = page_h - *baseline_y;
                emit_pdf_glyph_path(&mut content, cmds, *x, pdf_base_y, *size_pt, *slant);
                if use_stroke {
                    content.fill_nonzero_and_stroke();
                } else {
                    content.fill_nonzero();
                }
            }
        }
    }

    // Invisible searchable/selectable text overlay (3 Tr) matching exact glyph positions & widths
    if let Some(table) = text_table {
        if !page.text_lines.is_empty() {
            emit_invisible_text_layer(&mut content, page, table);
        }
    }

    content.finish()
}

fn emit_invisible_text_layer(content: &mut Content, page: &PageLayout, table: &TextFontTable) {
    let page_h = page.height_pt;
    content.save_state();
    content.begin_text();
    content.set_text_rendering_mode(TextRenderingMode::Invisible);

    let mut cur_font_size = -1.0f32;
    let mut run_bytes: Vec<u8> = Vec::new();

    for line in &page.text_lines {
        if line.glyphs.is_empty() {
            continue;
        }
        let pdf_base_y = page_h - line.baseline_y;
        let mut run_start_x = 0.0f32;
        let mut run_size = 0.0f32;
        let mut expected_x = 0.0f32;
        run_bytes.clear();

        let flush_run = |content: &mut Content,
                         cur_font_size: &mut f32,
                         run_bytes: &mut Vec<u8>,
                         start_x: f32,
                         size_pt: f32| {
            if run_bytes.is_empty() {
                return;
            }
            if (*cur_font_size - size_pt).abs() > 0.02 {
                content.set_font(Name(b"F0"), size_pt);
                *cur_font_size = size_pt;
            }
            content.set_text_matrix([1.0, 0.0, 0.0, 1.0, start_x, pdf_base_y]);
            content.show(Str(run_bytes));
            run_bytes.clear();
        };

        for g in &line.glyphs {
            let Some((cid, w_1000)) = table.cid_for(g.ch, g.width_pt, g.size_pt) else {
                continue;
            };
            let adv_pt = (f32::from(w_1000) / 1000.0) * g.size_pt;

            let can_continue = !run_bytes.is_empty()
                && (g.size_pt - run_size).abs() <= 0.05
                && (g.x - expected_x).abs() <= 0.6;

            if !can_continue {
                flush_run(
                    content,
                    &mut cur_font_size,
                    &mut run_bytes,
                    run_start_x,
                    run_size,
                );
                run_start_x = g.x;
                run_size = g.size_pt;
                expected_x = g.x;
            }

            run_bytes.extend_from_slice(&cid.to_be_bytes());
            expected_x += adv_pt;
        }

        flush_run(
            content,
            &mut cur_font_size,
            &mut run_bytes,
            run_start_x,
            run_size,
        );
    }

    content.end_text();
    content.restore_state();
}

/// Constructs a minimal, 100% spec-compliant Glyphless TrueType font (SFNT) with 2 empty glyphs
/// (`.notdef` and GID 1) for embedding as `/FontFile2` in the invisible searchable text layer.
fn build_glyphless_ttf() -> Vec<u8> {
    // 1. cmap (Format 4, 1 sentinel segment 0xFFFF..0xFFFF -> 12 + 24 = 36 bytes)
    let mut cmap = Vec::with_capacity(36);
    cmap.extend_from_slice(&0u16.to_be_bytes()); // version
    cmap.extend_from_slice(&1u16.to_be_bytes()); // numTables
    cmap.extend_from_slice(&3u16.to_be_bytes()); // platformID = Windows
    cmap.extend_from_slice(&1u16.to_be_bytes()); // encodingID = Unicode BMP
    cmap.extend_from_slice(&12u32.to_be_bytes()); // subtable offset
    cmap.extend_from_slice(&4u16.to_be_bytes()); // format = 4
    cmap.extend_from_slice(&24u16.to_be_bytes()); // length (12 u16 fields = 24 bytes)
    cmap.extend_from_slice(&0u16.to_be_bytes()); // language
    cmap.extend_from_slice(&2u16.to_be_bytes()); // segCountX2
    cmap.extend_from_slice(&2u16.to_be_bytes()); // searchRange
    cmap.extend_from_slice(&0u16.to_be_bytes()); // entrySelector
    cmap.extend_from_slice(&0u16.to_be_bytes()); // rangeShift
    cmap.extend_from_slice(&0xFFFFu16.to_be_bytes()); // endCode[0]
    cmap.extend_from_slice(&0u16.to_be_bytes()); // reservedPad
    cmap.extend_from_slice(&0xFFFFu16.to_be_bytes()); // startCode[0]
    cmap.extend_from_slice(&1u16.to_be_bytes()); // idDelta[0]
    cmap.extend_from_slice(&0u16.to_be_bytes()); // idRangeOffset[0]

    // 2. glyf (empty 4-byte table; both glyphs have length 0 in loca)
    let glyf = vec![0u8; 4];

    // 3. head (54 bytes; checkSumAdjustment patched after full assembly)
    let mut head = Vec::with_capacity(54);
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // majorVersion=1, minorVersion=0
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // fontRevision=1.0
    head.extend_from_slice(&0u32.to_be_bytes()); // checkSumAdjustment (placeholder)
    head.extend_from_slice(&0x5F0F_3CF5u32.to_be_bytes()); // magicNumber
    head.extend_from_slice(&0x0003u16.to_be_bytes()); // flags
    head.extend_from_slice(&1000u16.to_be_bytes()); // unitsPerEm
    head.extend_from_slice(&0i64.to_be_bytes()); // created
    head.extend_from_slice(&0i64.to_be_bytes()); // modified
    head.extend_from_slice(&0i16.to_be_bytes()); // xMin
    head.extend_from_slice(&(-220i16).to_be_bytes()); // yMin
    head.extend_from_slice(&1000i16.to_be_bytes()); // xMax
    head.extend_from_slice(&820i16.to_be_bytes()); // yMax
    head.extend_from_slice(&0u16.to_be_bytes()); // macStyle
    head.extend_from_slice(&8u16.to_be_bytes()); // lowestRecPPEM
    head.extend_from_slice(&2i16.to_be_bytes()); // fontDirectionHint
    head.extend_from_slice(&0i16.to_be_bytes()); // indexToLocFormat = short (16-bit)
    head.extend_from_slice(&0i16.to_be_bytes()); // glyphDataFormat

    // 4. hhea (36 bytes)
    let mut hhea = Vec::with_capacity(36);
    hhea.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // version 1.0
    hhea.extend_from_slice(&820i16.to_be_bytes()); // ascender
    hhea.extend_from_slice(&(-220i16).to_be_bytes()); // descender
    hhea.extend_from_slice(&0i16.to_be_bytes()); // lineGap
    hhea.extend_from_slice(&1000u16.to_be_bytes()); // advanceWidthMax
    hhea.extend_from_slice(&0i16.to_be_bytes()); // minLeftSideBearing
    hhea.extend_from_slice(&0i16.to_be_bytes()); // minRightSideBearing
    hhea.extend_from_slice(&1000i16.to_be_bytes()); // xMaxExtent
    hhea.extend_from_slice(&1i16.to_be_bytes()); // caretSlopeRise
    hhea.extend_from_slice(&0i16.to_be_bytes()); // caretSlopeRun
    hhea.extend_from_slice(&0i16.to_be_bytes()); // caretOffset
    hhea.extend_from_slice(&[0u8; 8]); // 4 reserved i16s
    hhea.extend_from_slice(&0i16.to_be_bytes()); // metricDataFormat
    hhea.extend_from_slice(&2u16.to_be_bytes()); // numberOfHMetrics = 2

    // 5. hmtx (2 longHorMetric entries = 8 bytes)
    let mut hmtx = Vec::with_capacity(8);
    hmtx.extend_from_slice(&1000u16.to_be_bytes());
    hmtx.extend_from_slice(&0i16.to_be_bytes());
    hmtx.extend_from_slice(&1000u16.to_be_bytes());
    hmtx.extend_from_slice(&0i16.to_be_bytes());

    // 6. loca (3 short offsets for 2 glyphs = 6 bytes)
    let loca = vec![0u8; 6];

    // 7. maxp (version 1.0 = 32 bytes, numGlyphs = 2)
    let mut maxp = Vec::with_capacity(32);
    maxp.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // version 1.0
    maxp.extend_from_slice(&2u16.to_be_bytes()); // numGlyphs = 2
    maxp.extend_from_slice(&0u16.to_be_bytes()); // maxPoints
    maxp.extend_from_slice(&0u16.to_be_bytes()); // maxContours
    maxp.extend_from_slice(&0u16.to_be_bytes()); // maxCompositePoints
    maxp.extend_from_slice(&0u16.to_be_bytes()); // maxCompositeContours
    maxp.extend_from_slice(&1u16.to_be_bytes()); // maxZones
    maxp.extend_from_slice(&[0u8; 16]); // remaining 8 u16 fields = 0

    // 8. name (minimal English family/subfamily/full/PostScript records)
    let name_records: [(u16, &str); 4] = [
        (1, "MarupoText"),
        (2, "Regular"),
        (4, "MarupoText"),
        (6, "MarupoText"),
    ];
    let mut str_storage = Vec::new();
    let mut rec_entries = Vec::new();
    for (name_id, text) in name_records {
        let off = str_storage.len() as u16;
        for u in text.encode_utf16() {
            str_storage.extend_from_slice(&u.to_be_bytes());
        }
        let len = (str_storage.len() as u16) - off;
        rec_entries.push((name_id, len, off));
    }
    let mut name = Vec::new();
    name.extend_from_slice(&0u16.to_be_bytes()); // format 0
    name.extend_from_slice(&(rec_entries.len() as u16).to_be_bytes()); // count
    let string_offset = (6 + rec_entries.len() * 12) as u16;
    name.extend_from_slice(&string_offset.to_be_bytes());
    for (name_id, len, off) in rec_entries {
        name.extend_from_slice(&3u16.to_be_bytes()); // platformID = Windows
        name.extend_from_slice(&1u16.to_be_bytes()); // encodingID = Unicode BMP
        name.extend_from_slice(&0x0409u16.to_be_bytes()); // languageID = en-US
        name.extend_from_slice(&name_id.to_be_bytes());
        name.extend_from_slice(&len.to_be_bytes());
        name.extend_from_slice(&off.to_be_bytes());
    }
    name.extend_from_slice(&str_storage);

    // 9. post (format 3.0 = 32 bytes)
    let mut post = Vec::with_capacity(32);
    post.extend_from_slice(&0x0003_0000u32.to_be_bytes()); // format 3.0
    post.extend_from_slice(&0i32.to_be_bytes()); // italicAngle
    post.extend_from_slice(&(-100i16).to_be_bytes()); // underlinePosition
    post.extend_from_slice(&50i16.to_be_bytes()); // underlineThickness
    post.extend_from_slice(&0u32.to_be_bytes()); // isFixedPitch
    post.extend_from_slice(&[0u8; 16]); // min/maxMem*

    // Tables MUST be sorted alphabetically by 4-byte tag
    let tables: [(&[u8; 4], Vec<u8>); 9] = [
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name),
        (b"post", post),
    ];

    let num_tables = tables.len() as u16;
    let entry_selector = (num_tables as u32).ilog2() as u16;
    let search_range = (1u16 << entry_selector) * 16;
    let range_shift = num_tables * 16 - search_range;

    let mut out = Vec::with_capacity(512);
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // sfntVersion = TrueType
    out.extend_from_slice(&num_tables.to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&range_shift.to_be_bytes());

    let mut data_offset = 12 + tables.len() * 16;
    let mut head_offset = 0usize;

    for (tag, data) in &tables {
        if *tag == b"head" {
            head_offset = data_offset;
        }
        let checksum = sfnt_checksum(data);
        out.extend_from_slice(*tag);
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&(data_offset as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        data_offset += (data.len() + 3) & !3;
    }

    for (_, data) in &tables {
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }

    // Patch head.checkSumAdjustment
    let whole_checksum = sfnt_checksum(&out);
    let adjustment = 0xB1B0_AFBAu32.wrapping_sub(whole_checksum);
    out[head_offset + 8..head_offset + 12].copy_from_slice(&adjustment.to_be_bytes());

    out
}

fn sfnt_checksum(bytes: &[u8]) -> u32 {
    let mut sum = 0u32;
    let mut chunks = bytes.chunks_exact(4);
    for c in &mut chunks {
        sum = sum.wrapping_add(u32::from_be_bytes([c[0], c[1], c[2], c[3]]));
    }
    let rem = chunks.remainder();
    if !rem.is_empty() {
        let mut last = [0u8; 4];
        last[..rem.len()].copy_from_slice(rem);
        sum = sum.wrapping_add(u32::from_be_bytes(last));
    }
    sum
}

fn emit_pdf_glyph_path(
    content: &mut Content,
    cmds: &[PathCmd],
    origin_x: f32,
    pdf_base_y: f32,
    size_pt: f32,
    slant: f32,
) {
    let map_pt = |px: f32, py: f32| -> (f32, f32) {
        let tx = px + py * slant;
        (origin_x + tx * size_pt, pdf_base_y + py * size_pt)
    };

    let mut last_x = origin_x;
    let mut last_y = pdf_base_y;

    for cmd in cmds {
        match *cmd {
            PathCmd::MoveTo(x, y) => {
                let (px, py) = map_pt(x, y);
                content.move_to(px, py);
                last_x = px;
                last_y = py;
            }
            PathCmd::LineTo(x, y) => {
                let (px, py) = map_pt(x, y);
                content.line_to(px, py);
                last_x = px;
                last_y = py;
            }
            PathCmd::QuadTo(x1, y1, x, y) => {
                let (qx1, qy1) = map_pt(x1, y1);
                let (qx, qy) = map_pt(x, y);
                // Exact degree elevation from quadratic Bezier to cubic Bezier
                let c1x = last_x + (2.0 / 3.0) * (qx1 - last_x);
                let c1y = last_y + (2.0 / 3.0) * (qy1 - last_y);
                let c2x = qx + (2.0 / 3.0) * (qx1 - qx);
                let c2y = qy + (2.0 / 3.0) * (qy1 - qy);
                content.cubic_to(c1x, c1y, c2x, c2y, qx, qy);
                last_x = qx;
                last_y = qy;
            }
            PathCmd::CurveTo(x1, y1, x2, y2, x, y) => {
                let (c1x, c1y) = map_pt(x1, y1);
                let (c2x, c2y) = map_pt(x2, y2);
                let (px, py) = map_pt(x, y);
                content.cubic_to(c1x, c1y, c2x, c2y, px, py);
                last_x = px;
                last_y = py;
            }
            PathCmd::Close => {
                content.close_path();
            }
        }
    }
}

fn to_rgb_f32(c: [u8; 3]) -> (f32, f32, f32) {
    (
        c[0] as f32 / 255.0,
        c[1] as f32 / 255.0,
        c[2] as f32 / 255.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ThemeConfig;
    use crate::markdown::parse_markdown;
    use crate::renderer::layout::layout_document;
    use miniz_oxide::inflate::decompress_to_vec_zlib;

    #[test]
    fn test_glyphless_ttf_is_valid_truetype() {
        let ttf = build_glyphless_ttf();
        let face = ttf_parser::Face::parse(&ttf, 0).expect("glyphless TTF must parse cleanly");
        assert_eq!(face.units_per_em(), 1000);
        assert_eq!(face.number_of_glyphs(), 2);
        assert_eq!(face.ascender(), 820);
        assert_eq!(face.descender(), -220);
        let cmap = face.tables().cmap.expect("cmap table must be valid");
        assert_eq!(cmap.subtables.len(), 1);
        assert!(cmap.subtables.get(0).unwrap().is_unicode());
    }

    #[test]
    fn test_pdf_contains_searchable_invisible_text_layer_and_tounicode() {
        let md = "# 日本語テスト\n\nPure Rust PDF検索と文字選択の確認。数式 $E = mc^2$ も対象。";
        let doc = parse_markdown(md);
        let theme = ThemeConfig::default();
        let mut fonts = FontSystem::new();
        let layout = layout_document(&doc, &theme, &mut fonts);
        let pdf_bytes = export_pdf_bytes(&layout, &fonts);
        let pdf_str = String::from_utf8_lossy(&pdf_bytes);

        assert!(pdf_str.contains("/Subtype /Type0"));
        assert!(pdf_str.contains("/Subtype /CIDFontType2"));
        assert!(pdf_str.contains("/Encoding /Identity-H"));
        assert!(pdf_str.contains("/ToUnicode "));
        assert!(pdf_str.contains("/FontFile2 "));
        assert!(pdf_str.contains("/CIDToGIDMap "));
        assert!(pdf_str.contains("/F0 "));

        // Decompress all FlateDecode streams and check invisible text layer + ToUnicode entries
        let mut found_invisible_text = false;
        let mut found_tounicode_jp = false;
        let mut pos = 0;
        let stream_marker = b"stream\n";
        let end_marker = b"\nendstream";
        while let Some(s_rel) = pdf_bytes[pos..]
            .windows(stream_marker.len())
            .position(|w| w == stream_marker)
        {
            let data_start = pos + s_rel + stream_marker.len();
            if let Some(e_rel) = pdf_bytes[data_start..]
                .windows(end_marker.len())
                .position(|w| w == end_marker)
            {
                let raw_slice = &pdf_bytes[data_start..data_start + e_rel];
                if let Ok(decompressed) = decompress_to_vec_zlib(raw_slice) {
                    let txt = String::from_utf8_lossy(&decompressed);
                    if txt.contains("3 Tr") && txt.contains("/F0 ") && txt.contains("BT") {
                        found_invisible_text = true;
                    }
                    // '日' = U+65E5, '検' = U+691C, 'P' = U+0050
                    if txt.contains("beginbfchar")
                        && txt.contains("<65E5>")
                        && txt.contains("<691C>")
                        && txt.contains("<0050>")
                    {
                        found_tounicode_jp = true;
                    }
                }
                pos = data_start + e_rel + end_marker.len();
            } else {
                break;
            }
        }
        assert!(
            found_invisible_text,
            "PDF page stream must contain invisible text layer (3 Tr + /F0)"
        );
        assert!(
            found_tounicode_jp,
            "PDF ToUnicode CMap must map Japanese and ASCII characters to UTF-16BE"
        );
    }
}
