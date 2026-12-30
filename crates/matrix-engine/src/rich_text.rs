//! Formatted message bodies (`org.matrix.custom.html`) flattened to display text plus style spans,
//! so the timeline draws them with its plain styled text. The HTML is sanitized first (SDK/ruma
//! compat rules, reply fallback removed, nesting capped).
// shortcut: no inline images, tables are flattened to lines, a labelled link shows its address in
// brackets after the label; upgrade when the timeline draws blocks instead of one styled text.
use crate::history::HistorySender;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Bold,
    Italic,
    Strike,
    Code,
    Quote,
}

/// A styled byte range of the display text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleSpan {
    pub range: Range<usize>,
    pub style: Style,
}

/// A link in the display text: `range` is the visible label, `href` the real destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkSpan {
    pub range: Range<usize>,
    pub href: String,
}

/// A room topic as shown: display text, styles and links (no SDK types, so it travels in `RoomInfo`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Topic {
    pub text: String,
    pub styles: Vec<StyleSpan>,
    pub links: Vec<LinkSpan>,
}

/// What a mention pill stands for (the MATRIX_MENZIONI_UI notes D3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionKind {
    /// A room member, named as on their own bubbles; `me` is the active user.
    User { sender: HistorySender, me: bool },
    /// The literal «@room», only when the event's `m.mentions.room` is set.
    AtRoom,
    /// A link to a room (or an event in it) or to a user who is not a member here: tapping it follows `url`
    /// (always a matrix.to one); `sender` names and pictures the target.
    Link { url: String, sender: HistorySender },
}

/// A mention in the display text, as a byte range of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionSpan {
    pub range: Range<usize>,
    pub kind: MentionKind,
}

/// What the engine knows about the room while flattening a body.
pub struct MentionCtx<'a> {
    /// Members (joined or invited) the body's links point at, by user id.
    pub users: &'a std::collections::HashMap<String, HistorySender>,
    /// Rooms and non-members the client already knows, by id or alias. None: no link pills (plain text keeps the label).
    pub linked: Option<&'a std::collections::HashMap<String, HistorySender>>,
    pub me: &'a str,
    pub at_room: bool,
}

/// «@room» as a whole word outside code and outside the spans already taken.
pub fn at_room_spans(text: &str, styles: &[StyleSpan], taken: &[MentionSpan]) -> Vec<MentionSpan> {
    text.match_indices("@room")
        .filter(|(i, w)| {
            let end = i + w.len();
            text[..*i].chars().next_back().is_none_or(|c| !c.is_alphanumeric() && c != '@')
                && text[end..].chars().next().is_none_or(|c| !c.is_alphanumeric() && !"_:-".contains(c))
                && !styles.iter().any(|s| s.style == Style::Code && s.range.start < end && *i < s.range.end)
                && !taken.iter().any(|m| m.range.start < end && *i < m.range.end)
        })
        .map(|(i, w)| MentionSpan { range: i..i + w.len(), kind: MentionKind::AtRoom })
        .collect()
}

#[cfg(feature = "sdk")]
#[derive(Default)]
struct Rich {
    text: String,
    spans: Vec<StyleSpan>,
    mentions: Vec<MentionSpan>,
    links: Vec<LinkSpan>,
}

#[cfg(feature = "sdk")]
impl Rich {
    fn newline(&mut self) {
        self.text.truncate(self.text.trim_end_matches(' ').len());
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
    }

    fn push_text(&mut self, s: &str, verbatim: bool) {
        if verbatim {
            self.text.push_str(s);
            return;
        }
        let mut space = self.text.is_empty() || self.text.ends_with(['\n', ' ']);
        for c in s.chars() {
            if c.is_whitespace() {
                if !space {
                    self.text.push(' ');
                    space = true;
                }
            } else {
                self.text.push(c);
                space = false;
            }
        }
    }

    fn append(&mut self, other: Rich) {
        let base = self.text.len();
        self.text.push_str(&other.text);
        self.spans
            .extend(other.spans.into_iter().map(|s| StyleSpan {
                range: s.range.start + base..s.range.end + base,
                style: s.style,
            }));
        self.mentions
            .extend(other.mentions.into_iter().map(|m| MentionSpan {
                range: m.range.start + base..m.range.end + base,
                kind: m.kind,
            }));
        self.links
            .extend(other.links.into_iter().map(|l| LinkSpan {
                range: l.range.start + base..l.range.end + base,
                href: l.href,
            }));
    }

    fn styled(&mut self, inner: Rich, style: Style) {
        let start = self.text.len();
        self.append(inner);
        if self.text.len() > start {
            self.spans.push(StyleSpan {
                range: start..self.text.len(),
                style,
            });
        }
    }

    /// Drop trailing blanks and newlines, clamping the spans.
    fn trimmed(mut self) -> Rich {
        self.text.truncate(self.text.trim_end().len());
        let end = self.text.len();
        self.spans.retain_mut(|s| {
            s.range.end = s.range.end.min(end);
            s.range.start < s.range.end
        });
        self.mentions.retain_mut(|m| {
            m.range.end = m.range.end.min(end);
            m.range.start < m.range.end
        });
        self.links.retain_mut(|l| {
            l.range.end = l.range.end.min(end);
            l.range.start < l.range.end
        });
        self
    }

    /// `first` before the first line and `rest` before every other one.
    fn prefixed(self, first: &str, rest: &str) -> Rich {
        let mut out = Rich::default();
        // (old line start, new line start)
        let mut starts = Vec::new();
        let mut old = 0;
        for (i, line) in self.text.split_inclusive('\n').enumerate() {
            out.text.push_str(if i == 0 { first } else { rest });
            starts.push((old, out.text.len()));
            out.text.push_str(line);
            old += line.len();
        }
        let shift = |at: usize| {
            let (o, n) = starts
                .iter()
                .rev()
                .find(|(o, _)| *o <= at)
                .copied()
                .unwrap_or((0, 0));
            at - o + n
        };
        out.spans = self
            .spans
            .into_iter()
            .map(|s| StyleSpan {
                range: shift(s.range.start)..shift(s.range.end.saturating_sub(1)) + 1,
                style: s.style,
            })
            .collect();
        out.mentions = self
            .mentions
            .into_iter()
            .map(|m| MentionSpan {
                range: shift(m.range.start)..shift(m.range.end.saturating_sub(1)) + 1,
                kind: m.kind,
            })
            .collect();
        out.links = self
            .links
            .into_iter()
            .map(|l| LinkSpan {
                range: shift(l.range.start)..shift(l.range.end.saturating_sub(1)) + 1,
                href: l.href,
            })
            .collect();
        out
    }
}

#[cfg(feature = "sdk")]
/// `topic`: the room topic subset: headings and code blocks are plain text, no pills.
fn render(nodes: matrix_sdk::ruma::html::Children, verbatim: bool, ctx: &MentionCtx, topic: bool) -> Rich {
    let mut out = Rich::default();
    for node in nodes {
        if let Some(text) = node.as_text() {
            out.push_text(&text.borrow(), verbatim);
            continue;
        }
        let Some(element) = node.as_element() else {
            continue;
        };
        let name: &str = &element.name.local;
        let attr = |wanted: &str| {
            element
                .attrs
                .borrow()
                .iter()
                .find(|a| &*a.name.local == wanted)
                .map(|a| a.value.to_string())
        };
        let inner = |verbatim| render(node.children(), verbatim, ctx, topic);
        match name {
            "strong" | "b" => out.styled(inner(verbatim), Style::Bold),
            "em" | "i" => out.styled(inner(verbatim), Style::Italic),
            "del" | "s" | "strike" => out.styled(inner(verbatim), Style::Strike),
            "code" => out.styled(inner(verbatim), Style::Code),
            "br" => out.text.push('\n'),
            "hr" => {
                out.newline();
                out.text.push_str("───\n");
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                out.newline();
                if topic {
                    out.append(inner(false).trimmed());
                } else {
                    out.styled(inner(false).trimmed(), Style::Bold);
                }
                out.text.push('\n');
            }
            "p" => {
                out.newline();
                out.append(inner(false).trimmed());
                out.text.push_str("\n\n");
            }
            "pre" => {
                out.newline();
                if topic {
                    let mut block = inner(true).trimmed();
                    block.spans.retain(|s| s.style != Style::Code);
                    out.append(block);
                } else {
                    out.styled(inner(true).trimmed(), Style::Code);
                }
                out.text.push('\n');
            }
            "blockquote" => {
                out.newline();
                let mut quote = inner(false).trimmed().prefixed("▎ ", "▎ ");
                if !quote.text.is_empty() {
                    quote.spans.push(StyleSpan {
                        range: 0..quote.text.len(),
                        style: Style::Quote,
                    });
                }
                out.append(quote);
                out.text.push('\n');
            }
            "ul" | "ol" => {
                out.newline();
                let first = attr("start")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(1);
                for (number, item) in (first..).zip(
                    node.children()
                        .filter(|n| n.as_element().is_some_and(|e| &*e.name.local == "li")),
                ) {
                    let marker = if name == "ol" {
                        format!("{number}. ")
                    } else {
                        "• ".to_owned()
                    };
                    let rest = " ".repeat(marker.chars().count());
                    out.append(
                        render(item.children(), false, ctx, topic)
                            .trimmed()
                            .prefixed(&marker, &rest),
                    );
                    out.text.push('\n');
                }
            }
            "tr" => {
                out.newline();
                out.append(inner(false).trimmed());
                out.text.push('\n');
            }
            "td" | "th" => {
                out.append(inner(false));
                out.text.push(' ');
            }
            "a" => {
                if let Some((kind, name)) = attr("href").filter(|_| !topic).and_then(|h| mention_of(&h, ctx)) {
                    let start = out.text.len();
                    out.text.push_str(&name);
                    if out.text.len() > start {
                        out.mentions.push(MentionSpan { range: start..out.text.len(), kind });
                    }
                    continue;
                }
                // No pills in a topic, but a Matrix link still shows where it goes, not what its author wrote.
                if topic && let Some((url, target)) = attr("href").and_then(|h| topic_target(&h)) {
                    let start = out.text.len();
                    out.text.push_str(&target);
                    out.links.push(LinkSpan { range: start..out.text.len(), href: url });
                    continue;
                }
                let label = inner(verbatim);
                let shown = label.text.clone();
                let start = out.text.len();
                out.append(label);
                if let Some(href) = attr("href")
                    && out.text.len() > start
                {
                    out.links.push(LinkSpan { range: start..out.text.len(), href });
                }
                // The target stays visible: a label must not hide where the link goes.
                if let Some(href) = attr("href").filter(|h| {
                    (h.starts_with("http://") || h.starts_with("https://"))
                        && !h.starts_with("https://matrix.to/")
                        && !shown.contains(h.as_str())
                        // An autolink's href is percent-encoded: the same address written bare is not a hidden target.
                        && !url::Url::parse(h).ok().is_some_and(|u| Some(u) == url::Url::parse(shown.trim()).ok())
                }) {
                    out.text.push_str(&format!(" ({href})"));
                }
            }
            "img" => {
                if let Some(alt) = attr("alt") {
                    out.push_text(&alt, false);
                }
            }
            "div" | "details" | "summary" | "table" | "thead" | "tbody" => {
                out.newline();
                out.append(inner(false).trimmed());
                out.text.push('\n');
            }
            _ => out.append(inner(verbatim)),
        }
    }
    out
}

/// Matrix.to URL and target (id or alias) of a topic link, read as the app reads it on tap (address normalised).
#[cfg(feature = "sdk")]
fn topic_target(href: &str) -> Option<(String, String)> {
    use crate::matrix_link::{MatrixLink, matrix_to_url, parse_matrix_link};
    let href = url::Url::parse(href).map_or_else(|_| href.to_owned(), String::from);
    let target = match parse_matrix_link(&href).ok()? {
        MatrixLink::User { user_id } => user_id,
        MatrixLink::Room { target, .. } => target,
    };
    Some((matrix_to_url(&href)?, target))
}

/// A pill repeats its name once per link and the other side picks that name: cut it here.
#[cfg(feature = "sdk")]
fn capped(sender: &HistorySender) -> HistorySender {
    const MAX_CHARS: usize = 100;
    let mut sender = sender.clone();
    // Real media URIs are tens of bytes; this one is copied into every pill too.
    sender.avatar = sender.avatar.filter(|a| a.len() <= 512);
    if let Some(name) = &sender.name {
        // «Name (@id)» tells two members apart: the id stays whole.
        let twin = format!(" ({})", sender.id);
        let (name, twin) = name.strip_suffix(&twin).map_or((name.as_str(), ""), |n| (n, twin.as_str()));
        if let Some((cut, _)) = name.char_indices().nth(MAX_CHARS) {
            sender.name = Some(format!("{}…{twin}", &name[..cut]));
        }
    }
    sender
}

/// A matrix.to or `matrix:` link as a mention, with the text the pill shows instead of the sender's label:
/// it names the target (bubble name, known name, else the id itself). None = no pill: not parsable.
#[cfg(feature = "sdk")]
fn mention_of(href: &str, ctx: &MentionCtx) -> Option<(MentionKind, String)> {
    use crate::matrix_link::{MatrixLink, matrix_to_url, parse_matrix_link};
    let shown = |s: &HistorySender| s.name.clone().unwrap_or_else(|| s.id.clone());
    let target = match parse_matrix_link(href).ok()? {
        MatrixLink::User { user_id } => {
            if let Some(sender) = ctx.users.get(&user_id) {
                let sender = capped(sender);
                let name = shown(&sender);
                return Some((MentionKind::User { sender, me: user_id == ctx.me }, name));
            }
            user_id
        }
        MatrixLink::Room { target, .. } => target,
    };
    let sender = ctx.linked?.get(&target).map_or_else(|| HistorySender::new(&target, None), capped);
    let name = shown(&sender);
    Some((MentionKind::Link { url: matrix_to_url(href)?, sender }, name))
}

/// Display text and styles of an `org.matrix.custom.html` body.
#[cfg(feature = "sdk")]
pub fn from_html(html: &str) -> (String, Vec<StyleSpan>) {
    let users = Default::default();
    let (text, styles, _) = from_html_mentions(html, &MentionCtx { users: &users, linked: None, me: "", at_room: false });
    (text, styles)
}

/// Like `from_html`, plus the mention pills (user links resolved through `ctx`, «@room» if allowed).
#[cfg(feature = "sdk")]
pub fn from_html_mentions(html: &str, ctx: &MentionCtx) -> (String, Vec<StyleSpan>, Vec<MentionSpan>) {
    let mut rich = flatten(html, ctx, false);
    if ctx.at_room {
        let found = at_room_spans(&rich.text, &rich.spans, &rich.mentions);
        rich.mentions.extend(found);
        rich.mentions.sort_by_key(|m| m.range.start);
    }
    (rich.text, rich.spans, rich.mentions)
}

/// Limits of the single decision «draw this HTML or show the plain body»: past any of them `flatten` refuses the HTML.
#[cfg(feature = "sdk")]
const MAX_CONTAINER_NESTING: usize = 4; // `<table>`/`<details>` inside each other
#[cfg(feature = "sdk")]
const MAX_CELLS: usize = 200; // `<td>`/`<th>`
#[cfg(feature = "sdk")]
const MAX_OUTPUT_LINES: usize = 200;

/// `None` when the parsed tree is past the nesting or cell limits; else `Some(has_container)`, whether it holds a
/// `<table>`/`<details>` (the line limit applies only then). Iterative, and it stops at the first excess,
/// so a hostile tree is never walked deeper than the limit says.
#[cfg(feature = "sdk")]
fn within_limits(html: &matrix_sdk::ruma::html::Html) -> Option<bool> {
    let (mut stack, mut cells, mut container) = (vec![(html.children(), 0usize)], 0usize, false);
    while let Some((children, level)) = stack.last_mut() {
        let level = *level;
        let Some(node) = children.next() else {
            stack.pop();
            continue;
        };
        let Some(element) = node.as_element() else { continue };
        let name: &str = &element.name.local;
        let is_container = matches!(name, "table" | "details");
        container |= is_container;
        let level = level + usize::from(is_container);
        cells += usize::from(matches!(name, "td" | "th"));
        if level > MAX_CONTAINER_NESTING || cells > MAX_CELLS {
            return None;
        }
        stack.push((node.children(), level));
    }
    Some(container)
}

#[cfg(feature = "sdk")]
fn flatten(html: &str, ctx: &MentionCtx, topic: bool) -> Rich {
    use matrix_sdk::ruma::html::{Html, SanitizerConfig};
    // html5ever builds the tree by its own rules (ignored self-closing, stray end tags, adoption agency), so no
    // textual guard can bound the depth, and ruma's parse/sanitize/Drop recurse per level. A Matrix event is <= 64 KiB
    // (<= ~21 800 nested `<i>`): 64 MiB of virtual stack (committed lazily) is ~3 KiB/level, enough even in debug.
    // The whole life of the `Html` (parse, sanitize, render, drop) stays on this thread.
    let work = || {
        let html = Html::parse(html);
        let Some(has_container) = within_limits(&html) else { return Rich::default() };
        html.sanitize_with(
            &SanitizerConfig::compat()
                .remove_reply_fallback()
                .remove_elements(["script", "style"])
                .max_depth(24),
        );
        let rich = render(html.children(), false, ctx, topic).trimmed();
        if has_container && rich.text.lines().count() > MAX_OUTPUT_LINES {
            return Rich::default();
        }
        rich
    };
    std::thread::scope(|s| {
        match std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, work).map(|h| h.join()) {
            Ok(Ok(rich)) => rich,
            Ok(Err(panic)) => std::panic::resume_unwind(panic),
            Err(e) => panic!("cannot spawn the HTML worker thread: {e}"),
        }
    })
}

/// Wrap bare `http(s)://` words in `<…>` so markdown keeps them whole (no emphasis inside).
#[cfg(feature = "sdk")]
fn wrap_bare_urls(src: &str) -> String {
    // shortcut: word-level heuristic, a URL inside a multi-word code span may stay wrapped; use pulldown offsets if it shows up.
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while !rest.is_empty() {
        let blank = rest.len() - rest.trim_start().len();
        out.push_str(&rest[..blank]);
        rest = &rest[blank..];
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let word = &rest[..end];
        rest = &rest[end..];
        let core = word.trim_start_matches(['(', '[', '"']);
        let lead = word.len() - core.len();
        let mut core = core.trim_end_matches(['.', ',', ';', ':', '!', '?', '"', '\'', ']']);
        while core.ends_with(')') && core.matches(')').count() > core.matches('(').count() {
            core = &core[..core.len() - 1];
        }
        let url = (core.starts_with("http://") || core.starts_with("https://"))
            && !core.contains(['<', '>', '`'])
            && !core.contains("](")
            && out.matches('`').count().is_multiple_of(2);
        if url {
            out.push_str(&word[..lead]);
            out.push('<');
            out.push_str(core);
            out.push('>');
            out.push_str(&word[lead + core.len()..]);
        } else {
            out.push_str(word);
        }
    }
    out
}

/// Markdown (CommonMark core, no extensions) to HTML; raw HTML in the source stays literal text.
#[cfg(feature = "sdk")]
fn markdown_html(src: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser, html::push_html};
    let src = wrap_bare_urls(src);
    let events = Parser::new_ext(&src, Options::empty()).map(|e| match e {
        Event::SoftBreak => Event::HardBreak,
        Event::Html(s) | Event::InlineHtml(s) => Event::Text(s),
        e => e,
    });
    let mut html = String::new();
    push_html(&mut html, events);
    html
}

/// The topic as shown: `m.topic` text/html if there is one, else the plain text read as markdown,
/// else the plain text as it is. Links keep their real href; images and raw HTML are never loaded.
#[cfg(feature = "sdk")]
pub fn topic(plain: &str, html: Option<&str>) -> Topic {
    let users = Default::default();
    let ctx = MentionCtx { users: &users, linked: None, me: "", at_room: false };
    let rich = html
        .filter(|h| !h.trim().is_empty())
        .map(|h| flatten(h, &ctx, true))
        .filter(|r| !r.text.is_empty())
        .or_else(|| Some(flatten(&markdown_html(plain), &ctx, true)).filter(|r| !r.text.is_empty()));
    match rich {
        Some(r) => Topic { text: r.text, styles: r.spans, links: r.links },
        None => Topic { text: plain.trim().to_owned(), ..Default::default() },
    }
}

#[cfg(all(test, feature = "sdk"))]
mod tests {
    use super::{MentionCtx, MentionKind, Style, from_html, from_html_mentions};
    use crate::history::HistorySender;
    use std::collections::HashMap;

    fn styled<'a>(text: &'a str, spans: &[super::StyleSpan], style: Style) -> Vec<&'a str> {
        spans
            .iter()
            .filter(|s| s.style == style)
            .map(|s| &text[s.range.clone()])
            .collect()
    }

    #[test]
    fn inline_styles_become_spans() {
        let (text, spans) =
            from_html("a <strong>b</strong> <em>c</em> <del>d</del> <code>e</code>");
        assert_eq!(text, "a b c d e");
        assert_eq!(styled(&text, &spans, Style::Bold), ["b"]);
        assert_eq!(styled(&text, &spans, Style::Italic), ["c"]);
        assert_eq!(styled(&text, &spans, Style::Strike), ["d"]);
        assert_eq!(styled(&text, &spans, Style::Code), ["e"]);
    }

    #[test]
    fn lists_quotes_and_code_blocks() {
        let (text, spans) = from_html(
            "<p>x</p>\n<ul>\n<li>uno</li>\n<li><strong>due</strong>\n<ol><li>in</li></ol></li>\n</ul>\n\
             <blockquote>\n<p>cita</p>\n</blockquote>\n<pre><code>a\n  b\n</code></pre>",
        );
        assert_eq!(text, "x\n\n• uno\n• due\n  1. in\n▎ cita\na\n  b");
        assert_eq!(styled(&text, &spans, Style::Bold), ["due"]);
        assert_eq!(styled(&text, &spans, Style::Quote), ["▎ cita"]);
        assert_eq!(styled(&text, &spans, Style::Code), ["a\n  b", "a\n  b"]);
    }

    #[test]
    fn dangerous_markup_is_dropped_and_link_targets_stay_visible() {
        let (text, _) = from_html(
            "<script>alert(1)</script><a href=\"javascript:x\">j</a> <a href=\"https://e.org/p\">sito</a> \
             <a href=\"https://matrix.to/#/@a:x\">@Anna</a> <img src=\"x\" onerror=\"y\"><mx-reply>old</mx-reply>ok",
        );
        assert_eq!(text, "j sito (https://e.org/p) @Anna ok");
    }

    #[test]
    fn deep_nesting_is_capped() {
        let html = format!(
            "{}x{}",
            "<blockquote>".repeat(5000),
            "</blockquote>".repeat(5000)
        );
        let (text, _) = from_html(&html);
        assert!(text.len() < 200_000);
    }

    fn spans_fit(text: &str, spans: &[super::StyleSpan]) {
        for s in spans {
            assert!(
                s.range.start < s.range.end && s.range.end <= text.len(),
                "{s:?} in {text:?}"
            );
            assert!(
                text.is_char_boundary(s.range.start) && text.is_char_boundary(s.range.end),
                "{s:?}"
            );
        }
    }

    #[test]
    fn composed_emoji_and_nested_styles_keep_spans_on_character_boundaries() {
        let (text, spans) = from_html(
            "<blockquote><ul><li>è <strong>👩‍👩‍👧‍👦 <em>ñ</em></strong> <code>🇮🇹</code></li></ul></blockquote>",
        );
        assert_eq!(text, "▎ • è 👩‍👩‍👧‍👦 ñ 🇮🇹");
        spans_fit(&text, &spans);
        assert_eq!(styled(&text, &spans, Style::Bold), ["👩‍👩‍👧‍👦 ñ"]);
        assert_eq!(styled(&text, &spans, Style::Italic), ["ñ"]);
        assert_eq!(styled(&text, &spans, Style::Code), ["🇮🇹"]);
        assert_eq!(styled(&text, &spans, Style::Quote), [text.as_str()]);
    }

    #[test]
    fn messages_from_other_clients_flatten_to_their_text() {
        // Element: reply fallback, matrix.to mention pill, colour, spoiler, custom emoji, heading.
        let (text, spans) = from_html(
            "<mx-reply><blockquote>quoted</blockquote></mx-reply><h2>Titolo</h2>\
             <a href=\"https://matrix.to/#/@anna:x\">Anna</a>: <font color=\"#ff0000\">rosso</font> \
             <span data-mx-spoiler>segreto</span> <img data-mx-emoticon src=\"mxc://x/y\" alt=\":gatto:\" \
             title=\":gatto:\" height=\"32\"><br>fine <a href=\"https://good.example\">https://evil.example</a>",
        );
        assert_eq!(
            text,
            "Titolo\nAnna: rosso segreto :gatto:\nfine https://evil.example (https://good.example)"
        );
        spans_fit(&text, &spans);
        assert_eq!(styled(&text, &spans, Style::Bold), ["Titolo"]);
    }

    #[test]
    fn hostile_markup_never_reaches_the_text_and_wide_bodies_stay_bounded() {
        let (text, _) = from_html(
            "<a href=\"data:text/html,x\">d</a><a href=\"vbscript:x\">v</a><iframe src=\"https://e.org\"></iframe>\
             <svg onload=\"x\"><script>y</script></svg><style>z</style><form action=\"https://e.org\"><input value=\"i\"></form>\
             <a href=\"https://e.org\" onclick=\"c\" target=\"_blank\">ok</a><span style=\"display:none\">hidden</span>",
        );
        // Dropped elements leave no text (a form field is not a message), a bad href keeps only its label.
        assert_eq!(text, "dvok (https://e.org)hidden");
        // The event size cap is 64 KiB: a body made of thousands of styled fragments must finish and fit.
        let wide = "<b>x</b><i>y</i>".repeat(4096);
        let (text, spans) = from_html(&wide);
        assert_eq!(text.len(), 8192);
        assert_eq!(spans.len(), 8192);
        spans_fit(&text, &spans);
    }

    fn pills(html: &str, at_room: bool) -> (String, Vec<(String, MentionKind)>) {
        let mut users = HashMap::new();
        // Two members share a name: the second one is already «Nome (@id)» on its bubbles.
        for (id, name) in [("@anna:x", "Anna"), ("@me:x", "Io"), ("@bo:x", "Bo (@bo:x)")] {
            users.insert(id.to_owned(), HistorySender::new(id, Some(name)));
        }
        let (text, _, mentions) = from_html_mentions(html, &MentionCtx { users: &users, linked: Some(&Default::default()), me: "@me:x", at_room });
        let shown = mentions.into_iter().map(|m| (text[m.range].to_owned(), m.kind)).collect();
        (text, shown)
    }

    #[test]
    fn user_links_become_pills_named_like_their_bubble_and_flag_me() {
        let (text, shown) = pills(
            "<a href=\"https://matrix.to/#/@anna:x\">@anna-label</a> e <a href=\"https://matrix.to/#/%40me%3Ax\">me</a> e <strong><a href=\"https://matrix.to/#/@bo:x\">@bo</a></strong>",
            false,
        );
        assert_eq!(text, "Anna e Io e Bo (@bo:x)");
        let user = |id: &str, name: &str, me| MentionKind::User { sender: HistorySender::new(id, Some(name)), me };
        assert_eq!(
            shown,
            [
                ("Anna".into(), user("@anna:x", "Anna", false)),
                ("Io".into(), user("@me:x", "Io", true)),
                ("Bo (@bo:x)".into(), user("@bo:x", "Bo (@bo:x)", false)),
            ]
        );
    }

    #[test]
    fn rooms_and_strangers_are_link_pills_and_unparsable_links_keep_their_label() {
        let (text, shown) = pills(
            "<a href=\"https://matrix.to/#/#sala:x\">#sala:x</a> <a href=\"https://matrix.to/#/@ghost:x\">@Ghost</a> \
             <a href=\"https://matrix.to/#/!r:x/$e:x\">msg</a> <a href=\"https://matrix.to/#/nonsense\">@Rotto</a>",
            false,
        );
        assert_eq!(text, "#sala:x @ghost:x !r:x @Rotto");
        let link = |url: &str, id: &str| MentionKind::Link { url: url.into(), sender: HistorySender::new(id, None) };
        assert_eq!(
            shown,
            [
                ("#sala:x".into(), link("https://matrix.to/#/#sala:x", "#sala:x")),
                ("@ghost:x".into(), link("https://matrix.to/#/@ghost:x", "@ghost:x")),
                ("!r:x".into(), link("https://matrix.to/#/!r:x/$e:x", "!r:x")),
            ]
        );
    }

    #[test]
    fn links_to_non_members_and_matrix_uris_are_tappable_pills() {
        // The reply of a bridge bot: the contact's ghost is not in this room, then the portal room.
        let (text, shown) = pills(
            "<code>lid-1</code> / <a href=\"https://matrix.to/#/@wa_lid-1:x\">+39 1</a>: <a href=\"https://matrix.to/#/!p:x?via=x\">+39 1</a>",
            false,
        );
        assert_eq!(text, "lid-1 / @wa_lid-1:x: !p:x", "the pill names the target, never the sender's label");
        assert_eq!(shown.len(), 2);
        let (text, shown) = pills(
            "<a href=\"matrix:u/ghost:x\">a</a> <a href=\"matrix:r/sala:x\">b</a> <a href=\"matrix:u/anna:x\">c</a> \
             <a href=\"https://matrix.to/#/!r:x/$e:x\">msg</a>",
            false,
        );
        assert_eq!(text, "@ghost:x #sala:x Anna !r:x");
        let urls: Vec<_> = shown.iter().filter_map(|(_, k)| match k {
            MentionKind::Link { url, .. } => Some(url.as_str()),
            _ => None,
        }).collect();
        // The app only opens web addresses: a `matrix:` one left as written would be a dead tap.
        assert_eq!(urls, ["https://matrix.to/#/@ghost:x", "https://matrix.to/#/%23sala:x", "https://matrix.to/#/!r:x/$e:x"]);
    }

    /// The name of a room or member is the other side's choice: repeated on every link it must not blow up the row.
    #[test]
    fn a_pill_name_is_capped_however_often_it_is_linked() {
        let long = "n".repeat(60_000);
        let known = |id: &str, name: &str| (id.to_owned(), HistorySender::new(id, Some(name)).with_avatar(Some(format!("mxc://x/{long}"))));
        let users = HashMap::from([known("@long:x", &long), known("@twin:x", &format!("{long} (@twin:x)"))]);
        let linked = HashMap::from([known("!r:x", &long), known("@dm:x", &"è".repeat(30_000))]);
        let ctx = MentionCtx { users: &users, linked: Some(&linked), me: "@me:x", at_room: false };
        for id in ["@long:x", "@twin:x", "!r:x", "@dm:x"] {
            let html = format!("<a href=\"https://matrix.to/#/{id}\">x</a>").repeat(1500);
            let (text, _, mentions) = from_html_mentions(&html, &ctx);
            assert_eq!(mentions.len(), 1500, "{id}");
            assert!(text.len() < 1_000_000, "{id}: {}", text.len());
            let (MentionKind::User { sender, .. } | MentionKind::Link { sender, .. }) = &mentions[0].kind else { panic!("{id}") };
            assert_eq!(sender.name.as_deref(), Some(&text[mentions[0].range.clone()]), "{id}");
            assert!(sender.avatar.is_none(), "{id}: an oversized avatar URI is copied into every pill too");
            // The part that tells two members with the same name apart survives the cut.
            assert_eq!(text[mentions[0].range.clone()].ends_with("… (@twin:x)"), id == "@twin:x", "{id}");
            assert!(text[mentions[0].range.clone()].chars().count() <= 111, "{id}");
        }
    }

    #[test]
    fn topic_matrix_links_show_where_they_go_not_the_authors_label() {
        for (href, shown, url) in [
            ("https://matrix.to/#/@evil:x", "@evil:x", "https://matrix.to/#/@evil:x"),
            ("matrix:u/evil:x", "@evil:x", "https://matrix.to/#/@evil:x"),
            ("matrix:r/sala:x", "#sala:x", "https://matrix.to/#/%23sala:x"),
            ("https://matrix.to/#/!r:x?via=x", "!r:x", "https://matrix.to/#/!r:x?via=x"),
            // The app normalises the address before reading it: this one opens the same DM.
            ("https://matrix.to:443/#/@evil:x", "@evil:x", "https://matrix.to/#/@evil:x"),
        ] {
            let html = format!("x <a href=\"{href}\"><b>@marco:mecomsrl.com</b></a> y");
            let t = super::topic("", Some(&html));
            assert_eq!(t.text, format!("x {shown} y"), "{href}");
            assert_eq!(labels(&t), [(shown, url)], "{href}");
        }
        // An upper-case scheme is dropped by the sanitizer: nothing to tap.
        let t = super::topic("", Some("<a href=\"HTTPS://MATRIX.TO/#/@evil:x\">@marco:mecomsrl.com</a>"));
        assert!(t.links.is_empty(), "{t:?}");
        let t = topic_of("[@marco:mecomsrl.com](https://matrix.to/#/@evil:x)");
        assert_eq!(t.text, "@evil:x");
    }

    #[test]
    fn at_room_is_a_pill_only_when_allowed_and_outside_code() {
        let html = "<p>@room ciao@roomx <code>@room</code> a @room.</p>";
        let (text, shown) = pills(html, true);
        assert_eq!(text, "@room ciao@roomx @room a @room.");
        assert_eq!(shown.iter().map(|(t, k)| (t.as_str(), k)).collect::<Vec<_>>(), [("@room", &MentionKind::AtRoom), ("@room", &MentionKind::AtRoom)]);
        assert_eq!(shown.len(), 2);
        assert!(pills(html, false).1.is_empty());
    }

    #[test]
    fn pills_survive_lists_quotes_and_malformed_markup() {
        let (text, shown) = pills(
            "<blockquote><ul><li>x <a href=\"https://matrix.to/#/@anna:x\">a</a></li></ul></blockquote><a href=\"https://matrix.to/#/@me:x\">m",
            false,
        );
        assert_eq!(text, "▎ • x Anna\nIo");
        assert_eq!(shown.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["Anna", "Io"]);
    }

    fn topic_of(plain: &str) -> super::Topic {
        super::topic(plain, None)
    }

    fn labels(t: &super::Topic) -> Vec<(&str, &str)> {
        t.links.iter().map(|l| (&t.text[l.range.clone()], l.href.as_str())).collect()
    }

    #[test]
    fn topic_screenshot_case_is_a_link_labelled_with_the_alias() {
        let t = topic_of("Welcome, use [#offtopic:grin.hu](https://matrix.to/#/#offtopic:grin.hu) room!");
        assert_eq!(t.text, "Welcome, use #offtopic:grin.hu room!");
        assert_eq!(labels(&t), [("#offtopic:grin.hu", "https://matrix.to/#/#offtopic:grin.hu")]);
    }

    #[test]
    fn topic_bare_urls_stay_whole_and_unstyled() {
        let t = topic_of("Vedi https://x.org/_a_/b*c*d, poi (https://y.org/p).");
        assert_eq!(t.text, "Vedi https://x.org/_a_/b*c*d, poi (https://y.org/p).");
        assert!(t.styles.is_empty());
        assert_eq!(labels(&t), [("https://x.org/_a_/b*c*d", "https://x.org/_a_/b*c*d"), ("https://y.org/p", "https://y.org/p")]);
    }

    #[test]
    fn topic_inline_styles_lists_and_breaks() {
        let t = topic_of("**g** *c* `k`\nseconda\n\nterza\n\n- uno\n- due");
        assert_eq!(t.text, "g c k\nseconda\n\nterza\n\n• uno\n• due");
        assert_eq!(styled(&t.text, &t.styles, Style::Bold), ["g"]);
        assert_eq!(styled(&t.text, &t.styles, Style::Italic), ["c"]);
        assert_eq!(styled(&t.text, &t.styles, Style::Code), ["k"]);
    }

    #[test]
    fn topic_escapes_are_literal() {
        let t = topic_of("\\*no\\* \\[x\\](https://e.org)");
        assert_eq!(t.text, "*no* [x](https://e.org)");
        assert!(t.styles.is_empty());
    }

    #[test]
    fn topic_images_html_headings_and_code_blocks_are_plain_text() {
        let t = topic_of("![alt](https://e.org/i.png) <b>x</b> <script>y</script>");
        assert_eq!(t.text, "alt <b>x</b> <script>y</script>");
        assert!(t.styles.is_empty() && t.links.is_empty());
        let t = topic_of("# Titolo\n\n```\ncodice\n```");
        assert_eq!(t.text, "Titolo\ncodice");
        assert!(t.styles.is_empty());
    }

    #[test]
    fn topic_bare_non_ascii_url_stays_intact() {
        let t = topic_of("Vedi https://例え.jp/ä/ö poi");
        assert_eq!(t.text, "Vedi https://例え.jp/ä/ö poi");
        assert_eq!(t.links.len(), 1, "{t:?}");
        assert_eq!(&t.text[t.links[0].range.clone()], "https://例え.jp/ä/ö");
        assert!(t.styles.is_empty(), "{t:?}");
    }

    #[test]
    fn topic_deceptive_label_shows_the_real_address() {
        let t = topic_of("[https://buono.example](https://cattivo.example)");
        assert_eq!(t.text, "https://buono.example (https://cattivo.example)");
        assert_eq!(labels(&t), [("https://buono.example", "https://cattivo.example")]);
    }

    #[test]
    fn topic_other_schemes_keep_their_href_for_the_caller_to_refuse() {
        // The sanitizer drops javascript:; mailto stays in `links` and the caller (SafeWebUrl) refuses it.
        let t = topic_of("[a](javascript:alert(1)) [b](matrix:r/a:s) [c](mailto:a@b.it)");
        assert!(t.links.iter().all(|l| !l.href.starts_with("javascript:")), "{t:?}");
        assert_eq!(t.text, "a #a:s c");
    }

    #[test]
    fn topic_html_part_wins_and_is_sanitized() {
        let t = super::topic("x", Some("<h1>T</h1><strong>y</strong> <img src=\"https://e.org/i\" alt=\"a\"><script>z</script><a href=\"javascript:q\">j</a>"));
        assert_eq!(t.text, "T\ny aj");
        assert_eq!(styled(&t.text, &t.styles, Style::Bold), ["y"]);
        assert!(t.links.is_empty());
        assert_eq!(super::topic("**p**", Some("  ")).text, "p");
    }

    #[test]
    fn topic_unrenderable_plain_falls_back_to_itself() {
        assert_eq!(topic_of("<>").text, "<>");
    }

    // Limits of `flatten`: HTML past them is REFUSED (empty text, no spans, no mentions), so every caller shows the plain body.
    fn refused(html: &str) -> bool {
        let users = Default::default();
        let (text, spans, mentions) = from_html_mentions(html, &MentionCtx { users: &users, linked: None, me: "", at_room: false });
        text.trim().is_empty() && spans.is_empty() && mentions.is_empty()
    }

    fn chain(depth: usize, open: &str, close: &str) -> String {
        format!("{}✼{}", open.repeat(depth), close.repeat(depth))
    }

    fn tree(depth: u32) -> String {
        if depth == 0 {
            return "<table><tr><td>✼</td><td>✼</td></tr></table>".into();
        }
        let sub = tree(depth - 1);
        format!("<table><tr><td><details><summary>✼</summary>{sub}</details></td><td>{sub}</td></tr></table>")
    }

    #[test]
    fn hostile_tree_and_extreme_depth_are_refused() {
        assert!(refused(&tree(7)));
        assert_eq!(super::topic("✼", Some(&tree(7))).text, "✼");
        for html in [
            chain(1500, "<details><summary>✼</summary>", "</details>"),
            chain(1500, "<table><tr><td>", "</td></tr></table>"),
            tree(9),
        ] {
            assert!(refused(&html));
        }
    }

    #[test]
    fn small_table_and_details_render_as_before() {
        assert_eq!(from_html("<table><tr><td>a</td><td>b</td></tr></table>").0, "a b");
        assert_eq!(from_html("<details><summary>s</summary>t</details>").0, "s\nt");
        assert_eq!(from_html("<table><tr><td><details><summary>s</summary>t</details></td></tr></table>").0, "s\nt");
    }

    #[test]
    fn nesting_at_the_limit_is_kept_and_one_above_is_refused() {
        for (open, close) in [("<details><summary>✼</summary>", "</details>"), ("<table><tr><td>", "</td></tr></table>")] {
            assert!(from_html(&chain(4, open, close)).0.contains('✼'));
            assert!(refused(&chain(5, open, close)));
        }
    }

    #[test]
    fn cells_at_the_limit_are_kept_and_one_above_is_refused() {
        let wide = |n: usize, tag: &str| format!("<table><tr>{}</tr></table>", format!("<{tag}>✼</{tag}>").repeat(n));
        assert_eq!(from_html(&wide(200, "td")).0.matches('✼').count(), 200);
        assert!(refused(&wide(201, "td")));
        assert!(refused(&wide(201, "th")));
        assert!(refused(&format!("<table>{}</table>", "<tr><td>✼</td></tr>".repeat(201))));
    }

    #[test]
    fn line_limit_applies_only_with_a_table_or_details() {
        let in_table = |n: usize| format!("<table><tr><td>{}</td></tr></table>", "✼<br>".repeat(n));
        assert!(refused(&in_table(5000)));
        assert!(from_html(&in_table(200)).0.contains('✼'));
        assert!(refused(&in_table(201)));
        // no table/details: unchanged, however many lines
        let pre = format!("<pre><code>{}</code></pre>", (0..250).map(|i| format!("l{i}\n")).collect::<String>());
        let (text, spans) = from_html(&pre);
        assert_eq!(text, (0..250).map(|i| format!("l{i}")).collect::<Vec<_>>().join("\n"));
        assert_eq!(styled(&text, &spans, Style::Code), [text.as_str(); 2]); // `<pre>` and `<code>` each add a Code span, as before
        let ps = from_html(&"<p>✼</p>".repeat(150));
        assert_eq!(ps.0, vec!["✼"; 150].join("\n\n"));
        assert!(ps.1.is_empty());
        assert_eq!(from_html(&"<li>✼</li>".repeat(201)).0.matches('✼').count(), 201);
        assert_eq!(from_html(&"✼<br>".repeat(201)).0.matches('✼').count(), 201);
    }
}
