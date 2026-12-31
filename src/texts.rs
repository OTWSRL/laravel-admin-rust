//! The texts that packages keep, for whoever has to find something in all of them, or to change it wherever it stands.
//!
//! A post's body, an earlier version of it and a note's text each lie in a table that only their own package knows. A site
//! that moves to another address, and a package whose files do, have to find the old address in all of them. So each package
//! says how its texts are gone through and how one of them is written, and whoever looks for something asks the admin.

use std::fmt;
use std::sync::Arc;

use crate::belongings::Piece;
use crate::section::standing;
use crate::sign_in::Pending;

/// The texts a package keeps. Register them with [`Admin::texts`](crate::Admin::texts).
///
/// # What belongs to them
///
/// Everything somebody wrote that a visitor or an editor may be shown: a body and an excerpt, and also what is in the Trash,
/// an earlier version, and what a form kept while somebody typed. What is left out comes back with its old words on the day
/// somebody restores it.
///
/// # Who asks
///
/// A command, as a rule, or a package that offers one: whoever may go through every text of the site. No person's rights are
/// asked here, so nothing that answers a visitor or an editor should go through them.
///
/// ```ignore
/// struct NoteTexts;
///
/// impl Texts for NoteTexts {
///     fn id(&self) -> &str {
///         "notes"
///     }
///
///     async fn holding(&self, words: &str, piece: &Piece) -> laravel::Result<Vec<Text>> {
///         let behind: i64 = piece.behind().unwrap_or("0").parse()?;
///         let notes = Note::query()
///             .filter(Note::text.contains(words) & Note::id.gt(behind))
///             .order_by(Note::id.asc())
///             .limit(piece.at_most() as u64)
///             .get()
///             .await?;
///
///         Ok(notes.into_iter().map(|note| Text::new(note.id, format!("Note {}", note.id), note.text)).collect())
///     }
///
///     async fn rewrite(&self, text: &Text, new: &str) -> laravel::Result<bool> {
///         let id: i64 = text.key().parse()?;
///
///         db::transaction(async |_| {
///             let held = Note::query().filter(Note::id.eq(id)).lock_for_update().first().await?;
///             // Somebody else changed it since it was read: it is left as it is by now.
///             let Some(mut note) = held.filter(|note| note.text == text.text()) else {
///                 return Ok(false);
///             };
///             update!(note { text: new }).await?;
///
///             Ok(true)
///         })
///         .await
///     }
/// }
///
/// // In a provider's `register`, or the application's `with_services`:
/// app.admin().texts(NoteTexts);
/// ```
pub trait Texts: Send + Sync + 'static {
    /// The name of these texts: lowercase letters, digits, `-` and `_`. No two have one.
    fn id(&self) -> &str;

    /// The next texts that `words` may stand in, letter for letter: at most [`Piece::at_most`] of them, in one order that
    /// no change of a text turns round, each [behind](Piece::behind) the one whose [key](Text::key) was named. An empty
    /// answer is the end.
    ///
    /// One that doesn't hold the words is no mistake, and is passed over: a database that takes `A` for `a`, or an underscore for
    /// any letter, finds more than it should. One that holds them and is left out is never found.
    fn holding(&self, words: &str, piece: &Piece) -> impl Future<Output = laravel::Result<Vec<Text>>> + Send;

    /// Writes `new` in the place of `text`, if that is still what stands there, and says whether it did. `false` is for one
    /// that somebody changed or deleted since it was read.
    ///
    /// The two are compared letter for letter, behind a lock on the row: a statement that says `where body = ..` takes `A` for
    /// `a` on some databases. A text that wouldn't be kept whole, such as one that is too long for its column, is an error.
    /// Nobody edited it: when it was changed, and by whom, stays as it was.
    fn rewrite(&self, text: &Text, new: &str) -> impl Future<Output = laravel::Result<bool>> + Send;
}

/// One text, as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    key: String,
    title: String,
    text: String,
}

impl Text {
    /// The text `text`, which its package finds again by `key`. `title` says to a person which one it is: "Post 12, Opening
    /// hours", "An earlier version of post 12".
    #[must_use]
    pub fn new(key: impl ToString, title: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            key: key.to_string(),
            title: title.into(),
            text: text.into(),
        }
    }

    /// What its package finds it by.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Which one it is, in words.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// What it says.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// [`Texts`] behind a pointer.
pub(crate) trait AnyTexts: Send + Sync {
    fn id(&self) -> &str;
    fn holding<'a>(&'a self, words: &'a str, piece: &'a Piece) -> Pending<'a, Vec<Text>>;
    fn rewrite<'a>(&'a self, text: &'a Text, new: &'a str) -> Pending<'a, bool>;
}

impl<T: Texts> AnyTexts for T {
    fn id(&self) -> &str {
        Texts::id(self)
    }

    fn holding<'a>(&'a self, words: &'a str, piece: &'a Piece) -> Pending<'a, Vec<Text>> {
        Box::pin(Texts::holding(self, words, piece))
    }

    fn rewrite<'a>(&'a self, text: &'a Text, new: &'a str) -> Pending<'a, bool> {
        Box::pin(Texts::rewrite(self, text, new))
    }
}

/// How many texts are read in one go. Each may be as long as a book, and all of them are in memory at once.
const AT_ONCE: usize = 10;

/// Every text of every package that holds the same words, a few at a time: see [`Admin::texts_holding`](crate::Admin::texts_holding).
pub struct TextsHolding {
    words: String,
    packages: Vec<Arc<dyn AnyTexts>>,
    /// Which of them is gone through, and the text it came to.
    at: usize,
    behind: Option<String>,
}

impl fmt::Debug for TextsHolding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TextsHolding")
            .field("words", &self.words)
            .field("packages", &self.packages())
            .finish_non_exhaustive()
    }
}

impl TextsHolding {
    pub(crate) const fn new(words: String, packages: Vec<Arc<dyn AnyTexts>>) -> Self {
        Self {
            words,
            packages,
            at: 0,
            behind: None,
        }
    }

    /// The [ids](Texts::id) of the packages whose texts it goes through, in their order. None at all means that no package
    /// said which texts it keeps, and not that nothing holds the words.
    #[must_use]
    pub fn packages(&self) -> Vec<&str> {
        self.packages.iter().map(|package| package.id()).collect()
    }

    /// The next few of them, all of one package, or `None` when there are no more. Of what is written meanwhile, a text
    /// behind the place it came to is among them, and one before it isn't.
    ///
    /// # Errors
    ///
    /// When a package fails, with its name. Whoever goes on after that begins with the next package.
    pub async fn next(&mut self) -> laravel::Result<Option<Vec<FoundText>>> {
        while let Some(package) = self.packages.get(self.at) {
            let piece = Piece::new(AT_ONCE, self.behind.as_deref());
            let found = match standing(|| package.holding(&self.words, &piece)).await {
                Ok(found) if found.last().is_some_and(|last| piece.behind() == Some(last.key())) => {
                    Err(laravel::Error::msg("it came no further than it was"))
                }
                found => found,
            };
            let package = Arc::clone(package);
            self.behind = found
                .as_ref()
                .ok()
                .and_then(|found| found.last())
                .map(|last| last.key().to_owned());
            if self.behind.is_none() {
                self.at += 1;
            }
            let found = found
                .map_err(|error| error.context(format!("the texts of `{}` can't be gone through", package.id())))?;
            let holding: Vec<FoundText> = found
                .into_iter()
                .filter(|text| text.text.contains(&self.words))
                .map(|text| FoundText {
                    package: Arc::clone(&package),
                    text,
                })
                .collect();
            if !holding.is_empty() {
                return Ok(Some(holding));
            }
        }

        Ok(None)
    }
}

/// One text that holds the words that were looked for.
pub struct FoundText {
    package: Arc<dyn AnyTexts>,
    text: Text,
}

impl fmt::Debug for FoundText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FoundText")
            .field("package", &self.package.id())
            .field("key", &self.text.key)
            .finish_non_exhaustive()
    }
}

impl FoundText {
    /// The [id](Texts::id) of the package it belongs to.
    #[must_use]
    pub fn package(&self) -> &str {
        self.package.id()
    }

    /// Which one it is, in its package's words.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.text.title
    }

    /// What it says.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text.text
    }

    /// Writes `new` in its place, if it still says what it said when it was read. `false` when somebody changed or deleted
    /// it since: go through the texts once more to come to it again.
    ///
    /// # Errors
    ///
    /// When its package fails, with its name and the text's.
    pub async fn rewrite(&self, new: &str) -> laravel::Result<bool> {
        standing(|| self.package.rewrite(&self.text, new))
            .await
            .map_err(|error| {
                error.context(format!(
                    "the text `{}` of `{}` can't be written",
                    self.text.key,
                    self.package.id()
                ))
            })
    }
}
