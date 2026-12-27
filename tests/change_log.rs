//! What the log says of a change a package makes through the admin: who made it, whose it is and
//! where, and no value. One test, in a file of its own: the log is the whole program's.

mod common;

use common::*;
use laravel::prelude::Request;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{
    About, Act, Answer, Button, Card, Field, Group, Invalid, Person, RegistersAdmin, Section, SettingsScreen, Values,
};
use serde_json::json;

struct Badge;

impl Section for Badge {
    fn id(&self) -> &str {
        "badge"
    }

    fn title(&self) -> &str {
        "Badge"
    }

    async fn show(&self, _: &About) -> laravel::Result<Option<Card>> {
        Ok(Some(Card::new().buttons([Button::new("give", "Give")])))
    }

    async fn act(&self, act: &Act) -> laravel::Result<Answer> {
        let why = act.value("why").to_owned();
        act.change(async move {
            match &*why {
                "no" => Err(Invalid::form("No.").into()),
                "later" => {
                    laravel::task::sleep(300.milliseconds()).await;

                    Err(laravel::Error::msg("the printer is on fire"))
                }
                _ => Ok(()),
            }
        })
        .await?;

        Ok(Answer::done("Given."))
    }
}

struct Badges;

impl SettingsScreen for Badges {
    fn slug(&self) -> &str {
        "badges"
    }

    fn label(&self) -> &str {
        "Badges"
    }

    fn capability(&self) -> &str {
        "manage_badges"
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![Group::new("All").field(Field::text("colour", "Colour"))])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(Values::new())
    }

    async fn save(&self, values: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        Ok(if values["colour"] == "none" {
            Err(Invalid::field("colour", "Name one."))
        } else {
            Ok(())
        })
    }
}

#[laravel::test]
async fn a_change_a_package_makes_is_a_line_in_the_log() -> laravel::Result<()> {
    keep_the_log();
    let app = bare()
        .with_services(|app| {
            app.admin().capability("manage_badges", "Change badges");
            app.admin().section(Badge);
            app.admin().settings(Badges);
        })
        .create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        let session = enter(&app, "Ada").await;
        let press = async |why: &str| {
            app.post(format!("/admin/users/{}/sections/badge/give", ben.id))
                .with_cookies_from(&session)
                .json(json!({ "values": { "why": why } }))
                .await
                .status()
                .as_u16()
        };
        logged("");
        assert_eq!(press("no").await, 422);
        assert!(logged("made a change").is_empty(), "what was undone is no change");
        assert_eq!(press("because").await, 200);
        let lines = logged("made a change");
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = lines[0].replace('"', "");
        for said in [
            format!("actor={}", ada.id),
            format!("user={}", ben.id),
            "section=badge".to_owned(),
            "action=give".to_owned(),
        ] {
            assert!(line.contains(&said), "{said}: {line}");
        }
        assert!(!line.contains("because"), "{line}");

        // Whoever asked has left by the time it goes wrong. The log says so once, as where somebody is told.
        for waits in [true, false] {
            logged_elsewhere();
            let wait = if waits { 5_000 } else { 100 }.milliseconds();
            assert_eq!(laravel::task::timeout(wait, press("later")).await.is_ok(), waits);
            laravel::task::sleep(600.milliseconds()).await;
            assert_eq!(logged_elsewhere(), 1, "somebody waits: {waits}");
        }

        let page = inertia(&app, &session, "/admin/settings/badges").await;
        let seen = page["props"]["options"]["seen"].as_str().expect("what the form showed");
        for (colour, saves) in [("none", 0), ("green", 1)] {
            app.put("/admin/settings/badges")
                .with_cookies_from(&session)
                .form([("seen", seen), ("values[colour]", colour)])
                .await;
            let lines = logged("settings were saved");
            assert_eq!(lines.len(), saves, "{lines:?}");
            assert!(
                lines
                    .iter()
                    .all(|line| line.contains("badges") && !line.contains("green"))
            );
        }

        Ok(())
    })
    .await
}
