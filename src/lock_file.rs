//! What an application is built from, as its `Cargo.lock` has it.
//!
//! There is one reader, and it is run at two times. [`packages!`](crate::packages) has the compiler run it, so that the
//! program holds what the Packages screen shows and nothing else of the file;
//! [`Packages::from_lock`](crate::Packages::from_lock) runs it in the program. What the compiler runs has no `String`, no
//! iterator and no `str::find`, and each call takes it some millionths of a second. So these functions go by bytes and by
//! places in the text, and read an entry only once somebody asks for it.
//!
//! Cargo writes the file itself, in one fixed layout: a `[[package]]` line, then `key = "value"` lines and a
//! `dependencies` list with one name on each line, all of them at the line's beginning but for the names.

use std::borrow::Cow;

use crate::packages::Packages;

/// What this crate's publisher puts before the names of its crates: this crate's own name up to
/// its first hyphen. The screen shows those crates without it, so that an admin running under
/// another name doesn't say on this screen whose it is.
const PUBLISHER: &[u8] = {
    let name = env!("CARGO_PKG_NAME").as_bytes();
    let mut length = 0;
    loop {
        if length == name.len() {
            break b"";
        }
        length += 1;
        if name[length - 1] == b'-' {
            break name.split_at(length).0;
        }
    }
};

/// What a crate is to the application, in the order the screen lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Framework,
    Laravel,
    Crate,
}

impl Kind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Framework => "Framework",
            Self::Laravel => "Laravel package",
            Self::Crate => "Rust crate",
        }
    }
}

/// A piece of a text: where it begins, and where it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    from: u32,
    to: u32,
}

impl Span {
    const NONE: Self = Self { from: 0, to: 0 };

    #[expect(clippy::cast_possible_truncation, reason = "Cargo reads no lock file of 4 GB")]
    const fn new(from: usize, to: usize) -> Self {
        Self {
            from: from as u32,
            to: to as u32,
        }
    }

    const fn length(self) -> usize {
        (self.to - self.from) as usize
    }

    const fn of(self, text: &[u8]) -> &[u8] {
        text.split_at(self.to as usize).0.split_at(self.from as usize).1
    }

    pub(crate) fn read(self, text: &str) -> &str {
        &text[self.from as usize..self.to as usize]
    }
}

/// A line of the screen: its name and its version as pieces of a text, the lock file's first and its own in the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) name: Span,
    pub(crate) version: Span,
    pub(crate) source: &'static str,
    pub(crate) kind: Kind,
}

impl Line {
    const NONE: Self = Self {
        name: Span::NONE,
        version: Span::NONE,
        source: "",
        kind: Kind::Crate,
    };
}

/// One entry of a lock file, in pieces of its text.
#[derive(Clone, Copy)]
struct Entry {
    name: Span,
    version: Span,
    source: Option<Span>,
    /// Where the first line of its list begins, and the text's end for an entry that has none.
    dependencies: usize,
}

/// Which entry a name stands for.
#[derive(Clone, Copy)]
enum Wanted<'a> {
    /// The application's own, which names no source, since it is built from its own folder. A package of the same name from
    /// a registry or a repository is another package.
    BuiltHere,
    /// The only one of its name.
    Only,
    Version(&'a [u8]),
}

/// Why nothing can be said from a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// There is no `[[package]]` in it, and in a lock file there is at least the application's own.
    NoLockFile,
    /// None of its packages is the application, built from its own folder.
    NotInIt,
}

const fn same(one: &[u8], other: &[u8]) -> bool {
    if one.len() != other.len() {
        return false;
    }
    let mut at = 0;
    while at < one.len() {
        if one[at] != other[at] {
            return false;
        }
        at += 1;
    }

    true
}

/// Where the line ends that a place is in. Eight bytes at a turn: the compiler takes longer for the turn than for them.
const fn line_end(text: &[u8], mut at: usize) -> usize {
    let mut rest = text.split_at(at).1;
    loop {
        at += match rest {
            [b'\n', ..] => return at,
            [_, b'\n', ..] => return at + 1,
            [_, _, b'\n', ..] => return at + 2,
            [_, _, _, b'\n', ..] => return at + 3,
            [_, _, _, _, b'\n', ..] => return at + 4,
            [_, _, _, _, _, b'\n', ..] => return at + 5,
            [_, _, _, _, _, _, b'\n', ..] => return at + 6,
            [_, _, _, _, _, _, _, b'\n', ..] => return at + 7,
            [_, _, _, _, _, _, _, _, after @ ..] => {
                rest = after;
                8
            }
            _ => return text.len(),
        }
    }
}

/// Where the line behind this one begins, or the text's end.
const fn next_line(text: &[u8], at: usize) -> usize {
    let end = line_end(text, at);
    if end < text.len() { end + 1 } else { end }
}

/// Where a `[` stands, of every second byte from a place on, or the text's end. An entry begins with two of them, and one
/// of the two is among those, so half of the text is enough to find it.
const fn next_bracket(text: &[u8], mut at: usize) -> usize {
    let mut rest = text.split_at(at).1;
    loop {
        at += match rest {
            [_, b'[', ..] => return at + 1,
            [_, _, _, b'[', ..] => return at + 3,
            [_, _, _, _, _, b'[', ..] => return at + 5,
            [_, _, _, _, _, _, _, b'[', ..] => return at + 7,
            [_, _, _, _, _, _, _, _, _, b'[', ..] => return at + 9,
            [_, _, _, _, _, _, _, _, _, _, _, b'[', ..] => return at + 11,
            [_, _, _, _, _, _, _, _, _, _, _, _, _, b'[', ..] => return at + 13,
            [_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, b'[', ..] => return at + 15,
            [_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, after @ ..] => {
                rest = after;
                16
            }
            _ => return text.len(),
        }
    }
}

/// Whether a text goes on with some words at a place.
const fn goes_on(text: &[u8], at: usize, words: &[u8]) -> bool {
    at + words.len() <= text.len() && same(text.split_at(at).1.split_at(words.len()).0, words)
}

/// Where the next entry begins: behind the `[[package]]` line that comes first from a place on. None is at 0.
const fn next_entry(text: &[u8], mut at: usize) -> usize {
    loop {
        let bracket = next_bracket(text, at);
        if bracket == text.len() {
            return 0;
        }
        at = bracket + 1;
        let head = if text[bracket - 1] == b'[' {
            bracket - 1
        } else {
            bracket
        };
        if head != 0 && text[head - 1] != b'\n' {
            continue;
        }
        let line = text.split_at(head).1;
        if let Some(b"[[package]]\n") = line.first_chunk() {
            return head + 12;
        }
        // On Windows Git may write the file with two characters at a line's end.
        if let Some(b"[[package]]\r\n") = line.first_chunk() {
            return head + 13;
        }
    }
}

const NAME: &[u8] = b"name = \"";

/// What is between the quotes of a line that begins with these words.
const fn quoted(from: usize, line: &[u8], words: &[u8]) -> Option<Span> {
    let end = match line {
        [.., b'"', b'\r'] => line.len() - 2,
        [.., b'"'] => line.len() - 1,
        _ => return None,
    };

    if end >= words.len() && goes_on(line, 0, words) {
        Some(Span::new(from + words.len(), from + end))
    } else {
        None
    }
}

/// The entry that begins at a place. Its dependencies come last, and are read by whoever wants them.
const fn entry(text: &[u8], mut at: usize) -> Entry {
    let mut entry = Entry {
        name: Span::NONE,
        version: Span::NONE,
        source: None,
        dependencies: text.len(),
    };
    while at < text.len() {
        let end = line_end(text, at);
        let line = text.split_at(end).0.split_at(at).1;
        match line {
            [b'n', ..] => {
                if let Some(name) = quoted(at, line, NAME) {
                    entry.name = name;
                }
            }
            [b'v', ..] => {
                if let Some(version) = quoted(at, line, b"version = \"") {
                    entry.version = version;
                }
            }
            [b's', ..] => entry.source = quoted(at, line, b"source = \""),
            [b'd', ..] => {
                entry.dependencies = next_line(text, end);
                break;
            }
            [b'[', ..] => break,
            _ => {}
        }
        at = end + 1;
    }

    entry
}

/// Where a word ends in a dependency's line.
const fn word_end(text: &[u8], mut at: usize) -> usize {
    while at < text.len() && !matches!(text[at], b' ' | b'"' | b'\n') {
        at += 1;
    }

    at
}

/// The dependency whose line begins at a place: its name, and its version where two of that name are in use.
const fn dependency(text: &[u8], line: usize) -> (Span, Option<Span>) {
    let from = line + b" \"".len();
    let to = word_end(text, from);
    let name = Span::new(from, to);
    if goes_on(text, to, b" ") {
        (name, Some(Span::new(to + 1, word_end(text, to + 1))))
    } else {
        (name, None)
    }
}

const fn kind(text: &[u8], entry: &Entry) -> Kind {
    if let b"laravel-rust" = entry.name.of(text) {
        return Kind::Framework;
    }
    let mut line = entry.dependencies;
    while goes_on(text, line, b" \"") {
        // With its version behind it where two are in use.
        if let Some(b" \"laravel-rust\"" | b" \"laravel-rust ") = text.split_at(line).1.first_chunk() {
            return Kind::Laravel;
        }
        line = next_line(text, line);
    }

    Kind::Crate
}

/// Where a package came from, in a word.
const fn source(text: &[u8], entry: &Entry) -> &'static str {
    let Some(source) = entry.source else {
        return "local";
    };
    match source.of(text) {
        b"registry+https://github.com/rust-lang/crates.io-index" | b"sparse+https://index.crates.io/" => "crates.io",
        [b'g', b'i', b't', b'+', ..] => "git",
        [b'p', b'a', b't', b'h', b'+', ..] => "local",
        source if goes_on(source, 0, b"registry+") || goes_on(source, 0, b"sparse+") => "registry",
        _ => "other",
    }
}

/// The name an entry is shown by.
const fn shown(text: &[u8], name: Span) -> Span {
    if name.length() > PUBLISHER.len() && goes_on(name.of(text), 0, PUBLISHER) {
        Span::new(name.from as usize + PUBLISHER.len(), name.to as usize)
    } else {
        name
    }
}

/// Whether one line stands before another on the screen: the framework, the Laravel packages, the rest, each by name.
const fn before(text: &[u8], one: &Line, other: &Line) -> bool {
    if one.kind as u8 != other.kind as u8 {
        return (one.kind as u8) < other.kind as u8;
    }
    let (name, other) = (one.name.of(text), other.name.of(text));
    let mut at = 0;
    while at < name.len() && at < other.len() {
        if name[at] != other[at] {
            return name[at] < other[at];
        }
        at += 1;
    }

    name.len() < other.len()
}

/// The entry of this name that will do, by its number among those that begin at `entries`. Cargo sorts them, and the
/// dependencies of each, by name. So whoever looks for one dependency after the other begins at the number of the last one,
/// and each entry is looked at once; the look goes round, so that nothing hangs on that order.
const fn entry_of(text: &[u8], entries: &[u32], first: usize, name: &[u8], wanted: Wanted<'_>) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    let mut number = first;
    loop {
        let at = entries[number] as usize;
        let from = at + NAME.len();
        // Asked of nearly every entry in vain: so by the closing quote and the first letter before anything is called.
        if from + name.len() < text.len()
            && text[from + name.len()] == b'"'
            && text[from] == name[0]
            && goes_on(text, from, name)
            && goes_on(text, at, NAME)
        {
            let found = entry(text, at);
            let will_do = match wanted {
                Wanted::BuiltHere => found.source.is_none(),
                Wanted::Only => true,
                Wanted::Version(version) => same(found.version.of(text), version),
            };
            if will_do {
                return Some(number);
            }
        }
        number += 1;
        if number == entries.len() {
            number = 0;
        }
        if number == first {
            return None;
        }
    }
}

/// How many places there have to be for the entries of a text, and for the packages it is built from: as many as could
/// stand in it.
#[must_use]
pub const fn room(text: &str) -> usize {
    text.len() / 4 + 1
}

/// How much is kept of a text: so many lines, with names and versions that are so long together.
#[derive(Clone, Copy)]
struct Size {
    lines: usize,
    bytes: usize,
}

/// Finds the entries of what the application depends on directly, and writes down where each begins, in the order the
/// application's own entry names them. `entries` and `found` have the text's [`room`], with 0 in each place.
const fn find(application: &[u8], text: &[u8], entries: &mut [u32], found: &mut [u32]) -> Result<Size, Unread> {
    let (mut count, mut at) = (0, next_entry(text, 0));
    if at == 0 {
        return Err(Unread::NoLockFile);
    }
    while at != 0 {
        entries[count] = Span::new(at, at).from;
        count += 1;
        at = next_entry(text, at);
    }
    let entries = entries.split_at(count).0;
    let Some(application) = entry_of(text, entries, 0, application, Wanted::BuiltHere) else {
        return Err(Unread::NotInIt);
    };
    let mut line = entry(text, entries[application] as usize).dependencies;
    let mut last = 0;
    let mut size = Size { lines: 0, bytes: 0 };
    while goes_on(text, line, b" \"") {
        let (name, version) = dependency(text, line);
        let wanted = match version {
            Some(version) => Wanted::Version(version.of(text)),
            None => Wanted::Only,
        };
        if let Some(number) = entry_of(text, entries, last, name.of(text), wanted) {
            last = number;
            let entry = entry(text, entries[number] as usize);
            found[size.lines] = entries[number];
            size.lines += 1;
            size.bytes += shown(text, entry.name).length() + entry.version.length();
        }
        line = next_line(text, line);
    }

    Ok(size)
}

/// Reads the entries that were found, sorts them, and copies their names and versions out of the text into one of their
/// own. A piece of the lock file's text would take all of it along into the program.
const fn keep(text: &[u8], found: &[u32], lines: &mut [Line], own: &mut [u8]) {
    let mut count = 0;
    while count < lines.len() {
        let entry = entry(text, found[count] as usize);
        let line = Line {
            name: shown(text, entry.name),
            version: entry.version,
            source: source(text, &entry),
            kind: kind(text, &entry),
        };
        // Behind all it doesn't stand before: two of one name stay as the application's entry has them.
        let mut place = count;
        while place > 0 && before(text, &line, &lines[place - 1]) {
            lines[place] = lines[place - 1];
            place -= 1;
        }
        lines[place] = line;
        count += 1;
    }
    let (mut each, mut end) = (0, 0);
    while each < lines.len() {
        lines[each].name = copied(text, lines[each].name, own, end);
        lines[each].version = copied(text, lines[each].version, own, lines[each].name.to as usize);
        end = lines[each].version.to as usize;
        each += 1;
    }
}

const fn copied(text: &[u8], piece: Span, own: &mut [u8], from: usize) -> Span {
    let to = from + piece.length();
    own.split_at_mut(to)
        .0
        .split_at_mut(from)
        .1
        .copy_from_slice(piece.of(text));

    Span::new(from, to)
}

/// The names and versions that were copied. Each was cut at a quote or at a space, and so between two characters.
const fn as_text(own: &[u8]) -> &str {
    match str::from_utf8(own) {
        Ok(own) => own,
        Err(_) => panic!("a name or a version was cut in the middle of a character"),
    }
}

/// Where a lock file has what the application depends on directly: the first of the two things
/// [`packages!`](crate::packages) has the compiler work out. The second, [`Kept`], is of a size that this one knows.
pub struct Found<const ROOM: usize> {
    places: [u32; ROOM],
    lines: usize,
    bytes: usize,
}

impl<const ROOM: usize> Found<ROOM> {
    /// Reads the text of a lock file, with the [`room`] it asks for.
    ///
    /// # Errors
    ///
    /// [`Unread`] when the text is no lock file, or isn't the application's.
    pub const fn read(application: &str, text: &str) -> Result<Self, Unread> {
        let (mut entries, mut places) = ([0; ROOM], [0; ROOM]);
        match find(application.as_bytes(), text.as_bytes(), &mut entries, &mut places) {
            Ok(Size { lines, bytes }) => Ok(Self { places, lines, bytes }),
            Err(why) => Err(why),
        }
    }

    /// How many packages were found.
    #[must_use]
    pub const fn lines(&self) -> usize {
        self.lines
    }

    /// How long their names and versions are together.
    #[must_use]
    pub const fn bytes(&self) -> usize {
        self.bytes
    }
}

/// What the program holds of a lock file: what the Packages screen shows, and nothing else.
pub struct Kept<const LINES: usize, const BYTES: usize> {
    lines: [Line; LINES],
    text: [u8; BYTES],
}

impl<const LINES: usize, const BYTES: usize> Kept<LINES, BYTES> {
    /// Takes over what was found in a text.
    #[must_use]
    pub const fn of<const ROOM: usize>(found: &Found<ROOM>, text: &str) -> Self {
        let mut kept = Self {
            lines: [Line::NONE; LINES],
            text: [0; BYTES],
        };
        keep(text.as_bytes(), &found.places, &mut kept.lines, &mut kept.text);

        kept
    }

    /// What the Packages screen is given.
    #[must_use]
    pub const fn packages(&'static self) -> Packages {
        Packages {
            text: Cow::Borrowed(as_text(&self.text)),
            lines: Cow::Borrowed(&self.lines),
        }
    }
}

impl Packages {
    /// The direct dependencies of the package named `application`, from the text of the
    /// `Cargo.lock` it was built with. Use [`packages!`](crate::packages), which fills in both and has the compiler read them:
    /// a text that is handed over here is in the program, all of it.
    ///
    /// There are none where the text is no lock file, or has no entry of that package.
    #[must_use]
    pub fn from_lock(application: &str, lock: &str) -> Self {
        let (mut entries, mut found) = (vec![0; room(lock)], vec![0; room(lock)]);
        let lock = lock.as_bytes();
        let Ok(size) = find(application.as_bytes(), lock, &mut entries, &mut found) else {
            return Self::default();
        };
        let (mut lines, mut text) = (vec![Line::NONE; size.lines], vec![0; size.bytes]);
        keep(lock, &found, &mut lines, &mut text);

        Self {
            text: as_text(&text).to_owned().into(),
            lines: lines.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: &str = r#"# This file is automatically @generated by Cargo.
# It is not intended for manual editing.
version = 4

[[package]]
name = "blog"
version = "0.1.0"
dependencies = [
 "laravel-rust",
 "serde 1.0.200",
 "shop-admin",
 "spatie-laravel-permission",
 "widgets",
 "gone",
]

[[package]]
name = "laravel-rust"
version = "0.4.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aa"
dependencies = [
 "serde 1.0.200",
]

[[package]]
name = "serde"
version = "0.9.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "bb"

[[package]]
name = "serde"
version = "1.0.200"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "cc"

[[package]]
name = "shop-admin"
version = "0.2.0"
dependencies = [
 "laravel-rust",
]

[[package]]
name = "spatie-laravel-permission"
version = "0.1.7"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "dd"
dependencies = [
 "laravel-rust",
 "serde 1.0.200",
]

[[package]]
name = "transitive-only"
version = "9.9.9"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "ee"

[[package]]
name = "widgets"
version = "3.1.4"
source = "git+https://example.test/widgets#abc123"
dependencies = [
 "laravel-rust-extra",
]

[metadata]
name = "not-a-package"
"#;

    /// What the screen shows of each: its name, its version, what it is and where it came from.
    fn shown_of(application: &str, lock: &str) -> Vec<[String; 4]> {
        let packages = Packages::from_lock(application, lock);

        packages
            .lines
            .iter()
            .map(|line| {
                [
                    line.name.read(&packages.text),
                    line.version.read(&packages.text),
                    line.kind.label(),
                    line.source,
                ]
                .map(str::to_owned)
            })
            .collect()
    }

    /// A lock file of the application `blog` and of what it depends on, each named with its version and its source.
    fn lock_of(packages: &[(&str, &str, Option<&str>)], dependencies: &[&str]) -> String {
        let mut lock =
            "version = 4\n\n[[package]]\nname = \"blog\"\nversion = \"0.1.0\"\ndependencies = [\n".to_owned();
        for dependency in dependencies {
            lock += &format!(" \"{dependency}\",\n");
        }
        lock += "]\n";
        for (name, version, source) in packages {
            lock += &format!("\n[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n");
            if let Some(source) = source {
                lock += &format!("source = \"{source}\"\n");
            }
        }

        lock
    }

    #[test]
    fn the_applications_direct_dependencies_are_read_from_its_lock_file() {
        assert_eq!(
            shown_of("blog", LOCK),
            [
                ["laravel-rust", "0.4.0", "Framework", "crates.io"],
                ["shop-admin", "0.2.0", "Laravel package", "local"],
                ["spatie-laravel-permission", "0.1.7", "Laravel package", "crates.io"],
                ["serde", "1.0.200", "Rust crate", "crates.io"],
                ["widgets", "3.1.4", "Rust crate", "git"],
            ],
            "the framework, then the Laravel packages, then the rest; the version named is the one shown"
        );
    }

    #[test]
    fn a_lock_file_reads_the_same_in_each_format_cargo_has_written_it_in() {
        let read = shown_of("blog", LOCK);
        assert_eq!(shown_of("blog", &LOCK.replace("version = 4\n", "version = 3\n")), read);
        assert_eq!(
            shown_of("blog", &LOCK.replace('\n', "\r\n")),
            read,
            "with a line's end as on Windows"
        );
        assert_eq!(shown_of("blog", LOCK.split("\n[metadata]").next().unwrap()), read);
        assert_eq!(
            shown_of("blog", LOCK.split("\n\n[metadata]").next().unwrap()),
            read,
            "with no end of its last line"
        );

        // The first two named no format, had each dependency with its version and its source, and the checksums at the end.
        let mut first = LOCK.replace("version = 4\n\n", "");
        let index = "registry+https://github.com/rust-lang/crates.io-index";
        for (named, with) in [
            ("laravel-rust", format!("laravel-rust 0.4.0 ({index})")),
            ("serde 1.0.200", format!("serde 1.0.200 ({index})")),
            ("shop-admin", "shop-admin 0.2.0".to_owned()),
            (
                "widgets",
                "widgets 3.1.4 (git+https://example.test/widgets#abc123)".to_owned(),
            ),
        ] {
            first = first.replace(&format!(" \"{named}\",\n"), &format!(" \"{with}\",\n"));
        }
        let first: String = first
            .lines()
            .filter(|line| !line.starts_with("checksum"))
            .map(|line| format!("{line}\n"))
            .collect();
        assert!(first.contains(&format!(" \"serde 1.0.200 ({index})\",\n")));
        assert_eq!(
            shown_of(
                "blog",
                &format!("{first}\"checksum serde 1.0.200 ({index})\" = \"cc\"\n")
            ),
            read
        );
    }

    #[test]
    fn a_source_is_named_for_what_it_is_and_not_for_how_it_starts() {
        for (written, named) in [
            (None, "local"),
            (
                Some("registry+https://github.com/rust-lang/crates.io-index"),
                "crates.io",
            ),
            (Some("sparse+https://index.crates.io/"), "crates.io"),
            // An address that begins as the public registry's does is another registry.
            (
                Some("registry+https://github.com/rust-lang/crates.io-index-evil"),
                "registry",
            ),
            (Some("sparse+https://crates.example.test/index/"), "registry"),
            (Some("git+https://example.test/crate.git#0123abc"), "git"),
            (Some("git+https://example.test/crate.git?branch=main#0123abc"), "git"),
            (Some("path+file:///srv/crates/thing"), "local"),
            (Some("something else"), "other"),
        ] {
            let lock = lock_of(&[("thing", "1.0.0", written)], &["thing"]);
            assert_eq!(
                shown_of("blog", &lock),
                [["thing", "1.0.0", "Rust crate", named]],
                "{written:?}"
            );
        }
    }

    #[test]
    fn a_crate_that_is_there_twice_is_shown_in_the_version_that_is_named() {
        let index = Some("registry+https://github.com/rust-lang/crates.io-index");
        let packages = [
            ("rand", "0.8.6", index),
            ("rand", "0.9.2", index),
            ("rand", "0.10.1", None),
            ("rand_core", "0.9.3", index),
            ("anyhow", "1.0.100", index),
        ];
        let both = lock_of(&packages, &["anyhow", "rand 0.8.6", "rand 0.10.1", "rand_core"]);
        assert_eq!(
            shown_of("blog", &both),
            [
                ["anyhow", "1.0.100", "Rust crate", "crates.io"],
                ["rand", "0.8.6", "Rust crate", "crates.io"],
                ["rand", "0.10.1", "Rust crate", "local"],
                ["rand_core", "0.9.3", "Rust crate", "crates.io"],
            ],
            "two of one name stay in the order the application's entry has them"
        );
        // Whatever the order of the entries, and of the names.
        let turned: Vec<_> = packages.iter().rev().copied().collect();
        let turned = lock_of(&turned, &["rand_core", "rand 0.8.6", "rand 0.10.1", "anyhow"]);
        assert_eq!(shown_of("blog", &turned), shown_of("blog", &both));
        assert!(
            shown_of(
                "blog",
                &lock_of(&packages, &["rand 0.7.0", "ran", "rand_cor", "rand_core2"])
            )
            .is_empty()
        );
    }

    #[test]
    fn a_text_that_says_nothing_of_the_application_says_why() {
        let read = |application, text: &str| {
            let room = room(text);
            find(application, text.as_bytes(), &mut vec![0; room], &mut vec![0; room]).map(|size| size.lines)
        };
        let manifest = "[package]\nname = \"blog\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n";
        for text in [
            "",
            "[",
            "[[package]]",
            "[[packages]]\n",
            "a = \"[[package]]\"\n",
            " [[package]]\n",
            manifest,
        ] {
            assert_eq!(read(b"blog", text), Err(Unread::NoLockFile), "{text:?}");
            assert!(Packages::from_lock("blog", text).is_empty());
        }
        for application in ["shop", "blo", "blogs", "not-a-package", "serde", ""] {
            assert_eq!(
                read(application.as_bytes(), LOCK),
                Err(Unread::NotInIt),
                "{application:?}"
            );
            assert!(Packages::from_lock(application, LOCK).is_empty());
        }
        assert_eq!(
            read(b"transitive-only", LOCK),
            Err(Unread::NotInIt),
            "it comes from a registry"
        );
        assert_eq!(read(b"", &lock_of(&[("", "1.0.0", None)], &[])), Err(Unread::NotInIt));
        assert_eq!(read(b"blog", LOCK), Ok(5));
        assert_eq!(
            read(b"blog", &lock_of(&[], &[])),
            Ok(0),
            "an application may depend on nothing"
        );
    }

    /// The compiler reads the same as the program would, whatever is in the way: `packages!` has no other reader.
    #[test]
    fn what_is_kept_of_a_text_is_as_long_as_what_it_shows() {
        const FOUND: Found<{ room(LOCK) }> = match Found::read("blog", LOCK) {
            Ok(found) => found,
            Err(_) => panic!("it is a lock file"),
        };
        const KEPT: Kept<{ FOUND.lines() }, { FOUND.bytes() }> = Kept::of(&FOUND, LOCK);
        const PACKAGES: Packages = KEPT.packages();

        assert_eq!(PACKAGES, Packages::from_lock("blog", LOCK));
        assert_eq!(
            PACKAGES.text,
            "laravel-rust0.4.0shop-admin0.2.0spatie-laravel-permission0.1.7serde1.0.200widgets3.1.4"
        );
    }
}
