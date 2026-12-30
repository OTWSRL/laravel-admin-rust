//! The library's files on a page that anybody may open. The library here is a list of this file's own, kept in memory, and
//! the page is one of a site's own: it looks its record up, and asks for the file that record holds.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::testing::prelude::*;
use otwdesign_admin::testing::{Queries, site};
use otwdesign_admin::{Action, Attachment, Column, Library, ListQuery, Listing, RegistersAdmin, Resource};

/// What the library does when it is asked for files that anybody may see.
#[derive(Clone, Default)]
struct Files(Arc<Mutex<Kept>>);

#[derive(Default)]
struct Kept {
    /// What it answers, whatever it was asked.
    says: Vec<(String, Attachment)>,
    fails: bool,
    /// The ids of each time it was asked.
    asked: Vec<Vec<String>>,
}

impl Files {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// It answers with a file for each of `ids`.
    fn says(&self, ids: &[&str]) {
        self.kept().says = ids.iter().map(|id| ((*id).to_owned(), file(id))).collect();
    }

    fn asked(&self) -> Vec<Vec<String>> {
        std::mem::take(&mut self.kept().asked)
    }
}

fn file(id: &str) -> Attachment {
    Attachment::new(format!("/kept/{id}.png"), format!("{id}.png"), "image/png")
        .alt(format!("Picture {id}"))
        .picture(640, 480)
}

impl Resource for Files {
    fn slug(&self) -> &str {
        "files"
    }

    fn label(&self) -> &str {
        "Files"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "see_files"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn grid(&self) -> bool {
        true
    }

    async fn for_visitors(&self, ids: &[String]) -> laravel::Result<Vec<(String, Attachment)>> {
        let mut kept = self.kept();
        kept.asked.push(ids.to_vec());
        if kept.fails {
            return Err(laravel::Error::msg("the files can't be read"));
        }

        Ok(kept.says.clone())
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

/// The records of the site's own page: the name in its address, whether it is published, and the file it holds.
const ALBUMS: [(&str, bool, i64); 3] = [("summer", true, 3), ("next-year", false, 4), ("autumn", true, 9)];

/// The page: `/albums/summer`.
async fn album(Params(name): Params<String>) -> laravel::Result<String> {
    let found = ALBUMS
        .iter()
        .find(|(called, is_public, _)| *called == name && *is_public);
    let Some((_, _, cover)) = found else {
        laravel::abort!(404);
    };
    let files = Library::for_visitors(&[*cover]).await?;

    Ok(files
        .get(cover)
        .map_or_else(|| "no cover".to_owned(), |file| format!("{} ({})", file.url, file.alt)))
}

fn with(files: &Files) -> ApplicationBuilder {
    let files = files.clone();

    site(env!("CARGO_MANIFEST_DIR"))
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/albums/{name}", album);
            });
        })
        .with_services(move |app| {
            app.admin().capability("see_files", "See the files");
            app.admin().resource(files.clone());
            app.admin().library("files");
        })
        .refresh_database()
}

#[laravel::test]
async fn a_page_for_visitors_shows_the_file_of_its_own_published_record() -> laravel::Result<()> {
    let files = Files::default();
    files.says(&["3", "4"]);
    let app = with(&files).create();

    let summer = app.get("/albums/summer").await;
    summer.assert_ok();
    assert_eq!(summer.text(), "/kept/3.png (Picture 3)");
    assert_eq!(files.asked(), [["3"]]);
    // A record that isn't published has no page, so nobody asks for its file.
    app.get("/albums/next-year").await.assert_not_found();
    assert!(files.asked().is_empty());
    // The library has no file 9 any more, or none that anybody may see.
    assert_eq!(app.get("/albums/autumn").await.text(), "no cover");

    Ok(())
}

#[laravel::test]
async fn the_answer_holds_what_was_asked_for_and_nothing_else() -> laravel::Result<()> {
    let files = Files::default();
    let app = with(&files).create();
    app.scope(async || {
        // 5 was asked for and isn't answered. 8 is answered and wasn't asked for, and `07` is no spelling of 7.
        files.says(&["3", "8", "07"]);
        let found = Library::for_visitors(&[3, 5, 7]).await?;
        assert_eq!(found.keys().copied().collect::<Vec<_>>(), [3]);
        assert_eq!(found[&3], file("3"));

        // Nothing to show a visitor: the file is there, and its storage can't be reached.
        files.kept().says = vec![("3".to_owned(), Attachment::new("", "3.png", "image/png"))];
        assert!(Library::for_visitors(&[3]).await?.is_empty());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn many_files_are_asked_for_once_and_the_admin_asks_the_database_nothing() -> laravel::Result<()> {
    let files = Files::default();
    files.says(&["1", "2"]);
    let app = with(&files).create();
    app.scope(async || {
        let queries = Queries::listen();
        assert_eq!(Library::for_visitors(&[2, 1, 2, 2]).await?.len(), 2);
        assert_eq!(files.asked(), [["1", "2"]]);
        let page: Vec<i64> = (1..=200).collect();
        assert_eq!(Library::for_visitors(&page).await?.len(), 2);
        assert_eq!(files.asked().concat().len(), 200);

        assert!(Library::for_visitors(&[]).await?.is_empty());
        let too_many: Vec<i64> = (1..=201).collect();
        let error = Library::for_visitors(&too_many).await.unwrap_err();
        assert!(error.to_string().contains("201 files"), "{error}");
        assert!(files.asked().is_empty(), "neither asks the library");
        assert_eq!(queries.take(), Vec::<String>::new());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn an_error_of_the_library_goes_to_the_page() -> laravel::Result<()> {
    let files = Files::default();
    files.kept().fails = true;
    let app = with(&files).create();
    app.scope(async || {
        let error = Library::for_visitors(&[3]).await.unwrap_err();
        assert!(error.to_string().contains("the files can't be read"), "{error}");
    })
    .await;

    Ok(())
}

#[laravel::test]
async fn without_a_library_there_is_no_file() -> laravel::Result<()> {
    let app = site(env!("CARGO_MANIFEST_DIR")).refresh_database().create();
    app.scope(async || {
        assert!(Library::for_visitors(&[3]).await?.is_empty());

        Ok(())
    })
    .await
}
