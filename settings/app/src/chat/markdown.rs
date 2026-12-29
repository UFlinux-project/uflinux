//! Translate Markdown events to native widgets. Only markup generated here
//! reaches GtkLabel. Model HTML, image URLs and code never reach a web view.
mod visual;
use crate::widgets::tr;
use adw::prelude::*;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use settings_core::ai::visual::Visual;
use sourceview5::{
    self as source,
    prelude::{BufferExt, ViewExt},
};

#[derive(Debug, PartialEq)]
enum Block {
    Text(String),
    Code(String, String),
    Table(Vec<Vec<String>>),
    Visual(Visual),
    Rule,
    Link(String),
}

fn safe_link(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() || c.is_whitespace())
        && glib::Uri::parse(s, glib::UriFlags::NONE).is_ok_and(|uri| {
            matches!(uri.scheme().as_str(), "http" | "https")
                && uri.host().is_some_and(|h| !h.is_empty())
                && uri.userinfo().is_none()
        })
}
fn escaped(s: &str) -> glib::GString {
    glib::markup_escape_text(s)
}
fn parse(input: &str) -> Vec<Block> {
    let mut visuals = 0;
    let mut closed = false;
    let mut blocks = Vec::new();
    let mut line = String::new();
    let mut lists: Vec<Option<u64>> = vec![];
    let mut quote = 0usize;
    let mut code = None;
    let mut table = vec![];
    let mut row = vec![];
    let mut links = Vec::<String>::new();
    let mut link = None;
    let flush = |blocks: &mut Vec<Block>, line: &mut String| {
        if !line.is_empty() {
            blocks.push(Block::Text(std::mem::take(line)))
        }
    };
    for (event, range) in Parser::new_ext(
        input,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS,
    )
    .into_offset_iter()
    {
        use Event::*;
        if blocks.len() > 256 || lists.len() + quote > 32 || table.len() > 128 || row.len() > 32 {
            return vec![Block::Text(escaped(input).to_string())];
        }
        match event {
            Start(Tag::CodeBlock(kind)) => {
                flush(&mut blocks, &mut line);
                // CommonMark accepts unterminated fences. A truncated chart
                // could misrepresent the data, so require a closing fence.
                let source = &input[range];
                closed = source.starts_with("```uf-")
                    && source.lines().last().is_some_and(|s| s.trim() == "```");
                code = Some(match kind {
                    CodeBlockKind::Fenced(s) => s
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(32)
                        .collect(),
                    _ => String::new(),
                });
            }
            End(TagEnd::CodeBlock) => {
                let lang: String = code.take().unwrap_or_default();
                let data = std::mem::take(&mut line);
                if closed
                    && visuals < 4
                    && let Some(view) = Visual::parse(&lang, &data)
                {
                    visuals += 1;
                    blocks.push(Block::Visual(view));
                } else {
                    blocks.push(Block::Code(lang, data));
                }
            }
            Text(t) if code.is_some() => line.push_str(&t),
            Text(t) | Html(t) | InlineHtml(t) => line.push_str(&escaped(&t)),
            Code(t) => line.push_str(&format!("<tt>{}</tt>", escaped(&t))),
            Start(Tag::Strong) => line.push_str("<b>"),
            End(TagEnd::Strong) => line.push_str("</b>"),
            Start(Tag::Emphasis) => line.push_str("<i>"),
            End(TagEnd::Emphasis) => line.push_str("</i>"),
            Start(Tag::Strikethrough) => line.push_str("<s>"),
            End(TagEnd::Strikethrough) => line.push_str("</s>"),
            Start(Tag::Heading { level, .. }) => {
                let size = match level as u8 {
                    1 => "x-large",
                    2 => "large",
                    _ => "medium",
                };
                line.push_str(&format!("<span size=\"{size}\" weight=\"bold\">"));
            }
            End(TagEnd::Heading(_)) => {
                line.push_str("</span>");
                flush(&mut blocks, &mut line);
            }
            Start(Tag::Link { dest_url, .. }) if safe_link(&dest_url) => {
                let uri = dest_url.to_string();
                if let Some(i) = links.iter().position(|u| *u == uri) {
                    link = Some(i + 1);
                } else if links.len() < 16 {
                    links.push(uri);
                    link = Some(links.len());
                }
            }
            End(TagEnd::Link) => {
                if let Some(i) = link.take() {
                    line.push_str(&format!(" <sup>[{i}]</sup>"));
                }
            }
            Start(Tag::BlockQuote(_)) => quote += 1,
            End(TagEnd::BlockQuote(_)) => quote = quote.saturating_sub(1),
            Start(Tag::Paragraph) => line.push_str(&"│  ".repeat(quote)),
            End(TagEnd::Paragraph | TagEnd::HtmlBlock | TagEnd::Item) => {
                flush(&mut blocks, &mut line)
            }
            Start(Tag::List(n)) => {
                flush(&mut blocks, &mut line);
                lists.push(n);
            }
            End(TagEnd::List(_)) => {
                lists.pop();
            }
            Start(Tag::Item) => {
                line.push_str(&"    ".repeat(lists.len().saturating_sub(1)));
                if let Some(Some(n)) = lists.last_mut() {
                    line.push_str(&format!("{n}.  "));
                    *n = n.saturating_add(1)
                } else {
                    line.push_str("•  ")
                }
            }
            TaskListMarker(done) => line.push_str(if done { "☑ " } else { "☐ " }),
            HardBreak => line.push('\n'),
            SoftBreak => line.push(' '),
            Rule => blocks.push(Block::Rule),
            End(TagEnd::TableCell) => row.push(std::mem::take(&mut line)),
            End(TagEnd::TableRow | TagEnd::TableHead) => table.push(std::mem::take(&mut row)),
            End(TagEnd::Table) => blocks.push(Block::Table(std::mem::take(&mut table))),
            _ => {}
        }
    }
    flush(&mut blocks, &mut line);
    // A streaming label can be replaced while AT-SPI is querying its links.
    // Keep destinations in separate controls, with their actual URL visible.
    blocks.extend(links.into_iter().map(Block::Link));
    blocks
}

fn label(markup: &str) -> gtk::Label {
    let l = gtk::Label::builder()
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.)
        .yalign(0.)
        .hexpand(true)
        .build();
    l.set_markup(markup);
    l
}
fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(child)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .hexpand(true)
        .build()
}
fn code_block(lang: &str, text: &str) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
    card.add_css_class("card");
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    header.set_margin_start(10);
    header.set_margin_end(4);
    header.set_margin_top(4);
    header.append(
        &gtk::Label::builder()
            .label(lang)
            .hexpand(true)
            .xalign(0.)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    let copy = gtk::Button::from_icon_name("edit-copy-symbolic");
    copy.add_css_class("flat");
    copy.set_tooltip_text(Some(&tr("Copy to clipboard")));
    let original = text.to_owned();
    copy.connect_clicked(move |b| b.clipboard().set_text(&original));
    header.append(&copy);
    card.append(&header);
    let buffer = source::Buffer::new(None);
    let id = lang.to_ascii_lowercase();
    let id = match id.as_str() {
        "py" | "python" => "python3",
        "js" => "js",
        "sh" | "shell" => "sh",
        "rs" => "rust",
        "c++" => "cpp",
        other => other,
    };
    buffer.set_language(source::LanguageManager::default().language(id).as_ref());
    buffer.set_text(text.strip_suffix('\n').unwrap_or(text));
    let styles = adw::StyleManager::default();
    let update = glib::clone!(
        #[weak]
        buffer,
        move |s: &adw::StyleManager| {
            let name = if s.is_dark() {
                "Adwaita-dark"
            } else {
                "Adwaita"
            };
            buffer.set_style_scheme(source::StyleSchemeManager::default().scheme(name).as_ref());
        }
    );
    update(&styles);
    let handler = styles.connect_dark_notify(update);
    let view = source::View::with_buffer(&buffer);
    view.add_weak_ref_notify_local(move || styles.disconnect(handler));
    view.set_show_line_numbers(false);
    view.set_monospace(true);
    view.set_editable(false);
    view.set_left_margin(10);
    view.set_right_margin(10);
    view.set_top_margin(8);
    view.set_bottom_margin(8);
    card.append(&scroll(&view));
    card
}
impl Block {
    fn widget(&self, reference: usize) -> gtk::Widget {
        match self {
            Self::Text(s) => label(s).upcast(),
            Self::Visual(v) => visual::widget(v),
            Self::Link(uri) => {
                let button = gtk::LinkButton::with_label(uri, &format!("[{reference}] {uri}"));
                button.set_tooltip_text(Some(uri));
                if let Some(text) = button.child().and_downcast::<gtk::Label>() {
                    text.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    text.set_xalign(0.);
                    text.set_max_width_chars(40);
                }
                button.upcast()
            }
            Self::Code(lang, s) => code_block(lang, s).upcast(),
            Self::Rule => gtk::Separator::new(gtk::Orientation::Horizontal).upcast(),
            Self::Table(rows) => {
                let grid = gtk::Grid::builder()
                    .column_spacing(16)
                    .row_spacing(8)
                    .margin_start(10)
                    .margin_end(10)
                    .margin_top(10)
                    .margin_bottom(10)
                    .build();
                let wide = rows.first().is_some_and(|row| row.len() > 3);
                for (i, row) in rows.iter().enumerate() {
                    for (j, text) in row.iter().enumerate() {
                        let cell = label(text);
                        let width = if j == 0 { 10 } else { 17 };
                        cell.set_width_chars(if wide { width } else { 4 });
                        cell.set_max_width_chars(width);
                        if i == 0 {
                            cell.add_css_class("heading")
                        }
                        grid.attach(&cell, j as i32, i as i32, 1, 1);
                    }
                }
                let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
                frame.add_css_class("card");
                if wide {
                    frame.append(&scroll(&grid))
                } else {
                    frame.append(&grid)
                }
                frame.upcast()
            }
        }
    }
}
pub(super) struct Reply {
    body: gtk::Box,
    blocks: Vec<Block>,
}
impl Reply {
    pub fn new(thread: &gtk::Box) -> Self {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 7);
        body.set_margin_bottom(12);
        thread.append(&body);
        Self {
            body,
            blocks: vec![],
        }
    }
    pub fn plain(&mut self, text: &str) {
        self.update(vec![Block::Text(escaped(text).to_string())]);
    }
    pub fn stream(&mut self, text: &str) {
        let mut blocks = parse(text);
        // Keep links inert and avoid creating source buffers for incomplete fences.
        blocks.retain(|b| !matches!(b, Block::Link(_)));
        if let Some(Block::Code(_, code)) = blocks.last() {
            let preview = format!("<tt>{}</tt>", escaped(code));
            blocks.pop();
            blocks.push(Block::Text(preview));
        }
        self.update(blocks);
    }
    pub fn render(&mut self, text: &str) {
        self.update(parse(text));
    }
    fn update(&mut self, next: Vec<Block>) {
        let mut keep = self
            .blocks
            .iter()
            .zip(&next)
            .take_while(|(a, b)| a == b)
            .count();
        if self.blocks.len() == keep + 1
            && matches!(self.blocks[keep], Block::Text(_))
            && let Some(Block::Text(markup)) = next.get(keep)
            && let Some(l) = self.body.last_child().and_downcast::<gtk::Label>()
        {
            l.set_markup(markup);
            keep += 1;
        }
        for _ in keep..self.blocks.len() {
            self.body.remove(&self.body.last_child().unwrap());
        }
        let mut reference = next[..keep]
            .iter()
            .filter(|b| matches!(b, Block::Link(_)))
            .count();
        for block in &next[keep..] {
            if matches!(block, Block::Link(_)) {
                reference += 1
            }
            self.body.append(&block.widget(reference));
        }
        self.blocks = next;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn untrusted() {
        assert!(!safe_link("file:///etc/passwd"));
        assert!(!safe_link("javascript:alert(1)"));
        assert!(safe_link("https://docs.uflinux.org/"));
        let link = parse("[docs](https://docs.uflinux.org/) [same](https://docs.uflinux.org/)");
        assert_eq!(link.len(), 2);
        assert!(matches!(&link[1],Block::Link(uri) if uri=="https://docs.uflinux.org/"));
        let blocks = parse("<b>test</b> [click](file:///oops) ![photo](http://invalid/pixel)");
        assert_eq!(
            blocks,
            vec![Block::Text("&lt;b&gt;test&lt;/b&gt; click photo".into())]
        );
    }
    #[test]
    fn visual_fences() {
        let snippet = "```uf-bars\nStorage (GB)\nPhotos | 12\nMusic | 5\n";
        assert!(matches!(&parse(snippet)[0], Block::Code(..)));
        let complete = format!("{snippet}```\n");
        assert!(matches!(&parse(&complete)[0], Block::Visual(_)));
        assert!(matches!(
            &parse(&format!("Before\n{complete}After"))[..],
            [Block::Text(_), Block::Visual(_), Block::Text(_)]
        ));
        assert!(matches!(&parse(&complete.repeat(5))[4], Block::Code(..)));
        assert!(matches!(
            &parse("```uf-bars\nSize\nA | NaN\n```")[0],
            Block::Code(..)
        ));
        assert!(matches!(
            &parse("```uf-facts\nProfile\nName | <b>literal</b>\n```")[0],
            Block::Visual(_)
        ));
    }

    #[test]
    fn rich() {
        let b = parse("# Title\n\n1. *one*\n2. **two**\n\n|a|b|\n|-|-|\n|1|2|\n\n```rust\na < b");
        assert!(matches!(&b[3],Block::Table(rows) if rows.len()==2 && rows[1][1]=="2"));
        assert!(matches!(&b[4],Block::Code(lang,s) if lang=="rust" && s=="a < b"));
        assert!(matches!(&b[1],Block::Text(s) if s=="1.  <i>one</i>"));
    }
}
