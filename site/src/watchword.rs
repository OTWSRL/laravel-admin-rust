//! A word of a person's own that is asked for after the password: the example of a step every
//! sign-in passes ([`SignInStep`]), and of the section where a person sets it up. It is kept in
//! memory, as its hash. Only who has set a word is asked for one.
//!
//! Whoever forgot theirs can have another one mailed, which works once. Not while their password is
//! one that a mailed link set ([`Person::password_came_by_mail`]): then somebody who reads their
//! mail has the password already, and this word would be no second thing to know.
//!
//! Another word ends what the word before it let in ([`SignInStep::mark_stands`]): the person's other
//! sessions are asked for the new one.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use laravel::db::{self, col};
use laravel::hash::{self, PasswordHash};
use laravel::mail::{self, Message};
use laravel::time::{Timestamp, ToSpan};
use otwdesign_admin::mail::{Private, reaches_people};
use otwdesign_admin::{
    About, Act, Answer, Asks, Button, Card, Checked, Field, Invalid, Person, Section, Sending, SignInStep, Visit, Way,
    Ways,
};

struct Word {
    hash: PasswordHash,
    /// Another one for each word that is set, also for the same word set again.
    mark: String,
}

/// Each person's word, by their id.
static WORDS: LazyLock<Mutex<BTreeMap<String, Word>>> = LazyLock::new(Mutex::default);

fn words() -> MutexGuard<'static, BTreeMap<String, Word>> {
    WORDS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The word that was mailed to a person, by their id, and until when it works.
static MAILED: LazyLock<Mutex<BTreeMap<String, (PasswordHash, Timestamp)>>> = LazyLock::new(Mutex::default);

/// The mark of the word this person has.
fn mark_of(user_id: &str) -> Option<String> {
    words().get(user_id).map(|word| word.mark.clone())
}

fn mailed() -> MutexGuard<'static, BTreeMap<String, (PasswordHash, Timestamp)>> {
    MAILED.lock().unwrap_or_else(PoisonError::into_inner)
}

const LEAST: usize = 6;
/// How long a mailed word works, in minutes. A minute after one was sent there may be another.
const WORKS: i64 = 10;

pub struct Watchword;

impl SignInStep for Watchword {
    fn name(&self) -> &str {
        "watchword"
    }

    async fn ways(&self, person: &Person, _: &Visit) -> laravel::Result<Ways> {
        let Some(mark) = mark_of(person.id()) else {
            return Ok(Ways::none());
        };
        let own = Way::new("word", "Your watchword", "Type your watchword.");
        if !reaches_people().await.is_people() {
            return Ok(Ways::of([own]).marked(mark));
        }
        // Asked only where it matters: it is a statement.
        if person.password_came_by_mail().await? {
            return Ok(Ways::of([own]).marked(mark).say(
                "You set your password by a link in an email, so no word can be mailed to you before you have signed in \
                 with your own. If you forgot it too, ask somebody who manages users to set a new password for you.",
            ));
        }

        Ok(Ways::of([
            own,
            Way::new("mail", "A word by email", "Type the word we just mailed you.").sends(),
        ])
        .marked(mark))
    }

    /// The words are in memory, so it is known here who has one. The query finds them, and nobody else is asked.
    fn may_ask(&self, user_id: &str, _: &Visit) -> Option<db::Builder> {
        if !words().contains_key(user_id) {
            return None;
        }

        Some(db::table("accounts").filter(col("id").eq(user_id.parse::<i64>().ok()?)))
    }

    async fn mark(&self, person: &Person) -> laravel::Result<String> {
        Ok(mark_of(person.id()).unwrap_or_default())
    }

    /// Known here as well, so nobody whose word is the same costs a statement. For the others it is a query that finds
    /// nothing.
    fn mark_stands(&self, user_id: &str, mark: &str) -> Option<db::Builder> {
        if mark_of(user_id).is_some_and(|now| now == mark) {
            return None;
        }

        Some(db::table("accounts").filter(col("id").is_null()))
    }

    async fn send(&self, person: &Person, _way: &str, _: &Visit) -> laravel::Result<Sending> {
        let now = laravel::now().timestamp();
        let last = mailed().get(person.id()).map(|(_, end)| *end);
        if last.is_some_and(|end| end - now > laravel::time::SignedDuration::from_mins(WORKS - 1)) {
            return Ok(Sending::Refused(
                "Wait a minute before you ask for another word.".to_owned(),
            ));
        }
        let word = laravel::str::random(10);
        let hash = hash::make(word.clone()).await?;
        mailed().insert(person.id().to_owned(), (hash, now + WORKS.minutes()));
        let message = Message::new()
            .subject("A word to sign in with")
            .text(format!(
                "Type this word to sign in: {word}\n\nIt works once, for {WORKS} minutes."
            ))
            .with(Private);
        mail::to(person.email()).queue(message).await?;

        Ok(Sending::Sent)
    }

    async fn check(&self, person: &Person, way: &str, code: &str, _: &Visit) -> laravel::Result<Checked> {
        if way != "mail" {
            let word = words().get(person.id()).map(|word| word.hash.clone());

            return Ok(match word {
                Some(word) => hash::check(code, word).await,
                None => false,
            }
            .into());
        }
        let Some((word, end)) = mailed().get(person.id()).cloned() else {
            return Ok(Checked::Wrong);
        };
        let right = laravel::now().timestamp() < end && hash::check(code, word.clone()).await;

        // It works once: of two that bring it at one moment, the one that takes it away.
        Ok((right && {
            let mut mailed = mailed();
            let there = mailed
                .get(person.id())
                .is_some_and(|(kept, _)| kept.as_str() == word.as_str());
            if there {
                mailed.remove(person.id());
            }
            there
        })
        .into())
    }
}

impl Section for Watchword {
    fn id(&self) -> &str {
        "watchword"
    }

    fn title(&self) -> &str {
        "Watchword"
    }

    async fn show(&self, about: &About) -> laravel::Result<Option<Card>> {
        let set = words().contains_key(about.person().id());
        let card = Card::new().text("A word that is asked for after the password, at every sign-in to the admin.");

        Ok(Some(match (set, about.own()) {
            (true, own) => card.row(
                "Watchword",
                "Set",
                Some(
                    Button::new("remove", if own { "Remove" } else { "Remove it for them" })
                        .removes()
                        .confirm("Remove the watchword?"),
                ),
            ),
            (false, true) => card
                .field(
                    Field::text("word", "Watchword")
                        .max(64)
                        .help("Six letters or more, without spaces."),
                )
                .buttons([Button::new("set", "Set watchword").primary()]),
            // Nobody sets a word for somebody else.
            (false, false) => card.row("Watchword", "Not set", None),
        }))
    }

    /// Whoever sits at an open session can't take the word away.
    fn asks(&self, action: &str) -> Asks {
        if action == "remove" {
            Asks::EachTime
        } else {
            Asks::Lately
        }
    }

    async fn act(&self, act: &Act) -> laravel::Result<Answer> {
        let person = act.about().person().id().to_owned();
        match act.action() {
            "set" if act.about().own() => {
                let word = act.value("word");
                if word.chars().count() < LEAST || word.contains(char::is_whitespace) {
                    return Ok(Answer::refused(Invalid::field(
                        "word",
                        format!("A watchword has {LEAST} letters or more, and no spaces."),
                    )));
                }
                // The slow part comes before the change.
                let hash = hash::make(word).await?;
                let mark = laravel::str::random(16);
                let set = Word {
                    hash,
                    mark: mark.clone(),
                };
                act.change(async move {
                    words().insert(person, set);

                    Ok(())
                })
                .await?;

                // They just typed it, so this session isn't asked for it. Any other is.
                Ok(
                    Answer::done("Your watchword is set. It is asked for at your next sign-in.")
                        .passed()
                        .marked(mark),
                )
            }
            "remove" => {
                act.change(async move {
                    words().remove(&person);

                    Ok(())
                })
                .await?;

                Ok(Answer::done("The watchword was removed."))
            }
            _ => laravel::abort!(404),
        }
    }
}
