//! The texts that packages keep, gone through by whoever looks for the same words in all of them.
//!
//! The one who looks here is a site that moved to another address. The packages are two that know nothing of each other
//! or of it: one with notes in a table, and one with signs that it keeps in memory and finds loosely.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::console::{Command, Console, clap};
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::model::{create, model, update};
use laravel::testing::prelude::*;
use otwdesign_admin::{Admin, Piece, RegistersAdmin, Text, Texts};

const OLD: &str = "http://old.example.com/a_b/";
const NEW: &str = "https://www.example.com/a_b/";

/// Of the table that the tests of what people have make as well.
#[model(table = "kept_notes")]
struct Note {
    id: i64,
    owner_id: i64,
    text: String,
}

struct Notes;

impl Texts for Notes {
    fn id(&self) -> &str {
        "notes"
    }

    async fn holding(&self, words: &str, piece: &Piece) -> laravel::Result<Vec<Text>> {
        let behind: i64 = piece.behind().unwrap_or("0").parse()?;
        let notes = Note::query()
            .filter(Note::text.contains(words) & Note::id.gt(behind))
            .order_by(Note::id.asc())
            .limit(piece.at_most() as u64)
            .get()
            .await?;

        Ok(notes
            .into_iter()
            .map(|note| Text::new(note.id, format!("Note {}", note.id), note.text))
            .collect())
    }

    async fn rewrite(&self, text: &Text, new: &str) -> laravel::Result<bool> {
        let id: i64 = text.key().parse()?;

        db::transaction(async |_| {
            let held = Note::query().filter(Note::id.eq(id)).lock_for_update().first().await?;
            let Some(mut note) = held.filter(|note| note.text == text.text()) else {
                return Ok(false);
            };
            update!(note { text: new }).await?;

            Ok(true)
        })
        .await
    }
}

/// What a package does in the place of what it should.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Does {
    Fails,
    Panics,
    ComesNoFurther,
}

/// Every sign, whether or not it holds the words; and how many were asked for each time.
#[derive(Clone, Default)]
struct Signs {
    signs: Arc<Mutex<Vec<String>>>,
    asked: Arc<Mutex<Vec<usize>>>,
    does: Option<Does>,
}

impl Texts for Signs {
    fn id(&self) -> &str {
        "signs"
    }

    async fn holding(&self, _: &str, piece: &Piece) -> laravel::Result<Vec<Text>> {
        self.asked.lock().unwrap().push(piece.at_most());
        match self.does {
            Some(Does::Fails) => return Err(laravel::Error::msg("the signs are away")),
            Some(Does::Panics) => panic!("the signs fell down"),
            // Whoever goes on asking for ever ends here as well, and is found out.
            Some(Does::ComesNoFurther) if self.asked.lock().unwrap().len() > 100 => return Ok(Vec::new()),
            Some(Does::ComesNoFurther) => return Ok(vec![Text::new(1, "A sign", "nothing")]),
            None => {}
        }
        let behind: usize = piece.behind().map_or(Ok(0), str::parse)?;
        let signs = self.signs.lock().unwrap();

        Ok((behind..signs.len())
            .take(piece.at_most())
            .map(|at| Text::new(at + 1, format!("Sign {}", at + 1), signs[at].clone()))
            .collect())
    }

    async fn rewrite(&self, text: &Text, new: &str) -> laravel::Result<bool> {
        let at: usize = text.key().parse()?;
        let mut signs = self.signs.lock().unwrap();
        if signs[at - 1] != text.text() {
            return Ok(false);
        }
        new.clone_into(&mut signs[at - 1]);

        Ok(true)
    }
}

/// The site moved: every text that names its old address gets the new one.
#[derive(clap::Parser)]
#[command(name = "site:moved")]
struct Moved;

impl Command for Moved {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let mut texts = laravel::resolve::<Admin>().await?.texts_holding(OLD);
        while let Some(found) = texts.next().await? {
            for text in found {
                if text.rewrite(&text.text().replace(OLD, NEW)).await? {
                    console.info(format!("{}: {}", text.package(), text.title()));
                }
            }
        }

        Ok(0)
    }
}

fn site(signs: &Signs) -> ApplicationBuilder {
    let signs = signs.clone();

    bare().with_services(move |app| {
        app.admin().texts(Notes).texts(signs.clone());
        app.commands().add::<Moved>();
    })
}

async fn notes() -> laravel::Result<Vec<String>> {
    Note::query().order_by(Note::id.asc()).pluck(Note::text).await
}

/// More texts than are read in one go, some of which only look alike to a database: each that holds the address, letter for
/// letter, is given the new one, and no other is touched.
#[laravel::test]
async fn a_site_that_moved_finds_its_old_address_in_every_text_of_every_package() -> laravel::Result<()> {
    let signs = Signs::default();
    let app = site(&signs).create();
    app.scope(async || {
        let mut expected = Vec::new();
        for nth in 0..25 {
            create!(Note {
                owner_id: 1,
                text: format!("{nth}: <a href=\"{OLD}{nth}\">{OLD}</a>")
            })
            .await?;
            expected.push(format!("{nth}: <a href=\"{NEW}{nth}\">{NEW}</a>"));
        }
        for alike in [
            "HTTP://OLD.example.com/a_b/",
            "http://old.example.com/aXb/",
            "nothing of it",
            "",
        ] {
            create!(Note {
                owner_id: 1,
                text: alike
            })
            .await?;
            expected.push(alike.to_owned());
        }
        signs.signs.lock().unwrap().extend((0..23).map(|nth| match nth % 11 {
            10 => format!("{OLD}{nth}"),
            _ => "nothing of it".to_owned(),
        }));

        let moved = app.command("site:moved").await;

        moved.assert_successful();
        assert_eq!(notes().await?, expected);
        let said = format!("{}{}", moved.output(), moved.error_output());
        assert_eq!(said.matches("notes: Note ").count(), 25, "{said}");
        assert!(
            said.contains("signs: Sign 11") && said.contains("signs: Sign 22"),
            "{said}"
        );
        assert_eq!(signs.signs.lock().unwrap()[10], format!("{NEW}10"));
        let asked = std::mem::take(&mut *signs.asked.lock().unwrap());
        assert!(
            asked.iter().all(|at_most| *at_most == 10) && asked.len() == 4,
            "{asked:?}"
        );
        app.command("site:moved").await.assert_successful();
        assert_eq!(notes().await?, expected);

        Ok(())
    })
    .await
}

/// Somebody saves a text between its reading and its writing: what they saved stays, and is found the next time.
#[laravel::test]
async fn a_text_that_was_saved_since_it_was_read_is_left_as_it_was_saved() -> laravel::Result<()> {
    let app = site(&Signs::default()).create();
    app.scope(async || {
        let mut note = create!(Note {
            owner_id: 1,
            text: format!("{OLD} once")
        })
        .await?;
        let gone = create!(Note {
            owner_id: 1,
            text: format!("{OLD} for a while")
        })
        .await?;
        let admin = laravel::resolve::<Admin>().await?;
        let found = admin.texts_holding(OLD).next().await?.expect("two texts");
        assert_eq!(
            found
                .iter()
                .map(|text| (text.package(), text.title().to_owned()))
                .collect::<Vec<_>>(),
            [
                ("notes", format!("Note {}", note.id)),
                ("notes", format!("Note {}", gone.id))
            ]
        );
        update!(note {
            text: format!("{OLD} twice")
        })
        .await?;
        Note::query().filter(Note::id.eq(gone.id)).delete().await?;

        for text in &found {
            assert!(!text.rewrite("written over").await?, "{}", text.title());
        }

        assert_eq!(notes().await?, [format!("{OLD} twice")]);
        app.command("site:moved").await.assert_successful();
        assert_eq!(notes().await?, [format!("{NEW} twice")]);

        Ok(())
    })
    .await
}

/// A package that fails, panics or goes round in a circle is named, and whoever goes on comes to the next one.
#[laravel::test]
async fn a_package_that_fails_is_named_and_the_others_are_still_gone_through() -> laravel::Result<()> {
    for (does, why) in [
        (Does::Fails, "the signs are away"),
        (Does::Panics, "it panicked"),
        (Does::ComesNoFurther, "it came no further than it was"),
    ] {
        let signs = Signs {
            does: Some(does),
            ..Signs::default()
        };
        let app = bare()
            .with_services(move |app| {
                app.admin().texts(signs.clone()).texts(Notes);
            })
            .create();
        app.scope(async || {
            create!(Note { owner_id: 1, text: OLD }).await?;
            let mut texts = laravel::resolve::<Admin>().await?.texts_holding(OLD);
            assert_eq!(texts.packages(), ["signs", "notes"]);

            let said = format!("{:#}", texts.next().await.expect_err("it fails"));

            assert!(
                said.contains("the texts of `signs` can't be gone through") && said.contains(why),
                "{said}"
            );
            let found = texts.next().await?.expect("the note");
            assert_eq!((found.len(), found[0].package()), (1, "notes"));
            assert!(texts.next().await?.is_none() && texts.next().await?.is_none());

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

#[laravel::test]
async fn two_of_one_name_are_an_application_that_does_not_start() {
    let app = site(&Signs::default())
        .with_services(|app| {
            app.admin().texts(Signs::default());
        })
        .create();
    let said = app.boot().await.expect_err("it doesn't start").to_string();

    assert!(said.contains("two of the admin's texts are named `signs`"), "{said}");
}
