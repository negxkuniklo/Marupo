#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod app;
pub mod config;
pub mod icon;
pub mod markdown;
pub mod renderer;

use app::MarkdownToPdfApp;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return Ok(());
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        #[cfg(feature = "bundled-fonts")]
        println!("Marupo {} (bundled-fonts)", env!("CARGO_PKG_VERSION"));
        #[cfg(not(feature = "bundled-fonts"))]
        println!("Marupo {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.len() >= 4 && args[1] == "--export" {
        run_cli_export(&args[2..]);
        return Ok(());
    }

    let initial_files: Vec<std::path::PathBuf> = args
        .iter()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file())
        .collect();

    let icon_rgba = icon::render_mrp_icon_rgba(64);
    let app_icon = std::sync::Arc::new(egui::IconData {
        rgba: icon_rgba,
        width: 64,
        height: 64,
    });

    #[allow(unused_mut)]
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Marupo (マルポ) — MarkdownをRustでPDFにするアプリ")
        .with_icon(app_icon)
        .with_inner_size([1280.0, 840.0])
        .with_min_inner_size([900.0, 600.0])
        .with_drag_and_drop(true);

    #[cfg(target_os = "linux")]
    {
        viewport = viewport.with_app_id("io.github.negxkuniklo.Marupo");
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Marupo",
        native_options,
        Box::new(move |cc| Ok(Box::new(MarkdownToPdfApp::new_with_files(cc, initial_files)))),
    )
}

fn print_help() {
    println!(
        "Marupo {} — Pure Rust Markdown to PDF / HTML converter

USAGE:
  Marupo [FILES...]
  Marupo --export <INPUT.md> <OUTPUT.pdf|OUTPUT.html> [--theme <THEME.json|STYLE.css>]

OPTIONS:
  -h, --help       Show this help message
  -V, --version    Show version information
  --export         Convert Markdown directly to PDF or HTML in CLI mode",
        env!("CARGO_PKG_VERSION")
    );
}

fn run_cli_export(args: &[String]) {
    let input_md = &args[0];
    let output_pdf = &args[1];
    let mut theme = config::ThemeConfig::default();

    if args.len() >= 4 && args[2] == "--theme" {
        let theme_path = &args[3];
        if let Ok(content) = std::fs::read_to_string(theme_path) {
            if theme_path.to_lowercase().ends_with(".css") {
                let _ = config::apply_css_to_theme(&content, &mut theme);
            } else if let Ok(t) = serde_json::from_str::<config::ThemeConfig>(&content) {
                theme = t;
            }
        }
    }

    let md_content = std::fs::read_to_string(input_md).expect("Failed to read input markdown");
    let parsed = markdown::parse_markdown(&md_content);

    if output_pdf.to_lowercase().ends_with(".html") || output_pdf.to_lowercase().ends_with(".htm") {
        let html_str = renderer::export_html_string(&parsed, &theme);
        std::fs::write(output_pdf, html_str.as_bytes()).expect("Failed to write output HTML");
        println!("Exported HTML ({} bytes) to {}", html_str.len(), output_pdf);
        return;
    }

    let mut fonts = renderer::FontSystem::new();
    let layout = renderer::layout_document(&parsed, &theme, &mut fonts);
    let pdf_bytes = renderer::export_pdf_bytes(&layout, &fonts);
    std::fs::write(output_pdf, &pdf_bytes).expect("Failed to write output PDF");
    println!(
        "Exported {} pages ({} bytes) to {}",
        layout.pages.len(),
        pdf_bytes.len(),
        output_pdf
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_end_to_end_pipeline() {
        let parsed = markdown::parse_markdown(app::DEFAULT_SAMPLE_MD);
        assert!(!parsed.frontmatter.is_empty());
        assert_eq!(
            parsed.frontmatter.get("title"),
            Some("Marupo — 純Rust製ドキュメント変換エンジン")
        );
        assert!(!parsed.blocks.is_empty());
        assert_eq!(parsed.footnotes.len(), 1);

        let mut theme = config::ThemeConfig::preset_vivid_emphasis();
        let css = config::theme_to_css(&theme);
        let applied = config::apply_css_to_theme(&css, &mut theme).unwrap();
        assert!(applied > 10);

        let html = renderer::export_html_string(&parsed, &theme);
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("class=\"page-sheet\""));
        assert!(html.contains("class=\"math-frac\""));
        // Verify emphasis & highlight in DEFAULT_SAMPLE_MD render properly without raw markers leaking
        assert!(html.contains("<strong>100%純粋なRustコード</strong>"));
        assert!(html.contains("<strong>システム内フォントの切り替え</strong>"));
        assert!(html.contains("<strong>太字強調の色・サイズ倍率</strong>"));
        assert!(html.contains("<em>斜体スタイル</em>"));
        assert!(html.contains("<mark>ハイライト (</mark><mark><code class=\"inline-code\">==Highlight==</code></mark><mark>)</mark>"));

        let mut fonts = renderer::FontSystem::new();
        assert!(!fonts.families().is_empty());

        let layout = renderer::layout_document(&parsed, &theme, &mut fonts);
        assert!(!layout.pages.is_empty());

        let preview = renderer::render_page_preview(&layout.pages[0], &fonts, 1.0);
        assert!(preview.is_some());

        let pdf_bytes = renderer::export_pdf_bytes(&layout, &fonts);
        assert!(pdf_bytes.starts_with(b"%PDF-"));
        assert!(pdf_bytes.len() > 1000);
    }

    #[test]
    fn test_page_break_div_and_cjk_bold_layout_and_html() {
        let md = "1ページ目の本文\n\n<div style=\"page-break-before:always\"></div>\n\n2ページ目の**【重要】**テストとあと**【】**が装飾される確認";
        let parsed = markdown::parse_markdown(md);
        let theme = config::ThemeConfig::default();

        let html = renderer::export_html_string(&parsed, &theme);
        assert!(html.contains(r#"<div class="page-break"></div>"#));
        assert!(html.contains("<strong>【重要】</strong>"));
        assert!(html.contains("<strong>【】</strong>"));
        assert!(!html.contains("**【】**"));

        let mut fonts = renderer::FontSystem::new();
        let layout = renderer::layout_document(&parsed, &theme, &mut fonts);
        assert_eq!(layout.pages.len(), 2);
    }

    #[test]
    fn test_pdf_toc_internal_goto_links() {
        let md = "# 第1章\n\n本文1\n\n<div style=\"page-break-before:always\"></div>\n\n## 第2章\n\n本文2";
        let parsed = markdown::parse_markdown(md);
        let mut theme = config::ThemeConfig::default();
        theme.show_toc = true;

        let mut fonts = renderer::FontSystem::new();
        let layout = renderer::layout_document(&parsed, &theme, &mut fonts);
        assert_eq!(layout.pages.len(), 2);

        let toc_links: Vec<_> = layout.pages[0]
            .links
            .iter()
            .filter_map(|l| match l.target {
                renderer::LinkTarget::Internal { page_index, y_pt } => Some((page_index, y_pt)),
                _ => None,
            })
            .collect();
        assert_eq!(toc_links.len(), 2);
        assert_eq!(toc_links[0].0, 0);
        assert_eq!(toc_links[1].0, 1);

        let pdf_bytes = renderer::export_pdf_bytes(&layout, &fonts);
        let pdf_text = String::from_utf8_lossy(&pdf_bytes);
        assert!(pdf_text.contains("/Subtype /Link"));
        assert!(pdf_text.contains("/S /GoTo"));

        // Explicit [TOC] placeholder should also render clickable TOC links
        let md_explicit = "[TOC]\n\n# 見出しA\n\n<div style=\"page-break-before:always\"></div>\n\n## 見出しB";
        let parsed_ex = markdown::parse_markdown(md_explicit);
        let theme_ex = config::ThemeConfig::default();
        let layout_ex = renderer::layout_document(&parsed_ex, &theme_ex, &mut fonts);
        let ex_links: Vec<_> = layout_ex.pages[0]
            .links
            .iter()
            .filter(|l| matches!(l.target, renderer::LinkTarget::Internal { .. }))
            .collect();
        assert_eq!(ex_links.len(), 2);
    }
}
