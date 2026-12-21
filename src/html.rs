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
    fn cleaning_twice_changes_nothing_more() {
        let sent = "<div><p style=\"text-align:center;color:red\" onclick=x>a <b>b</b><script>x</script></p>\
                    <a href=\"/x\" target=_blank>l</a><table><tr><td>cell</td></tr></table></div>";
        let once = clean_html(sent);

        assert_eq!(clean_html(&once), once);
    }
}
