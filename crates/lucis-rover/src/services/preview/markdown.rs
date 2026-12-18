//! Project Markdown and approved HTML onto a bounded, inert document. Nothing here opens links
//! or resolves image addresses while parsing.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use pulldown_cmark::{Event, Options, Parser, html};
use scraper::{ElementRef, Html};

pub(crate) mod images;

const MAX_SOURCE: usize = 256 * 1024;
const MAX_NODES: usize = 8_192;
const MAX_DEPTH: usize = 48;
const MAX_IMAGES: usize = 32;

pub(crate) struct Markdown {
    pub(crate) initial: Document,
    pub(crate) approved: Option<Result<Document, String>>,
}

pub(crate) struct Document {
    pub(crate) nodes: Vec<Node>,
    pub(crate) images: Vec<String>,
}

pub(crate) enum Node {
    Text(String),
    Image { src: String, alt: String },
    Element { kind: Kind, children: Vec<Node> },
}

pub(crate) enum Kind {
    Paragraph,
    Heading { level: u8, anchor: String },
    Strong,
    Emphasis,
    Strike,
    Code,
    Pre,
    Quote,
    List(Option<i64>),
    Item,
    Rule,
    Break,
    Link(String),
    Checkbox(bool),
    Table,
    Row,
    Cell(bool),
    Details,
    Summary,
    Group,
}

pub(crate) fn supports(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

impl Markdown {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        if text.len() > MAX_SOURCE {
            return Err(
                "Rendered Markdown is limited to 256 KiB. Source is still available.".into(),
            );
        }
        let mut has_html = false;
        let initial = parse(text, false, &mut has_html)?;
        let approved = has_html.then(|| parse(text, true, &mut has_html));
        Ok(Self { initial, approved })
    }
}

fn parse(text: &str, approve_html: bool, has_html: &mut bool) -> Result<Document, String> {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    let mut intermediate = String::new();
    html::push_html(
        &mut intermediate,
        Parser::new_ext(text, options).map(|event| match event {
            Event::Html(raw) | Event::InlineHtml(raw) => {
                *has_html = true;
                if approve_html {
                    Event::Html(raw)
                } else {
                    Event::Text(raw)
                }
            }
            event => event,
        }),
    );
    let tree = Html::parse_fragment(&intermediate);
    let mut projection = Projection {
        remaining: MAX_NODES,
        images: Vec::new(),
        anchors: HashSet::new(),
        suffixes: HashMap::new(),
    };
    let nodes = projection.children(tree.root_element(), 0)?;
    Ok(Document {
        nodes,
        images: projection.images,
    })
}

struct Projection {
    remaining: usize,
    images: Vec<String>,
    anchors: HashSet<String>,
    suffixes: HashMap<String, usize>,
}

impl Projection {
    fn children(&mut self, parent: ElementRef<'_>, depth: usize) -> Result<Vec<Node>, String> {
        if depth > MAX_DEPTH {
            return Err("Markdown nesting is too deep to render.".into());
        }
        let mut children = Vec::new();
        for node in parent.children() {
            self.remaining = self
                .remaining
                .checked_sub(1)
                .ok_or("Markdown has too many elements to render.")?;
            if let Some(text) = node.value().as_text() {
                children.push(Node::Text(text.to_string()));
            } else if let Some(element) = ElementRef::wrap(node)
                && let Some(node) = self.element(element, depth + 1)?
            {
                children.push(node);
            }
        }
        Ok(children)
    }

    fn element(&mut self, element: ElementRef<'_>, depth: usize) -> Result<Option<Node>, String> {
        let tag = element.value().name();
        let attr = |name| element.value().attr(name);
        let kind = match tag {
            "p" => Kind::Paragraph,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let base = slug(&element.text().collect::<String>());
                let mut anchor = base.clone();
                if !self.anchors.insert(anchor.clone()) {
                    let suffix = self.suffixes.entry(base.clone()).or_insert(1);
                    loop {
                        anchor = format!("{base}-{suffix}");
                        *suffix += 1;
                        if self.anchors.insert(anchor.clone()) {
                            break;
                        }
                    }
                }
                Kind::Heading {
                    level: tag.as_bytes()[1] - b'0',
                    anchor,
                }
            }
            "strong" | "b" => Kind::Strong,
            "em" | "i" => Kind::Emphasis,
            "s" | "del" | "strike" => Kind::Strike,
            "code" => Kind::Code,
            "pre" => Kind::Pre,
            "blockquote" => Kind::Quote,
            "ul" => Kind::List(None),
            "ol" => Kind::List(Some(
                attr("start").and_then(|n| n.parse().ok()).unwrap_or(1),
            )),
            "li" => Kind::Item,
            "hr" => Kind::Rule,
            "br" => Kind::Break,
            "a" => attr("href").map_or(Kind::Group, |href| Kind::Link(href.into())),
            "input" if attr("type") == Some("checkbox") => {
                Kind::Checkbox(attr("checked").is_some())
            }
            "table" => Kind::Table,
            "tr" => Kind::Row,
            "td" | "th" => Kind::Cell(tag == "th"),
            "details" => Kind::Details,
            "summary" => Kind::Summary,
            "thead" | "tbody" | "tfoot" | "div" | "span" => Kind::Group,
            "img" => {
                let alt = attr("alt").unwrap_or("Image").to_owned();
                let Some(src) = attr("src").filter(|src| !src.is_empty()) else {
                    return Ok(Some(Node::Text(format!("[{alt}: no image address]"))));
                };
                if !self.images.iter().any(|known| known == src) {
                    if self.images.len() == MAX_IMAGES {
                        return Ok(Some(Node::Text(format!("[{alt}: image limit reached]"))));
                    }
                    self.images.push(src.to_owned());
                }
                return Ok(Some(Node::Image {
                    src: src.to_owned(),
                    alt,
                }));
            }
            // Drop entire unsupported subtrees, including scripts, embeds and foreign markup.
            _ => return Ok(None),
        };
        Ok(Some(Node::Element {
            kind,
            children: self.children(element, depth)?,
        }))
    }
}

fn slug(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter_map(|c| match c {
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            c if c.is_whitespace() => Some('-'),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headings(nodes: &[Node]) -> Vec<&str> {
        nodes
            .iter()
            .filter_map(|node| match node {
                Node::Element {
                    kind: Kind::Heading { anchor, .. },
                    ..
                } => Some(anchor.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn projects_gfm_and_assigns_unique_heading_targets() {
        let parsed = Markdown::parse(
            "# Read **this**\n\n## Read this\n\n- [x] ~~Checked~~\n\n| A | B |\n|---|---|\n| 1 | 2 |",
        )
        .unwrap();
        let nodes = &parsed.initial.nodes;
        assert_eq!(headings(nodes), ["read-this", "read-this-1"]);
        assert!(nodes.iter().any(|n| matches!(
            n,
            Node::Element {
                kind: Kind::Table,
                ..
            }
        )));
        fn contains(nodes: &[Node], check: fn(&Kind) -> bool) -> bool {
            nodes.iter().any(|n| match n {
                Node::Element { kind, children } => check(kind) || contains(children, check),
                _ => false,
            })
        }
        assert!(contains(nodes, |k| matches!(k, Kind::Checkbox(true))));
        assert!(contains(nodes, |k| matches!(k, Kind::Strike)));
    }

    #[test]
    fn html_images_only_exist_in_the_approved_view_and_active_markup_is_dropped() {
        let parsed = Markdown::parse(
            "<details><summary>More</summary><img src=\"https://example.test/a.png\" \
             onerror=\"never\"><iframe src=\"https://example.test/frame\"></iframe>\
             <script>never</script></details>\n\n![Local](pic.png)",
        )
        .unwrap();
        assert_eq!(parsed.initial.images, ["pic.png"]);
        let approved = parsed.approved.unwrap().unwrap();
        assert_eq!(approved.images, ["https://example.test/a.png", "pic.png"]);
        let Node::Element { children, .. } = &approved.nodes[0] else {
            panic!("expected the approved disclosure");
        };
        assert_eq!(children.len(), 2);
    }

    #[test]
    fn source_that_exceeds_the_render_limit_is_rejected() {
        assert!(Markdown::parse(&"a".repeat(MAX_SOURCE + 1)).is_err());
    }
}
