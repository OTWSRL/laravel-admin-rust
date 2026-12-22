//! The HTML of a rich-text field, cleaned when it is saved.
//!
//! What a person writes in the editor is shown again to other people, in the admin and on the
//! application's own pages. So the admin keeps only what the editor makes: paragraphs, headings,
//! emphasis, lists, quotes, links and the like. Everything else is taken out before a resource
//! is handed the value, for every role: scripts, event handlers, styles other than a text's
//! alignment, frames, forms, and links that aren't web, mail or telephone links.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use ammonia::{Builder, UrlRelative};

/// The elements that are kept. Everything else is dropped, its text left in place; a script's
/// and a stylesheet's own text goes with it.
const TAGS: [&str; 26] = [
    "p",
    "br",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "strong",
    "b",
    "em",
    "i",
    "u",
    "s",
    "del",
    "ins",
    "sub",
    "sup",
    "blockquote",
    "pre",
    "code",
    "ul",
    "ol",
    "li",
    "a",
    "hr",
];

/// The elements whose text can be aligned.
const ALIGNED: [&str; 7] = ["p", "h1", "h2", "h3", "h4", "h5", "h6"];

/// The one style that is kept, on the elements above, with one of these values.
const ALIGNMENTS: [&str; 4] = ["left", "center", "right", "justify"];

/// What a link may lead to. A relative address is kept as well: it leads to the same site.
const SCHEMES: [&str; 4] = ["http", "https", "mailto", "tel"];

/// The alignment a `style` asks for, if it asks for one, as one of four fixed texts. Whatever
/// else the style says is dropped: nothing of what was sent is ever written back.
fn alignment(style: &str) -> Option<&'static str> {
    style.split(';').find_map(|declaration| {
        let (property, value) = declaration.split_once(':')?;
        if !property.trim().eq_ignore_ascii_case("text-align") {
            return None;
        }
        let value = value.trim();

        ALIGNMENTS
            .into_iter()
            .find(|known| value.eq_ignore_ascii_case(known))
            .map(|known| match known {
                "left" => "text-align:left",
                "center" => "text-align:center",
                "right" => "text-align:right",
                _ => "text-align:justify",
            })
    })
}

/// How deep the elements of a formatted text may sit inside each other. Text that people write
/// is a few deep: a list in a quote, bold inside a link.
const MAX_DEPTH: usize = 100;

/// Elements that are never closed, so they open nothing.
const VOID: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr",
];

/// The elements a parser keeps a list of so that it can open them again: bold, italic, links
/// and their like. They are what makes misbuilt HTML costly.
const FORMATTING: [&str; 14] = [
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];

/// What may sit inside one of those besides another of them: elements that run with the text,
/// and that close nothing when they open.
const INLINE: [&str; 20] = [
    "abbr", "bdi", "bdo", "cite", "data", "del", "dfn", "ins", "kbd", "label", "mark", "q", "rp", "rt", "ruby", "samp",
    "span", "sub", "sup", "var",
];

fn one_of(names: &[&str], name: &str) -> bool {
    names.iter().any(|known| name.eq_ignore_ascii_case(known))
}

/// Why HTML is refused before it is cleaned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unfit {
    /// Elements sit more than [`MAX_DEPTH`] deep.
    TooDeep,
    /// An element is closed while another, opened inside it, is still open; or a paragraph, a
    /// list or another block starts inside bold, italic or a link.
    OutOfOrder,
}

/// Whether `html` is built in a way the cleaner should not be handed: a quick look, in one pass,
/// before the parser does its work.
///
/// A browser's parser forgives everything, and what it forgives is what costs. Formatting left
/// open when a paragraph ends is opened again in the next one, and the next: forty such
/// elements and ten thousand paragraphs are four hundred thousand elements. Elements left open
/// a thousand deep are walked through at every tag. Time and memory then grow far faster than
/// the text. The editor never writes such HTML. So three things are asked: elements sit at most
/// [`MAX_DEPTH`] deep, they are closed in the order they were opened, and formatting (bold,
/// italic, a link) wraps text and never a paragraph, a list or another block. Anything else is
/// sent back to be put right.
///
/// A paragraph or a list item may be left open, as people write them: the next one closes it.
/// An end tag that closes nothing is passed over, as a parser passes over it. This is not a
/// parser and doesn't decide what is safe: [`clean_html`] does that. It only bounds the work,
/// and where it reads HTML otherwise than a parser would, it counts more open, never fewer.
pub(crate) fn unfit(html: &str) -> Option<Unfit> {
    let bytes = html.as_bytes();
    let mut open: Vec<&str> = Vec::new();
    // How many of the open elements are formatting.
    let mut formatting = 0_usize;
    let mut at = 0;
    while let Some(found) = bytes[at..].iter().position(|byte| *byte == b'<') {
        let start = at + found + 1;
        let Some(tag) = Tag::read(html, start) else {
            at = skipped(bytes, start);
            continue;
        };
        at = tag.end;
        let name = tag.name;
        if one_of(&VOID, name) {
            continue;
        }
        let left_open = |opened: &&str| one_of(&["p", "li"], opened);
        if tag.closing {
            let Some(place) = open.iter().rposition(|opened| opened.eq_ignore_ascii_case(name)) else {
                continue;
            };
            if !open[place + 1..].iter().all(left_open) {
                return Some(Unfit::OutOfOrder);
            }
            formatting -= usize::from(one_of(&FORMATTING, name));
            open.truncate(place);
            continue;
        }
        let is_formatting = one_of(&FORMATTING, name);
        if formatting > 0 {
            // Inside formatting: only what runs with the text, and no link inside a link.
            let again = one_of(&["a", "nobr"], name) && open.iter().any(|opened| opened.eq_ignore_ascii_case(name));
            if again || !(is_formatting || one_of(&INLINE, name)) {
                return Some(Unfit::OutOfOrder);
            }
        } else if open
            .last()
            .is_some_and(|top| left_open(top) && top.eq_ignore_ascii_case(name))
        {
            // A paragraph after a paragraph left open, a list item after a list item.
            open.pop();
        }
        formatting += usize::from(is_formatting);
        open.push(name);
        if open.len() > MAX_DEPTH {
            return Some(Unfit::TooDeep);
        }
    }

    None
}

/// A start or end tag, read the way a browser's tokenizer reads one. Where this and a parser
/// disagreed about where a tag ends, markup could be hidden from this look and not from the
/// parser, so the steps are the tokenizer's own: a name up to a space, `/` or `>`; then
/// attributes, whose values are quoted, or run to the next space or `>`; a quote anywhere else
/// is an ordinary character.
struct Tag<'a> {
    name: &'a str,
    closing: bool,
    /// Where the text after the tag begins.
    end: usize,
}

impl<'a> Tag<'a> {
    /// The tag whose `<` is just before `start`, or `None` when what follows is no tag.
    fn read(html: &'a str, start: usize) -> Option<Self> {
        let bytes = html.as_bytes();
        let closing = bytes.get(start) == Some(&b'/');
        let name_from = start + usize::from(closing);
        if !bytes.get(name_from).is_some_and(u8::is_ascii_alphabetic) {
            return None;
        }
        let ends_name = |byte: &u8| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>');
        let mut at = name_from
            + bytes[name_from..]
                .iter()
                .position(ends_name)
                .unwrap_or(bytes.len() - name_from);
        let name = &html[name_from..at];
        let space = |at: &mut usize| {
            while bytes
                .get(*at)
                .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'/')
            {
                *at += 1;
            }
        };
        loop {
            space(&mut at);
            match bytes.get(at) {
                None => break,
                Some(b'>') => {
                    at += 1;
                    break;
                }
                Some(_) => {}
            }
            // An attribute's name: its first character whatever it is, then up to a space,
            // `/`, `>` or `=`.
            at += 1;
            while bytes.get(at).is_some_and(|byte| !ends_name(byte) && *byte != b'=') {
                at += 1;
            }
            space(&mut at);
            if bytes.get(at) != Some(&b'=') {
                continue;
            }
            at += 1;
            while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
                at += 1;
            }
            match bytes.get(at) {
                Some(quote @ (b'"' | b'\'')) => {
                    let closes = bytes[at + 1..].iter().position(|byte| byte == quote);
                    at = closes.map_or(bytes.len(), |closes| at + 1 + closes + 1);
                }
                // `=>`: a missing value, and the tag's end.
                Some(b'>') | None => {}
                Some(_) => {
                    while bytes
                        .get(at)
                        .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'>')
                    {
                        at += 1;
                    }
                }
            }
        }

        Some(Self { name, closing, end: at })
    }
}

/// Where to go on reading after a `<` that opened no tag: past a comment or a declaration, whose
/// inside a parser doesn't read as markup, or just past the `<` when it was text.
fn skipped(bytes: &[u8], start: usize) -> usize {
    let rest = &bytes[start..];
    let to = |end: Option<usize>, length: usize| end.map_or(bytes.len(), |end| start + end + length);
    let find = |from: usize, needle: &[u8]| {
        rest[from..]
            .windows(needle.len())
            .position(|window| window == needle)
            .map(|found| from + found)
    };
    if rest.starts_with(b"!--") {
        // `<!-->` and `<!--->` are whole comments.
        if rest[3..].starts_with(b">") {
            return start + 4;
        }
        if rest[3..].starts_with(b"->") {
            return start + 5;
        }
        let plain = find(3, b"-->");
        let banged = find(3, b"--!>");
        return match (plain, banged) {
            (Some(plain), Some(banged)) if banged < plain => start + banged + 4,
            (Some(plain), _) => start + plain + 3,
            (None, banged) => to(banged, 4),
        };
    }
    // A declaration, a processing instruction, or `</` before something that is no name: each
    // is a comment to a parser, up to the next `>`.
    let bogus =
        rest.starts_with(b"!") || rest.starts_with(b"?") || (rest.starts_with(b"/") && !rest[1..].starts_with(b">"));
    if bogus {
        return to(find(0, b">"), 1);
    }

    start
}

/// Whether cleaned HTML holds nothing to read: no text, and no line across the page.
pub(crate) fn blank(html: &str) -> bool {
    let mut in_tag = false;
    for (at, c) in html.char_indices() {
        match c {
            '<' => {
                if html[at..].starts_with("<hr") {
                    return false;
                }
                in_tag = true;
            }
            '>' => in_tag = false,
            c if !in_tag && !c.is_whitespace() => return html[at..].starts_with("&nbsp;") && blank(&html[at + 6..]),
            _ => {}
        }
    }

    true
}

/// Cleans HTML as the admin cleans a rich-text field's value: what the editor can make is kept,
/// and nothing that runs, loads or styles. A package that takes HTML from somewhere else, such
/// as an import, cleans it with this before storing it.
///
/// The rules are built for each call and kept nowhere: a save is rare, and memory is not.
#[must_use]
pub fn clean_html(html: &str) -> String {
    let mut attributes: HashMap<&str, HashSet<&str>> = HashMap::new();
    attributes.insert("a", HashSet::from(["href", "title"]));
    for tag in ALIGNED {
        attributes.insert(tag, HashSet::from(["style"]));
    }

    Builder::new()
        .tags(HashSet::from(TAGS))
        .tag_attributes(attributes)
        .generic_attributes(HashSet::new())
        .url_schemes(HashSet::from(SCHEMES))
        .url_relative(UrlRelative::PassThrough)
        // A page a link opens gets no handle on the page it came from.
        .link_rel(Some("noopener noreferrer"))
        .filter_style_properties(HashSet::from(["text-align"]))
        .attribute_filter(|_, attribute, value| match attribute {
            "style" => alignment(value).map(Cow::Borrowed),
            _ => Some(Cow::Borrowed(value)),
        })
        .clean(html)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_editor_makes_is_kept() {
        for kept in [
            "<p>Plain <strong>bold</strong> <em>italic</em> <u>under</u> <s>struck</s> <code>code</code></p>",
            "<h2>Heading</h2><h3>Smaller</h3>",
            "<ul><li><p>one</p></li><li><p>two</p></li></ul><ol><li><p>first</p></li></ol>",
            "<blockquote><p>quoted</p></blockquote><pre><code>fn main() {}</code></pre><hr>",
            "<p>line<br>break</p>",
            "<p style=\"text-align:center\">centred</p><h2 style=\"text-align:right\">right</h2>",
            "<p><a href=\"https://example.com/a?b=1&amp;c=2\" rel=\"noopener noreferrer\">a link</a></p>",
            "<p><a href=\"/about\" rel=\"noopener noreferrer\">here</a> <a href=\"mailto:a@example.com\" rel=\"noopener noreferrer\">mail</a></p>",
            "<p>Zoë — “quoted” &amp; &lt;not a tag&gt;</p>",
        ] {
            assert_eq!(clean_html(kept), kept);
        }
    }

    #[test]
    fn nothing_that_runs_loads_or_styles_is_kept() {
        for (sent, kept) in [
            ("<p>a</p><script>alert(1)</script>", "<p>a</p>"),
            ("<p onclick=\"alert(1)\">a</p>", "<p>a</p>"),
            ("<img src=x onerror=alert(1)>", ""),
            ("<svg onload=alert(1)><circle/></svg>", ""),
            ("<iframe src=\"https://example.com\"></iframe>", ""),
            ("<style>p{color:red}</style><p>a</p>", "<p>a</p>"),
            ("<form action=\"/x\"><input name=a><button>go</button></form>", "go"),
            (
                "<a href=\"javascript:alert(1)\">x</a>",
                "<a rel=\"noopener noreferrer\">x</a>",
            ),
            (
                "<a href=\"JaVaScRiPt:alert(1)\">x</a>",
                "<a rel=\"noopener noreferrer\">x</a>",
            ),
            (
                "<a href=\" java\tscript:alert(1)\">x</a>",
                "<a rel=\"noopener noreferrer\">x</a>",
            ),
            (
                "<a href=\"data:text/html,<script>alert(1)</script>\">x</a>",
                "<a rel=\"noopener noreferrer\">x</a>",
            ),
            ("<a href=\"vbscript:x\">x</a>", "<a rel=\"noopener noreferrer\">x</a>"),
            (
                "<a href=\"https://example.com\" target=\"_blank\" rel=\"opener\" onmouseover=\"x()\">x</a>",
                "<a href=\"https://example.com\" rel=\"noopener noreferrer\">x</a>",
            ),
            ("<p style=\"color:red\">a</p>", "<p>a</p>"),
            (
                "<p style=\"text-align:center;background:url(https://example.com/x)\">a</p>",
                "<p style=\"text-align:center\">a</p>",
            ),
            ("<p style=\"background:url(x;text-align:center)\">a</p>", "<p>a</p>"),
            (
                "<p style=\"color:red;TEXT-ALIGN : right ;position:fixed\">a</p>",
                "<p style=\"text-align:right\">a</p>",
            ),
            ("<p style=\"text-align: expression(alert(1))\">a</p>", "<p>a</p>"),
            ("<p style=\"position:fixed;top:0;left:0\">a</p>", "<p>a</p>"),
            (
                "<p style=\"TEXT-ALIGN: Center;\">a</p>",
                "<p style=\"text-align:center\">a</p>",
            ),
            ("<span style=\"text-align:center\">a</span>", "a"),
            ("<p class=\"wp-block\" id=\"x\" data-x=\"1\">a</p>", "<p>a</p>"),
            ("<math><mi xlink:href=\"javascript:alert(1)\">x</mi></math>", ""),
            ("<p>a<!-- a comment --></p>", "<p>a</p>"),
            ("<base href=\"https://evil.example/\"><p>a</p>", "<p>a</p>"),
            (
                "<meta http-equiv=\"refresh\" content=\"0;url=https://evil.example\"><p>a</p>",
                "<p>a</p>",
            ),
            ("<object data=\"x\"></object><embed src=\"x\"><p>a</p>", "<p>a</p>"),
            ("<p>unclosed <strong>bold", "<p>unclosed <strong>bold</strong></p>"),
        ] {
            assert_eq!(clean_html(sent), kept, "{sent}");
        }
    }

    #[test]
    fn what_is_not_on_the_list_is_not_kept() {
        // Elements: their text stays where the element isn't one that holds text of its own.
        for (sent, kept) in [
            ("<table><tr><td>A1</td><td>B1</td></tr></table>", "A1B1"),
            ("<details><summary>s</summary>d</details>", "sd"),
            (
                "<video src=\"/v.mp4\" controls></video><audio src=\"/a.mp3\"></audio>",
                "",
            ),
            (
                "<figure><img src=\"/a.png\" alt=\"a\"><figcaption>c</figcaption></figure>",
                "c",
            ),
            ("<span>s</span><div>d</div><section>x</section>", "sdx"),
            ("<textarea>t</textarea><title>T</title><noscript>n</noscript>", "tTn"),
            (
                "<button>b</button><select><option>o</option></select><input value=\"v\">",
                "bo",
            ),
            (
                "<marquee>m</marquee><font color=\"red\">f</font><center>c</center>",
                "mfc",
            ),
        ] {
            let cleaned = clean_html(sent);
            assert!(!cleaned.contains('<'), "{sent} left {cleaned}");
            assert_eq!(cleaned, kept, "{sent}");
        }
        // Attributes: none but a link's address and title, and a paragraph's or heading's alignment.
        for (sent, kept) in [
            (
                "<a href=\"/x\" name=\"n\" id=\"i\" class=\"c\" download>x</a>",
                "<a href=\"/x\" rel=\"noopener noreferrer\">x</a>",
            ),
            ("<p dir=\"rtl\" lang=\"ar\" title=\"t\" hidden>x</p>", "<p>x</p>"),
            ("<em title=\"t\" id=\"i\">x</em>", "<em>x</em>"),
            (
                "<ol start=\"3\" type=\"a\"><li value=\"7\">x</li></ol>",
                "<ol><li>x</li></ol>",
            ),
            ("<li style=\"text-align:center\">x</li>", "<li>x</li>"),
            (
                "<blockquote style=\"text-align:right\">x</blockquote>",
                "<blockquote>x</blockquote>",
            ),
            (
                "<a href=\"/x\" style=\"text-align:center\">x</a>",
                "<a href=\"/x\" rel=\"noopener noreferrer\">x</a>",
            ),
        ] {
            assert_eq!(clean_html(sent), kept, "{sent}");
        }
        // Addresses: the web, mail, a telephone, a place on this site, and nothing else.
        for address in [
            "ftp://host/f",
            "sms:+15550100",
            "file:///etc/passwd",
            "blob:x",
            "ws://host",
            "intent://x",
        ] {
            let sent = format!("<a href=\"{address}\">x</a>");
            assert_eq!(clean_html(&sent), "<a rel=\"noopener noreferrer\">x</a>", "{address}");
        }
        for address in [
            "https://example.com/a",
            "http://example.com",
            "mailto:a@example.com",
            "tel:+15550100",
            "/a",
            "a/b",
            "#top",
            "?p=1",
        ] {
            let sent = format!("<a href=\"{address}\" rel=\"noopener noreferrer\">x</a>");
            assert_eq!(clean_html(&sent), sent, "{address}");
        }
    }

    #[test]
    fn the_look_before_cleaning_reads_tags_as_a_parser_does() {
        // Forty kinds of bold left open in a paragraph, and then paragraph after paragraph: a
        // parser opens the forty again in each.
        let costly = format!("<p>{}x{}", "<b>".repeat(40), "<p>y".repeat(50));
        assert_eq!(unfit(&costly), Some(Unfit::OutOfOrder));
        // Nothing put in front of it, or between its parts, hides it: each of these reads to a
        // parser as text, a comment or one whole tag, and the costly part comes after.
        for front in [
            "<x \">",
            "<x '>",
            "<x a=\">\" \">",
            "<x a=b\">",
            "<x =\">",
            "<!-->",
            "<!--->",
            "<!-- a comment -->",
            "<!-- --!>",
            "<!doctype html>",
            "<?php \" ?>",
            "</ \">",
            "</>",
            "1 < 2 \"",
            "<3 \"",
        ] {
            assert_eq!(unfit(&format!("{front}{costly}")), Some(Unfit::OutOfOrder), "{front}");
        }
        // End tags inside a comment close nothing.
        let closed_in_a_comment = format!(
            "<p>{}<!-- {} -->{}",
            "<b>".repeat(40),
            "</b>".repeat(40),
            "<p>y".repeat(50)
        );
        assert_eq!(unfit(&closed_in_a_comment), Some(Unfit::OutOfOrder));
        assert_eq!(unfit("<p><b></ </b>><p>y"), Some(Unfit::OutOfOrder));
        // And what is built as the editor builds it goes on, whatever its attributes hold.
        for fit in [
            "<p title=\"a > b\"><b>x</b></p><p>y</p>",
            "<p title=\"x><b>\">a</p><p>b</p>",
            "<p title='x><b>'>a</p><p>b</p>",
            "<p title='a > b'><a href=/x>x</a></p>",
            "<p data-a=\"'\" data-b='\"'>x</p><ul><li>a<li>b</ul>",
            "<p>a<!-- <b> --></p><p>b</p>",
            "<P><B>x</B></P><p>y</p>",
            "<br/><hr /><img src=x><p>y</p>",
        ] {
            assert_eq!(unfit(fit), None, "{fit}");
        }
    }

    /// Prints how long the longest texts that pass the look take to clean. Run by hand:
    /// `cargo test --release --lib longest -- --ignored --nocapture`.
    #[test]
    #[ignore = "prints timings"]
    fn longest_fit_texts_timed() {
        type Shape = fn(usize) -> String;
        let shapes: [(&str, Shape); 8] = [
            ("paragraphs left open", |n| "<p>x".repeat(n / 4)),
            ("list items left open", |n| format!("<ul>{}", "<li>x".repeat(n / 5))),
            ("links", |n| "<a href=\"/x\">a</a>".repeat(n / 18)),
            ("ninety-nine deep, then spans", |n| {
                format!("{}{}", "<em>".repeat(99), "<span>x</span>".repeat((n - 400) / 14))
            }),
            ("a hundred quotes deep, again and again", |n| {
                format!("{}x{}", "<blockquote>".repeat(100), "</blockquote>".repeat(100)).repeat(n / 2501)
            }),
            ("bold in a paragraph", |n| format!("<p>{}", "<b>x</b>".repeat(n / 8))),
            ("plain text", |n| "word ".repeat(n / 5)),
            ("stray end tags", |n| "</div>".repeat(n / 6)),
        ];
        for length in [200_000, 500_000] {
            for (name, shape) in shapes {
                let html = shape(length);
                assert!(html.len() <= length + 500 && unfit(&html).is_none(), "{name}");
                let began = std::time::Instant::now();
                let cleaned = clean_html(&html);
                println!(
                    "{length:>7} {name:<40} {:>8.1} ms, {} out",
                    began.elapsed().as_secs_f64() * 1000.0,
                    cleaned.len()
                );
            }
        }
    }

    /// One text, cleaned and cleaned again. It is an example and no more: a parser rebuilds
    /// some misbuilt HTML differently the second time round (a heading inside a paragraph, a
    /// line break at the start of preformatted text). What comes of it is still only listed
    /// elements, so nothing rests on a second cleaning changing nothing.
    #[test]
    fn this_text_cleaned_twice_is_as_it_was_cleaned_once() {
        let sent = "<div><p style=\"text-align:center;color:red\" onclick=x>a <b>b</b><script>x</script></p>\
                    <a href=\"/x\" target=_blank>l</a><table><tr><td>cell</td></tr></table></div>";
        let once = clean_html(sent);

        assert_eq!(clean_html(&once), once);
    }
}
