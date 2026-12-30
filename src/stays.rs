//! What a page says of a change that came to nothing in its time, or of which nobody knows. The page stays as it stands: what
//! was typed, what was ticked and where somebody was. The page of an error in its place would lose all of that.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use laravel::http::Method;
use laravel::http::middleware::TimedOut;
use laravel::prelude::*;

use crate::access::{ManyWait, NoRoom, NoTimeLeft};
use crate::behind::{LookedTooLong, TookTooLong};
use crate::http::is_of_a_page_that_stays;
use crate::sign_in::Held;
use crate::unmade::{Said, Unmade};

const NOTHING: &str = "This took too long and was given up. Nothing was changed: send it again.";
const IN_THE_WAY: &str = "Another change was in the way of this one. Nothing was changed: send it again.";
const A_PART: &str = "This took too long and was given up after a part of it was done. Look how it stands now before you send \
                      it again.";
/// Behind the words of a refusal.
const DONE_BEFORE: &str = " A part of it was done before that: look how it stands now.";
const NOT_SAID: &str =
    "The database did not say whether this was done. Look how it stands now before you send it again.";
const NOT_TOLD: &str =
    "This took too long to be answered. It can't be told whether it was done: look before you send it again.";

/// What became of the changes that one request asked for, in whatever task of its own they were made.
#[derive(Default)]
pub(crate) struct Became {
    /// Of one that may be kept, too.
    kept: AtomicBool,
    undone: AtomicBool,
    /// What the list says of a bulk action that was refused.
    refused: OnceLock<String>,
}

impl Became {
    /// Of the request at work, or of the job or the command.
    pub(crate) async fn here() -> Arc<Self> {
        laravel::context::once(async || Arc::default()).await
    }

    pub(crate) fn is(&self, kept: bool) {
        let mark = if kept { &self.kept } else { &self.undone };
        mark.store(true, Ordering::Release);
    }

    /// Whether one of them is kept, or may be.
    pub(crate) fn is_kept(&self) -> bool {
        self.kept.load(Ordering::Acquire)
    }

    /// The request is answered with a `403` next, and there is one answer.
    pub(crate) fn is_refused(&self, words: String) {
        self.refused.get_or_init(|| words);
    }
}

/// What the page that sent a change says of it, or the program.
#[derive(Debug, PartialEq, Eq)]
struct OnThePage {
    words: Cow<'static, str>,
    /// Whether nothing was changed, so that it can be sent again as it stands.
    is_unmade: bool,
}

impl OnThePage {
    /// What is said of a change that failed with `error`. `None` for an error that a page of its own is for.
    ///
    /// That nothing was changed is said of the admin's own functions alone. What a package did before it gave up by itself is
    /// not known here.
    fn of(error: &laravel::Error, became: &Became) -> Option<Self> {
        let look = |words: &'static str| {
            Some(Self {
                words: words.into(),
                is_unmade: false,
            })
        };
        let is_kept = became.is_kept();
        // Not of one that something else came to, such as what follows a change that is made.
        if let Some(Said { why, words }) = error.downcast_ref() {
            return Some(Self {
                words: words.clone(),
                is_unmade: *why != Unmade::NotKnown && !is_kept,
            });
        }
        if let Some(refusal) = became.refused.get() {
            let part = if is_kept { DONE_BEFORE } else { "" };

            return Some(Self {
                words: format!("{refusal}{part}").into(),
                is_unmade: !is_kept,
            });
        }
        let is_late = error.status().as_u16() == 504;
        let why = Unmade::of(error);
        let unmade: Cow<'static, str> = match why {
            Some(Unmade::NotKnown) => return look(NOT_SAID),
            _ if error.is::<Held>() => Held.to_string().into(),
            _ if error.is::<ManyWait>() => ManyWait.to_string().into(),
            _ if error.is::<NoRoom>() => NoRoom.to_string().into(),
            _ if error.is::<TookTooLong>() || error.is::<LookedTooLong>() || error.is::<NoTimeLeft>() => NOTHING.into(),
            // The database gave it up before the admin did, and it was undone.
            Some(why) if !is_late && became.undone.load(Ordering::Acquire) => match why {
                Unmade::InTheWay => IN_THE_WAY.into(),
                _ => NOTHING.into(),
            },
            _ if is_late || error.is::<TimedOut>() => return look(NOT_TOLD),
            _ => return None,
        };
        if is_kept {
            return look(A_PART);
        }

        Some(Self {
            words: unmade,
            is_unmade: true,
        })
    }
}

/// Answers a change that ran into a limit with what its page says of it, in place of the page of an error. The status stays,
/// so whatever watches the site sees what it saw. Only a page of the admin's that runs the script which is served now, or a
/// program that asks for JSON, can read it: anybody else gets the page of the error.
///
/// Every answer passes it on its way out of [`LoadAccess`](crate::access::LoadAccess).
pub(crate) struct Stays {
    is_read: bool,
}

impl Stays {
    pub(crate) fn of(request: &Request) -> Self {
        let reads = matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS);

        Self {
            is_read: is_of_a_page_that_stays(request) || (!reads && request.expects_json()),
        }
    }

    pub(crate) async fn on(&self, response: Response) -> Response {
        // All it costs an answer that is no error is this look at its status.
        if !self.is_read || !(response.status().is_client_error() || response.status().is_server_error()) {
            return response;
        }
        let Some(error) = response.error() else {
            return response;
        };
        let Some(OnThePage { words, is_unmade }) = OnThePage::of(error, &*Became::here().await) else {
            return response;
        };

        // By `nothing_changed` a page knows these words from those of any other error.
        let mut said = response.with_body(Json(
            serde_json::json!({ "message": words, "nothing_changed": is_unmade }),
        ));
        said.headers_mut().remove("x-inertia");

        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What follows a change that is made, and fails with another change's words.
    #[derive(Debug)]
    struct Follows(Said);

    impl std::fmt::Display for Follows {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("the change is made, and what follows it failed")
        }
    }

    impl std::error::Error for Follows {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn words_are_said_of_the_change_that_failed_with_them_and_of_no_other() {
        let words = "Others were at that printer. Nothing was changed: send it again.";
        let became = Became::default();
        let said = Unmade::InTheWay.said(words);
        let on_the_page = OnThePage {
            words: words.into(),
            is_unmade: true,
        };
        assert_eq!(OnThePage::of(&said, &became), Some(on_the_page));

        let why = Unmade::InTheWay;
        let follows = laravel::Error::from(Follows(Said {
            why,
            words: words.into(),
        }));
        assert_eq!(OnThePage::of(&follows, &became), None);
    }

    /// SQLite's one writer was at work for as long as the connection waits: the change never began.
    #[laravel::test]
    async fn a_change_that_could_not_begin_changed_nothing() -> laravel::Result<()> {
        let folder = std::env::temp_dir().join(format!("admin-stays-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        let file = folder.join("busy.sqlite");
        // As one that is served: in the environment `testing` a change is a part of a test's own transaction.
        let app = laravel::Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("APP_ENV", "staging")
            .with_env("DB_CONNECTION", "sqlite")
            .with_env(
                "DATABASE_URL",
                format!("sqlite://{}?mode=rwc&busy_timeout=100", file.display()),
            )
            .with_env("DB_MAX_CONNECTIONS", "2")
            .create();
        let told = app
            .scope(async || {
                let writer = laravel::db::begin().await?;
                let made = crate::made_within(5, async |_| Ok(())).await;
                writer.rollback().await?;
                let error = made.expect_err("another one writes");
                assert_eq!(Unmade::of(&error), Some(Unmade::WaitedInVain), "{error:#}");

                Ok::<_, laravel::Error>(OnThePage::of(&error, &*Became::here().await))
            })
            .await;
        std::fs::remove_dir_all(&folder)?;
        let nothing = OnThePage {
            words: NOTHING.into(),
            is_unmade: true,
        };
        assert_eq!(told?, Some(nothing));

        Ok(())
    }
}
