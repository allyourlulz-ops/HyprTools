//! Preview Pane: show a file without opening an application.
//!
//! SVG and images render directly, Markdown is styled through its own parse tree
//! (no HTML engine needed), PDF pages are rasterised with `pdftoppm`, and plain
//! text gets a readable monospace pane. `--json` prints the metadata the file
//! manager integrations use to decide whether to hand a file to HTLX at all.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use htlx_core::util;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Vector,
    Markdown,
    Pdf,
    Text,
    Binary,
}

pub fn kind_of(path: &Path) -> Kind {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "avif" | "heic" => {
            Kind::Image
        }
        "svg" | "svgz" => Kind::Vector,
        "md" | "markdown" | "mdown" | "mkd" => Kind::Markdown,
        "pdf" => Kind::Pdf,
        "txt" | "rs" | "toml" | "json" | "yaml" | "yml" | "ini" | "conf" | "sh" | "py"
        | "js" | "ts" | "css" | "html" | "xml" | "c" | "h" | "cpp" | "go" | "java" | "kt"
        | "swift" | "lua" | "nix" | "desktop" | "service" | "log" | "csv" => Kind::Text,
        _ => {
            // A cheap binary check beats trusting the extension. Read only the
            // head: a huge file must not be loaded just to classify it.
            use std::io::Read;
            match std::fs::File::open(path) {
                Ok(file) => {
                    let mut sample = Vec::with_capacity(4096);
                    let mut limited = file.take(4096);
                    if limited.read_to_end(&mut sample).is_err() {
                        return Kind::Binary;
                    }
                    if sample.contains(&0) {
                        Kind::Binary
                    } else {
                        Kind::Text
                    }
                }
                Err(_) => Kind::Binary,
            }
        }
    }
}

/// Markdown rendered as styled spans: `(text, style)` where style is one of
/// `body`, `h1`, `h2`, `h3`, `bold`, `italic`, `code`, `bullet`, `quote`, `link`.
///
/// Block structure is kept as newlines in the span text: a paragraph or heading
/// ends with a blank line, a list item or table row with one line break, and a
/// soft break inside a paragraph is a space (CommonMark renders it as one).
pub fn markdown_spans(source: &str) -> Vec<(String, &'static str)> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

    let mut spans: Vec<(String, &'static str)> = Vec::new();
    let mut current = String::new();
    let mut style: &'static str = "body";
    let mut outer_styles: Vec<&'static str> = Vec::new();
    // One entry per open list: `Some(n)` for an ordered list's next number.
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut first_cell = true;

    fn flush(spans: &mut Vec<(String, &'static str)>, current: &mut String, style: &str) {
        if !current.is_empty() {
            spans.push((std::mem::take(current), leak_style(style)));
        }
    }
    // A block ends with `breaks` newlines in total, counting the ones already
    // at the end of the output, so nested blocks never stack blank lines.
    fn end_block(spans: &mut Vec<(String, &'static str)>, current: &mut String, style: &str, breaks: usize) {
        flush(spans, current, style);
        let trailing = spans
            .iter()
            .rev()
            .flat_map(|(text, _)| text.chars().rev())
            .take_while(|c| *c == '\n')
            .count();
        if spans.is_empty() {
            return;
        }
        if trailing < breaks {
            spans.push(("\n".repeat(breaks - trailing), "body"));
        }
    }

    for event in Parser::new_ext(source, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH) {
        match event {
            Event::Start(tag) => {
                flush(&mut spans, &mut current, style);
                outer_styles.push(style);
                style = match &tag {
                    Tag::Heading { level, .. } => match *level as u8 {
                        1 => "h1",
                        2 => "h2",
                        _ => "h3",
                    },
                    Tag::Strong => "bold",
                    Tag::Emphasis => "italic",
                    Tag::CodeBlock(_) => "code",
                    Tag::Item => "bullet",
                    Tag::BlockQuote(_) => "quote",
                    Tag::Link { .. } => "link",
                    // Container tags keep the style they are inside.
                    _ => style,
                };
                match tag {
                    Tag::List(start) => lists.push(start),
                    Tag::Item => {
                        let depth = lists.len().saturating_sub(1);
                        let marker = match lists.last_mut() {
                            Some(Some(number)) => {
                                let text = format!("{number}. ");
                                *number += 1;
                                text
                            }
                            _ => "• ".to_string(),
                        };
                        current.push_str(&"    ".repeat(depth));
                        current.push_str("  ");
                        current.push_str(&marker);
                    }
                    Tag::TableRow | Tag::TableHead => first_cell = true,
                    Tag::TableCell => {
                        if !first_cell {
                            current.push_str("  │  ");
                        }
                        first_cell = false;
                    }
                    _ => {}
                }
            }
            Event::End(tag) => {
                match tag {
                    TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::Table | TagEnd::BlockQuote(_) => {
                        // Inside a list item a paragraph only ends its line.
                        let breaks = if lists.is_empty() { 2 } else { 1 };
                        end_block(&mut spans, &mut current, style, breaks);
                    }
                    TagEnd::Item | TagEnd::TableRow | TagEnd::TableHead => {
                        end_block(&mut spans, &mut current, style, 1)
                    }
                    TagEnd::List(_) => {
                        lists.pop();
                        end_block(&mut spans, &mut current, style, if lists.is_empty() { 2 } else { 1 });
                    }
                    _ => flush(&mut spans, &mut current, style),
                }
                style = outer_styles.pop().unwrap_or("body");
            }
            Event::Text(text) => current.push_str(&text),
            Event::Code(text) => {
                flush(&mut spans, &mut current, style);
                spans.push((text.to_string(), "code"));
            }
            Event::SoftBreak => current.push(' '),
            Event::HardBreak => current.push('\n'),
            Event::Rule => {
                end_block(&mut spans, &mut current, style, 1);
                spans.push(("────────────────────\n\n".to_string(), "body"));
            }
            _ => {}
        }
    }
    flush(&mut spans, &mut current, style);
    // No blank lines after the last block.
    while let Some((text, _)) = spans.last_mut() {
        let trimmed = text.trim_end_matches('\n').len();
        if trimmed == 0 {
            spans.pop();
        } else {
            text.truncate(trimmed);
            break;
        }
    }
    spans
}

fn leak_style(style: &str) -> &'static str {
    match style {
        "h1" => "h1",
        "h2" => "h2",
        "h3" => "h3",
        "bold" => "bold",
        "italic" => "italic",
        "code" => "code",
        "bullet" => "bullet",
        "quote" => "quote",
        "link" => "link",
        _ => "body",
    }
}

pub struct Options {
    /// Print metadata as JSON instead of showing a window.
    pub json: bool,
    /// Rasterisation DPI for PDF pages.
    pub dpi: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            json: false,
            dpi: 110,
        }
    }
}

pub fn run(file: PathBuf, options: Options) -> Result<()> {
    if !file.exists() {
        bail!("{} does not exist", file.display());
    }
    if file.is_dir() {
        bail!("{} is a directory", file.display());
    }
    let kind = kind_of(&file);
    let size = std::fs::metadata(&file)
        .map(|meta| meta.len())
        .unwrap_or_default();

    if options.json {
        println!(
            "{}",
            serde_json::json!({
                "path": file.display().to_string(),
                "kind": match kind {
                    Kind::Image => "image",
                    Kind::Vector => "vector",
                    Kind::Markdown => "markdown",
                    Kind::Pdf => "pdf",
                    Kind::Text => "text",
                    Kind::Binary => "binary",
                },
                "bytes": size,
                "handled": kind != Kind::Binary,
            })
        );
        return Ok(());
    }

    if kind == Kind::Binary {
        bail!(
            "{} looks like a binary file; HTLX preview handles images, SVG, Markdown, PDF and text",
            file.display()
        );
    }

    window(file, kind, options.dpi)
}

fn window(file: PathBuf, kind: Kind, dpi: u32) -> Result<()> {
    use gtk::prelude::*;

    gtk::init().context("GTK could not open a display")?;
    let title = file
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "Preview".into());
    let window = gtk::Window::builder()
        .title(format!("{} — HTLX Preview", title))
        .default_width(760)
        .default_height(900)
        .build();

    let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    toolbar.set_margin_top(6);
    toolbar.set_margin_bottom(6);
    toolbar.set_margin_start(10);
    toolbar.set_margin_end(10);
    let label = gtk::Label::new(Some(&title));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    toolbar.append(&label);
    container.append(&toolbar);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    container.append(&scroller);

    match kind {
        Kind::Image | Kind::Vector => {
            let picture = gtk::Picture::for_filename(file.to_string_lossy().as_ref());
            picture.set_can_shrink(true);
            picture.set_content_fit(gtk::ContentFit::Contain);
            picture.set_vexpand(true);
            scroller.set_child(Some(&picture));
        }
        Kind::Markdown => {
            let source = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            let view = gtk::TextView::new();
            view.set_editable(false);
            view.set_cursor_visible(false);
            view.set_wrap_mode(gtk::WrapMode::Word);
            view.set_top_margin(18);
            view.set_bottom_margin(18);
            view.set_left_margin(24);
            view.set_right_margin(24);
            let buffer = view.buffer();
            for (text, style) in markdown_spans(&source) {
                let tag_name = format!("md-{style}");
                ensure_tag(&buffer, &tag_name, style);
                buffer.insert_with_tags_by_name(&mut buffer.end_iter(), &text, &[&tag_name]);
            }
            scroller.set_child(Some(&view));
        }
        Kind::Text => {
            let source = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {} as UTF-8 text", file.display()))?;
            let view = gtk::TextView::new();
            view.set_editable(false);
            view.set_monospace(true);
            view.set_wrap_mode(gtk::WrapMode::WordChar);
            view.buffer().set_text(&source);
            scroller.set_child(Some(&view));
        }
        Kind::Pdf => {
            util::require_tool("pdftoppm", "poppler")?;
            let pages = pdf_pages(&file, dpi)?;
            if pages.is_empty() {
                bail!("{} has no pages", file.display());
            }
            let picture = gtk::Picture::for_filename(pages[0].to_string_lossy().as_ref());
            picture.set_can_shrink(true);
            picture.set_content_fit(gtk::ContentFit::Contain);
            scroller.set_child(Some(&picture));

            if pages.len() > 1 {
                let navigation = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                let previous = gtk::Button::with_label("Previous");
                let next = gtk::Button::with_label("Next");
                let counter = gtk::Label::new(Some(&format!("1 / {}", pages.len())));
                navigation.append(&previous);
                navigation.append(&counter);
                navigation.append(&next);
                navigation.set_margin_bottom(8);
                container.append(&navigation);

                let index = std::rc::Rc::new(std::cell::Cell::new(0usize));
                {
                    let picture = picture.clone();
                    let counter = counter.clone();
                    let pages = pages.clone();
                    let index = index.clone();
                    previous.connect_clicked(move |_| {
                        let current = index.get();
                        let next_index = current.saturating_sub(1);
                        index.set(next_index);
                        if let Ok(texture) =
                            gtk::gdk::Texture::from_filename(&pages[next_index])
                        {
                            picture.set_paintable(Some(&texture));
                        }
                        counter.set_text(&format!("{} / {}", next_index + 1, pages.len()));
                    });
                }
                {
                    let picture = picture.clone();
                    let counter = counter.clone();
                    let pages = pages.clone();
                    let index = index.clone();
                    next.connect_clicked(move |_| {
                        let current = index.get();
                        let next_index = (current + 1).min(pages.len() - 1);
                        index.set(next_index);
                        if let Ok(texture) =
                            gtk::gdk::Texture::from_filename(&pages[next_index])
                        {
                            picture.set_paintable(Some(&texture));
                        }
                        counter.set_text(&format!("{} / {}", next_index + 1, pages.len()));
                    });
                }
            }
        }
        Kind::Binary => unreachable!("binary files are rejected before the window opens"),
    }

    window.set_child(Some(&container));
    window.present();

    let main_loop = gtk::glib::MainLoop::new(None, false);
    let quitter = main_loop.clone();
    // close-request, not just destroy: the handlers above keep clones of the
    // window, so its destroy signal never fired and the process stayed running
    // after the window closed.
    {
        let quitter = quitter.clone();
        window.connect_close_request(move |_| {
            quitter.quit();
            gtk::glib::Propagation::Proceed
        });
    }
    window.connect_destroy(move |_| quitter.quit());
    main_loop.run();
    Ok(())
}

fn ensure_tag(buffer: &gtk::TextBuffer, name: &str, style: &str) {
    use gtk::prelude::*;

    let table = buffer.tag_table();
    if table.lookup(name).is_some() {
        return;
    }
    let tag = gtk::TextTag::builder().name(name).build();
    match style {
        "h1" => {
            tag.set_scale(1.9);
            tag.set_weight(700);
            tag.set_pixels_above_lines(16);
            tag.set_pixels_below_lines(6);
        }
        "h2" => {
            tag.set_scale(1.45);
            tag.set_weight(700);
            tag.set_pixels_above_lines(14);
            tag.set_pixels_below_lines(4);
        }
        "h3" => {
            tag.set_scale(1.2);
            tag.set_weight(700);
            tag.set_pixels_above_lines(10);
        }
        "bold" => tag.set_weight(700),
        "italic" => tag.set_style(gtk::pango::Style::Italic),
        "code" => {
            tag.set_family(Some("monospace"));
            // A translucent grey reads on light and dark themes alike; a fixed
            // dark colour left dark text unreadable on the default light theme.
            tag.set_background_rgba(Some(&gtk::gdk::RGBA::new(0.5, 0.5, 0.5, 0.18)));
        }
        "bullet" => {
            tag.set_left_margin(18);
            tag.set_pixels_below_lines(3);
        }
        "quote" => {
            tag.set_style(gtk::pango::Style::Italic);
            tag.set_left_margin(24);
        }
        "link" => {
            tag.set_foreground(Some("#3c9ff9"));
            tag.set_underline(gtk::pango::Underline::Single);
        }
        _ => {}
    }
    table.add(&tag);
}

/// Rasterise each PDF page to a PNG in the cache directory.
pub fn pdf_pages(file: &Path, dpi: u32) -> Result<Vec<PathBuf>> {
    util::require_tool("pdftoppm", "poppler")?;
    let prefix = htlx_core::paths::cache_file(&format!(
        "preview-{}-{}",
        util::timestamp(),
        file.file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| "doc".into())
    ));
    let status = std::process::Command::new("pdftoppm")
        .arg("-png")
        .arg("-r")
        .arg(dpi.to_string())
        .arg(file)
        .arg(&prefix)
        .status()
        .context("running pdftoppm")?;
    if !status.success() {
        bail!("pdftoppm could not rasterise {}", file.display());
    }

    let parent = prefix.parent().unwrap_or_else(|| Path::new("."));
    let stem = prefix
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut pages: Vec<PathBuf> = std::fs::read_dir(parent)
        .context("reading the cache directory")?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().starts_with(&stem))
                .unwrap_or(false)
                && path.extension().and_then(|ext| ext.to_str()) == Some("png")
        })
        .collect();
    pages.sort_by_key(|path| page_number(path));
    Ok(pages)
}

fn page_number(path: &Path) -> u32 {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| stem.rsplit('-').next())
        .and_then(|number| number.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_detected_from_extensions() {
        assert_eq!(kind_of(Path::new("/tmp/a.png")), Kind::Image);
        assert_eq!(kind_of(Path::new("/tmp/a.SVG")), Kind::Vector);
        assert_eq!(kind_of(Path::new("/tmp/a.md")), Kind::Markdown);
        assert_eq!(kind_of(Path::new("/tmp/a.pdf")), Kind::Pdf);
        assert_eq!(kind_of(Path::new("/tmp/a.rs")), Kind::Text);
    }

    #[test]
    fn unknown_extensions_are_probed_for_binary_content() {
        let dir = std::env::temp_dir().join(format!("htlx-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("note.weird");
        std::fs::write(&text, b"plain words").unwrap();
        assert_eq!(kind_of(&text), Kind::Text);

        let binary = dir.join("blob.weird");
        std::fs::write(&binary, [0u8, 1, 2, 3, 0, 9]).unwrap();
        assert_eq!(kind_of(&binary), Kind::Binary);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn markdown_produces_styled_spans() {
        let spans = markdown_spans("# Title\n\nSome **bold** text and `code`.\n\n- one\n- two\n");
        assert!(spans.iter().any(|(text, style)| text == "Title" && *style == "h1"));
        assert!(spans.iter().any(|(text, style)| text == "bold" && *style == "bold"));
        assert!(spans.iter().any(|(_, style)| *style == "code"));
        assert!(spans.iter().any(|(text, _)| text.contains('•')));
    }

    #[test]
    fn markdown_keeps_block_structure() {
        let text: String = markdown_spans("# Title\n\nOne\ntwo.\n\nNext **b** end.\n\n- a\n- b\n\n1. x\n2. y\n")
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert_eq!(text, "Title\n\nOne two.\n\nNext b end.\n\n  • a\n  • b\n\n  1. x\n  2. y");
    }

    #[test]
    fn markdown_list_items_get_one_bullet_each() {
        let text: String = markdown_spans("- **bold** and `code` and *it*\n")
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert_eq!(text.matches('•').count(), 1, "{text}");
    }

    #[test]
    fn markdown_links_and_quotes_survive() {
        let spans = markdown_spans("> quoted\n\n[link](https://example.com)\n");
        assert!(spans.iter().any(|(_, style)| *style == "quote"));
        assert!(spans.iter().any(|(text, style)| text == "link" && *style == "link"));
    }

    #[test]
    fn previewing_a_missing_file_fails_clearly() {
        let err = run(PathBuf::from("/no/such/file.md"), Options::default()).unwrap_err();
        assert!(err.to_string().contains("does not exist"), "{err}");
    }

    #[test]
    fn json_metadata_is_printed_without_a_display() {
        let dir = std::env::temp_dir().join(format!("htlx-preview-json-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.md");
        std::fs::write(&file, "# hi").unwrap();

        run(
            file.clone(),
            Options {
                json: true,
                ..Default::default()
            },
        )
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_numbers_sort_numerically() {
        assert_eq!(page_number(Path::new("/tmp/x-1.png")), 1);
        assert_eq!(page_number(Path::new("/tmp/x-10.png")), 10);
    }
}
