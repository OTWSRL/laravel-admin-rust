//! Why a change came to nothing, and whether it may be made again from its start.

use std::error::Error;

use laravel::db::{AfterCommitError, DatabaseError, ErrorKind};

use crate::behind::NotKnown;

/// What a change made with [`tried_within`](crate::tried_within) fails with when what it went by no longer stands once it
/// holds its rows: a place it chose before that somebody has taken by now, say. Nothing of it is kept, and it is made again
/// from its start, which looks anew.
///
/// ```ignore
/// if !still_free(&place).await? {
///     return Err(BeginAgain.into());
/// }
/// ```
///
/// A change that says so on its last try, and one made in another way than that, fails with this error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeginAgain;

impl std::fmt::Display for BeginAgain {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("nothing was changed: other changes took what this one went by, each time it was begun")
    }
}

impl Error for BeginAgain {}

/// Why a change came to nothing at no fault of its own, for the sentence a person is told: sent again a moment later the
/// same change may go through. Only of [`NotKnown`](Self::NotKnown) it can't be said that nothing was changed.
///
/// ```ignore
/// match Unmade::of(&error) {
///     Some(Unmade::NotKnown) => "Look whether the printer was added before you send it again.",
///     Some(_) => "Nothing was changed: others were at the same printer. Send it again.",
///     None => return Err(error),
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unmade {
    /// Another change was in its way: the database ended this one for it, or it found that itself ([`BeginAgain`]).
    InTheWay,
    /// It waited for what another change holds, for as long as the database lets one wait.
    WaitedInVain,
    /// It wasn't through in its own time, in what its request had left, or in what the database gives a statement.
    OutOfTime,
    /// The database didn't say whether it is kept: it may have been made ([`NotKnown`](struct@NotKnown)).
    NotKnown,
}

impl Unmade {
    /// Why the change that failed with `error` came to nothing, or `None` for an error that is another's to answer: one of the
    /// site's, a refusal, and what comes after a commit, since that change is made.
    ///
    /// The database's own error is found inside another one too, such as that of a library which sent the statement.
    #[must_use]
    pub fn of(error: &laravel::Error) -> Option<Self> {
        if error
            .chain()
            .any(|cause| is_or_says::<NotKnown>(cause, &NotKnown.to_string()))
        {
            return Some(Self::NotKnown);
        }
        // Something was kept on another connection, and would be made twice.
        if error
            .chain()
            .any(|cause| is_or_says::<AfterCommitError>(cause, COMMITTED))
        {
            return None;
        }
        if error.status().as_u16() == 504 {
            return Some(Self::OutOfTime);
        }
        if error.chain().any(|cause| cause.is::<BeginAgain>()) {
            return Some(Self::InTheWay);
        }

        error.chain().find_map(|cause| {
            let server = cause.downcast_ref::<DatabaseError>()?.as_server_error()?;

            match (server.kind, server.mysql_errno, server.code.as_deref()) {
                // MariaDB says 1020 where another change overtook what this one had read. SQLite says so with 517, and that
                // a table is taken by a connection it shares its cache with, both at once and not after a wait.
                (ErrorKind::Deadlock | ErrorKind::SerializationFailure | ErrorKind::Locked, ..)
                | (_, Some(1020), _)
                | (ErrorKind::Busy, _, Some("517")) => Some(Self::InTheWay),
                (ErrorKind::Busy, ..) | (_, Some(1205), _) | (_, _, Some("55P03")) => Some(Self::WaitedInVain),
                (_, Some(1969 | 3024), _) | (_, _, Some("57014")) => Some(Self::OutOfTime),
                _ => None,
            }
        })
    }
}

/// What the framework says of an [`AfterCommitError`].
const COMMITTED: &str = "database transaction committed, but an after-commit callback failed";

/// Whether `cause` is an `E`. Where a library took it over as any error of the framework's it stands in a box, which has
/// its `words` and what caused it, and hides that it is one.
fn is_or_says<E: Error + 'static>(cause: &(dyn Error + 'static), words: &str) -> bool {
    cause.is::<E>() || cause.to_string().ends_with(words)
}

/// Whether SQLite's one writer was at work for as long as a connection waits for it.
pub(crate) fn waited_for_the_writer(error: &laravel::Error) -> bool {
    Unmade::of(error) == Some(Unmade::WaitedInVain)
        && error.chain().any(|cause| {
            cause
                .downcast_ref::<DatabaseError>()
                .and_then(DatabaseError::as_server_error)
                .is_some_and(|server| server.kind == ErrorKind::Busy)
        })
}
