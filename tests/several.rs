//! A field that holds several things: the tree of tick boxes and the box of tags. What a page is
//! told of them, what a resource is handed and what is refused, with a resource kept in memory.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{Action, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Row, Values};
use serde_json::{Value, json};

/// The most tags a clip takes, and the longest name of one.
const MOST: usize = 3;
const LONGEST: usize = 10;

/// Clips from the papers: each under any number of topics, with tags.
#[derive(Clone)]
struct Clips {
    kept: Arc<Mutex<Vec<Values>>>,
    /// The value of the last topic offered: a test gives it one that can't be told from two.
    odd: &'static str,
}

impl Resource for Clips {
    fn slug(&self) -> &str {
        "clips"
    }

    fn label(&self) -> &str {
        "Clips"
    }

    fn noun(&self) -> (&str, &str) {
        ("clip", "clips")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    async fn fields(&self, request: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        let mut fields = vec![Field::text("title", "Title")];
        // A form without either says nothing of the file that draws them.
        if request.uri().query() != Some("plain") {
            fields.push(Field::checklist(
                "topics",
                "Topics",
                [
                    ("1", "News", 0),
                    ("12", "Local", 1),
                    ("5", "Science", 0),
                    (self.odd, "Odd", 0),
                ],
            ));
            fields.push(Field::tags("tags", "Tags", "/clips/names/", MOST).max(LONGEST));
        }

        Ok(fields)
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        let kept = self.kept.lock().unwrap();
        let rows = (0..kept.len())
            .map(|index| Row::new(index).cell("title", &kept[index]["title"]))
            .collect();

        Ok(Listing {
            rows,
            total: kept.len() as u64,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let kept = self.kept.lock().unwrap();

        Ok(id.parse::<usize>().ok().and_then(|index| kept.get(index)).cloned())
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut kept = self.kept.lock().unwrap();
        kept.push(values.clone());

        Ok(Ok((kept.len() - 1).to_string()))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let mut kept = self.kept.lock().unwrap();
        let Some(clip) = id.parse::<usize>().ok().and_then(|index| kept.get_mut(index)) else {
            return Ok(None);
        };
        *clip = values.clone();

        Ok(Some(Ok(())))
    }
}

fn clip(topics: &str, tags: &str) -> Values {
    Values::from([
        ("title".to_owned(), "A clip".to_owned()),
        ("topics".to_owned(), topics.to_owned()),
        ("tags".to_owned(), tags.to_owned()),
    ])
}

fn with_clips(kept: Vec<Values>, odd: &'static str) -> (Application, Clips) {
    let clips = Clips {
        kept: Arc::new(Mutex::new(kept)),
        odd,
    };
    let registered = clips.clone();
    let app = bare()
        .with_services(move |app| {
            app.admin().resource(registered.clone());
        })
        .create();

    (app, clips)
}

/// Saves the first clip as a browser does, and answers with what the form says of it then: what
/// is wrong by field, which is nothing when it was saved.
async fn save(app: &Application, session: &TestResponse, topics: &str, tags: &str) -> Value {
    let saved = app
        .put("/admin/clips/0/edit")
        .with_cookies_from(session)
        .form([
            ("values[title]", "A clip"),
            ("values[topics]", topics),
            ("values[tags]", tags),
        ])
        .await;
    saved.assert_redirect_to("/admin/clips/0/edit");
    let page = inertia(app, &saved, "/admin/clips/0/edit").await;

    page["props"]["errors"].clone()
}

#[laravel::test]
async fn a_form_is_told_where_the_two_fields_are_drawn_from_only_when_it_has_one() -> laravel::Result<()> {
    let (app, _) = with_clips(vec![clip("12", "rust")], "9");
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;

        for path in ["/admin/clips/new", "/admin/clips/0/edit"] {
            let page = inertia(&app, &session, path).await;
            let boxes = page["props"]["boxes"].as_str().expect("where the file is");
            assert!(
                boxes.starts_with('/') && boxes.contains("/fields.js"),
                "{path}: {boxes}"
            );
            app.get(boxes).await.assert_ok();

            let fields = &page["props"]["fields"];
            assert_eq!(fields[1]["type"], "checklist");
            assert_eq!(
                fields[1]["options"],
                json!([
                    ["1", "News", 0],
                    ["12", "Local", 1],
                    ["5", "Science", 0],
                    ["9", "Odd", 0]
                ])
            );
            assert_eq!(fields[2]["type"], "tags");
            assert_eq!(fields[2]["options"], json!({ "from": "clips/names", "most": MOST }));

            let plain = inertia(&app, &session, &format!("{path}?plain")).await;
            assert_eq!(plain["props"]["fields"].as_array().map(Vec::len), Some(1));
            assert_eq!(
                plain["props"].get("boxes"),
                None,
                "{path}: a page without them pays nothing"
            );
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_resource_is_handed_each_choice_once_in_the_lists_order_and_no_other() -> laravel::Result<()> {
    let (app, clips) = with_clips(vec![clip("", "")], "9");
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let kept = || clips.kept.lock().unwrap()[0].clone();

        // (what a browser sends, what the resource is handed)
        for (sent, handed) in [
            ("5,1", "1,5"),
            ("12", "12"),
            (" 5 ,, 5,12 , ", "12,5"),
            ("9,5,12,1", "1,12,5,9"),
            ("", ""),
            (" , ,", ""),
        ] {
            assert_eq!(save(&app, &session, sent, "").await, json!({}), "{sent:?}");
            assert_eq!(kept()["topics"], handed, "{sent:?}");
        }

        save(&app, &session, "5", "").await;
        for sent in ["5,2", "News", "05", "1 2", "1;5", "+5", "5,12,x", "٥"] {
            assert_eq!(
                save(&app, &session, sent, "").await,
                json!({ "topics": "Choose from the options for Topics." }),
                "{sent:?}"
            );
            assert_eq!(kept()["topics"], "5", "{sent:?}: nothing was saved");
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_resource_is_handed_each_name_once_as_it_was_typed() -> laravel::Result<()> {
    let (app, clips) = with_clips(vec![clip("", "")], "9");
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let kept = || clips.kept.lock().unwrap()[0].clone();

        for (sent, handed) in [
            ("rust", "rust"),
            (" rust ,wasm,, rust,", "rust, wasm"),
            // The two are the resource's to tell apart or not: the admin compares nothing but text.
            ("Rust, rust", "Rust, rust"),
            (
                "<b>, \u{5e9}\u{5dc}\u{5d5}\u{5dd}, a \" b",
                "<b>, \u{5e9}\u{5dc}\u{5d5}\u{5dd}, a \" b",
            ),
            // As long as a name may be, at four bytes a character, as many as there may be.
            (
                "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀, 🦀🦀🦀🦀🦀🦀🦀🦀🦀🐚, 🦀🦀🦀🦀🦀🦀🦀🦀🐚🦀",
                "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀, 🦀🦀🦀🦀🦀🦀🦀🦀🦀🐚, 🦀🦀🦀🦀🦀🦀🦀🦀🐚🦀",
            ),
            ("", ""),
        ] {
            assert_eq!(save(&app, &session, "", sent).await, json!({}), "{sent:?}");
            assert_eq!(kept()["tags"], handed, "{sent:?}");
        }

        save(&app, &session, "", "rust").await;
        let long = "Tags: a name can be at most 10 characters, and “elevenchars” is longer.";
        let unusable = "Tags: “ab” has characters that can't be used.";
        let many = "Tags: at most 3 can be added.";
        let flood = "a,".repeat(5_000);
        let endless = "a".repeat(5_000);
        let longer = "abcdefghij".repeat(5);
        let cut =
            "Tags: a name can be at most 10 characters, and “abcdefghijabcdefghijabcdefghijabcdefghij…” is longer.";
        for (sent, refused) in [
            ("rust, elevenchars", long),
            (longer.as_str(), cut),
            ("a\nb", unusable),
            ("a\tb", unusable),
            ("a\u{202e}b", unusable),
            ("a, b, c, d", many),
            // Refused by its length alone, whatever it holds.
            (&flood, many),
            (&endless, many),
        ] {
            assert_eq!(
                save(&app, &session, "", sent).await,
                json!({ "tags": refused }),
                "{:?}",
                sent.chars().take(20).collect::<String>()
            );
            assert_eq!(kept()["tags"], "rust", "nothing was saved");
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_a_record_holds_that_would_be_refused_now_stays_until_it_is_taken_off() -> laravel::Result<()> {
    // Five names where three are allowed, one of them longer than a name may be, and a topic that
    // is offered no more.
    let old = "one, two, three, four, a name of another day";
    let (app, clips) = with_clips(vec![clip("1,77", old)], "9");
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let kept = || clips.kept.lock().unwrap()[0].clone();

        assert_eq!(save(&app, &session, "1,77", old).await, json!({}));
        assert_eq!((kept()["topics"].as_str(), kept()["tags"].as_str()), ("1,77", old));

        assert_eq!(
            save(&app, &session, "1,77", &format!("{old}, six")).await,
            json!({ "tags": "Tags: at most 3 can be added." })
        );
        assert_eq!(
            save(&app, &session, "1,5,77", old).await,
            json!({ "topics": "Choose from the options for Topics." })
        );

        // One off, and one changed for another: no more than there were.
        assert_eq!(
            save(&app, &session, "1", "two, three, four, a name of another day").await,
            json!({})
        );
        assert_eq!(
            save(&app, &session, "1", "two, three, new, a name of another day").await,
            json!({})
        );
        assert_eq!(kept()["tags"], "two, three, new, a name of another day");
        assert_eq!(
            save(&app, &session, "1", "two, three, new, a name of another year").await,
            json!({
                "tags": "Tags: a name can be at most 10 characters, and “a name of another year” is longer."
            })
        );

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_choice_that_reads_as_two_or_as_none_fails_loudly() -> laravel::Result<()> {
    for odd in ["9,1", "", " 9", ","] {
        let (app, clips) = with_clips(vec![clip("", "")], odd);
        app.scope(async || {
            account("Ada", true).await?;
            let session = enter(&app, "Ada").await;
            let shown = app.get("/admin/clips/new").with_cookies_from(&session).await;
            assert_eq!(shown.status().as_u16(), 500, "{odd:?}");
            let sent = app
                .post("/admin/clips")
                .with_cookies_from(&session)
                .form([("values[title]", "x")])
                .await;
            assert_eq!(sent.status().as_u16(), 500, "{odd:?}");
            assert_eq!(clips.kept.lock().unwrap().len(), 1, "{odd:?}: nothing was added");

            Ok::<(), laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}
