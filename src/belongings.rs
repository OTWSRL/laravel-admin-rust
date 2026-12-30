//! What people have in a package's tables, and who gets it when one of them is deleted.
//!
//! A post has an author and a file somebody who uploaded it. When that person is deleted from the Users screen, the
//! page that asks once more says how much is theirs, and offers to give it to somebody else, as WordPress does. The
//! admin knows none of those tables: it asks each package that says it has such things.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use laravel::db::{self, Driver};
use laravel::task::sleep;
use tokio::time::{Instant, timeout_at};

use crate::access::{Access, Allowed};
use crate::behind::{FOR_A_PACKAGE, at_most, in_time, tried_for, whole};
use crate::capability::DELETE_USERS;
use crate::extension::refused;
use crate::resource::Invalid;
use crate::section::standing;
use crate::sign_in::{Held, Pending, Person};
use crate::user::AdminUser;

/// What people have in a package's tables. Register it with [`Admin::belongings`](crate::Admin::belongings).
///
/// # When it is asked
///
/// Whoever deletes users on the Users screen comes to a page that names them, says what is [theirs](Self::of), and
/// leaves it as it is unless they choose somebody to give it to. Only then [`give`](Self::give) is called. A user who
/// is deleted elsewhere, by the application or a command, is deleted as before: nobody asks.
///
/// # What is counted is what is given
///
/// `give` hands over every row that `of` counted: what is in the Trash, a draft, an upload that isn't through. Say so in
/// the words where a list shows it apart: "12 posts", "2 posts in the Trash".
///
/// ```ignore
/// struct Notes;
///
/// impl Belongings for Notes {
///     fn id(&self) -> &str {
///         "notes"
///     }
///
///     async fn of(&self, users: &[String]) -> laravel::Result<Vec<String>> {
///         let users: Vec<i64> = users.iter().filter_map(|user| user.parse().ok()).collect();
///
///         Ok(match Note::query().filter(Note::owner_id.is_in(users)).count().await? {
///             0 => vec![],
///             1 => vec!["1 note".to_owned()],
///             many => vec![format!("{many} notes")],
///         })
///     }
///
///     async fn give(&self, from: &str, to: &Person, piece: &Piece) -> laravel::Result<Given> {
///         let (from, to): (i64, i64) = (from.parse()?, to.id().parse()?);
///         let behind: i64 = piece.behind().unwrap_or("0").parse()?;
///         // The next of theirs, in the order of the keys, and then the change by those keys.
///         let ids: Vec<i64> = Note::query()
///             .filter(Note::owner_id.eq(from) & Note::id.gt(behind))
///             .order_by(Note::id.asc())
///             .limit(piece.at_most() as u64)
///             .pluck(Note::id)
///             .await?;
///         let theirs = Note::query().filter(Note::id.is_in(ids.clone()) & Note::owner_id.eq(from));
///         let given = update!(theirs { owner_id: to }).await?;
///
///         Ok(piece.given(given, &ids))
///     }
/// }
///
/// // In a provider's `register`, or the application's `with_services`:
/// app.admin().belongings(Notes);
/// ```
pub trait Belongings: Send + Sync + 'static {
    /// The name of these things: lowercase letters, digits, `-` and `_`. No two have one. The log calls them by it.
    fn id(&self) -> &str;

    /// What is theirs, all of `users` together, in the words the page shows: `["12 posts", "1 page"]`. Nothing, when they
    /// have nothing. The ids come from the address; those of people who aren't on the Users screen are left out.
    ///
    /// The packages are asked one after the other and have four seconds together. When one fails or is late the page
    /// says that it doesn't know all of it, and the log says why.
    fn of(&self, users: &[String]) -> impl Future<Output = laravel::Result<Vec<String>>> + Send;

    /// Gives the next `piece` of what is `from`'s to `to`: at most [`Piece::at_most`] rows, of those
    /// [behind](Piece::behind) the place it came to before.
    ///
    /// It runs in a transaction of the admin's, so its statements go to the default connection. `to` is there, is
    /// another one than `from`, and stays until that transaction is through. Mostly it is the very transaction that deletes `from`.
    /// For somebody with a hundred thousand rows it is one for each piece, before that, and what was given stays given
    /// whatever comes after it.
    ///
    /// # How it ends
    ///
    /// [`Given::all`] says that nothing of theirs is left behind the place it was asked from. [`Given::up_to`] says how far
    /// it came, and it is asked again from there. So go through the rows in one order that no change turns round, the one
    /// of their keys as a rule, and name a later place each time: one that names the same place twice is stopped. At the
    /// deletion it is asked from the beginning, and has to find what came to be `from`'s meanwhile.
    ///
    /// A row that `to` can't have, such as one of which they have the like, is for the package to settle: delete it, leave it
    /// out of what is looked for, or refuse with words. Where more than five pieces of rows are found and none of them is given,
    /// `from` isn't deleted, and the log names the package.
    ///
    /// To keep it from being done, fail with words for whoever asked: `Err(Invalid::form("Eve keeps no notes.").into())`.
    /// With that, and with any other error, the user is not deleted. It has three seconds.
    fn give(&self, from: &str, to: &Person, piece: &Piece) -> impl Future<Output = laravel::Result<Given>> + Send;
}

/// How much [`Belongings::give`] is to give in one go, and from where.
#[derive(Debug, Clone)]
pub struct Piece {
    at_most: usize,
    behind: Option<String>,
}

impl Piece {
    /// The next `at_most` behind the place `behind`. The admin makes these; it is here for the tests of a package.
    #[must_use]
    pub fn new(at_most: usize, behind: Option<&str>) -> Self {
        Self {
            at_most,
            behind: behind.map(str::to_owned),
        }
    }

    /// How many rows at the most.
    #[must_use]
    pub const fn at_most(&self) -> usize {
        self.at_most
    }

    /// The place the last piece came to, as the package named it. `None` at the beginning.
    #[must_use]
    pub fn behind(&self) -> Option<&str> {
        self.behind.as_deref()
    }

    /// What to answer once this piece is given, for rows that are gone through by their keys. `found` are the keys of the rows
    /// that were looked for, in their order, and `many` is how many of them were changed: fewer, where somebody else changed one
    /// in between. As many found as there may be in one piece means that there can be more behind the last.
    pub fn given(&self, many: impl TryInto<usize>, found: &[impl ToString]) -> Given {
        let many = many.try_into().unwrap_or(usize::MAX);

        match found.last() {
            Some(last) if found.len() >= self.at_most => Given::up_to(many, last.to_string()),
            _ => Given::all(many),
        }
    }
}

/// What a piece came to: see [`Belongings::give`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "the admin goes on by it"]
pub struct Given {
    many: usize,
    up_to: Option<String>,
}

impl Given {
    /// `many` were given, and nothing is left behind them.
    pub const fn all(many: usize) -> Self {
        Self { many, up_to: None }
    }

    /// `many` were given, and there may be more behind `place`.
    pub fn up_to(many: usize, place: impl Into<String>) -> Self {
        Self {
            many,
            up_to: Some(place.into()),
        }
    }

    /// How many were given.
    #[must_use]
    pub const fn many(&self) -> usize {
        self.many
    }

    /// The place it came to, where there may be more behind it.
    #[must_use]
    pub fn place(&self) -> Option<&str> {
        self.up_to.as_deref()
    }
}

/// [`Belongings`] behind a pointer.
pub(crate) trait AnyBelongings: Send + Sync {
    fn id(&self) -> &str;
    fn of<'a>(&'a self, users: &'a [String]) -> Pending<'a, Vec<String>>;
    fn give<'a>(&'a self, from: &'a str, to: &'a Person, piece: &'a Piece) -> Pending<'a, Given>;
}

impl<B: Belongings> AnyBelongings for B {
    fn id(&self) -> &str {
        Belongings::id(self)
    }

    fn of<'a>(&'a self, users: &'a [String]) -> Pending<'a, Vec<String>> {
        Box::pin(Belongings::of(self, users))
    }

    fn give<'a>(&'a self, from: &'a str, to: &'a Person, piece: &'a Piece) -> Pending<'a, Given> {
        Box::pin(Belongings::give(self, from, to, piece))
    }
}

/// How many rows a package gives in one go: fewer than any database takes in one statement.
const AT_ONCE: usize = 1_000;
/// How many pieces of each package are given in the transaction that deletes somebody, with the lock on users and roles held.
/// Of more, the most is given before it.
const WITH_THE_DELETION: usize = 5;
/// How long the packages have to say what is theirs, in seconds.
const SAID_IN: u64 = 4;
/// How long a piece has in all, in seconds, each time it is made again included.
const PIECE_TAKES: u16 = 8;
/// How long a piece waits for whatever changes the account of the one who gets it.
pub(crate) const WAITS: Duration = Duration::from_secs(3);

/// What keeps somebody's things from being given away, and them from being deleted: nothing of that transaction is kept.
#[derive(Debug)]
pub(crate) enum NotGiven {
    /// There is more of this package's than the deletion itself gives.
    More(String),
    /// The packages weren't through in the time that the deletion has for them.
    Late,
    /// The one who was to get it isn't there any more.
    NobodyToGiveTo,
    /// The request has no more time, and this package was at it.
    OutOfTime(String),
    /// Why, in a package's words or the admin's own.
    Why(String),
}

impl std::fmt::Display for NotGiven {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::More(_) | Self::Late => "There is more than is given in one go.",
            Self::NobodyToGiveTo => "The person who was to get it isn't there any more. Choose somebody else.",
            Self::OutOfTime(_) => "There is a lot, and it isn't through yet. Press the button again to go on.",
            Self::Why(why) => why,
        })
    }
}

impl std::error::Error for NotGiven {}

/// What is theirs, in words, and whether that is all there is to say.
pub(crate) async fn theirs(packages: &[Arc<dyn AnyBelongings>], users: &[String]) -> (Vec<String>, bool) {
    let until = Instant::now() + Duration::from_secs(SAID_IN);
    let (mut theirs, mut is_all) = (Vec::new(), true);
    for package in packages {
        let said = match timeout_at(until, standing(|| package.of(users))).await {
            Ok(said) => said,
            Err(_) => Err(laravel::Error::msg("it didn't say in time")),
        };
        match said {
            Ok(words) => theirs.extend(words),
            Err(error) => {
                is_all = false;
                tracing::error!(
                    belongings = package.id(),
                    error = format!("{error:#}"),
                    "Admin: what somebody has can't be said, and the page that asks before they are deleted says so"
                );
            }
        }
    }

    (theirs, is_all)
}

/// Who gets what is somebody's, and the packages that give it.
#[derive(Clone)]
pub(crate) struct Gives {
    pub(crate) to: Person,
    pub(crate) packages: Vec<Arc<dyn AnyBelongings>>,
}

impl Gives {
    /// Gives all that is `from`'s, inside the change that deletes them: [`NotGiven::More`] when that is too much for one, and
    /// [`NotGiven::Late`] when it takes too long there. The one who gets it is held first, as a piece of its own holds them:
    /// whoever saves something for them does it in this order too.
    pub(crate) async fn with_the_deletion(&self, from: &str) -> laravel::Result<usize> {
        if !self.to.stays_there().await? {
            return Err(NotGiven::NobodyToGiveTo.into());
        }

        let through = in_time(Instant::now() + whole(FOR_A_PACKAGE), async {
            let mut given = 0;
            for package in &self.packages {
                let mut behind = None;
                for nth in 0.. {
                    if nth == WITH_THE_DELETION {
                        return Err(NotGiven::More(package.id().to_owned()).into());
                    }
                    let one = piece(&**package, from, &self.to, behind.as_deref()).await?;
                    given += one.many;
                    behind = one.up_to;
                    if behind.is_none() {
                        break;
                    }
                }
            }

            Ok(given)
        });

        through.await.unwrap_or_else(|| Err(NotGiven::Late.into()))
    }

    /// Gives all of it, each piece in a transaction of its own and with no lock on users and roles held, until `until`.
    /// `given` counts what was, also when this fails.
    pub(crate) async fn in_pieces<U: AdminUser>(
        &self,
        (allowed, access): (&Allowed, &Access),
        from: &str,
        until: Instant,
        given: &mut usize,
    ) -> laravel::Result<()> {
        // SQLite has one writer, and whoever waits for it asks again at intervals: it is left alone in between.
        let is_the_only_writer = db::default_connection()?.driver() == Driver::Sqlite;
        for package in &self.packages {
            let mut behind: Option<String> = None;
            loop {
                let began = Instant::now();
                if began >= until {
                    return Err(NotGiven::OutOfTime(package.id().to_owned()).into());
                }
                let one = self
                    .a_piece::<U>((allowed, access), &**package, from, behind.as_deref())
                    .await?;
                *given += one.many;
                behind = one.up_to;
                if behind.is_none() {
                    break;
                }
                if is_the_only_writer {
                    pause(
                        began
                            .elapsed()
                            .clamp(Duration::from_millis(5), Duration::from_millis(100)),
                    )
                    .await;
                }
            }
        }

        Ok(())
    }

    /// One piece, in a transaction of its own that begins with whether whoever asked may still, and whether the one who gets it is
    /// there and stays.
    async fn a_piece<U: AdminUser>(
        &self,
        (allowed, access): (&Allowed, &Access),
        package: &dyn AnyBelongings,
        from: &str,
        behind: Option<&str>,
    ) -> laravel::Result<Given> {
        let began = Instant::now();
        loop {
            let made = tried_for(allowed, PIECE_TAKES, async |_| {
                let now = access.now::<U>().await?;
                if !now.manages().await? || !now.can(DELETE_USERS).await? {
                    laravel::abort!(403);
                }
                if !self.to.stays_there().await? {
                    return Err(NotGiven::NobodyToGiveTo.into());
                }

                at_most(FOR_A_PACKAGE, piece(package, from, &self.to, behind)).await
            })
            .await;
            match made {
                // Whatever has the account lets go of it in a moment. Each pause is another: two that are in each other's way
                // don't come back together.
                Err(error) if error.is::<Held>() && began.elapsed() < WAITS => an_uneven_pause().await,
                made => return made?.known_to_be(),
            }
        }
    }
}

/// How long whoever found an account held waits before it asks again.
pub(crate) async fn an_uneven_pause() {
    let uneven = std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .map_or(0, |since| since.subsec_micros() % 120);

    pause(Duration::from_millis(40 + u64::from(uneven))).await;
}

async fn pause(time: Duration) {
    sleep(laravel::time::SignedDuration::try_from(time).unwrap_or_default()).await;
}

/// Has a package give one piece, and holds it to what it promises: a place that is not the one it was asked from.
async fn piece(package: &dyn AnyBelongings, from: &str, to: &Person, behind: Option<&str>) -> laravel::Result<Given> {
    let piece = Piece::new(AT_ONCE, behind);
    let given = standing(|| package.give(from, to, &piece)).await;
    let given = given.map_err(|error| failed(package, error))?;
    if given.up_to.is_some() && given.up_to.as_deref() == behind {
        tracing::error!(
            belongings = package.id(),
            place = behind,
            "Admin: `Belongings::give` came no further than it was, so it was stopped"
        );

        return Err(NotGiven::Why(NOT_NOW.to_owned()).into());
    }

    Ok(given)
}

/// The end of a deletion that no other press brings further: `package` finds what `user` has and gives nothing of it.
pub(crate) fn gives_nothing(package: &str, user: &str) -> laravel::Error {
    tracing::error!(
        belongings = package,
        user,
        "Admin: `Belongings::give` went through what a user has and gave none of it, so the user wasn't deleted"
    );

    NotGiven::Why("Not all that is theirs can be given away, and the log says why.".to_owned()).into()
}

const NOT_NOW: &str = "What is theirs couldn't be given away, and the log says why.";

/// A package's refusal in its own words, what the database had against the change as it is, and any other error in words of
/// the admin's, with the error in the log.
fn failed(package: &dyn AnyBelongings, error: laravel::Error) -> laravel::Error {
    if let Some(Invalid(why)) = refused(&error) {
        return NotGiven::Why(why.into_values().collect::<Vec<_>>().join(" ")).into();
    }
    if crate::unmade::Unmade::of(&error).is_some() || error.is::<Held>() {
        return error;
    }
    tracing::error!(
        belongings = package.id(),
        error = format!("{error:#}"),
        "Admin: what a user has couldn't be given to somebody else, so the user wasn't deleted"
    );

    NotGiven::Why(NOT_NOW.to_owned()).into()
}
