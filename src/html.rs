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
const HOLDING: [&str; 47] = [
    "a",
    "abbr",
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

/// Elements that say nothing by themselves: a text made of these and of spaces is no text.
const SILENT: [&str; 25] = [
    "a",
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
}

impl<'a> Pieces<'a> {
    fn of(text: &'a str) -> Self {
        Self { text, at: 0 }
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.text.as_bytes().get(at).copied()
    }

    /// Moves to just after the next `>`, or to the end.
    fn past_the_next_close(&mut self) {
        let rest = &self.text.as_bytes()[self.at..];
        self.at = rest
            .iter()
            .position(|byte| *byte == b'>')
            .map_or(self.text.len(), |found| self.at + found + 1);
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
            match self.byte(self.at + 1) {
                Some(next) if next.is_ascii_alphabetic() => {
                    self.at += 1;
                    return self.tag(false);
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
                    } else {
                        self.at += 2;
                        self.past_the_next_close();
                    }
                }
                Some(b'?') => {
                    self.at += 2;
                    self.past_the_next_close();
                }
                _ => {
                    self.at += 1;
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
        if bytes.get(self.at) != Some(&b'=') {
            return Some((name, ""));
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
            Some(b'>') | None => "",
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

/// The most classes read of one picture. No picture the editor writes has more than three.
const MAX_CLASSES: usize = 16;

/// The classes a picture may carry, written out: how it is aligned, which size it is, and
/// which record of the library it is (`wp-image-12`). One of each at most, the first typed,
/// always in that order, and nothing else: a class is a hook for a page's styles and scripts,
/// so no name but these is ever written.
///
/// Each name is compared as it was typed, to the letter. An entity in it, or other capitals,
/// makes it some other name, which is left out.
fn picture_classes(typed: &str) -> String {
    let (mut alignment, mut size, mut record) = (None, None, None);
    for class in typed
        .split(|c: char| c.is_ascii_whitespace())
        .filter(|class| !class.is_empty())
        .take(MAX_CLASSES)
    {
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

/// Writes the opening tag of `name` with what it may carry of `rest`. `false` when the element
/// is left out altogether: a picture with no address it may have.
fn write_open(out: &mut String, name: &str, rest: &str) -> bool {
    let carried = Carried::of(rest);
    let from = out.len();
    out.push('<');
    out.push_str(name);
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
            // Only a picture carries classes, and only the ones `picture_classes` writes.
            let classes = carried.class.map(picture_classes).unwrap_or_default();
            if !classes.is_empty() {
                out.push_str(" class=\"");
                out.push_str(&classes);
                out.push('"');
            }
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
/// Kept: paragraphs, headings, lists, quotes, tables, links, pictures by address, and the usual
/// ways to mark words. Of attributes: a link's address, title and `target="_blank"`; a
/// picture's address, text and size, and of its classes the ones that say how it is aligned,
/// which of its sizes it is and which record of the library it is; a cell's span; and which
/// side a block's text is aligned to. Everything else is left out, and the text inside a tag that is left out stays, as in
/// WordPress: a script's source is shown as text, and never run.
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
                    if !closing {
                        write_open(&mut out, alone, rest);
                    }
                    continue;
                }
                let Ok(place) = HOLDING.binary_search(&name.as_str()) else {
                    continue;
                };
                if !closing {
                    if open.len() == MAX_OPEN {
                        left_out[place] += 1;
                    } else if write_open(&mut out, HOLDING[place], rest) {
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

/// Whether `text` is spaces and nothing else, the no-break kind and its references included.
fn is_spaces(text: &str) -> bool {
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{a0}');
        let Some(after) = ["&nbsp;", "&#160;", "&#xa0;", "&#xA0;"]
            .iter()
            .find_map(|space| rest.strip_prefix(space))
        else {
            return rest.is_empty();
        };
        rest = after;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
        ] {
            assert_eq!(filter_html(kept), kept);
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
            ("<td colspan=3 rowspan=999 width=10>x</td>", "<td colspan=\"3\">x</td>"),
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
        // The most an answer outgrows what was typed: links, which are written out with their `rel`.
        let links = format!("<b>{}</b>", "<a>".repeat(MAX_OPEN - 1)).repeat(100);
        let written = filter_html(&links);
        assert!(written.len() > links.len() * 10 && written.len() < links.len() * 11);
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
            ("<ul><li>a<li>b</ul>c", "<ul><li>a<li>b</li></li></ul>c"),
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
        for ((name, small), (_, large)) in shapes(50_000).into_iter().zip(shapes(800_000)) {
            // The best of three, so that another test's work on the machine isn't counted.
            let quick = (0..3).map(|_| time(&small)).min().unwrap_or_default();
            let slow = (0..3).map(|_| time(&large)).min().unwrap_or_default();
            // Sixteen times the text. Work that grew by the square would take 256 times as long.
            let bound = quick.max(std::time::Duration::from_micros(500)) * 64;
            assert!(
                slow <= bound,
                "{name}: {quick:?} for 50,000 characters, {slow:?} for 800,000"
            );
            assert!(
                slow <= std::time::Duration::from_secs(2),
                "{name}: {slow:?} for 800,000 characters, unoptimised"
            );
        }
    }
}
