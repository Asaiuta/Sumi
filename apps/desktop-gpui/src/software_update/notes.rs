use crate::{controls::tint, modal::Presentation, typography};
use gpui_kit::{prelude::FluentBuilder, *};
use markdown::{ParseOptions, mdast::Node};
use std::ops::Range;

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Notes(Vec<Block>);

#[derive(Debug, PartialEq, Eq)]
enum Block {
    Paragraph(Prose),
    Heading {
        depth: u8,
        prose: Prose,
    },
    List {
        start: Option<u32>,
        items: Vec<Notes>,
    },
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Prose {
    text: String,
    emphasis: Vec<(Range<usize>, Emphasis)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Emphasis {
    bold: bool,
    italic: bool,
}

impl Notes {
    pub(crate) fn parse(source: &str) -> Self {
        match markdown::to_mdast(source, &ParseOptions::gfm()) {
            Ok(Node::Root(root)) => Self::from_nodes(&root.children, 0),
            _ => Self::from_text(source),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn from_text(source: &str) -> Self {
        Self(
            source
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| Block::Paragraph(Prose::plain(line.to_owned())))
                .collect(),
        )
    }

    fn from_nodes(nodes: &[Node], depth: usize) -> Self {
        let mut blocks = Vec::new();
        for node in nodes {
            match node {
                Node::Html(_) | Node::Definition(_) | Node::FootnoteDefinition(_) => {}
                Node::Paragraph(paragraph) => {
                    let prose = Prose::from_nodes(&paragraph.children);
                    if !prose.text.trim().is_empty() {
                        blocks.push(Block::Paragraph(prose));
                    }
                }
                Node::Heading(heading) => {
                    let prose = Prose::from_nodes(&heading.children);
                    if !prose.text.trim().is_empty() {
                        blocks.push(Block::Heading {
                            depth: heading.depth,
                            prose,
                        });
                    }
                }
                Node::List(list) if depth < 16 => {
                    let items: Vec<_> = list
                        .children
                        .iter()
                        .filter_map(|node| match node {
                            Node::ListItem(item) => {
                                Some(Self::from_nodes(&item.children, depth + 1))
                            }
                            _ => None,
                        })
                        .collect();
                    if items.iter().any(|item| !item.is_empty()) {
                        blocks.push(Block::List {
                            start: list.start,
                            items,
                        });
                    }
                }
                Node::Blockquote(quote) if depth < 16 => {
                    blocks.extend(Self::from_nodes(&quote.children, depth + 1).0);
                }
                Node::Code(code) => blocks.extend(Self::from_text(&code.value).0),
                _ => {
                    let prose = Prose::from_nodes(std::slice::from_ref(node));
                    if !prose.text.trim().is_empty() {
                        blocks.push(Block::Paragraph(prose));
                    }
                }
            }
        }
        Self(blocks)
    }

    pub(crate) fn document(&self) -> Div {
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(10.))
            .text_size(px(14.))
            .line_height(px(21.))
            .whitespace_normal()
            .child(self.render_blocks(1., 0))
    }

    pub(super) fn panel(&self, presentation: &Presentation, muted: u32) -> Stateful<Div> {
        let unit = |value| presentation.unit(value);
        div()
            .id("software-update-notes")
            .min_h_0()
            .min_w_0()
            .w_full()
            .max_h(unit(240.))
            .overflow_y_scroll()
            .rounded(unit(8.))
            .bg(tint(muted, 0.08))
            .px(unit(12.))
            .py(unit(10.))
            .text_size(unit(13.))
            .line_height(unit(20.))
            .whitespace_normal()
            .child(self.render_blocks(presentation.scale, 0))
    }

    fn render_blocks(&self, scale: f32, depth: usize) -> Div {
        let unit = |value| px(value * scale);
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(unit(7.))
            .children(self.0.iter().map(|block| {
                match block {
                    Block::Paragraph(prose) => div().min_w_0().child(prose.label()),
                    Block::Heading {
                        depth: heading_depth,
                        prose,
                    } => div()
                        .min_w_0()
                        .mt(unit(if *heading_depth == 1 { 0. } else { 3. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(unit(match heading_depth {
                            1 => 18.,
                            2 => 16.,
                            _ => 14.,
                        }))
                        .child(prose.label()),
                    Block::List { start, items } => div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(unit(5.))
                        .children(items.iter().enumerate().filter_map(|(index, item)| {
                            if item.is_empty() {
                                return None;
                            }
                            let marker = start.map_or_else(
                                || "•".to_owned(),
                                |first| format!("{}.", first.saturating_add(index as u32)),
                            );
                            let content = item.render_blocks(scale, depth + 1);
                            Some(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .gap(unit(6.))
                                    .when(depth < 4, |row| {
                                        row.child(
                                            div().min_w(unit(12.)).flex_shrink_0().child(marker),
                                        )
                                    })
                                    .child(content.flex_1()),
                            )
                        })),
                }
            }))
    }
}

impl Prose {
    fn plain(text: String) -> Self {
        Self {
            text,
            emphasis: Vec::new(),
        }
    }

    fn from_nodes(nodes: &[Node]) -> Self {
        let mut prose = Self::default();
        let mut pending: Vec<_> = nodes
            .iter()
            .rev()
            .map(|node| (node, Emphasis::default()))
            .collect();
        while let Some((node, mut emphasis)) = pending.pop() {
            match node {
                Node::Text(text) => prose.push(&text.value, emphasis),
                Node::InlineCode(code) => prose.push(&code.value, emphasis),
                Node::Image(image) => prose.push(&image.alt, emphasis),
                Node::ImageReference(image) => prose.push(&image.alt, emphasis),
                Node::Break(_) => prose.push(" ", emphasis),
                _ => {
                    emphasis.bold |= matches!(node, Node::Strong(_));
                    emphasis.italic |= matches!(node, Node::Emphasis(_));
                    if let Some(children) = node.children() {
                        pending.extend(children.iter().rev().map(|child| (child, emphasis)));
                    }
                }
            }
        }
        prose
    }

    fn push(&mut self, content: &str, emphasis: Emphasis) {
        let start = self.text.len();
        self.text
            .push_str(&content.replace("\r\n", " ").replace(['\n', '\r'], " "));
        if emphasis != Emphasis::default() && self.text.len() > start {
            self.emphasis.push((start..self.text.len(), emphasis));
        }
    }

    fn label(&self) -> ProseLabel {
        ProseLabel {
            text: self.text.clone().into(),
            emphasis: self.emphasis.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Block, Emphasis, Notes};

    #[test]
    fn release_markdown_keeps_headings_list_structure_and_link_text() {
        let notes = Notes::parse(concat!(
            "### 播放\r\n\r\n",
            "3. **新增** _淡入淡出_，详见 [发布说明](https://example.com/release)。\r\n",
            "   - 支持 `FLAC`\r\n\r\n",
            "**Full Changelog**: https://example.com/compare/preview.1...preview.2",
        ));
        let [
            Block::Heading {
                depth: 3,
                prose: heading,
            },
            Block::List { start, items },
            Block::Paragraph(changelog),
        ] = notes.0.as_slice()
        else {
            panic!("unexpected release note layout: {notes:?}");
        };
        assert_eq!(heading.text, "播放");
        assert_eq!(*start, Some(3));
        let [
            Block::Paragraph(first),
            Block::List {
                start: None,
                items: nested,
            },
        ] = items[0].0.as_slice()
        else {
            panic!("unexpected release note list: {items:?}");
        };
        assert_eq!(first.text, "新增 淡入淡出，详见 发布说明。");
        let [
            (
                strong,
                Emphasis {
                    bold: true,
                    italic: false,
                },
            ),
            (
                italic,
                Emphasis {
                    bold: false,
                    italic: true,
                },
            ),
        ] = first.emphasis.as_slice()
        else {
            panic!("unexpected inline emphasis: {:?}", first.emphasis);
        };
        assert_eq!(&first.text[strong.clone()], "新增");
        assert_eq!(&first.text[italic.clone()], "淡入淡出");
        assert!(matches!(&nested[0].0[..], [Block::Paragraph(text)] if text.text == "支持 FLAC"));
        assert_eq!(
            changelog.text,
            "Full Changelog: https://example.com/compare/preview.1...preview.2"
        );
    }

    #[test]
    fn html_and_images_cannot_create_rendered_resources() {
        let notes = Notes::parse(concat!(
            "<div><img src=\"https://example.com/remote.png\"></div>\n\n",
            "- ![截图](https://example.com/image.png) [说明](https://example.com/notes)",
        ));
        let [Block::List { items, .. }] = notes.0.as_slice() else {
            panic!("unexpected external content layout: {notes:?}");
        };
        assert!(matches!(&items[0].0[..], [Block::Paragraph(text)] if text.text == "截图 说明"));
        assert!(Notes::parse("<!-- draft notes -->").is_empty());
    }
}

#[derive(IntoElement)]
struct ProseLabel {
    text: SharedString,
    emphasis: Vec<(Range<usize>, Emphasis)>,
}

impl RenderOnce for ProseLabel {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let text_style = window.text_style();
        let font = text_style.font();
        let mut runs = Vec::new();
        let mut offset = 0;
        for (span, emphasis) in self.emphasis {
            runs.extend(typography::runs(
                &self.text[offset..span.start],
                font.clone(),
                text_style.color,
            ));
            let mut styled_font = font.clone();
            if emphasis.bold {
                styled_font.weight = FontWeight::BOLD;
            }
            if emphasis.italic {
                styled_font.style = FontStyle::Italic;
            }
            offset = span.end;
            runs.extend(typography::runs(
                &self.text[span],
                styled_font,
                text_style.color,
            ));
        }
        runs.extend(typography::runs(
            &self.text[offset..],
            font,
            text_style.color,
        ));
        StyledText::new(self.text).with_runs(runs)
    }
}
