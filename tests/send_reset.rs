//! "Send password reset" on the Users screen: the same link, sent by somebody who manages users.

mod common;
#[path = "common/post.rs"]
mod post;

use common::*;
use laravel::db;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::capability::ADMINISTRATOR;
use post::*;
use serde_json::{Value, json};
use spatie_permission::{HasRoles, PermissionRegistrar};

/// Presses the button for the accounts named, in the session of `by`.
async fn send(app: &Application, by: &TestResponse, names: &[&str]) -> TestResponse {
    let mut form = vec![("action".to_owned(), "send_reset".to_owned())];
    for name in names {
        form.push(("ids[]".to_owned(), named(name).await.unwrap().id.to_string()));
    }

    app.post("/admin/users/bulk").with_cookies_from(by).form(form).await
}

/// What the screen says once it was pressed: whether it went well, and the words.
async fn notice(app: &Application, answer: &TestResponse) -> (bool, String) {
    answer.assert_redirect();
    let page = inertia(app, answer, "/admin/users").await;
    let notice = &page["props"]["admin"]["notice"];

    (
        notice["kind"] == "success",
        notice["message"].as_str().unwrap_or_default().to_owned(),
    )
}

fn row<'a>(page: &'a Value, name: &str) -> &'a Value {
    let rows = page["props"]["rows"].as_array().expect("rows");

    rows.iter()
        .find(|row| row["cells"].to_string().contains(name))
        .unwrap_or_else(|| panic!("{name} in {rows:?}"))
}

fn offers(actions: &Value) -> bool {
    actions
        .as_array()
        .is_some_and(|actions| actions.iter().any(|action| action["key"] == "send_reset"))
}

#[laravel::test]
async fn a_manager_has_a_link_sent_and_never_sees_it() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(bare(), &post).create();
    app.scope(async || {
        account("Ada", true).await?;
        let ben = account("Ben", true).await?;
        let adas = enter(&app, "Ada").await;

        // Offered under the rows of the others, and on their screens. Nobody deletes their own account either.
        let list = inertia(&app, &adas, "/admin/users").await;
        assert!(offers(&list["props"]["resource"]["bulk_actions"]));
        assert_eq!(row(&list, "Ada")["without"], json!(["send_reset", "delete"]));
        assert_eq!(row(&list, "Ben")["without"], Value::Null);
        let edit = inertia(&app, &adas, &format!("/admin/users/{}/edit", ben.id)).await;
        assert!(offers(&edit["props"]["actions"]), "{}", edit["props"]["actions"]);

        let pressed = send(&app, &adas, &["Ben"]).await;
        let said = notice(&app, &pressed).await;
        assert_eq!(
            said,
            (true, "The site is sending Ben a link to set a new password.".to_owned())
        );
        let letter = post.letter().await;
        assert_eq!(letter.to, "ben@example.test");
        assert!(letter.private);
        for body in [&letter.text, &letter.html] {
            assert!(body.contains("Someone who manages the users of this site"), "{body}");
            assert!(!body.contains("127.0.0.1"), "{body}");
        }
        let secret = letter.secret();
        for answer in [&pressed, &app.get("/admin/users").with_cookies_from(&pressed).await] {
            assert!(!answer.text().contains(&secret), "the manager is shown the link");
        }
        assert_eq!(looked_at(&app, &secret).await, "ben@example.test");
        // Until it is used, Ben's password is what it was.
        assert_eq!(named("Ben").await?.password.as_str(), ben.password.as_str());
        set(&app, &secret, "set by Ben")
            .await
            .assert_exact_json(json!({ "to": "/admin/login" }));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn several_get_one_each_and_oneself_and_who_cannot_sign_in_none() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(bare(), &post).create();
    app.scope(async || {
        for name in ["Ada", "Ben", "Cid"] {
            account(name, true).await?;
        }
        account("Nora", false).await?;
        let adas = enter(&app, "Ada").await;
        let pressed = send(&app, &adas, &["Ada", "Ben", "Cid", "Nora"]).await;
        let said = notice(&app, &pressed).await;
        assert_eq!(
            said,
            (
                true,
                "The site is sending 3 users a link to set a new password. Whoever can't sign in to the admin gets none. \
                 Your own account was left out: set your password on your profile."
                    .to_owned()
            )
        );
        let mut to: Vec<String> = post.letters(2).await.into_iter().map(|letter| letter.to).collect();
        to.sort();
        assert_eq!(to, ["ben@example.test", "cid@example.test"]);

        // Alone, each is told for what it is.
        for (name, why) in [
            ("Nora", "This user can't sign in to the admin, so no link was sent."),
            ("Ada", "Set your own password on your profile. No link was sent."),
        ] {
            let pressed = send(&app, &adas, &[name]).await;
            assert_eq!(notice(&app, &pressed).await, (false, why.to_owned()));
        }
        let gone = named("Cid").await?;
        let id = gone.id.to_string();
        gone.delete().await?;
        let pressed = app
            .post("/admin/users/bulk")
            .with_cookies_from(&adas)
            .form([("action", "send_reset"), ("ids[]", &id)])
            .await;
        assert_eq!(notice(&app, &pressed).await, (false, "No link was sent.".to_owned()));
        post.none().await;

        Ok(())
    })
    .await
}

/// The rights a manager needs to set somebody's password, and each of those that isn't enough.
#[laravel::test]
async fn whoever_may_not_set_a_users_password_has_no_link_sent() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(bare(), &post).create();
    app.scope(async || {
        account("Ada", true).await?;
        account("Ben", true).await?;
        account("Cid", true).await?;
        let everything = [
            "access_admin",
            "list_users",
            "create_users",
            "edit_users",
            "delete_users",
            "promote_users",
        ];
        role_with("not_quite", &everything).await?;
        role_with("lister", &["access_admin", "list_users"]).await?;
        for (name, role) in [("Eve", "not_quite"), ("Lee", "lister")] {
            account_as(name, role).await?;
            let session = enter(&app, name).await;
            session.assert_redirect_to("/admin");
            let list = inertia(&app, &session, "/admin/users").await;
            assert!(!offers(&list["props"]["resource"]["bulk_actions"]), "{name}");
            for names in [&["Ben"][..], &["Ben", "Cid"], &[name]] {
                send(&app, &session, names).await.assert_forbidden();
            }
        }
        // A manager until a moment ago.
        let bens = enter(&app, "Ben").await;
        bens.assert_redirect_to("/admin");
        let ben = named("Ben").await?;
        ben.sync_roles(["not_quite"]).await?;
        send(&app, &bens, &["Cid"]).await.assert_forbidden();
        send(&app, &bens, &["Cid", "Ada"]).await.assert_forbidden();
        // Nobody at all.
        let answer = app
            .post("/admin/users/bulk")
            .form([("action", "send_reset"), ("ids[]", "1")])
            .await;
        answer.assert_redirect_to("/admin/login");
        post.none().await;
        assert_eq!(post.state().asked, 0);

        Ok(())
    })
    .await
}

/// Whoever manages holds what the Administrator role holds. On a site that took "edit users" from that role nobody sets
/// another's password, so nobody sends a link for one.
#[laravel::test]
async fn where_managers_may_not_edit_users_they_send_no_link() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(bare(), &post).create();
    app.scope(async || {
        account("Ada", true).await?;
        account("Ben", true).await?;
        account("Cid", true).await?;
        let adas = enter(&app, "Ada").await;
        let registrar = laravel::resolve::<PermissionRegistrar>().await?;
        let administrator = registrar.find_role(ADMINISTRATOR, "web", None).await?;
        registrar
            .role(&administrator)
            .await?
            .revoke_permission_to("edit_users")
            .await?;

        let list = inertia(&app, &adas, "/admin/users").await;
        assert!(!offers(&list["props"]["resource"]["bulk_actions"]));
        send(&app, &adas, &["Ben"]).await.assert_forbidden();
        post.none().await;
        // She manages users all the same.
        let id = named("Cid").await?.id.to_string();
        app.post("/admin/users/bulk")
            .with_cookies_from(&adas)
            .form([("action", "delete"), ("ids[]", id.as_str())])
            .await
            .assert_redirect();
        assert_eq!(db::table("accounts").count().await?, 2);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_managers_link_waits_for_no_strangers_and_has_a_limit_of_its_own() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(bare(), &post).create();
    app.scope(async || {
        account("Ada", true).await?;
        account("Ben", true).await?;
        // A stranger asked a moment ago, so the page sends none.
        link_for(&app, &post, "ben@example.test").await;
        ask(&app, "ben@example.test").await;
        post.none().await;
        let adas = enter(&app, "Ada").await;
        for _ in 0..5 {
            let pressed = send(&app, &adas, &["Ben"]).await;
            assert!(notice(&app, &pressed).await.0);
            post.letter().await;
        }
        let pressed = send(&app, &adas, &["Ben"]).await;
        let (sent, said) = notice(&app, &pressed).await;
        assert!(
            !sent && said.starts_with("Several links for this user were asked for in the last hour"),
            "{said}"
        );
        post.none().await;

        Ok(())
    })
    .await
}

/// While the mail is broken the manager's tries count too, and after twelve minutes there is another one, however
/// long it lasted. What strangers asked for meanwhile doesn't hold the manager.
#[laravel::test]
async fn a_managers_link_is_twelve_minutes_away_at_most_while_the_mail_is_broken() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(bare(), &post).create();
    app.scope(async || {
        account("Ada", true).await?;
        account("Ben", true).await?;
        post.state().mood = Mood::Fails;
        for _ in 0..12 {
            ask(&app, "ben@example.test").await;
            app.travel(1.hours());
        }
        post.none().await;
        post.state().asked = 0;
        let adas = enter(&app, "Ada").await;
        for tries in 1..=6 {
            let pressed = send(&app, &adas, &["Ben"]).await;
            assert_eq!(notice(&app, &pressed).await.0, tries < 6, "{tries}");
        }
        post.none().await;
        assert_eq!(post.state().asked, 5);

        post.state().mood = Mood::Well;
        app.travel(12.minutes());
        assert!(notice(&app, &send(&app, &adas, &["Ben"]).await).await.0);
        assert_eq!(post.letter().await.to, "ben@example.test");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn where_mail_reaches_nobody_the_manager_is_told() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(bare(), &post).create();
    app.scope(async || {
        account("Ada", true).await?;
        account("Ben", true).await?;
        account("Cid", true).await?;
        let adas = enter(&app, "Ada").await;
        for (reaches, names) in [
            (Reaches::Nobody, &["Ben"][..]),
            (Reaches::Nobody, &["Ben", "Cid"]),
            (Reaches::SwitchedOff, &["Ben"]),
            (Reaches::SwitchedOff, &["Ben", "Cid"]),
        ] {
            post.state().reaches = reaches;
            let pressed = send(&app, &adas, names).await;
            assert_eq!(
                notice(&app, &pressed).await,
                (
                    false,
                    "This site can't send email at the moment, so no link was sent. You can set a new \
                     password for them in the form on Edit User."
                        .to_owned()
                )
            );
        }
        post.none().await;
        assert_eq!(post.state().asked, 0);

        // Not knowing is no "no": the mail may arrive, so it goes.
        post.state().reaches = Reaches::CantTell;
        let pressed = send(&app, &adas, &["Ben"]).await;
        assert_eq!(
            notice(&app, &pressed).await,
            (true, "The site is sending Ben a link to set a new password.".to_owned())
        );
        assert_eq!(post.letter().await.to, "ben@example.test");

        Ok(())
    })
    .await
}
