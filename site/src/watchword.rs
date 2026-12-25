//! A word of a person's own that is asked for after the password: the example of a step every
//! sign-in passes ([`SignInStep`]), and of the section where a person sets it up. It is kept in
//! memory, as its hash. Only who has set a word is asked for one.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use laravel::hash::{self, PasswordHash};
use otwdesign_admin::{
    About, Act, Answer, Asks, Button, Card, Checked, Field, Invalid, Person, Section, SignInStep, Visit, Way, Ways,
};

/// Each person's word, by their id.
static WORDS: LazyLock<Mutex<BTreeMap<String, PasswordHash>>> = LazyLock::new(Mutex::default);

fn words() -> MutexGuard<'static, BTreeMap<String, PasswordHash>> {
    WORDS.lock().unwrap_or_else(PoisonError::into_inner)
}

const LEAST: usize = 6;

pub struct Watchword;

impl SignInStep for Watchword {
    fn name(&self) -> &str {
        "watchword"
    }

    async fn ways(&self, person: &Person, _: &Visit) -> laravel::Result<Ways> {
        Ok(if words().contains_key(person.id()) {
            Ways::of([Way::new("word", "Your watchword", "Type your watchword.")])
        } else {
            Ways::none()
        })
    }

    async fn check(&self, person: &Person, _way: &str, code: &str, _: &Visit) -> laravel::Result<Checked> {
        let word = words().get(person.id()).cloned();

        Ok(match word {
            Some(word) => hash::check(code, word).await,
            None => false,
        }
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
                let word = hash::make(word).await?;
                act.change(async move {
                    words().insert(person, word);

                    Ok(())
                })
                .await?;

                // They just typed it, so this session isn't asked for it.
                Ok(Answer::done("Your watchword is set. It is asked for at your next sign-in.").passed())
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
