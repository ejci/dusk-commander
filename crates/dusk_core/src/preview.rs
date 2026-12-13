//! File previews for the Detail tab (SPEC §2.1, M3): code, Markdown, images and file info.
//! Everything here runs on the I/O runtime; the UI receives a finished [`Preview`].

use std::ops::Range;
use std::sync::Arc;

use bytes::Bytes;
use dusk_vfs::{CancellationToken, DirBatchSender, EntryKind, EntryMeta, FileSystem, VfsError, VfsUri};
use tokio::sync::mpsc;

use crate::IoRuntime;
use crate::highlight::{self, Language, StyledLine};

/// Bytes read for a text preview.
pub const TEXT_LIMIT: u64 = 512 * 1024;
/// Bytes read for a Markdown preview.
pub const MARKDOWN_LIMIT: u64 = 1024 * 1024;
/// Larger images show file info only.
pub const IMAGE_LIMIT: u64 = 64 * 1024 * 1024;
/// Folder entries counted before giving up ("more than …").
pub const FOLDER_COUNT_LIMIT: usize = 100_000;
const MAX_LINE: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Tiff,
    Svg,
}

impl ImageKind {
    fn detect(name: &str) -> Option<Self> {
        let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
        Some(match ext.as_str() {
            "png" => Self::Png,
            "jpg" | "jpeg" => Self::Jpeg,
            "gif" => Self::Gif,
            "webp" => Self::Webp,
            "bmp" => Self::Bmp,
            "tif" | "tiff" => Self::Tiff,
            "svg" => Self::Svg,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
pub enum Content {
    /// A folder: how many entries it holds (`None` if it couldn't be listed).
    Folder {
        entries: Option<usize>,
        more: bool,
    },
    Text {
        lines: Arc<Vec<StyledLine>>,
        language: Option<&'static str>,
        truncated: bool,
    },
    Markdown {
        blocks: Arc<Vec<Block>>,
        truncated: bool,
    },
    Image {
        kind: ImageKind,
        bytes: Bytes,
    },
    /// Not text and not a known image: file info only.
    Binary,
    /// An iCloud/FileProvider placeholder: reading it would download it, so Dusk Commander doesn't.
    NotDownloaded,
    /// Too large to preview.
    TooLarge,
}

#[derive(Debug, Clone)]
pub struct Preview {
    pub uri: VfsUri,
    pub name: String,
    pub meta: EntryMeta,
    pub content: Content,
}

/// Loads a preview. Cancelling `cancel` stops reading.
pub async fn load(fs: Arc<dyn FileSystem>, uri: VfsUri, cancel: CancellationToken) -> Result<Preview, VfsError> {
    let mut meta = fs.metadata(&uri, cancel.clone()).await?;
    let name = uri.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
    let content = if meta.is_dir_like() {
        count_entries(fs, &uri, cancel).await
    } else if meta.dataless {
        Content::NotDownloaded
    } else if !matches!(meta.kind, EntryKind::File | EntryKind::Symlink { .. }) {
        Content::Binary
    } else {
        if matches!(meta.kind, EntryKind::Symlink { .. })
            && let Some(local) = uri.local_path().map(std::path::Path::to_path_buf)
        {
            let target_info = IoRuntime::spawn_blocking(move || {
                use std::os::macos::fs::MetadataExt as _;
                let md = std::fs::metadata(&local).ok()?;
                Some((md.st_flags() & 0x4000_0000 != 0, md.is_file().then_some(md.len())))
            })
            .await
            .ok()
            .flatten();
            match target_info {
                Some((true, _)) => return Ok(Preview { uri, name, meta, content: Content::NotDownloaded }),
                Some((false, Some(len))) => meta.size = Some(len),
                _ => {}
            }
        }
        let size = meta.size.unwrap_or(0);
        if let Some(kind) = ImageKind::detect(&name) {
            if size > IMAGE_LIMIT {
                Content::TooLarge
            } else {
                let bytes = read_head(&*fs, &uri, size.max(1), &cancel).await?;
                Content::Image { kind, bytes }
            }
        } else {
            let markdown = is_markdown(&name);
            let limit = if markdown { MARKDOWN_LIMIT } else { TEXT_LIMIT };
            let mut bytes = read_head(&*fs, &uri, size.min(limit).max(1), &cancel).await?;
            if bytes.starts_with(b"bplist00") {
                if size > PLIST_LIMIT {
                    return Ok(Preview { uri, name, meta, content: Content::TooLarge });
                }
                if size > bytes.len() as u64 {
                    bytes = read_head(&*fs, &uri, size, &cancel).await?;
                }
                let content = IoRuntime::spawn_blocking(move || binary_plist(&bytes))
                    .await
                    .map_err(|e| VfsError::Other(e.to_string().into()))?;
                return Ok(Preview { uri, name, meta, content });
            }
            let truncated = size > limit;
            let name = name.clone();
            IoRuntime::spawn_blocking(move || text_content(&bytes, &name, markdown, truncated))
                .await
                .map_err(|e| VfsError::Other(e.to_string().into()))?
        }
    };
    Ok(Preview { uri, name, meta, content })
}

/// The first `len` bytes: a ranged read where the file system can seek, a stream otherwise
/// (files in compressed tarballs).
pub(crate) async fn read_head(
    fs: &dyn FileSystem,
    uri: &VfsUri,
    len: u64,
    cancel: &CancellationToken,
) -> Result<Bytes, VfsError> {
    match fs.read_range(uri, 0..len, cancel.clone()).await {
        Err(VfsError::Unsupported) => {
            use tokio::io::AsyncReadExt as _;
            let mut reader = fs.open_read(uri, cancel.clone()).await?.take(len);
            let mut buf = Vec::with_capacity(len.min(16 << 20) as usize);
            tokio::select! {
                r = reader.read_to_end(&mut buf) => {
                    r.map_err(|e| VfsError::Other(e.to_string().into()))?;
                }
                _ = cancel.cancelled() => return Err(VfsError::Cancelled),
            }
            Ok(Bytes::from(buf))
        }
        other => other,
    }
}

fn is_markdown(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".md", ".markdown", ".mdown", ".mkd"].iter().any(|e| lower.ends_with(e))
}

async fn count_entries(fs: Arc<dyn FileSystem>, uri: &VfsUri, cancel: CancellationToken) -> Content {
    let (tx, mut rx): (DirBatchSender, _) = mpsc::channel(16);
    let child = cancel.child_token();
    let reader = {
        let (fs, uri, child) = (fs.clone(), uri.clone(), child.clone());
        IoRuntime::spawn(async move { fs.read_dir(&uri, tx, child).await })
    };
    let mut entries = 0usize;
    let mut more = false;
    while let Some(batch) = rx.recv().await {
        entries += batch.len();
        if entries >= FOLDER_COUNT_LIMIT {
            more = true;
            child.cancel();
            break;
        }
    }
    drop(rx);
    let ok = matches!(reader.await, Ok(Ok(()))) || more;
    Content::Folder { entries: ok.then_some(entries), more }
}

struct LimitedWriter {
    buf: Vec<u8>,
    max: usize,
}

impl std::io::Write for LimitedWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.buf.len().saturating_add(data.len()) > self.max {
            return Err(std::io::Error::other("xml limit exceeded"));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Largest binary property list decoded for the preview.
pub const PLIST_LIMIT: u64 = 16 << 20;
const PLIST_XML_LIMIT: usize = 2 << 20;

/// What the header says for a binary property list shown as XML.
pub const BINARY_PLIST: &str = "Binary property list, shown as XML";

/// A binary property list (SPEC M8) as XML text; files that don't parse show as binary.
pub fn binary_plist(bytes: &[u8]) -> Content {
    let Ok(value) = plist::Value::from_reader(std::io::Cursor::new(bytes)) else { return Content::Binary };
    let mut xml = LimitedWriter { buf: Vec::new(), max: PLIST_XML_LIMIT };
    if value.to_writer_xml(&mut xml).is_err() {
        return Content::TooLarge;
    }
    match text_content(&xml.buf, "x.plist", false, false) {
        Content::Text { lines, truncated, .. } => Content::Text { lines, language: Some(BINARY_PLIST), truncated },
        other => other,
    }
}

/// Decides between text, Markdown and binary, and prepares the lines or blocks.
pub fn text_content(bytes: &[u8], name: &str, markdown: bool, truncated: bool) -> Content {
    let head = &bytes[..bytes.len().min(8192)];
    if head.contains(&0) {
        return Content::Binary;
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t,
        // A multi-byte character cut by the read limit is fine; anything else is binary.
        Err(e) if truncated && e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap_or(""),
        Err(_) => return Content::Binary,
    };
    if markdown {
        return Content::Markdown { blocks: Arc::new(parse_markdown(text)), truncated };
    }
    let language = Language::detect(name);
    Content::Text {
        lines: Arc::new(highlight::highlight(text, language, MAX_LINE)),
        language: language.map(Language::name),
        truncated,
    }
}

// ---- Markdown -------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: bool,
    pub strike: bool,
}

/// Text with styled byte ranges.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub spans: Vec<(Range<usize>, InlineStyle)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading { level: u8, text: Inline },
    Paragraph(Inline),
    ListItem { depth: u8, marker: String, text: Inline },
    Quote(Inline),
    Code { language: Option<&'static str>, lines: Vec<StyledLine> },
    Rule,
    TableRow { cells: Vec<Inline>, header: bool },
}

pub fn parse_markdown(text: &str) -> Vec<Block> {
    use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

    let mut blocks = Vec::new();
    let mut inline = Inline::default();
    let mut style = InlineStyle::default();
    // Ordered lists: the next number at each depth (`None` for bullets).
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut item_marker: Option<String> = None;
    let mut quote = 0usize;
    let mut code: Option<(Option<Language>, String)> = None;
    let mut cells: Vec<Inline> = Vec::new();
    let mut in_head = false;

    let push_text = |inline: &mut Inline, text: &str, style: InlineStyle| {
        let start = inline.text.len();
        inline.text.push_str(text);
        if style != InlineStyle::default() {
            inline.spans.push((start..inline.text.len(), style));
        }
    };
    let take = |inline: &mut Inline| std::mem::take(inline);

    let flush = |blocks: &mut Vec<Block>,
                 inline: &mut Inline,
                 item_marker: &mut Option<String>,
                 lists: &Vec<Option<u64>>,
                 quote: usize| {
        if inline.text.trim().is_empty() {
            *inline = Inline::default();
            return;
        }
        let text = take(inline);
        if let Some(marker) = item_marker.take() {
            blocks.push(Block::ListItem { depth: lists.len().saturating_sub(1) as u8, marker, text });
        } else if quote > 0 {
            blocks.push(Block::Quote(text));
        } else {
            blocks.push(Block::Paragraph(text));
        }
    };

    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for event in Parser::new_ext(text, options) {
        if let Some((_, buf)) = &mut code {
            match event {
                Event::Text(t) => buf.push_str(&t),
                Event::End(TagEnd::CodeBlock) => {
                    let (lang, buf) = code.take().expect("inside a code block");
                    blocks.push(Block::Code {
                        language: lang.map(Language::name),
                        lines: highlight::highlight(buf.trim_end_matches('\n'), lang, MAX_LINE),
                    });
                }
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(Tag::Heading { .. }) => flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote),
            Event::End(TagEnd::Heading(level)) => {
                let level = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                blocks.push(Block::Heading { level, text: take(&mut inline) });
            }
            Event::Start(Tag::Paragraph) if item_marker.is_none() => {
                flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote);
            }
            Event::End(TagEnd::Paragraph) => flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote),
            Event::Start(Tag::List(first)) => {
                flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote);
                lists.push(first);
            }
            Event::End(TagEnd::List(_)) => {
                flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote);
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote);
                let marker = match lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{n}.");
                        *n += 1;
                        m
                    }
                    _ => "•".to_string(),
                };
                item_marker = Some(marker);
            }
            Event::End(TagEnd::Item) => flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote),
            Event::TaskListMarker(done) => {
                item_marker = Some(if done { "☑".into() } else { "☐".into() });
            }
            Event::Start(Tag::BlockQuote(_)) => {
                flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote);
                quote += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote);
                quote = quote.saturating_sub(1);
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote);
                let lang = match kind {
                    CodeBlockKind::Fenced(tag) => Language::from_fence(&tag),
                    CodeBlockKind::Indented => None,
                };
                code = Some((lang, String::new()));
            }
            Event::Start(Tag::Emphasis) => style.italic = true,
            Event::End(TagEnd::Emphasis) => style.italic = false,
            Event::Start(Tag::Strong) => style.bold = true,
            Event::End(TagEnd::Strong) => style.bold = false,
            Event::Start(Tag::Strikethrough) => style.strike = true,
            Event::End(TagEnd::Strikethrough) => style.strike = false,
            Event::Start(Tag::Link { .. }) => style.link = true,
            Event::End(TagEnd::Link) => style.link = false,
            Event::Start(Tag::Image { .. }) => push_text(&mut inline, "🖼 ", style),
            Event::Start(Tag::TableHead) => in_head = true,
            Event::End(TagEnd::TableHead) => {
                blocks.push(Block::TableRow { cells: std::mem::take(&mut cells), header: true });
                in_head = false;
            }
            Event::End(TagEnd::TableCell) => cells.push(take(&mut inline)),
            Event::End(TagEnd::TableRow) if !in_head => {
                blocks.push(Block::TableRow { cells: std::mem::take(&mut cells), header: false });
            }
            Event::Text(t) => push_text(&mut inline, &t, style),
            Event::Code(t) => push_text(&mut inline, &t, InlineStyle { code: true, ..style }),
            Event::InlineHtml(t) | Event::Html(t) => push_text(&mut inline, &t, style),
            Event::SoftBreak => push_text(&mut inline, " ", style),
            Event::HardBreak => push_text(&mut inline, "\n", style),
            Event::Rule => {
                flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote);
                blocks.push(Block::Rule);
            }
            _ => {}
        }
    }
    flush(&mut blocks, &mut inline, &mut item_marker, &lists, quote);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_plists_show_as_xml() {
        let mut dict = plist::Dictionary::new();
        dict.insert("CFBundleIdentifier".into(), "dev.duskc".into());
        let mut buf = Vec::new();
        plist::Value::Dictionary(dict).to_writer_binary(&mut buf).unwrap();
        assert!(buf.starts_with(b"bplist00"));
        let Content::Text { lines, language, .. } = binary_plist(&buf) else { panic!("not text") };
        assert_eq!(language, Some(BINARY_PLIST));
        let text: String = lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("\n");
        assert!(text.contains("<string>dev.duskc</string>"), "{text}");
        assert!(matches!(binary_plist(b"bplist00junk"), Content::Binary));
    }

    #[test]
    fn markdown_blocks() {
        let md = "# Title\n\nSome **bold** and `code`.\n\n- one\n- two\n  1. nested\n\n> quoted\n\n```rust\nfn x() {}\n```\n\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let blocks = parse_markdown(md);
        assert!(matches!(&blocks[0], Block::Heading { level: 1, text } if text.text == "Title"));
        let Block::Paragraph(p) = &blocks[1] else { panic!("{:?}", blocks[1]) };
        assert_eq!(p.text, "Some bold and code.");
        assert_eq!(p.spans.len(), 2);
        assert!(
            matches!(&blocks[2], Block::ListItem { depth: 0, marker, text } if marker == "•" && text.text == "one")
        );
        assert!(matches!(&blocks[3], Block::ListItem { depth: 0, text, .. } if text.text == "two"));
        assert!(
            matches!(&blocks[4], Block::ListItem { depth: 1, marker, text } if marker == "1." && text.text == "nested")
        );
        assert!(matches!(&blocks[5], Block::Quote(q) if q.text == "quoted"));
        assert!(matches!(&blocks[6], Block::Code { language: Some("Rust"), lines } if lines.len() == 1));
        assert_eq!(blocks[7], Block::Rule);
        assert!(matches!(&blocks[8], Block::TableRow { header: true, cells } if cells.len() == 2));
        assert!(matches!(&blocks[9], Block::TableRow { header: false, cells } if cells[1].text == "2"));
    }

    #[test]
    fn binary_and_cut_utf8() {
        assert!(matches!(text_content(b"\x00\x01abc", "a.bin", false, false), Content::Binary));
        assert!(matches!(text_content(&[0xff, 0xfe, b'a'], "a.txt", false, false), Content::Binary));
        let cut = "aé".as_bytes()[..2].to_vec();
        assert!(matches!(text_content(&cut, "a.txt", false, true), Content::Text { .. }));
    }
}
