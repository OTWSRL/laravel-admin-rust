//! A line under what somebody writes: the example of a section on Profile and Edit User that has
//! nothing to do with signing in. Kept in memory.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use otwdesign_admin::{About, Act, Answer, Button, Card, Field, Section};

static SIGNATURES: LazyLock<Mutex<BTreeMap<String, String>>> = LazyLock::new(Mutex::default);

fn signatures() -> MutexGuard<'static, BTreeMap<String, String>> {
    SIGNATURES.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Signatures;

impl Section for Signatures {
    fn id(&self) -> &str {
        "signature"
    }

    fn title(&self) -> &str {
        "Signature"
    }

    async fn show(&self, about: &About) -> laravel::Result<Option<Card>> {
        let signature = signatures().get(about.person().id()).cloned().unwrap_or_default();

        Ok(Some(
            Card::new()
                .field(
                    Field::text("line", "Signature")
                        .max(80)
                        .initial(signature)
                        .help("A line under every note."),
                )
                .buttons([Button::new("save", "Save signature")]),
        ))
    }

    async fn act(&self, act: &Act) -> laravel::Result<Answer> {
        if act.action() != "save" {
            laravel::abort!(404);
        }
        let (person, line) = (act.about().person().id().to_owned(), act.value("line").to_owned());
        act.change(async move {
            signatures().insert(person, line);

            Ok(())
        })
        .await?;

        Ok(Answer::done("Signature saved."))
    }
}
