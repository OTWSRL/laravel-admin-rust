//! Formatted text from someone who isn't trusted with any HTML.
//!
//! The admin follows WordPress: whoever holds `unfiltered_html` (the Administrator and Editor
//! roles, as installed) saves the HTML they wrote, scripts and styles included, and nothing here
//! touches it. Everyone else's text goes through [`filter_html`] when it is saved.
//!
//! The filter reads what was typed once, front to back, and never goes back over a character. It
//! builds no tree and calls no parser, so its work and its memory grow with the length of the
//! text and with nothing else.
//!
//! What keeps a page safe is what the filter writes, not how well it reads. Its answer is made
//! of two things only: text, in which every `<` and `>` is written as an entity, and tags the
//! filter writes itself, from a list of names, with values it has escaped. Nothing that was
//! typed is ever copied out as a tag. So whatever a browser makes of the typed text, and however
//! the filter's reading of it differs from a browser's, the tags a browser finds in the answer
//! are the ones written here.

use std::borrow::Cow;

/// How many elements may be open inside one another. Past it, an opening tag is left out and
/// its text stays. Browsers do work for each open element when the next one starts, so this is
/// also what bounds the work a visitor's browser does on a filtered text.
const MAX_OPEN: usize = 50;

/// Elements that hold other things, and that the filter writes.
const HOLDING: [&str; 48] = [
    "a",
    "abbr",
    "aside",
    "b",
    "blockquote",
    "caption",
    "cite",
    "code",
    "dd",
    "del",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "i",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "u",
    "ul",
    "var",
];

/// Elements that hold nothing, and that the filter writes.
const ALONE: [&str; 3] = ["br", "hr", "img"];

/// Elements that hold a table's parts and nothing else: right inside one of them a browser
/// takes no other element. It moves whatever else it finds there out in front of the table,
/// and takes a second `table` for the end of the first.
const TABLE_INSIDES: [&str; 5] = ["table", "tbody", "tfoot", "thead", "tr"];

const HEADINGS: [&str; 6] = ["h1", "h2", "h3", "h4", "h5", "h6"];

/// Elements whose start ends an open paragraph in a browser: a paragraph holds none of them.
const ENDS_A_PARAGRAPH: [&str; 19] = [
    "aside",
    "blockquote",
    "div",
    "dl",
    "figcaption",
    "figure",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "ol",
    "p",
    "pre",
    "table",
    "ul",
    // A term, a meaning and an item end one too, but they are written only right inside their
    // list, where no paragraph is the innermost thing open.
    "li",
];

/// How many of the innermost open elements a browser ends when `name` starts, because a
/// paragraph is open round them: the paragraph and everything opened inside it. A browser
/// looks for one no further out than the cell or the caption it is in; in the filter's record
/// no paragraph is open outside a table, whose own start has ended it.
///
/// The filter ends them itself, in the end tags it writes, and then they are ended in its
/// record too. Left to the browser, the paragraph's own end tag, written later, would find no
/// paragraph, and every end tag after it would be read against a different set of open
/// elements than the one the filter wrote it for.
fn paragraph_ended_by(open: &[usize], name: &str) -> usize {
    if !ENDS_A_PARAGRAPH.contains(&name) {
        return 0;
    }
    open.iter()
        .rev()
        .position(|place| HOLDING[*place] == "p")
        .map_or(0, |inside| inside + 1)
}

/// Where a part of a list or of a table stands among the elements the text has open, innermost
/// last: how many of the innermost end first, when the part has a place there. `Some(0)` for
/// every element that is no such part.
///
/// A part is written only right inside an element that holds such parts, as the filter's own
/// record of what is open has it: an item in a list, a term or its meaning in a list of terms,
/// a row in a table or in one of its sections, a cell in a row, a section or a caption in a
/// table. Where the innermost open element is a part that the new one would end in a browser
/// (an item by the next item, a cell by the next cell or row, a row by the next row or
/// section), the filter ends it first, by the end tags it writes itself, so that hand-typed
/// lists and tables with their end tags left out keep every item.
///
/// A browser attaches a part to whatever list or table is open where it meets one, and ends
/// open parts of its own accord when the next arrives. Written anywhere else, a part could be
/// read as the page's: the next item of the list a page printed the text in, the next cell or
/// row of its table. Written only where the filter's record and a browser's agree on what the
/// part's parent is, it is the text's own.
fn place_of_part(open: &[usize], name: &str) -> Option<usize> {
    // What the new part ends, innermost first, and what must then be right above it.
    let (ends, holders): (&[&[&str]], &[&str]) = match name {
        "li" => (&[&["li"]], &["ol", "ul"]),
        "dd" | "dt" => (&[&["dd", "dt"]], &["dl"]),
        "td" | "th" => (&[&["td", "th"]], &["tr"]),
        "tr" => (&[&["td", "th"], &["tr"]], &["table", "tbody", "tfoot", "thead"]),
        "caption" | "tbody" | "tfoot" | "thead" => (
            &[&["td", "th"], &["tr"], &["caption", "tbody", "tfoot", "thead"]],
            &["table"],
        ),
        // A browser ends an open heading when the next heading starts right inside it. Left to
        // the browser, the first one's end tag, written later, would end whatever heading is
        // open by then, and every list and table opened since with it.
        heading if HEADINGS.contains(&heading) => {
            let in_a_heading = open
                .last()
                .is_some_and(|innermost| HEADINGS.contains(&HOLDING[*innermost]));
            return Some(usize::from(in_a_heading));
        }
        _ => return Some(0),
    };
    let above = |ended: usize| open.len().checked_sub(ended + 1).map(|at| HOLDING[open[at]]);
    let mut ended = 0;
    for kinds in ends {
        if above(ended).is_some_and(|innermost| kinds.contains(&innermost)) {
            ended += 1;
        }
    }

    above(ended)
        .is_some_and(|holder| holders.contains(&holder))
        .then_some(ended)
}

/// Whether `name` is a part of a table: the one kind of element written right inside a table,
/// a section or a row.
fn stands_in_a_table(name: &str) -> bool {
    matches!(name, "caption" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr")
}

/// Whether the innermost open element takes a table's parts and nothing else.
fn inside_a_table(open: &[usize]) -> bool {
    open.last()
        .is_some_and(|innermost| TABLE_INSIDES.contains(&HOLDING[*innermost]))
}

/// Elements that say nothing by themselves: a text made of these and of spaces is no text.
const SILENT: [&str; 26] = [
    "a",
    "aside",
    "b",
    "blockquote",
    "br",
    "code",
    "div",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "i",
    "li",
    "ol",
    "p",
    "pre",
    "s",
    "span",
    "strong",
    "sub",
    "sup",
    "u",
    "ul",
];

/// Where a link may lead: these, or an address on the site itself.
const LINK_SCHEMES: [&str; 4] = ["http", "https", "mailto", "tel"];

/// Where a picture may come from: these, or an address on the site itself.
const PICTURE_SCHEMES: [&str; 2] = ["http", "https"];

fn is_space(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

/// One piece of a text, in the order they stand in it.
enum Piece<'a> {
    /// Text between tags. It holds no `<`.
    Text(&'a str),
    /// A `<` that begins no tag: a browser shows it.
    Less,
    /// A tag. `name` is as typed; `rest` is what stands between the name and the closing `>`.
    Tag {
        name: &'a str,
        closing: bool,
        rest: &'a str,
    },
}

/// Goes through a text once and hands out its pieces. `at` only ever grows.
struct Pieces<'a> {
    text: &'a str,
    at: usize,
    /// Whether the text ended inside something a `<` began: a tag, one of its values, a
    /// comment, the `<` itself, or (where the [reading](Pieces::reading) passes over it) the
    /// content of an element whose content is no markup. Known once the last piece has been
    /// handed out.
    unended: bool,
    /// Where the last `<` that was read stands: once the text has [ended inside
    /// something](Pieces::unended), that is where the unfinished thing began.
    began: usize,
    reading: Reading,
}

/// What the reader makes of the content of a `<script>`, a `<style>` and the like.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// Markup, like everything else: the filter's reading. It writes none of those elements, and
    /// shows what stood in one as text.
    Filter,
    /// No markup: it is passed over up to the element's own end tag ([`content_of`]), as a
    /// browser does in HTML.
    Html,
    /// Markup, and a `<![CDATA[` is passed over to its `]]>`: as a browser does inside an
    /// `<svg>` or a `<math>`.
    Picture,
}

/// How a browser reads what stands inside an element, for the elements whose content it doesn't
/// read as markup. The names are the ones the HTML standard's tree construction switches the
/// tokenizer for, in a body and in a head ("in body" and "in head" insertion modes).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Content {
    /// Text up to the element's own end tag: `title` and `textarea` (RCDATA), `style`, `xmp`,
    /// `iframe`, `noembed`, `noframes`, and `noscript` where scripts run (RAWTEXT).
    Text,
    /// A script: text up to `</script`, but for what stands between `<!--` and `-->`, where a
    /// `<script` hides the next `</script`.
    Script,
    /// `plaintext`: everything after it, to the end.
    Rest,
}

/// The names [`content_of`] knows, in order.
const UNREAD: [(&str, Content); 10] = [
    ("iframe", Content::Text),
    ("noembed", Content::Text),
    ("noframes", Content::Text),
    ("noscript", Content::Text),
    ("plaintext", Content::Rest),
    ("script", Content::Script),
    ("style", Content::Text),
    ("textarea", Content::Text),
    ("title", Content::Text),
    ("xmp", Content::Text),
];

/// How a browser reads the content of the element `name`, when it is one whose content is no
/// markup.
fn content_of(name: &str) -> Option<Content> {
    UNREAD
        .iter()
        .find(|(unread, _)| name.eq_ignore_ascii_case(unread))
        .map(|(_, content)| *content)
}

/// Whether `</name` stands at `at`, with what ends a tag's name after it: a space, a `/` or a
/// `>`. Anything else there (the end of the text too) and a browser reads on.
fn ends_here(bytes: &[u8], at: usize, name: &str) -> bool {
    let after = at + 2 + name.len();
    bytes.get(at) == Some(&b'<')
        && bytes.get(at + 1) == Some(&b'/')
        && bytes
            .get(at + 2..after)
            .is_some_and(|typed| typed.eq_ignore_ascii_case(name.as_bytes()))
        && bytes
            .get(after)
            .is_some_and(|byte| is_space(*byte) || matches!(byte, b'/' | b'>'))
}

/// Where the end tag of the element `name` begins, from `from` on, for an element whose content
/// is text up to that tag.
fn end_of_text(bytes: &[u8], from: usize, name: &str) -> Option<usize> {
    (from..bytes.len()).find(|at| bytes[*at] == b'<' && ends_here(bytes, *at, name))
}

/// Where the `</script` that ends a script begins, from `from` on, as the HTML standard's
/// tokenizer finds it (its "script data" states). A `<!--` begins a stretch that `-->` ends;
/// inside it a `<script` begins one more, which the next `</script` ends in place of ending
/// the script.
fn end_of_script(bytes: &[u8], from: usize) -> Option<usize> {
    #[derive(PartialEq, Eq)]
    enum Within {
        Script,
        Comment,
        ScriptInComment,
    }
    let begins = |at: usize| {
        bytes
            .get(at + 1..at + 7)
            .is_some_and(|typed| typed.eq_ignore_ascii_case(b"script"))
            && bytes
                .get(at + 7)
                .is_some_and(|byte| is_space(*byte) || matches!(byte, b'/' | b'>'))
    };
    let mut within = Within::Script;
    // How many `-` stand right before `at`, inside a stretch a `<!--` began.
    let mut dashes = 0usize;
    let mut at = from;
    while at < bytes.len() {
        let byte = bytes[at];
        match within {
            Within::Script => {
                if byte == b'<' && ends_here(bytes, at, "script") {
                    return Some(at);
                }
                if bytes[at..].starts_with(b"<!--") {
                    within = Within::Comment;
                    dashes = 2;
                    at += 4;
                    continue;
                }
            }
            Within::Comment | Within::ScriptInComment => match byte {
                b'-' => dashes += 1,
                b'>' if dashes >= 2 => {
                    within = Within::Script;
                    dashes = 0;
                }
                b'<' => {
                    dashes = 0;
                    if within == Within::Comment {
                        if ends_here(bytes, at, "script") {
                            return Some(at);
                        }
                        if begins(at) {
                            within = Within::ScriptInComment;
                        }
                    } else if ends_here(bytes, at, "script") {
                        within = Within::Comment;
                    }
                }
                _ => dashes = 0,
            },
        }
        at += 1;
    }

    None
}

impl<'a> Pieces<'a> {
    fn of(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            unended: false,
            began: 0,
            reading: Reading::Filter,
        }
    }

    /// The pieces of `text`, read so.
    fn read(text: &'a str, reading: Reading) -> Self {
        Self {
            reading,
            ..Self::of(text)
        }
    }

    /// Moves past the content of the element `name`, whose start tag has just been read, when
    /// it is one whose content a browser doesn't read as markup: to its end tag, which is read
    /// next like any other, or to the end of the text, which then ended inside that element.
    fn past_the_content_of(&mut self, name: &str) {
        let bytes = self.text.as_bytes();
        let end = match content_of(name) {
            None => return,
            Some(Content::Text) => end_of_text(bytes, self.at, name),
            Some(Content::Script) => end_of_script(bytes, self.at),
            Some(Content::Rest) => None,
        };
        match end {
            Some(at) => self.at = at,
            None => {
                self.at = bytes.len();
                self.unended = true;
            }
        }
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.text.as_bytes().get(at).copied()
    }

    /// Moves to just after the next `>`, or to the end.
    fn past_the_next_close(&mut self) {
        let rest = &self.text.as_bytes()[self.at..];
        match rest.iter().position(|byte| *byte == b'>') {
            Some(found) => self.at += found + 1,
            None => {
                self.at = self.text.len();
                self.unended = true;
            }
        }
    }

    /// Moves past a comment whose `<!--` has been read, or to the end.
    fn past_the_comment(&mut self) {
        let bytes = self.text.as_bytes();
        // `<!-->` and `<!--->` are whole comments.
        if bytes.get(self.at) == Some(&b'>') {
            self.at += 1;
            return;
        }
        if bytes.get(self.at) == Some(&b'-') && bytes.get(self.at + 1) == Some(&b'>') {
            self.at += 2;
            return;
        }
        let mut at = self.at;
        while at < bytes.len() {
            if bytes[at] == b'-' && bytes.get(at + 1) == Some(&b'-') {
                match (bytes.get(at + 2), bytes.get(at + 3)) {
                    (Some(b'>'), _) => {
                        self.at = at + 3;
                        return;
                    }
                    (Some(b'!'), Some(b'>')) => {
                        self.at = at + 4;
                        return;
                    }
                    _ => {}
                }
            }
            at += 1;
        }
        self.at = bytes.len();
        self.unended = true;
    }

    /// Reads a tag whose name starts at `self.at`. `None` when the text ends inside it: a
    /// browser drops such a tag and everything in it, and so does this.
    fn tag(&mut self, closing: bool) -> Option<Piece<'a>> {
        let bytes = self.text.as_bytes();
        let start = self.at;
        while self.at < bytes.len() && !is_space(bytes[self.at]) && !matches!(bytes[self.at], b'/' | b'>') {
            self.at += 1;
        }
        let name = &self.text[start..self.at];
        let rest_from = self.at;
        let mut attributes = Attributes {
            text: self.text,
            at: self.at,
            ended: false,
        };
        while attributes.next().is_some() {}
        self.at = attributes.at;
        if !attributes.ended {
            self.unended = true;
            return None;
        }

        Some(Piece::Tag {
            name,
            closing,
            // Up to the `>` that ended it.
            rest: &self.text[rest_from..self.at - 1],
        })
    }
}

impl<'a> Iterator for Pieces<'a> {
    type Item = Piece<'a>;

    fn next(&mut self) -> Option<Piece<'a>> {
        loop {
            let bytes = self.text.as_bytes();
            if self.at >= bytes.len() {
                return None;
            }
            if bytes[self.at] != b'<' {
                let start = self.at;
                let rest = &bytes[start..];
                self.at = rest
                    .iter()
                    .position(|byte| *byte == b'<')
                    .map_or(bytes.len(), |found| start + found);
                return Some(Piece::Text(&self.text[start..self.at]));
            }
            self.began = self.at;
            match self.byte(self.at + 1) {
                Some(next) if next.is_ascii_alphabetic() => {
                    self.at += 1;
                    let tag = self.tag(false);
                    if self.reading == Reading::Html
                        && let Some(Piece::Tag { name, .. }) = &tag
                    {
                        self.past_the_content_of(name);
                    }
                    return tag;
                }
                Some(b'/') => match self.byte(self.at + 2) {
                    Some(next) if next.is_ascii_alphabetic() => {
                        self.at += 2;
                        return self.tag(true);
                    }
                    // `</>` is nothing at all.
                    Some(b'>') => self.at += 3,
                    // `</` at the very end is shown as it stands.
                    None => {
                        self.at += 1;
                        self.unended = true;
                        return Some(Piece::Less);
                    }
                    Some(_) => {
                        self.at += 2;
                        self.past_the_next_close();
                    }
                },
                Some(b'!') => {
                    if self.text[self.at..].starts_with("<!--") {
                        self.at += 4;
                        self.past_the_comment();
                    } else if self.reading == Reading::Picture && self.text[self.at..].starts_with("<![CDATA[") {
                        match self.text[self.at..].find("]]>") {
                            Some(end) => self.at += end + 3,
                            None => {
                                self.at = bytes.len();
                                self.unended = true;
                            }
                        }
                    } else {
                        self.at += 2;
                        self.past_the_next_close();
                    }
                }
                Some(b'?') => {
                    self.at += 2;
                    self.past_the_next_close();
                }
                after => {
                    self.at += 1;
                    // A `<` with nothing after it is one the next text could make a tag of.
                    self.unended |= after.is_none();
                    return Some(Piece::Less);
                }
            }
        }
    }
}

/// A tag's attributes as `(name, value)`, both as typed. `at` only ever grows. `ended` says
/// whether the tag's `>` was reached; when it wasn't, the text ended inside the tag.
struct Attributes<'a> {
    text: &'a str,
    at: usize,
    ended: bool,
}

impl<'a> Attributes<'a> {
    /// The attributes in `rest`, which a tag handed out as what stood before its `>`.
    fn of(rest: &'a str) -> Self {
        Self {
            text: rest,
            at: 0,
            ended: false,
        }
    }

    fn skip_spaces(&mut self) {
        let bytes = self.text.as_bytes();
        while self.at < bytes.len() && is_space(bytes[self.at]) {
            self.at += 1;
        }
    }
}

impl<'a> Iterator for Attributes<'a> {
    type Item = (&'a str, &'a str);

    fn next(&mut self) -> Option<(&'a str, &'a str)> {
        let bytes = self.text.as_bytes();
        loop {
            self.skip_spaces();
            match bytes.get(self.at) {
                None => return None,
                Some(b'>') => {
                    self.at += 1;
                    self.ended = true;
                    return None;
                }
                Some(b'/') => self.at += 1,
                Some(_) => break,
            }
        }
        // A name's first character is part of it whatever it is, an `=` too.
        let start = self.at;
        self.at += 1;
        while self.at < bytes.len() && !is_space(bytes[self.at]) && !matches!(bytes[self.at], b'/' | b'>' | b'=') {
            self.at += 1;
        }
        let name = &self.text[start..self.at];
        self.skip_spaces();
        // What has no value has an empty piece of the text, as all others have a piece of it.
        let none = &self.text[self.at..self.at];
        if bytes.get(self.at) != Some(&b'=') {
            return Some((name, none));
        }
        self.at += 1;
        self.skip_spaces();
        let value = match bytes.get(self.at) {
            Some(quote @ (b'"' | b'\'')) => {
                let from = self.at + 1;
                match bytes[from..].iter().position(|byte| byte == quote) {
                    Some(length) => {
                        self.at = from + length + 1;
                        &self.text[from..from + length]
                    }
                    // The quote is never closed: the tag runs to the end of the text.
                    None => {
                        self.at = bytes.len();
                        return None;
                    }
                }
            }
            Some(b'>') | None => none,
            Some(_) => {
                let from = self.at;
                while self.at < bytes.len() && !is_space(bytes[self.at]) && bytes[self.at] != b'>' {
                    self.at += 1;
                }
                &self.text[from..self.at]
            }
        };

        Some((name, value))
    }
}

/// How long a character reference at the start of `text` is, when there is one: `&name;`,
/// `&#123;` or `&#x1f;`. Only so far is looked as a reference can reach.
fn reference(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'&') {
        return None;
    }
    let (from, fits): (usize, fn(&u8) -> bool) = match (bytes.get(1), bytes.get(2)) {
        (Some(b'#'), Some(b'x' | b'X')) => (3, u8::is_ascii_hexdigit),
        (Some(b'#'), _) => (2, u8::is_ascii_digit),
        (Some(first), _) if first.is_ascii_alphabetic() => (1, u8::is_ascii_alphanumeric),
        _ => return None,
    };
    let length = bytes[from..].iter().take(32).take_while(|byte| fits(byte)).count();
    (length > 0 && bytes.get(from + length) == Some(&b';')).then_some(from + length + 1)
}

/// Writes text that stood between tags, or inside an attribute that is only ever read as text
/// (`quoted`). A reference stays a reference; any other `&`, every `<` and `>`, and inside an
/// attribute every `"`, is written as one.
fn write_text(out: &mut String, text: &str, quoted: bool) {
    let mut from = 0;
    for (at, byte) in text.bytes().enumerate() {
        let entity = match byte {
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' if quoted => "&quot;",
            b'&' if reference(&text[at..]).is_none() => "&amp;",
            _ => continue,
        };
        out.push_str(&text[from..at]);
        out.push_str(entity);
        from = at + 1;
    }
    out.push_str(&text[from..]);
}

/// Writes a value the filter has read for itself, with nothing left for a browser to read
/// again: every `&` is written as an entity, so what a browser decodes is the value as it is.
fn write_value(out: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

/// An address as a browser reads it out of an attribute, as far as the filter reads: numeric
/// references and the five named ones every writer uses. Any other reference stays as its
/// letters, and is written back so that a browser reads those letters too.
fn decoded(raw: &str) -> Cow<'_, str> {
    if !raw.contains('&') {
        return Cow::Borrowed(raw);
    }
    let mut out = String::with_capacity(raw.len());
    let mut at = 0;
    while at < raw.len() {
        let rest = &raw[at..];
        let Some(length) = reference(rest) else {
            let c = rest.chars().next().unwrap_or('\u{fffd}');
            out.push(c);
            at += c.len_utf8();
            continue;
        };
        let name = &rest[1..length - 1];
        let character = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name.strip_prefix('#').map(|digits| {
                let number = match digits.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => digits.parse::<u32>().ok(),
                };
                // A number that names no character is read as the replacement character.
                number.and_then(char::from_u32).unwrap_or('\u{fffd}')
            }),
        };
        match character {
            Some(character) => out.push(character),
            None => out.push_str(&rest[..length]),
        }
        at += length;
    }

    Cow::Owned(out)
}

/// The address a link or a picture may carry, or `None` when it may carry none of what was
/// typed. What comes back is what is written: the address a browser would go to, with the tabs
/// and line ends a browser drops already dropped.
fn address(raw: &str, schemes: &[&str]) -> Option<String> {
    let read: String = decoded(raw)
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let read = read.trim_matches(|c: char| c <= ' ');
    if read.is_empty() || read.chars().any(char::is_control) {
        return None;
    }
    // A `:` before any `/`, `?` or `#` may be read as the end of a scheme. Then what stands
    // before it has to be a scheme on the list, whatever a browser would make of it.
    let first = read.find([':', '/', '?', '#']);
    if let Some(colon) = first.filter(|at| read[*at..].starts_with(':')) {
        let scheme = &read[..colon];
        if !schemes.iter().any(|known| scheme.eq_ignore_ascii_case(known)) {
            return None;
        }
    }

    Some(read.to_owned())
}

/// The side a `style` aligns its text to, when it names one. Nothing else of a style is kept.
fn alignment(style: &str) -> Option<&'static str> {
    style.split(';').find_map(|rule| {
        let (property, value) = rule.split_once(':')?;
        if !property.trim().eq_ignore_ascii_case("text-align") {
            return None;
        }
        let value = value.trim();
        ["left", "center", "right", "justify"]
            .into_iter()
            .find(|side| value.eq_ignore_ascii_case(side))
    })
}

/// How a picture may be aligned, as WordPress names it.
const ALIGNMENTS: [&str; 4] = ["alignleft", "aligncenter", "alignright", "alignnone"];

/// Which of its sizes a picture is shown in, as WordPress names it.
const SIZES: [&str; 4] = ["size-thumbnail", "size-medium", "size-large", "size-full"];

/// The most classes read of one element. Nothing the editor writes has more than three.
const MAX_CLASSES: usize = 16;

/// The classes typed for one element, each as it was typed.
fn typed_classes(typed: &str) -> impl Iterator<Item = &str> {
    typed
        .split(|c: char| c.is_ascii_whitespace())
        .filter(|class| !class.is_empty())
        .take(MAX_CLASSES)
}

/// What a note may be more closely.
const NOTE_KINDS: [&str; 2] = ["is-tip", "is-warning"];

/// The classes of a note: `note`, and which kind of one. Without the first the kinds say nothing.
fn note_classes(typed: &str) -> String {
    if !typed_classes(typed).any(|class| class == "note") {
        return String::new();
    }
    let kind = typed_classes(typed).find(|class| NOTE_KINDS.contains(class));

    kind.map_or_else(|| "note".to_owned(), |kind| format!("note {kind}"))
}

/// Whether `class` names the language of a code sample: `language-rust`, as HTML's own standard
/// does and every script that colours code reads it. The name is one of small letters, digits
/// and what stands in names like `c++`, `c#`, `objective-c` and `asp.net`.
fn is_language(class: &str) -> bool {
    class.strip_prefix("language-").is_some_and(|name| {
        name.len() <= 32
            && name.starts_with(|first: char| first.is_ascii_lowercase() || first.is_ascii_digit())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"+#._-".contains(&byte))
    })
}

/// The classes the element `name` may carry of those `typed`, written out; `within` is the
/// element it stands right inside. Each of these names means something on its own element and is
/// written on no other: a picture's ([`picture_classes`]), a note's, `code` on a figure that holds
/// a code sample and its file's name, and the sample's language on the `code` in its `pre`.
fn classes(name: &str, within: Option<&str>, typed: &str) -> String {
    match (name, within) {
        ("img", _) => picture_classes(typed),
        ("aside", _) => note_classes(typed),
        ("figure", _) if typed_classes(typed).any(|class| class == "code") => "code".to_owned(),
        ("code", Some("pre")) => typed_classes(typed)
            .find(|class| is_language(class))
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    }
}

/// The classes a picture may carry, written out: how it is aligned, which size it is, and
/// which record of the library it is (`wp-image-12`). One of each at most, the first typed,
/// always in that order, and nothing else: a class is a hook for a page's styles and scripts,
/// so no name but these is ever written.
///
/// Each name is compared as it was typed, to the letter. An entity in it, or other capitals,
/// makes it some other name, which is left out.
fn picture_classes(typed: &str) -> String {
    let (mut alignment, mut size, mut record) = (None, None, None);
    for class in typed_classes(typed) {
        if let Some(known) = ALIGNMENTS.iter().find(|known| **known == class) {
            alignment.get_or_insert(*known);
        } else if let Some(known) = SIZES.iter().find(|known| **known == class) {
            size.get_or_insert(*known);
        } else if let Some(id) = class.strip_prefix("wp-image-")
            && !id.is_empty()
            && id.len() <= 18
            && id.bytes().all(|byte| byte.is_ascii_digit())
        {
            record.get_or_insert(id);
        }
    }
    let mut written = String::new();
    for class in [alignment, size].into_iter().flatten() {
        if !written.is_empty() {
            written.push(' ');
        }
        written.push_str(class);
    }
    if let Some(id) = record {
        if !written.is_empty() {
            written.push(' ');
        }
        written.push_str("wp-image-");
        written.push_str(id);
    }

    written
}

/// The cells a header cell may say it is for.
const SCOPES: [&str; 4] = ["col", "row", "colgroup", "rowgroup"];

/// A whole number of one to `digits` digits, as typed.
fn number(value: &str, digits: usize) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty() && value.len() <= digits && value.bytes().all(|byte| byte.is_ascii_digit())).then_some(value)
}

/// What a tag may carry, read in one pass over its attributes: of each name the first value
/// typed, as a browser takes the first of two.
#[derive(Default)]
struct Carried<'a> {
    href: Option<&'a str>,
    target: Option<&'a str>,
    src: Option<&'a str>,
    alt: Option<&'a str>,
    width: Option<&'a str>,
    height: Option<&'a str>,
    colspan: Option<&'a str>,
    rowspan: Option<&'a str>,
    scope: Option<&'a str>,
    title: Option<&'a str>,
    style: Option<&'a str>,
    class: Option<&'a str>,
}

impl<'a> Carried<'a> {
    fn of(rest: &'a str) -> Self {
        let mut carried = Self::default();
        for (name, value) in Attributes::of(rest) {
            // No name the filter knows is longer than this, and a long one isn't lowercased.
            if name.len() > 8 {
                continue;
            }
            let slot = match name.to_ascii_lowercase().as_str() {
                "href" => &mut carried.href,
                "target" => &mut carried.target,
                "src" => &mut carried.src,
                "alt" => &mut carried.alt,
                "width" => &mut carried.width,
                "height" => &mut carried.height,
                "colspan" => &mut carried.colspan,
                "rowspan" => &mut carried.rowspan,
                "scope" => &mut carried.scope,
                "title" => &mut carried.title,
                "style" => &mut carried.style,
                "class" => &mut carried.class,
                _ => continue,
            };
            slot.get_or_insert(value);
        }

        carried
    }
}

fn write_number(out: &mut String, name: &str, value: Option<&str>, digits: usize) {
    if let Some(value) = value.and_then(|value| number(value, digits)) {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        out.push_str(value);
        out.push('"');
    }
}

/// Writes the opening tag of `name`, right inside the element `within`, with what it may carry of
/// `rest`. `false` when the element is left out altogether: a picture with no address it may have.
fn write_open(out: &mut String, name: &str, within: Option<&str>, rest: &str) -> bool {
    let carried = Carried::of(rest);
    let from = out.len();
    out.push('<');
    out.push_str(name);
    if let Some(typed) = carried.class {
        let classes = classes(name, within, typed);
        if !classes.is_empty() {
            out.push_str(" class=\"");
            out.push_str(&classes);
            out.push('"');
        }
    }
    match name {
        "a" => {
            if let Some(href) = carried.href.and_then(|raw| address(raw, &LINK_SCHEMES)) {
                out.push_str(" href=\"");
                write_value(out, &href);
                out.push('"');
            }
            if carried
                .target
                .is_some_and(|target| target.trim().eq_ignore_ascii_case("_blank"))
            {
                out.push_str(" target=\"_blank\"");
            }
            out.push_str(" rel=\"noopener noreferrer\"");
        }
        "img" => {
            let Some(src) = carried.src.and_then(|raw| address(raw, &PICTURE_SCHEMES)) else {
                out.truncate(from);
                return false;
            };
            out.push_str(" src=\"");
            write_value(out, &src);
            out.push_str("\" alt=\"");
            write_text(out, carried.alt.unwrap_or_default(), true);
            out.push('"');
            write_number(out, "width", carried.width, 5);
            write_number(out, "height", carried.height, 5);
        }
        "td" | "th" => {
            write_number(out, "colspan", carried.colspan, 2);
            write_number(out, "rowspan", carried.rowspan, 2);
            if name == "th"
                && let Some(typed) = carried.scope.map(str::trim)
                && let Some(scope) = SCOPES.iter().find(|scope| typed.eq_ignore_ascii_case(scope))
            {
                out.push_str(" scope=\"");
                out.push_str(scope);
                out.push('"');
            }
        }
        _ => {}
    }
    if matches!(name, "a" | "abbr" | "img")
        && let Some(title) = carried.title
    {
        out.push_str(" title=\"");
        write_text(out, title, true);
        out.push('"');
    }
    if matches!(
        name,
        "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "td" | "th" | "li"
    ) && let Some(side) = carried.style.and_then(alignment)
    {
        out.push_str(" style=\"text-align: ");
        out.push_str(side);
        out.push_str(";\"");
    }
    out.push('>');

    true
}

/// HTML that is safe to show, made of what `html` says.
///
/// Kept: paragraphs, headings, lists, quotes, notes, tables, links, pictures by address, and the
/// usual ways to mark words. Of attributes: a link's address, title and `target="_blank"`; a
/// picture's address, text and size; a cell's span and which cells a header cell is for; and
/// which side a block's text is aligned to. Of classes, each on its own element and nowhere else:
/// how a picture is aligned, which of its sizes it is and which record of the library it is;
/// `note`, `is-tip` and `is-warning` on an `<aside>`; `code` on a `<figure>`; and
/// `language-…` on the `<code>` right inside a `<pre>`. Everything else is left out, and the text
/// inside a tag that is left out stays, as in WordPress: a script's source is shown as text, and
/// never run.
///
/// ```
/// use otwdesign_admin::filter_html;
///
/// let typed = r#"<aside class="note is-tip big" onclick="run()"><p>Try <b>this</b>.</p></aside><script>run()</script>"#;
/// assert_eq!(
///     filter_html(typed),
///     r#"<aside class="note is-tip"><p>Try <b>this</b>.</p></aside>run()"#
/// );
/// ```
///
/// The work is one pass over `html` and the answer is at most a few times as long, so this is
/// safe to call on text of any size from anyone.
#[must_use]
pub fn filter_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + html.len() / 8);
    // The elements open now, innermost last, as places in `HOLDING`.
    let mut open: Vec<usize> = Vec::new();
    // How many of each are open, and how many of each were left out for want of room.
    let mut opened = [0usize; HOLDING.len()];
    let mut left_out = [0usize; HOLDING.len()];
    for piece in Pieces::of(html) {
        match piece {
            Piece::Text(text) => write_text(&mut out, text, false),
            Piece::Less => out.push_str("&lt;"),
            Piece::Tag { name, closing, rest } => {
                // No name on the lists is longer than this, and a long one isn't lowercased.
                if name.len() > 10 {
                    continue;
                }
                let name = name.to_ascii_lowercase();
                if let Some(alone) = ALONE.iter().find(|alone| **alone == name) {
                    if !closing && !inside_a_table(&open) {
                        for _ in 0..paragraph_ended_by(&open, alone) {
                            end_innermost(&mut out, &mut open, &mut opened);
                        }
                        write_open(&mut out, alone, None, rest);
                    }
                    continue;
                }
                let Ok(place) = HOLDING.binary_search(&name.as_str()) else {
                    continue;
                };
                if !closing {
                    // A part of a list or of a table that has no place where it was typed is
                    // left out, and so is anything but a part right inside a table, a section
                    // or a row. Its text stays, and its end tag, when one comes, ends nothing.
                    let name = HOLDING[place];
                    // What a browser would end of its own accord when this one starts: an open
                    // paragraph, and then the part or the heading it stands right inside.
                    let paragraph = paragraph_ended_by(&open, name);
                    let left = &open[..open.len() - paragraph];
                    let part = place_of_part(left, name);
                    let fits = match part {
                        // A link inside a link is none in HTML: a browser ends the first one
                        // where the second starts, wherever it stands.
                        Some(0) if name == "a" && opened[place] > 0 => false,
                        Some(0) => !inside_a_table(left) || stands_in_a_table(name),
                        Some(_) => true,
                        None => false,
                    };
                    if !fits {
                        left_out[place] += 1;
                        continue;
                    }
                    // They are ended here, in the filter's own words.
                    for _ in 0..paragraph + part.unwrap_or_default() {
                        end_innermost(&mut out, &mut open, &mut opened);
                    }
                    let within = open.last().map(|innermost| HOLDING[*innermost]);
                    if open.len() == MAX_OPEN {
                        left_out[place] += 1;
                    } else if write_open(&mut out, name, within, rest) {
                        open.push(place);
                        opened[place] += 1;
                    }
                } else if left_out[place] > 0 {
                    left_out[place] -= 1;
                } else if opened[place] > 0 {
                    // Whatever was opened inside it and not closed is closed with it.
                    while let Some(inner) = open.pop() {
                        out.push_str("</");
                        out.push_str(HOLDING[inner]);
                        out.push('>');
                        opened[inner] -= 1;
                        if inner == place {
                            break;
                        }
                    }
                }
            }
        }
    }
    while let Some(inner) = open.pop() {
        out.push_str("</");
        out.push_str(HOLDING[inner]);
        out.push('>');
    }

    out
}

/// Writes the end of the innermost open element, and takes it out of the record.
fn end_innermost(out: &mut String, open: &mut Vec<usize>, opened: &mut [usize; HOLDING.len()]) {
    if let Some(inner) = open.pop() {
        out.push_str("</");
        out.push_str(HOLDING[inner]);
        out.push('>');
        opened[inner] -= 1;
    }
}

/// Whether `text` is white space and nothing else: Unicode's white space, written as itself, as
/// a numbered reference (`&#160;`, `&#x00A0;`: read by the filter's own [`decoded`]) or as
/// `&nbsp;`, the one name here that is a space.
///
/// Nothing more is promised. A character that shows nothing and is not white space, a
/// zero-width space or a blank braille pattern, is text; so is a named reference the filter
/// doesn't read, which it writes out as the text it is. And two things Unicode calls white
/// space are text here, because a browser draws them: the ogham space mark, which is a stroke,
/// and a reference to one of the numbers 128 to 159, which HTML reads as Windows-1252 (`&#133;`
/// is an ellipsis to every browser, whatever character the number names).
fn is_spaces(text: &str) -> bool {
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let length = match reference(rest) {
            Some(length) if &rest[..length] == "&nbsp;" => length,
            Some(length) => {
                // One reference is one character when the decoder reads it, and itself when not.
                let read = decoded(&rest[..length]);
                let mut characters = read.chars();
                let (Some(one), None) = (characters.next(), characters.next()) else {
                    return false;
                };
                if !shows_nothing(one) || ('\u{80}'..='\u{9f}').contains(&one) {
                    return false;
                }
                length
            }
            None if shows_nothing(first) => first.len_utf8(),
            None => return false,
        };
        rest = &rest[length..];
    }

    true
}

/// Whether `character` is white space a browser draws nothing for.
fn shows_nothing(character: char) -> bool {
    character.is_whitespace() && character != '\u{1680}'
}

/// Whether `html` ends unfinished, as a browser reads it: inside something a `<` began (a tag,
/// one of its attributes or values, a comment, or a `<` with nothing after it), or inside the
/// content of an element whose content a browser doesn't read as markup (`script`, `style`,
/// `textarea`, `title`, `xmp`, `iframe`, `noembed`, `noframes`, `noscript`, `plaintext`). It is
/// read by the filter's own reader, the one [`filter_html`] writes from, which for this passes
/// over the content of those elements as a browser does.
///
/// It is what a text looks like that a database cut short. MySQL and MariaDB outside strict mode
/// store the beginning of a text that doesn't fit its column, and a formatted text cut inside a
/// tag, or inside a style or a script, leaves it open on the page: whatever the page prints next
/// is read as part of it, and someone's next text can finish it with a handler of their own.
/// Whoever stores a formatted text checks what was stored when it is written
/// ([`stored_as_written`](crate::stored_as_written)); this is for the texts that were stored
/// before anything checked, and for a package's own look through its tables. A text that ends
/// so is not safe to print in front of anything else, whoever wrote it. Nothing here mends one:
/// a person finishes it, or takes out what stands at its end.
///
/// Whether the content of such an element is markup rests, in a browser, on where the element
/// stands: inside an `<svg>` or a `<math>` it is, and a `<template>`, a `<select>` or a
/// `<frameset>` makes nothing of some of those elements. This doesn't work that out. A text with
/// one of the five in it is read both ways, and is said to end unfinished when it does in
/// either: **so a whole text with such an element in it can be named too**, and a yes is for a
/// person to look at, never a reason to change a text by.
///
/// One pass over `html` of any size, or two.
#[must_use]
pub fn ends_inside_a_tag(html: &str) -> bool {
    let read = End::of(html, Reading::Html);

    read.open.is_some() || (read.in_two_ways && End::of(html, Reading::Picture).open.is_some())
}

/// One piece of a text in HTML, in the order they stand in it: see [`read_html`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HtmlPiece<'a> {
    /// Text between tags, as it is written: an `&amp;` is still one. There is no `<` in it, so any number of these printed one
    /// behind the other make no tag: a `<` that begins none is handed out as `&lt;`, a piece of its own.
    Text(&'a str),
    /// Where an element begins: `<h2 class="lead">`.
    Start(HtmlTag<'a>),
    /// Where one ends, with the name that is written there: `</h2>`.
    End(&'a str),
}

/// A tag that begins an element: see [`HtmlPiece::Start`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HtmlTag<'a> {
    name: &'a str,
    rest: &'a str,
}

impl<'a> HtmlTag<'a> {
    /// The element's name as it is written, in small letters or others.
    #[must_use]
    pub const fn name(&self) -> &'a str {
        self.name
    }

    /// Whether it begins an element of this name, in whatever letters it is written.
    #[must_use]
    pub fn is(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }

    /// Its attributes, each with its value as it is written, without the quotes: an `&amp;` in it is still one. An attribute
    /// without a value has an empty one. Of two with one name a browser takes the first.
    pub fn attributes(&self) -> impl Iterator<Item = (&'a str, &'a str)> + use<'a> {
        Attributes::of(self.rest)
    }

    /// What is written for the attribute `name`.
    #[must_use]
    pub fn attribute(&self, name: &str) -> Option<&'a str> {
        self.attributes()
            .find(|(written, _)| written.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }
}

/// What a text in HTML is made of, as a browser reads it: its tags, and the text between them. It is the reader
/// [`filter_html`] is built on.
///
/// A page that looks for the headings of a text, that wants its words without the tags or that writes addresses anew reads it
/// with this, and not with a search for `<h2`: that is found in a comment, in a script and in the `alt` of a picture too.
///
/// ```
/// use otwdesign_admin::{HtmlPiece, read_html};
///
/// let html = "<h2>Why?</h2><!-- <h2>No</h2> --><p title='<h2>'>Because &amp; so.</p>";
/// let words: String = read_html(html)
///     .filter_map(|piece| match piece {
///         HtmlPiece::Text(text) => Some(text),
///         _ => None,
///     })
///     .collect();
///
/// assert_eq!(words, "Why?Because &amp; so.");
/// ```
///
/// Comments are left out, and so is what stands inside a `<script>`, a `<style>`, a `<textarea>` and the other elements whose
/// content is no markup. So is a tag that the text ends in.
///
/// Names, values and texts are pieces of `html` itself, so where one stands can be told by where it begins. That holds for the
/// empty value of an attribute without one too, and not for the `&lt;` that stands for a `<` by itself. It builds nothing and
/// filters nothing: what it reads may have any tag and any attribute. Inside an `<svg>`, a `<math>`, a `<template>`, a
/// `<select>` or a `<frameset>` a browser reads a few elements by other rules, which this doesn't know.
#[must_use = "it reads as it is asked"]
pub fn read_html(html: &str) -> impl Iterator<Item = HtmlPiece<'_>> {
    Pieces::read(html, Reading::Html).map(|piece| match piece {
        Piece::Text(text) => HtmlPiece::Text(text),
        Piece::Less => HtmlPiece::Text("&lt;"),
        Piece::Tag {
            name, closing: true, ..
        } => HtmlPiece::End(name),
        Piece::Tag { name, rest, .. } => HtmlPiece::Start(HtmlTag { name, rest }),
    })
}

/// The elements inside which a browser doesn't switch to [reading a content as no
/// markup](Reading::Html) at each start tag it otherwise does so at: in the standard's tree
/// construction, foreign content, a template's own insertion modes, a select's, a frameset's.
const READ_IN_TWO_WAYS: [&str; 5] = ["frameset", "math", "select", "svg", "template"];

/// What a reading of a text says of its end.
struct End<'a> {
    /// The thing the text ends inside, from its `<` on, when it ends unfinished.
    open: Option<&'a str>,
    /// Whether one of [`READ_IN_TWO_WAYS`] stands in the text, as a start tag that is finished
    /// and has that very name. Read [as HTML](Reading::Html), everything in front of the first
    /// one is read as a browser reads it, so the first one is found where a browser finds it,
    /// and a text without one is read to its end as a browser reads it. A name inside a
    /// comment, a value or a script is no element, and neither is `<svg-icon>`.
    in_two_ways: bool,
}

impl<'a> End<'a> {
    fn of(html: &'a str, reading: Reading) -> Self {
        let mut pieces = Pieces::read(html, reading);
        let mut in_two_ways = false;
        for piece in pieces.by_ref() {
            if let Piece::Tag {
                name, closing: false, ..
            } = piece
            {
                in_two_ways |= READ_IN_TWO_WAYS.iter().any(|odd| name.eq_ignore_ascii_case(odd));
            }
        }

        Self {
            open: pieces.unended.then(|| &html[pieces.began..]),
            in_two_ways,
        }
    }
}

/// The thing `html` certainly ends inside, from its `<` on, and `None` for a text that ends
/// finished. Certain is a text with none of [`READ_IN_TWO_WAYS`] in it: it is read here as every
/// browser reads it (held against Chromium, WebKit and Firefox on some 143,000 texts: no
/// difference). A text that has one is refused where someone types it; so a text with one of
/// those elements in it, which can't be judged for certain, is none.
pub(crate) fn left_open(html: &str) -> Option<&str> {
    let read = End::of(html, Reading::Html);

    read.open.filter(|_| !read.in_two_ways)
}

/// Whether `html` says nothing: no text but spaces, and no element that shows something by
/// itself. One pass, on any HTML, the unfiltered kind too.
pub(crate) fn blank(html: &str) -> bool {
    Pieces::of(html).all(|piece| match piece {
        Piece::Text(text) => is_spaces(text),
        Piece::Less => false,
        Piece::Tag { name, .. } => name.len() <= 10 && SILENT.contains(&name.to_ascii_lowercase().as_str()),
    })
}

/// Whether `html` is nothing even to someone who writes any HTML: it says nothing ([`blank`])
/// and none of its tags carries anything. An empty paragraph is what an editor leaves in an
/// empty text. An empty element with a name, a class or anything else written on it is there
/// for a script or a stylesheet to fill, or to be linked to, and whoever may write any HTML
/// wrote it on purpose.
pub(crate) fn bare(html: &str) -> bool {
    Pieces::of(html).all(|piece| match piece {
        Piece::Text(text) => is_spaces(text),
        Piece::Less => false,
        Piece::Tag { name, rest, .. } => {
            name.len() <= 10
                && SILENT.contains(&name.to_ascii_lowercase().as_str())
                && rest.trim_matches(|c: char| c.is_whitespace() || c == '/').is_empty()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_handed_out_as_a_browser_reads_it() {
        let html = "<H2 class=lead ID='a&amp;b' hidden>Why &amp; how</H2><!-- <h2>No</h2> --><p title=\"<h2>\">2 < 3\
                    <script>document.write('<h2>No</h2>')</script><br/>Done</p ><h3";
        let mut said = Vec::new();
        for piece in read_html(html) {
            said.push(match piece {
                HtmlPiece::Text(text) => text.to_owned(),
                HtmlPiece::Start(tag) => format!("<{} {:?}>", tag.name(), tag.attributes().collect::<Vec<_>>()),
                HtmlPiece::End(name) => format!("</{name}>"),
            });
        }

        assert_eq!(
            said,
            [
                r#"<H2 [("class", "lead"), ("ID", "a&amp;b"), ("hidden", "")]>"#,
                "Why &amp; how",
                "</H2>",
                r#"<p [("title", "<h2>")]>"#,
                "2 ",
                "&lt;",
                " 3",
                "<script []>",
                "</script>",
                "<br []>",
                "Done",
                "</p>",
            ]
        );
    }

    #[test]
    fn a_tag_says_what_it_is_and_the_first_of_two_attributes() {
        let Some(HtmlPiece::Start(tag)) = read_html("<h2 id=one Id=two>").next() else {
            panic!("a tag");
        };

        assert!(tag.is("h2") && tag.is("H2") && !tag.is("h"));
        assert_eq!(tag.attribute("ID"), Some("one"));
        assert_eq!(tag.attribute("class"), None);
    }

    #[test]
    fn words_without_their_tags_never_make_a_tag() {
        for html in [
            "<<b>script>alert(1)</script>",
            "<<i></i>img src=x onerror=alert(1)>",
            "<",
            "</",
            "a <<<b>b</b>",
        ] {
            let words: String = read_html(html)
                .filter_map(|piece| match piece {
                    HtmlPiece::Text(text) => Some(text),
                    _ => None,
                })
                .collect();
            assert!(!words.contains('<'), "{html}: {words}");
        }
    }

    #[test]
    fn names_values_and_texts_are_pieces_of_the_text_itself() {
        let html = "<p>x</p><a href=\"/about\" download title='' rel= >y</a><video controls></video>";
        for piece in read_html(html) {
            let parts = match piece {
                HtmlPiece::Text(part) | HtmlPiece::End(part) => vec![part],
                HtmlPiece::Start(tag) => tag.attributes().fold(vec![tag.name()], |parts, (name, value)| {
                    [parts, vec![name, value]].concat()
                }),
            };
            for part in parts {
                let begins = (part.as_ptr() as usize).checked_sub(html.as_ptr() as usize);
                let there = begins.and_then(|begins| html.get(begins..begins + part.len()));
                assert_eq!(there, Some(part), "{piece:?}");
            }
        }
    }

    #[test]
    fn the_lists_are_in_order_and_share_nothing() {
        assert!(HOLDING.is_sorted(), "HOLDING is searched by halves");
        assert!(SILENT.is_sorted());
        assert!(HOLDING.iter().chain(&ALONE).chain(&SILENT).all(|name| name.len() <= 10));
        for name in ALONE {
            assert!(!HOLDING.contains(&name), "{name}");
        }
        // Nothing whose inside a browser reads by other rules than text and tags.
        for name in [
            "script",
            "style",
            "textarea",
            "title",
            "xmp",
            "iframe",
            "noembed",
            "noframes",
            "noscript",
            "plaintext",
            "svg",
            "math",
            "template",
            "select",
            "option",
            "object",
            "embed",
            "form",
            "input",
            "button",
            "base",
            "link",
            "meta",
            "frame",
            "frameset",
            "applet",
            "video",
            "audio",
            "source",
            "col",
            "colgroup",
        ] {
            assert!(!HOLDING.contains(&name) && !ALONE.contains(&name), "{name}");
        }
    }

    /// What stands inside a style, a script and the like is no markup to a browser: a text cut
    /// there is unfinished, and one that ends them is not, whatever stood inside.
    #[test]
    fn a_text_that_ends_inside_a_style_or_a_script_ends_unfinished() {
        for (text, unfinished) in [
            ("<p>x</p><style>.lead{color:red}", true),
            ("<p>x</p><style>.lead{color:red}</style>", false),
            ("<p>x</p><STYLE type=\"a>b\">p{}</Style >", false),
            ("<style>.a{}</style", true),
            ("<style>.a{}</styles>", true),
            ("<style><!--</style>", false),
            ("<p>x</p><script>/* tracking", true),
            ("<script>if (a < b && c > d) alert(\"<p>\")</script>", false),
            ("<script>var a = \"<!--\";</script><p>y</p>", false),
            ("<script><!-- x --></script>", false),
            ("<script><!-- <script> </script>", true),
            ("<script><!-- <script> </script> --></script>", false),
            ("<script><!-- <script> </script></script>", false),
            ("<script><!--<scriptx></script>", false),
            ("<script><!--></script>", false),
            ("<script>a</scriptx>", true),
            ("<script>a</script x", true),
            ("<script>a</script x>", false),
            ("<script/>x", true),
            ("<p>x</p><textarea>", true),
            ("<textarea><p></textarea>", false),
            ("<textarea><!--</textarea>y", false),
            ("<p>x</p><title>", true),
            ("<title>a</TITLE >", false),
            ("<xmp><p></xmp>", false),
            ("<iframe><p>", true),
            ("<iframe><p></iframe>z", false),
            ("<noembed><b>", true),
            ("<noframes><b></noframes>", false),
            ("<noscript><p>", true),
            ("<noscript><p></noscript>z", false),
            ("<plaintext>x</plaintext>", true),
            ("<styles>.a{}", false),
        ] {
            assert_eq!(ends_inside_a_tag(text), unfinished, "{text}");
        }
        // The filter reads none of that: it writes none of those elements, and what it writes
        // ends finished.
        assert_eq!(filter_html("<style>p{color:red}"), "p{color:red}");
        assert_eq!(filter_html("<script>a<b>c"), "a<b>c</b>");
    }

    /// A whole text of any shape is refused by nobody and named by nothing, and neither is what the
    /// filter makes of it.
    #[test]
    fn a_whole_text_is_not_said_to_end_unfinished() {
        // Whole texts of every shape a filter and a person who writes any HTML can write.
        let long = "é".repeat(15_990);
        let whole = [
            "",
            " ",
            "plain words",
            "5 < 6 and 7 > 2",
            "a < ",
            "<p>One</p>\n",
            "  <p>spaces round it</p>  ",
            "<p class=\"lead\">Kept</p><script>if (a < b) { window.hit(\"</p>\") }</script>",
            "<script>var a = \"<!--\";</script><p>y</p>",
            "<script><!-- <script> </script> --></script>",
            "<style>p > a::before { content: \"<\" }</style><p>x</p>",
            "<textarea><p>not markup</textarea>",
            "<title>a < b</title>",
            "<!-- a note --><p>x</p><!---->",
            "<!-->x",
            "<a title=\"a > b < c\" href='/x?a=1&amp;b=<2>'>x</a>",
            "<![CDATA[ x < y ]]>",
            "<?php echo 1 ?>",
            "&lt;p&gt; &amp; &#60; &#x3c; &#6",
            "<p>a\u{0}NUL</p>",
            "\u{feff}<p>x</p>",
            "<p>\u{fffe}\u{ffff}\u{10ffff}</p>",
            "<p>e\u{301}\u{323}</p>",
            "<p>a\u{2028}b\u{2029}</p>",
            "<p>\u{200f}\u{202e}abc</p>",
            "<p>a\tb</p>\r\n<p>c</p>\r\n",
            "<p>\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}</p>",
            "<P CLASS=\"X\">Capitals</P>",
            "<p>\u{2003c}img src=x\u{2003e}</p>",
            long.as_str(),
        ];
        for text in whole {
            assert!(!ends_inside_a_tag(text), "{text:?}");
            assert!(left_open(text).is_none(), "{text:?}");
            let filtered = filter_html(text);
            assert!(
                !ends_inside_a_tag(&filtered) && left_open(&filtered).is_none(),
                "{text:?}"
            );
        }
        // The work goes with the size: half a million bytes of nothing but beginnings.
        for begins in ["<", "<a ", "<svg><style>", "<svg><![CDATA[>", "<script><!--", "<math>"] {
            let text = begins.repeat(500_000 / begins.len());
            let begun = std::time::Instant::now();
            std::hint::black_box(ends_inside_a_tag(&text));
            assert!(
                begun.elapsed() < std::time::Duration::from_secs(5),
                "{begins}: {:?}",
                begun.elapsed()
            );
        }
    }

    /// What is certain is refused where it is typed, and what may be is named for a person to look
    /// at. A text with a picture, a formula, a template, a select or a frameset in it is never
    /// certain: a browser reads some of what stands inside those another way. The first four are
    /// whole to every browser, and a save once cut them short.
    #[test]
    fn a_text_a_browser_could_read_two_ways_is_named_and_never_refused() {
        for whole in [
            "<svg viewBox=\"0 0 24 24\"><title><img alt=\"</title><b c='\"></title><circle r=\"4\"/></svg><p>x</p>",
            "<svg><noembed><p title=\"</noembed><b c='\">A caption</p></svg><p>x</p>",
            "<p>Before</p><svg data-icons=/img/><script href=\"/a.js\"/><circle r=\"1\"/></svg><p>The rest</p>",
            "<template><col><title></template><p>rest</p>",
            "<svg><title/><circle r=\"1\"/></svg><p>after the svg</p>",
            "<select><title>x</select><p>rest</p>",
            "<math><mi>x</mi><style/></math><p>after</p>",
        ] {
            assert!(left_open(whole).is_none(), "{whole}");
        }
        for open in [
            "<svg viewBox=\"0 0 9 9\"><style type=\"text/css\"><![CDATA[ .icon>.dot{fill:#c00} .icon>.ri",
            "<svg><text><![CDATA[ a > b",
            "<p>x</p><svg><path d=\"M0",
            "<SVG><circle r=\"1\"/></SVG><a href=\"/x",
            "<template><p title=\"",
            "<frameset><frame src=\"",
        ] {
            assert!(ends_inside_a_tag(open) && left_open(open).is_none(), "{open}");
        }
        for whole in [
            "<svg viewBox=\"0 0 1 1\"><title>t</title><path d=\"M0 0\"/></svg><p>x</p>",
            "<svg><style><![CDATA[ .a>.b{} ]]></style></svg><p>x</p>",
            "<select><option>a<option>b</select>",
        ] {
            assert!(!ends_inside_a_tag(whole), "{whole}");
        }
        // Without one of them the two answers are one; and a name in a comment, a value or a script,
        // a longer name, an end tag and an element that is itself the unfinished thing are none.
        for (text, open) in [
            ("<p>x</p><a href=\"/x", true),
            ("a <", true),
            ("<p>x</p><!-- to do", true),
            ("<p>x</p>", false),
            ("<svg-icon></svg-icon><a href=\"/x", true),
            ("<math-field></math-field><!-- x", true),
            ("<selection><a href=\"/x", true),
            ("<!-- <svg> --><a href=\"/x", true),
            ("<p title=\"<template>\">x</p><a href=\"/x", true),
            ("<script>var a = \"<select>\"</script><a href=\"/x", true),
            ("</svg><a href=\"/x", true),
            ("<p>x</p><svg width=\"1", true),
            ("<svg-icon></svg-icon><p>x</p>", false),
        ] {
            assert_eq!(
                (left_open(text).is_some(), ends_inside_a_tag(text)),
                (open, open),
                "{text}"
            );
        }
    }

    /// What a cut leaves: the text ends inside a tag, a value or a comment, or on the `<` that
    /// would have begun one. The next text a page prints is then read as part of it.
    #[test]
    fn a_text_that_ends_inside_a_tag_is_told_from_one_that_ends_between_them() {
        let whole = "<p>One</p><p><a href=\"/somewhere\" rel=\"noopener noreferrer\">read on</a></p>";
        assert!(!ends_inside_a_tag(whole));
        // Cut anywhere, it ends inside a tag exactly where a browser would be inside one.
        for cut in 0..=whole.len() {
            let text = &whole[..cut];
            let inside = match (text.rfind('<'), text.rfind('>')) {
                (Some(opened), Some(closed)) => opened > closed,
                (Some(_), None) => true,
                _ => false,
            };
            assert_eq!(ends_inside_a_tag(text), inside, "{text}");
            // Filtered again, what is left is whole: the unfinished tag is left out.
            assert!(!ends_inside_a_tag(&filter_html(text)), "{text}");
        }
        for (text, inside) in [
            ("", false),
            ("plain words", false),
            ("5 < 6", false),
            ("a <", true),
            ("a </", true),
            ("a <b", true),
            ("a </b", true),
            ("a <b>", false),
            ("<a href=\"/x", true),
            ("<a href='/x", true),
            ("<a href=/x", true),
            ("<a href=\"/x\"", true),
            ("<a title=\"a > b\">", false),
            ("<a title=\"a > b", true),
            ("<!-- a note", true),
            ("<!-- a note -->", false),
            ("<!-- a note --", true),
            ("<!", true),
            ("<!doctype html", true),
            ("<?php", true),
            ("</ a", true),
            ("</>", false),
            ("&lt;p", false),
            ("<p>&#6", false),
            ("< b", false),
        ] {
            assert_eq!(ends_inside_a_tag(text), inside, "{text}");
        }
    }

    #[test]
    fn what_an_editor_writes_is_kept() {
        for kept in [
            "<p>Hello <strong>there</strong>, <em>you</em>.</p>",
            "<h2>Heading</h2><p style=\"text-align: center;\">Centred</p>",
            "<ul><li>One</li><li>Two</li></ul><ol><li>First</li></ol>",
            "<blockquote><p>Quoted</p></blockquote><hr><pre>a  b</pre>",
            "<p><a href=\"https://example.com/?a=1&amp;b=2\" rel=\"noopener noreferrer\">link</a></p>",
            "<p>5 &lt; 6 &amp; 7 &gt; 2 &nbsp; &copy; &#8212; &#x2014;</p>",
            "<table><thead><tr><th colspan=\"2\">H</th></tr></thead><tbody><tr><td>a</td><td>b</td></tr></tbody></table>",
            "<p><img src=\"/uploads/a.png\" alt=\"A &quot;cat&quot;\" width=\"300\" height=\"200\"></p>",
            "<p>Line<br>break, <u>under</u>, <s>struck</s>, <sub>1</sub><sup>2</sup>, <code>x</code></p>",
            // What the buttons for a table, a code sample and a note write.
            "<table>\n<thead>\n<tr>\n<th scope=\"col\">Name</th>\n<th scope=\"col\">What it is</th>\n</tr>\n</thead>\n<tbody>\n<tr>\n\
             <th scope=\"row\">a</th>\n<td>\u{a0}</td>\n</tr>\n</tbody>\n</table>",
            "<pre><code>plain</code></pre>",
            "<pre><code class=\"language-rust\">fn main() {\n\n\tif a &lt; b &amp;&amp; c &gt; d {}\n}</code></pre>",
            "<figure class=\"code\">\n<figcaption>src/main.rs</figcaption>\n<pre><code class=\"language-rust\">fn main() {}</code></pre>\n</figure>",
            "<aside class=\"note\">\n<p><strong>Note:</strong> Read this.</p>\n<ul>\n<li>And this</li>\n</ul>\n</aside>",
            "<aside class=\"note is-tip\">\n<p><strong>Tip:</strong> Try it.</p>\n</aside>",
            "<aside class=\"note is-warning\">\n<p><strong>Warning:</strong> Don't.</p>\n</aside>",
        ] {
            assert_eq!(filter_html(kept), kept);
        }
    }

    /// The README says to whoever makes a theme what the editor writes, and that the filter keeps
    /// it for everyone. (e2e/editor-blocks.spec.ts holds the editor to the same lines.)
    #[test]
    fn what_the_readme_gives_to_a_theme_is_kept_to_the_letter() {
        let (_, part) = include_str!("../README.md")
            .split_once("#### Tables, code samples and notes")
            .expect("the README has the part");
        let (_, html) = part.split_once("```html\n").expect("and its sample");
        let (html, _) = html.split_once("```").expect("which ends");
        assert!(html.contains("<aside class=\"note is-tip\">"), "{html}");
        assert_eq!(filter_html(html), html);
    }

    /// A page prints a filtered text inside an element of its own. An item, a term or a part
    /// of a table that the text wrote with no list or table of its own round it would be the
    /// page's: the next item of its list, the next cell or row of its table.
    #[test]
    fn a_part_of_a_list_or_a_table_is_written_only_inside_one_of_the_texts_own() {
        for (typed, written) in [
            // What was sent to add rows to a page's list and to its table.
            ("</li><li>a row of my own<li>and another", "a row of my ownand another"),
            (
                "</td><td>a cell of my own<tr><td>a row of my own",
                "a cell of my owna row of my own",
            ),
            ("<li>one</li><li>two</li>", "onetwo"),
            ("<dt>term</dt><dd>meaning</dd>", "termmeaning"),
            ("<tr><td>a</td><th>b</th></tr>", "ab"),
            ("<caption>c</caption><thead></thead><tbody></tbody><tfoot></tfoot>", "c"),
            // After its own list or table has ended, the text has none.
            ("<ul><li>a</li></ul><li>b</li>", "<ul><li>a</li></ul>b"),
            ("<ol></ol><li>b", "<ol></ol>b"),
            ("<dl><dt>t</dt></dl><dd>m</dd>", "<dl><dt>t</dt></dl>m"),
            (
                "<table><tr><td>a</td></tr></table><tr><td>b</td></tr>",
                "<table><tr><td>a</td></tr></table>b",
            ),
            // A list is no table, and a table no list.
            ("<ul><td>a</td></ul>", "<ul>a</ul>"),
            ("<table><li>a</li></table>", "<table>a</table>"),
            ("<ul><dd>a</dd></ul>", "<ul>a</ul>"),
            // What is left out keeps its attributes out too, and closes nothing later.
            ("<td colspan=3>x</td><p>y</p>", "x<p>y</p>"),
            ("<p><li style=\"text-align:right\">x</li></p>", "<p>x</p>"),
        ] {
            assert_eq!(filter_html(typed), written, "{typed}");
            assert_eq!(filter_html(written), written, "{typed}, again");
        }
        // Inside its own, however deep, each is written as before.
        for kept in [
            "<ul><li>a<ul><li>b</li></ul></li></ul>",
            "<ol><li><p>a</p><table><tbody><tr><td><ul><li>b</li></ul></td></tr></tbody></table></li></ol>",
            "<dl><dt>t</dt><dd>m</dd></dl>",
            "<table><caption>c</caption><thead><tr><th>h</th></tr></thead><tfoot><tr><td>f</td></tr></tfoot></table>",
        ] {
            assert_eq!(filter_html(kept), kept);
        }
    }

    /// A part is written right inside what holds such parts, and nowhere else: there the
    /// filter's record of what is open and a browser's can't differ on whose the part is.
    #[test]
    fn a_part_stands_right_inside_its_holder_and_ends_the_part_before_it() {
        for (typed, written) in [
            // Typed by hand with the end tags left out, a list and a table keep every item:
            // the filter ends each part where the next one starts, as a browser would.
            ("<ul><li>a<li>b", "<ul><li>a</li><li>b</li></ul>"),
            (
                "<ol><li>a<li>b<ul><li>c<li>d</ul><li>e",
                "<ol><li>a</li><li>b<ul><li>c</li><li>d</li></ul></li><li>e</li></ol>",
            ),
            (
                "<dl><dt>t<dd>m<dt>u<dd>n",
                "<dl><dt>t</dt><dd>m</dd><dt>u</dt><dd>n</dd></dl>",
            ),
            (
                "<table><tr><td>a<td>b<tr><th>c",
                "<table><tr><td>a</td><td>b</td></tr><tr><th>c</th></tr></table>",
            ),
            (
                "<table><caption>c<thead><tr><th>h<tbody><tr><td>a<tfoot><tr><td>f",
                "<table><caption>c</caption><thead><tr><th>h</th></tr></thead><tbody><tr><td>a</td></tr></tbody>\
                 <tfoot><tr><td>f</td></tr></tfoot></table>",
            ),
            // Anywhere but right inside its holder a part is left out, with its end tag.
            (
                "<ul><li>a<div><li>b</li>c</div></li></ul>",
                "<ul><li>a<div>bc</div></li></ul>",
            ),
            ("<ul><b><li>a</li></b></ul>", "<ul><b>a</b></ul>"),
            (
                "<table><tr><td><b><td>a</b></table>",
                "<table><tr><td><b>a</b></td></tr></table>",
            ),
            ("<table><td>a</td></table>", "<table>a</table>"),
            ("<dl><div><dt>t</dt></div></dl>", "<dl><div>t</div></dl>"),
            // What was read by a browser as the page's own, after a table it took for ended and
            // a meaning it had ended itself.
            (
                "<table><table></table><tr><td>mine",
                "<table><tr><td>mine</td></tr></table>",
            ),
            ("<table><ul><table></table><li>mine", "<table>mine</table>"),
            (
                "<dl><dd>a<dt>b</dt></dd><dd>mine</dd></dl>",
                "<dl><dd>a</dd><dt>b</dt><dd>mine</dd></dl>",
            ),
            // Right inside a table, a section or a row, nothing but a part of a table is
            // written: a browser would move it out in front of the table.
            (
                "<table><div>x</div><tr><p>y</p><td>a</td><br></tr><img src=\"/i.png\"></table>",
                "<table>x<tr>y<td>a</td></tr></table>",
            ),
            (
                "<table><tbody><ul><li>a</li></ul></tbody></table>",
                "<table><tbody>a</tbody></table>",
            ),
            // In a cell and in a caption anything goes again, a table of its own included.
            (
                "<table><caption><p>c</p></caption><tr><td><table><tr><td><ul><li>a</li></ul></td></tr></table></td></tr></table>",
                "<table><caption><p>c</p></caption><tr><td><table><tr><td><ul><li>a</li></ul></td></tr></table></td></tr></table>",
            ),
        ] {
            assert_eq!(filter_html(typed), written, "{typed}");
            assert_eq!(filter_html(written), written, "{typed}, again");
        }
    }

    /// A browser ends some elements of its own accord when another starts. Where it would, the
    /// filter ends them itself first, or leaves the newcomer out, so that every end tag it
    /// writes afterwards ends the element it was written for and never one of the page's.
    #[test]
    fn what_a_browser_would_end_by_itself_the_filter_ends_first() {
        for (typed, written) in [
            // A paragraph holds no block: it ends where one starts, with what was open in it.
            ("<p>a<div>b</div>c</p>", "<p>a</p><div>b</div>c"),
            ("<p>a<p>b", "<p>a</p><p>b</p>"),
            ("<p>a<ul><li>b</li></ul>c</p>", "<p>a</p><ul><li>b</li></ul>c"),
            ("<p><b>a<h2>b</h2></b></p>", "<p><b>a</b></p><h2>b</h2>"),
            ("<p>a<hr>b", "<p>a</p><hr>b"),
            (
                "<p>a<br>b<i>c</i><span>d</span></p>",
                "<p>a<br>b<i>c</i><span>d</span></p>",
            ),
            // A table ends the paragraph it starts in, so a paragraph in a cell is the only one
            // open there.
            (
                "<p>a<table><tr><td><div>b</div><p>c<div>d",
                "<p>a</p><table><tr><td><div>b</div><p>c</p><div>d</div></td></tr></table>",
            ),
            // A heading right inside a heading ends it.
            ("<h2>a<h3>b</h3>c</h2>", "<h2>a</h2><h3>b</h3>c"),
            ("<h2><p>a<h1>b", "<h2><p>a</p></h2><h1>b</h1>"),
            ("<h2><div><h3>a</h3></div></h2>", "<h2><div><h3>a</h3></div></h2>"),
            // A link inside a link is left out, wherever it stands.
            (
                "<a href=\"/a\">a<a href=\"/b\">b</a>c</a>",
                "<a href=\"/a\" rel=\"noopener noreferrer\">abc</a>",
            ),
            (
                "<a href=\"/a\"><div><em><a href=\"/b\">b</a></em></div></a>",
                "<a href=\"/a\" rel=\"noopener noreferrer\"><div><em>b</em></div></a>",
            ),
            // The text that closed a page's own numbered list, a heading's end tag reaching past
            // the list it stood in.
            (
                "<ul>x<h1><em><ol><h2><p><h1></h1></p></h2></ol></em></h1></ul>",
                "<ul>x<h1><em><ol><h2><p></p></h2><h1></h1></ol></em></h1></ul>",
            ),
        ] {
            assert_eq!(filter_html(typed), written, "{typed}");
            assert_eq!(filter_html(written), written, "{typed}, again");
        }
    }

    #[test]
    fn a_tag_is_only_ever_written_by_the_filter() {
        for (typed, written) in [
            ("<script>alert(1)</script>", "alert(1)"),
            ("<style>p{color:red}</style><p>x</p>", "p{color:red}<p>x</p>"),
            ("<p onclick=\"alert(1)\" class=\"x\" id=\"y\">x</p>", "<p>x</p>"),
            ("<img src=x onerror=alert(1)>", "<img src=\"x\" alt=\"\">"),
            ("<img onerror=alert(1)>", ""),
            ("<svg><script>alert(1)</script></svg>", "alert(1)"),
            ("<iframe src=\"https://example.com\"></iframe>", ""),
            (
                "<p style=\"background:url(javascript:alert(1));text-align:right\">x</p>",
                "<p style=\"text-align: right;\">x</p>",
            ),
            ("<p style=\"position:fixed\">x</p>", "<p>x</p>"),
            ("<p style=\"float:left; vertical-align: center\">x</p>", "<p>x</p>"),
            ("<P>Upper</P>", "<p>Upper</p>"),
            ("a < b and c > d", "a &lt; b and c &gt; d"),
            ("<p title=\"x\">y</p>", "<p>y</p>"),
            (
                "<a title='say \"hi\" <b>' href=/x>t</a>",
                "<a href=\"/x\" rel=\"noopener noreferrer\" title=\"say &quot;hi&quot; &lt;b&gt;\">t</a>",
            ),
            ("<textarea><p>x</p></textarea>", "<p>x</p>"),
            ("x<!-- <p> -->y<!doctype html>z<?php ?>w</>v", "xyzwv"),
            ("<!--><p>a</p><!---><p>b</p>", "<p>a</p><p>b</p>"),
            (
                "<a target=_BLANK href='https://example.com'>x</a>",
                "<a href=\"https://example.com\" target=\"_blank\" rel=\"noopener noreferrer\">x</a>",
            ),
            ("<a target=_top>x</a>", "<a rel=\"noopener noreferrer\">x</a>"),
            (
                "<a href='/x\"y<z>&w'>t</a>",
                "<a href=\"/x&quot;y&lt;z&gt;&amp;w\" rel=\"noopener noreferrer\">t</a>",
            ),
            (
                "<img src='/x\"y' alt='a\"b'>",
                "<img src=\"/x&quot;y\" alt=\"a&quot;b\">",
            ),
            (
                "<a href=/first href=javascript:x>x</a>",
                "<a href=\"/first\" rel=\"noopener noreferrer\">x</a>",
            ),
            (
                "<a href=javascript:x href=/second>x</a>",
                "<a rel=\"noopener noreferrer\">x</a>",
            ),
            (
                "<table><tr><td colspan=3 rowspan=999 width=10>x</td></tr></table>",
                "<table><tr><td colspan=\"3\">x</td></tr></table>",
            ),
            (
                "<img src=/a.png width=100% height=1e9>",
                "<img src=\"/a.png\" alt=\"\">",
            ),
            (
                "&amp &lt; &bogus &#; &#x; &#xZZ; &toolongtoolongtoolongtoolongtoolongtoo; &ok;",
                "&amp;amp &lt; &amp;bogus &amp;#; &amp;#x; &amp;#xZZ; &amp;toolongtoolongtoolongtoolongtoolongtoo; &ok;",
            ),
        ] {
            assert_eq!(filter_html(typed), written, "{typed}");
        }
    }

    #[test]
    fn a_picture_keeps_how_it_is_aligned_which_size_it_is_and_which_record_and_no_other_class() {
        // What the chooser writes is kept as it is.
        for kept in [
            "<img class=\"alignleft size-medium wp-image-12\" src=\"/storage/1/a.jpg\" alt=\"A cat\" width=\"300\" height=\"200\">",
            "<img class=\"aligncenter size-full wp-image-900000000000000000\" src=\"https://cdn.example.com/a.png\" alt=\"\">",
            "<img class=\"alignnone\" src=\"/a.png\" alt=\"\">",
            "<img class=\"size-thumbnail\" src=\"/a.png\" alt=\"\">",
            "<img class=\"wp-image-7\" src=\"/a.png\" alt=\"\">",
        ] {
            assert_eq!(filter_html(kept), kept);
        }
        let classes = |typed: &str| {
            let written = filter_html(&format!("<img class=\"{typed}\" src=/a.png>"));
            let Some(rest) = written.strip_prefix("<img class=\"") else {
                assert_eq!(written, "<img src=\"/a.png\" alt=\"\">", "{typed}");
                return String::new();
            };
            let (classes, rest) = rest.split_once('"').unwrap();
            assert_eq!(rest, " src=\"/a.png\" alt=\"\">", "{typed}");
            classes.to_owned()
        };
        for (typed, written) in [
            // One of each, the first typed, in one order.
            ("wp-image-3 size-large alignright", "alignright size-large wp-image-3"),
            ("alignleft alignright", "alignleft"),
            ("size-full size-thumbnail", "size-full"),
            ("wp-image-1 wp-image-2", "wp-image-1"),
            ("  alignleft\t\n size-medium ", "alignleft size-medium"),
            // Any other name is a hook for the page's styles and scripts, and is left out.
            ("alignleft lightbox js-delete btn", "alignleft"),
            ("screen-reader-text hidden", ""),
            ("wp-caption", ""),
            ("size-huge alignmiddle", ""),
            // A name is one name, to the letter: no capitals, no part of a name, nothing beside it.
            ("AlignLeft SIZE-MEDIUM WP-IMAGE-1", ""),
            ("alignleft-x xalignleft alignleft/ alignleft,size-full", ""),
            (
                "wp-image- wp-image-x wp-image-1x wp-image--1 wp-image-1.5 wp-image-+1",
                "",
            ),
            ("wp-image-1234567890123456789", ""),
            ("wp-image-\u{661}", ""),
            ("align\u{a0}left", ""),
            ("alignleft\u{a0}size-full", ""),
            ("alignleft\u{0}", ""),
            // What a browser would read as a name after decoding stays whatever was typed.
            ("align&#108;eft", ""),
            ("alignleft&#32;evil", ""),
            ("alignleft&quot; onerror=&quot;alert(1)", ""),
        ] {
            assert_eq!(classes(typed), written, "{typed:?}");
        }
        // A quote can't end the value early and begin another attribute: the filter writes the
        // names it knows and copies nothing.
        for typed in [
            "<img class='alignleft\" onerror=\"alert(1)' src=/a.png>",
            "<img class=alignleft\"onerror=alert(1) src=/a.png>",
            "<img class=\"x\" class=\"alignleft\" src=/a.png>",
            "<img class=`alignleft` src=/a.png>",
            "<img CLASS=\"evil\" src=/a.png>",
            "<img class src=/a.png>",
            "<img class= src=/a.png>",
            "<img class=\"\" src=/a.png>",
            "<img classname=alignleft className=alignleft class\u{0}=alignleft src=/a.png>",
        ] {
            let written = filter_html(typed);
            assert!(
                written == "<img src=\"/a.png\" alt=\"\">" || written.is_empty(),
                "{typed}: {written}"
            );
        }
        // The first of two is the one a browser takes, and so the one that is read.
        assert_eq!(
            filter_html("<img class=alignleft class=evil src=/a.png>"),
            "<img class=\"alignleft\" src=\"/a.png\" alt=\"\">"
        );
        // No other element carries a class, a picture's own names included.
        for typed in [
            "<p class=\"alignleft\">x</p>",
            "<a class=\"alignleft size-full wp-image-1\" href=\"/x\">x</a>",
            "<figure class=\"alignleft\"><figcaption class=\"wp-image-1\">x</figcaption></figure>",
            "<aside class=\"alignleft\"><pre class=\"size-full\"><code class=\"wp-image-1\">x</code></pre></aside>",
            "<div class=\"aligncenter\">x</div><span class=size-full>y</span>",
            "<table class=alignleft><tr class=alignleft><td class=alignleft>x</td></tr></table>",
        ] {
            assert!(!filter_html(typed).contains("class"), "{typed}");
        }
        // And a picture with no address it may have is left out, classes and all.
        assert_eq!(filter_html("<img class=\"alignleft\" src=\"javascript:alert(1)\">"), "");
        // Many classes are read up to a bound, and no further.
        let many = format!("<img class=\"{} alignleft\" src=/a.png>", "x ".repeat(MAX_CLASSES));
        assert_eq!(filter_html(&many), "<img src=\"/a.png\" alt=\"\">");
    }

    /// Every element that the filter writes, with every class that it knows and some that it doesn't: exactly these come
    /// out, so a name that one more element would carry fails here, and so does one name more.
    #[test]
    fn each_class_is_written_on_its_own_element_and_on_no_other() {
        let typed = [
            "alignleft",
            "size-full",
            "wp-image-1",
            "note",
            "is-tip",
            "is-warning",
            "note is-tip",
            "note is-warning",
            "note is-danger",
            "code",
            "language-rust",
            "lang-rust",
            "hidden",
            "screen-reader-text",
            "button",
        ];
        let around = |name: &str| match name {
            "li" => ("<ul>", "</ul>"),
            "dd" | "dt" => ("<dl>", "</dl>"),
            "caption" | "tbody" | "tfoot" | "thead" | "tr" => ("<table>", "</table>"),
            "td" | "th" => ("<table><tr>", "</tr></table>"),
            _ => ("", ""),
        };
        let mut written = Vec::new();
        for (name, (before, after)) in HOLDING.iter().chain(&ALONE).map(|name| (*name, around(name))).chain([
            ("code", ("<pre>", "</pre>")),
            ("code", ("<pre><b>", "</b></pre>")),
            ("code", ("<figure>", "</figure>")),
        ]) {
            for classes in typed {
                let html = filter_html(&format!("{before}<{name} src=\"/a.png\" class=\"{classes}\">x{after}"));
                assert!(html.contains(&format!("<{name}")), "{name} isn't written: {html}");
                if let Some((_, rest)) = html.split_once("class=\"") {
                    let kept = rest.split('"').next().unwrap();
                    written.push(format!("{before}{name}: {classes} -> {kept}"));
                }
            }
        }
        assert_eq!(
            written,
            [
                "aside: note -> note",
                "aside: note is-tip -> note is-tip",
                "aside: note is-warning -> note is-warning",
                "aside: note is-danger -> note",
                "figure: code -> code",
                "img: alignleft -> alignleft",
                "img: size-full -> size-full",
                "img: wp-image-1 -> wp-image-1",
                "<pre>code: language-rust -> language-rust",
            ]
        );
    }

    /// The same names typed in other ways. Each is one name, to the letter.
    #[test]
    fn a_sample_and_a_note_are_named_to_the_letter_and_once() {
        for (typed, written) in [
            (
                "<aside class=\"is-tip  note\">x</aside>",
                "<aside class=\"note is-tip\">x</aside>",
            ),
            (
                "<aside class=\"\n\tnote \">x</aside>",
                "<aside class=\"note\">x</aside>",
            ),
            (
                "<aside class=\"note note\">x</aside>",
                "<aside class=\"note\">x</aside>",
            ),
            // One kind, the first typed.
            (
                "<aside class=\"note is-warning is-tip\">x</aside>",
                "<aside class=\"note is-warning\">x</aside>",
            ),
            (
                "<aside class=\"note is-danger evil\">x</aside>",
                "<aside class=\"note\">x</aside>",
            ),
            // No note, and so no kind of one.
            ("<aside class=\"is-tip\">x</aside>", "<aside>x</aside>"),
            ("<aside>x</aside>", "<aside>x</aside>"),
            ("<aside class=\"Note IS-TIP\">x</aside>", "<aside>x</aside>"),
            (
                "<aside class=\"notes note- -note note,is-tip\">x</aside>",
                "<aside>x</aside>",
            ),
            ("<aside class=\"n&#111;te\">x</aside>", "<aside>x</aside>"),
            ("<aside class=\"note&#32;is-tip\">x</aside>", "<aside>x</aside>"),
            ("<aside class=\"note\u{a0}is-tip\">x</aside>", "<aside>x</aside>"),
            ("<aside class=\"note\u{0}\">x</aside>", "<aside>x</aside>"),
            ("<aside class='note\" onclick=\"alert(1)'>x</aside>", "<aside>x</aside>"),
            (
                "<aside class=\"note\" id=\"a\" role=\"alert\" style=\"position: fixed\" onclick=\"alert(1)\">x</aside>",
                "<aside class=\"note\">x</aside>",
            ),
            // The first of two is the one a browser takes.
            ("<aside class=evil class=note>x</aside>", "<aside>x</aside>"),
            ("<ASIDE CLASS=note>x</ASIDE>", "<aside class=\"note\">x</aside>"),
            // A note is a block, as a quote is.
            (
                "<p>a<aside class=\"note\">b</p>c</aside>d",
                "<p>a</p><aside class=\"note\">bc</aside>d",
            ),
            (
                "<figure class=\"wide code\">x</figure>",
                "<figure class=\"code\">x</figure>",
            ),
            ("<figure class=\"Code codes code-x\">x</figure>", "<figure>x</figure>"),
            ("<figure class=\"c&#111;de\">x</figure>", "<figure>x</figure>"),
            // A language is the word of the sample right inside its `pre`.
            (
                "<pre><code class=\"evil language-sh language-rust\">x</code></pre>",
                "<pre><code class=\"language-sh\">x</code></pre>",
            ),
            (
                "<pre>$ <code class=\"language-sh\">ls</code></pre>",
                "<pre>$ <code class=\"language-sh\">ls</code></pre>",
            ),
            ("<code class=\"language-rust\">x</code>", "<code>x</code>"),
            (
                "<pre><code class=\"language-a\"><code class=\"language-b\">x</code></code></pre>",
                "<pre><code class=\"language-a\"><code>x</code></code></pre>",
            ),
            ("<pre class=\"language-rust\">x</pre>", "<pre>x</pre>"),
        ] {
            assert_eq!(filter_html(typed), written, "{typed}");
            assert_eq!(filter_html(written), written, "{typed}, again");
        }

        let language = |typed: &str| {
            let html = filter_html(&format!("<pre><code class=\"{typed}\">x</code></pre>"));
            let inside = html
                .strip_prefix("<pre><code")
                .and_then(|html| html.strip_suffix(">x</code></pre>"));
            inside.unwrap_or_else(|| panic!("{typed:?}: {html}")).to_owned()
        };
        // The names as the scripts that colour code, and Markdown, write them.
        for name in [
            "rust",
            "c",
            "c++",
            "c#",
            "objective-c",
            "asp.net",
            "1c",
            "x86_64",
            &"a".repeat(32),
        ] {
            assert_eq!(
                language(&format!("language-{name}")),
                format!(" class=\"language-{name}\"")
            );
        }
        for name in [
            "",
            "Rust",
            "-rust",
            ".rust",
            "ru/st",
            "../rust",
            "ru:st",
            "ru&st",
            "ru&#115;t",
            "ru'st",
            "ru<st",
            "ru=st",
            "r\u{fc}st",
            "rust\u{0}",
            "rust\u{a0}x",
            &"a".repeat(33),
        ] {
            assert_eq!(language(&format!("language-{name}")), "", "{name:?}");
        }
        for class in [
            "rust",
            "Language-rust",
            "xlanguage-rust",
            "language",
            "language_rust",
            "languag&#101;-rust",
        ] {
            assert_eq!(language(class), "", "{class:?}");
        }
        // As many are read as of a picture's, and no more.
        let many = format!("{}language-rust", "x ".repeat(MAX_CLASSES));
        assert_eq!(language(&many), "");
        let many = format!("<aside class=\"{}note\">x</aside>", "x ".repeat(MAX_CLASSES));
        assert_eq!(filter_html(&many), "<aside>x</aside>");
    }

    /// Which cells a header cell is for, in one of the four words HTML has for it.
    #[test]
    fn a_header_cell_says_which_cells_it_is_for() {
        let cell = |typed: &str| {
            let html = filter_html(&format!("<table><tr><{typed}>x</table>"));
            let inside = html
                .strip_prefix("<table><tr><")
                .and_then(|html| html.split_once(">x<"));
            inside.unwrap_or_else(|| panic!("{typed}: {html}")).0.to_owned()
        };
        for scope in ["col", "row", "colgroup", "rowgroup"] {
            let written = format!("th scope=\"{scope}\"");
            assert_eq!(cell(&written), written);
            assert_eq!(cell(&format!("td scope={scope}")), "td");
        }
        for (typed, written) in [
            ("th scope=\" COL \"", "th scope=\"col\""),
            (
                "th scope=row style=\"text-align: right\" rowspan=3 colspan=2",
                "th colspan=\"2\" rowspan=\"3\" scope=\"row\" style=\"text-align: right;\"",
            ),
            ("th scope=auto", "th"),
            ("th scope=\"col row\"", "th"),
            ("th scope='col\" onclick=\"alert(1)'", "th"),
            ("th scope=c&#111;l", "th"),
            ("th scope", "th"),
        ] {
            assert_eq!(cell(typed), written, "{typed}");
        }
        assert_eq!(filter_html("<p scope=\"col\">x</p>"), "<p>x</p>");
    }

    #[test]
    fn filtering_again_changes_nothing() {
        for typed in [
            "<p>say \"hi\" & 'bye' &amp; &lt;b&gt; &bogus; &#106;</p>",
            "<a href=\"/a?x=1&y=2&amp;z=3&colon;\" title='\"&quot;&amp;quot;'>t</a>",
            "<img src=/a.png alt=\"a > b & c\"><b><i>x</b>",
            "<img class=\"wp-image-9  size-large evil alignright\" src=/a.png>",
            "<script>if (a < b && c > d) alert(\"x\")</script>",
            "</p><x a/=\"><p style='TEXT-ALIGN : Center'>x",
        ] {
            let once = filter_html(typed);
            assert_eq!(filter_html(&once), once, "{typed}");
        }
        assert_eq!(filter_html("say \"hi\""), "say \"hi\"");
        // The most an answer outgrows what was typed: links, which are written out with their
        // `rel`, each in a paragraph that the next paragraph ends for it. A link inside a link is
        // left out, so they can't be stacked.
        let links = "<p><a>".repeat(5_000);
        let written = filter_html(&links);
        assert!(written.len() > links.len() * 6 && written.len() < links.len() * 7);
        let stacked = format!("<b>{}</b>", "<a>".repeat(MAX_OPEN - 1)).repeat(100);
        assert!(filter_html(&stacked).len() < stacked.len());
    }

    #[test]
    fn a_link_leads_only_where_links_may() {
        for good in [
            "https://example.com/a?b=1#c",
            "HTTP://EXAMPLE.COM",
            "mailto:someone@example.com",
            "tel:+15550100",
            "/a/b",
            "a/b",
            "#top",
            "?page=2",
            "//example.com/x",
        ] {
            assert_eq!(address(good, &LINK_SCHEMES).as_deref(), Some(good), "{good}");
        }
        for bad in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            " javascript:alert(1)",
            "\u{1}javascript:alert(1)",
            "java\tscript:alert(1)",
            "java\nscript:alert(1)",
            "java&#9;script:alert(1)",
            "&#106;avascript:alert(1)",
            "&#x6A;avascript:alert(1)",
            "javascript&#58;alert(1)",
            "javascript&#x3a;alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:x",
            "\\javascript:alert(1)",
            "\u{a0}javascript:alert(1)",
            "x:y",
            "feed:javascript:alert(1)",
            "",
            "   ",
            "http://exa\u{0}mple.com",
            "http://exa&#0;mple.com&#x1b;",
        ] {
            assert_eq!(address(bad, &LINK_SCHEMES), None, "{bad:?}");
        }
        // What is written is what was read, so a browser reads the address that was judged.
        assert_eq!(address(" /a\tb\n", &LINK_SCHEMES).as_deref(), Some("/ab"));
        assert_eq!(address("/a?x=1&amp;y=2", &LINK_SCHEMES).as_deref(), Some("/a?x=1&y=2"));
        assert_eq!(
            filter_html("<a href=\"/a?x=1&amp;y=2&para=3&colon;\">t</a>"),
            "<a href=\"/a?x=1&amp;y=2&amp;para=3&amp;colon;\" rel=\"noopener noreferrer\">t</a>"
        );
        // A reference the filter doesn't read stays letters, for the browser too: it is written
        // with its `&` as an entity, so a browser reads `&colon;` as seven characters of a path
        // on the site, and no scheme.
        assert_eq!(
            filter_html("<a href=\"javascript&colon;alert(1)\">t</a>"),
            "<a href=\"javascript&amp;colon;alert(1)\" rel=\"noopener noreferrer\">t</a>"
        );
        // A number needs no `;` in a browser. Unread here, it stays letters there too.
        assert_eq!(
            filter_html("<a href=\"&#106avascript:alert(1)\">t</a>"),
            "<a href=\"&amp;#106avascript:alert(1)\" rel=\"noopener noreferrer\">t</a>"
        );
        assert_eq!(address("mailto:x@example.com", &PICTURE_SCHEMES), None);
        assert_eq!(filter_html("<img src=\"data:image/png;base64,AAAA\">"), "");
    }

    #[test]
    fn what_is_opened_is_closed_in_order_and_only_so_deep() {
        for (typed, written) in [
            ("<p><b>x", "<p><b>x</b></p>"),
            ("<b><i>x</b>y</i>", "<b><i>x</i></b>y"),
            ("x</p></b>y", "xy"),
            // An end of something that isn't open ends nothing that is.
            ("<b>x</p>y</b>", "<b>xy</b>"),
            ("<ul><li>a<li>b</ul>c", "<ul><li>a</li><li>b</li></ul>c"),
            ("<br></br><hr/>", "<br><hr>"),
        ] {
            assert_eq!(filter_html(typed), written, "{typed}");
        }
        let deep = filter_html(&"<div>".repeat(MAX_OPEN + 30));
        assert_eq!(deep.matches("<div>").count(), MAX_OPEN);
        assert_eq!(deep.matches("</div>").count(), MAX_OPEN);
        // A tag left out for want of room takes its own end with it, not someone else's.
        let typed = format!("<b>{}x{}z</b>y", "<i>".repeat(MAX_OPEN + 5), "</i>".repeat(6));
        let written = filter_html(&typed);
        assert!(
            written.contains("xz</i>"),
            "the six ends were those of the six left out"
        );
        assert_eq!(written.matches("<i>").count(), MAX_OPEN - 1);
        assert!(written.ends_with("</b>y"), "{}", &written[written.len() - 40..]);
        assert_eq!(written.matches("</i>").count(), MAX_OPEN - 1);
    }

    #[test]
    fn a_tag_the_text_ends_in_is_gone_with_what_it_held() {
        for (typed, written) in [
            ("<p>a</p><b title=\"never closed>x</b>", "<p>a</p>"),
            ("<p>a</p><b", "<p>a</p>"),
            ("<p>a</p><", "<p>a</p>&lt;"),
            ("<p>a</p></", "<p>a</p>&lt;/"),
            ("<p>a</p><!-- never closed", "<p>a</p>"),
            ("<x a/=\"><p>b</p>", "<p>b</p>"),
        ] {
            assert_eq!(filter_html(typed), written, "{typed}");
        }
    }

    #[test]
    fn nothing_is_said_by_spaces_and_empty_formatting() {
        for nothing in [
            "",
            "  \n ",
            "<p></p>",
            "<p><br></p>",
            "<p>&nbsp;</p><p>&#160;&#xa0;\u{a0}</p>",
            "<div><strong> </strong></div>",
            "<aside class=\"note\"><p></p></aside>",
            "<!-- only a note -->",
        ] {
            assert!(blank(nothing), "{nothing:?}");
        }
        for something in [
            "x",
            "<p>.</p>",
            "<hr>",
            "<img src=\"/a.png\">",
            "<script>track()</script>",
            "<script src=\"/a.js\"></script>",
            "<style>p{}</style>",
            "<iframe src=\"https://example.com\"></iframe>",
            "<table></table>",
            "&amp;",
            "<",
        ] {
            assert!(!blank(something), "{something:?}");
        }
    }

    #[test]
    fn an_empty_element_with_something_written_on_it_is_not_bare() {
        for nothing in [
            "",
            "  \n ",
            "<p></p>",
            "<p><br></p>",
            "<p><br /></p>",
            "<p>&nbsp;</p><p>&#160;</p>",
            "<div><strong> </strong></div>",
            "<!-- only a note -->",
            "<P ></P >",
        ] {
            assert!(bare(nothing), "{nothing:?}");
            assert!(blank(nothing), "{nothing:?}");
        }
        for something in [
            "<div id=\"map\"></div>",
            "<i class=\"fa fa-star\"></i>",
            "<a name=\"top\"></a>",
            "<div class=\"widget\" data-id=\"7\"></div><!-- filled by the theme's script -->",
            "<p hidden></p>",
            "<span id=x></span>",
        ] {
            assert!(!bare(something), "{something:?}");
            // To the filter, which writes none of that, it is still nothing.
            assert!(blank(&filter_html(something)), "{something:?}");
        }
        // Whatever isn't blank isn't bare.
        for something in ["x", "<hr>", "<script src=\"/a.js\"></script>", "<", "<table></table>"] {
            assert!(!bare(something), "{something:?}");
        }
    }

    /// The longest texts the filter can be given, of the kinds that have made HTML readers slow:
    /// each is read in a time that grows with its length and with nothing else.
    #[test]
    fn the_work_grows_with_the_length_and_nothing_else() {
        fn shapes(length: usize) -> Vec<(&'static str, String)> {
            let fill = |unit: &str| unit.repeat(length / unit.len() + 1);
            vec![
                ("opened and never closed", fill("<div>")),
                (
                    "formatting reopened",
                    format!("{}{}", "<b><i><u><s><em>".repeat(40), fill("<p>y")),
                ),
                ("ends with no start", fill("</x>")),
                ("ampersands", fill("&")),
                ("no-break spaces", format!("<p>{}", fill("\u{a0}"))),
                ("entities", fill("&nbsp;")),
                ("attributes", format!("<p {}>", fill("a=1 "))),
                ("attributes that are known", format!("<a {}>", fill("href=x "))),
                ("comments", fill("<!--a-->")),
                ("comments never closed", fill("<!--a")),
                ("quotes never closed", fill("<a \"")),
                ("less-than signs", fill("<")),
                ("ends of nothing", fill("</")),
                ("a slash before the value", format!("<x a/=\">{}", fill("<div>"))),
                ("raw text", format!("<textarea><!--</textarea>{}", fill("<div>"))),
                ("table columns", format!("<table>{}", fill("<col>x"))),
                (
                    "foreign names",
                    format!("<svg>{}{}", "<col>".repeat(1000), fill("</x>")),
                ),
                ("links", fill("<a href=\"&#106;&#97;v&#x61;script&colon;x\">")),
                ("pictures", fill("<img src=x alt=\"&quot;\">")),
                (
                    "classes",
                    format!("<img src=x class=\"{}\">", fill("alignleft wp-image-1 x ")),
                ),
                (
                    "pictures with classes",
                    fill("<img class=\"alignleft size-full wp-image-1\" src=x>"),
                ),
                ("notes", fill("<aside class=\"note is-warning\">")),
                (
                    "a note's classes",
                    format!("<aside class=\"{}\">", fill("note is-tip x ")),
                ),
                ("samples", fill("<pre><code class=\"language-rust\">x</code></pre>")),
                (
                    "a sample's language",
                    format!("<pre><code class=\"language-{}\">x", fill("a")),
                ),
                ("header cells", format!("<table><tr>{}", fill("<th scope=col>"))),
                ("styles", format!("<p style=\"{}\">", fill("a:b;"))),
                ("closing what is open", format!("{}{}", fill("<b>"), fill("</b>"))),
                ("one long name", format!("<{}>", fill("a"))),
                ("one long attribute name", format!("<p {}=1>", fill("a"))),
            ]
        }
        let time = |text: &str| {
            let started = std::time::Instant::now();
            let written = filter_html(text);
            assert!(
                written.len() <= text.len() * 12 + 64,
                "an answer many times its question"
            );
            let _ = blank(text);
            let _ = blank(&written);
            started.elapsed()
        };
        // A clock on a busy machine counts other programs' work too, and one slow reading of
        // the long text has failed this test with nothing wrong. So the two texts are read in
        // turn, the best reading of each is kept, and the pair is read again, up to twenty
        // times, until the best readings fit. Work that grew by the square would take 256
        // times as long on every reading, however often it is taken.
        let fits = |quick: std::time::Duration, slow: std::time::Duration| {
            // Sixteen times the text, and four times that for the clock.
            slow <= quick.max(std::time::Duration::from_micros(500)) * 64 && slow <= std::time::Duration::from_secs(2)
        };
        for ((name, small), (_, large)) in shapes(50_000).into_iter().zip(shapes(800_000)) {
            let (mut quick, mut slow) = (std::time::Duration::MAX, std::time::Duration::MAX);
            let fitted = (0..20).any(|_| {
                quick = quick.min(time(&small));
                slow = slow.min(time(&large));
                fits(quick, slow)
            });
            assert!(
                fitted,
                "{name}: at best {quick:?} for 50,000 characters and {slow:?} for 800,000, unoptimised, in twenty readings"
            );
        }
    }
}
