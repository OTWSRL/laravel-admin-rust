//! Signing in, who gets in, and the admin beside a host's own frontend.

mod common;

use common::*;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::ADMINISTRATOR;
use spatie_permission::HasRoles;

fn login_form<'a>(email: &'a str, password: &'a str) -> [(&'static str, &'a str); 2] {
    [("email", email), ("password", password)]
}

#[laravel::test(app = create)]
async fn a_guest_is_sent_to_the_sign_in_page_and_learns_nothing(app: Application) {
    app.get("/admin").await.assert_redirect_to("/admin/login");

    let page = app.get("/admin/login").await;
    page.assert_ok().assert_see("/vendor/admin/app.js");
    let html = page.text();
    assert!(html.contains("\"component\":\"Login\""));
    assert!(html.contains("\"menu\":[]"), "a guest gets no menu: {html}");
    assert!(html.contains("\"user\":null"));
    assert!(!html.contains("Reports"));

    app.get("/admin")
        .header("accept", "application/json")
        .await
        .assert_unauthorized();
}

#[laravel::test(app = create)]
async fn an_admin_signs_in_sees_the_menu_and_signs_out(app: Application) -> laravel::Result<()> {
    let admin = account("Ada", true).await?;

    let wrong = app
        .post("/admin/login")
        .from("/admin/login")
        .form(login_form(&admin.email, "wrong"))
        .await;
    wrong.assert_redirect_back_with_errors(&["email"]);
    wrong.assert_guest();

    let signed_in = app.post("/admin/login").form(login_form(&admin.email, PASSWORD)).await;
    signed_in.assert_redirect_to("/admin").assert_authenticated_as(&admin);

    let dashboard = app.get("/admin").with_cookies_from(&signed_in).await;
    dashboard.assert_ok();
    let html = dashboard.text();
    assert!(html.contains("\"component\":\"Dashboard\""));
    assert!(html.contains("\"name\":\"Ada\""));
    let (first, second, third) = (
        html.find("Dashboard\",\"path\"").unwrap(),
        html.find("\"Posts\"").unwrap(),
        html.find("\"Reports\"").unwrap(),
    );
    assert!(first < second && second < third, "the menu is in its order");
    assert!(
        html.contains("\"path\":\"posts\""),
        "menu paths lose the slashes around them"
    );

    app.get("/admin/login")
        .with_cookies_from(&signed_in)
        .await
        .assert_redirect_to("/admin");

    let signed_out = app.post("/admin/logout").with_cookies_from(&signed_in).await;
    signed_out.assert_redirect_to("/admin/login").assert_guest();
    app.get("/admin")
        .with_cookies_from(&signed_out)
        .await
        .assert_redirect_to("/admin/login");

    Ok(())
}

/// Someone the site signed in, at its own sign-in page, who holds nothing that lets them enter.
#[laravel::test(app = create)]
async fn a_user_without_the_right_is_refused_and_learns_nothing(app: Application) -> laravel::Result<()> {
    let user = account("Bob", false).await?;

    let refused = app.get("/admin").acting_as(&user).await;
    refused.assert_forbidden();
    let html = refused.text();
    assert!(html.contains("\"component\":\"Error\""), "{html}");
    assert!(html.contains("\"menu\":[]") && html.contains("\"user\":null"));
    assert!(!html.contains("Reports"));

    // The sign-in page stays reachable, so the user can sign out and in as someone else.
    app.get("/admin/login").acting_as(&user).await.assert_ok();
    app.post("/admin/logout")
        .acting_as(&user)
        .await
        .assert_redirect_to("/admin/login");

    Ok(())
}

/// The admin's own sign-in opens the session the whole site shares, so it opens none for an
/// account that may not enter, and says of it what it says of a wrong password.
#[laravel::test(app = create)]
async fn the_admins_sign_in_is_only_for_those_who_may_enter(app: Application) -> laravel::Result<()> {
    let user = account("Bob", false).await?;

    let wrong = app
        .post("/admin/login")
        .from("/admin/login")
        .form(login_form(&user.email, "wrong"))
        .await;
    wrong.assert_redirect_back_with_errors(&["email"]);
    let refused = app
        .post("/admin/login")
        .from("/admin/login")
        .form(login_form(&user.email, PASSWORD))
        .await;
    refused.assert_redirect_back_with_errors(&["email"]);
    refused.assert_guest();
    assert_eq!(
        refused.session("errors"),
        wrong.session("errors"),
        "the right password of such an account is answered like a wrong one"
    );
    assert!(refused.session("errors").is_some(), "the answer carries its message");

    // What the answer left behind is a guest's session, on the admin and on the site.
    app.get("/admin")
        .with_cookies_from(&refused)
        .await
        .assert_redirect_to("/admin/login");
    app.get("/admin")
        .header("accept", "application/json")
        .with_cookies_from(&refused)
        .await
        .assert_unauthorized();

    // Given the right to enter, the same account and password sign in.
    user.assign_role(otwdesign_admin::capability::SUBSCRIBER).await?;
    app.post("/admin/login")
        .form(login_form(&user.email, PASSWORD))
        .await
        .assert_redirect_to("/admin")
        .assert_authenticated_as(&user);

    Ok(())
}

#[laravel::test(app = create)]
async fn losing_the_right_takes_effect_on_the_next_request(app: Application) -> laravel::Result<()> {
    let admin = account("Cy", true).await?;
    let signed_in = app.post("/admin/login").form(login_form(&admin.email, PASSWORD)).await;
    app.get("/admin").with_cookies_from(&signed_in).await.assert_ok();

    admin.remove_role(ADMINISTRATOR).await?;

    app.get("/admin").with_cookies_from(&signed_in).await.assert_forbidden();

    Ok(())
}

#[laravel::test(app = create)]
async fn signing_in_returns_to_the_admin_page_that_was_asked_for(app: Application) -> laravel::Result<()> {
    let admin = account("Di", true).await?;

    let asked = app.get("/admin").await;
    asked.assert_redirect_to("/admin/login");
    let signed_in = app
        .post("/admin/login")
        .with_cookies_from(&asked)
        .form(login_form(&admin.email, PASSWORD))
        .await;
    signed_in.assert_redirect_to("/admin");

    Ok(())
}

#[laravel::test(app = create)]
async fn sign_in_is_limited_to_five_tries_a_minute(app: Application) -> laravel::Result<()> {
    let admin = account("Eve", true).await?;

    for _ in 0..5 {
        app.post("/admin/login")
            .from("/admin/login")
            .form(login_form(&admin.email, "wrong"))
            .await
            .assert_guest();
    }
    // The right password no longer gets in while the limit holds.
    app.post("/admin/login")
        .from("/admin/login")
        .form(login_form(&admin.email, PASSWORD))
        .await
        .assert_guest();

    Ok(())
}

#[laravel::test(app = create)]
async fn requests_from_another_site_are_refused(app: Application) -> laravel::Result<()> {
    let admin = account("Flo", true).await?;
    let signed_in = app.post("/admin/login").form(login_form(&admin.email, PASSWORD)).await;

    let cross = app
        .post("/admin/logout")
        .with_cookies_from(&signed_in)
        .header("sec-fetch-site", "cross-site")
        .header("origin", "https://evil.example")
        .await;
    assert!(cross.status().is_client_error(), "got {}", cross.status());
    app.get("/admin").with_cookies_from(&signed_in).await.assert_ok();

    // Signing out is a POST only.
    let get = app.get("/admin/logout").with_cookies_from(&signed_in).await;
    assert!(get.status().is_client_error(), "got {}", get.status());

    Ok(())
}

#[laravel::test]
async fn the_admin_keeps_to_itself_beside_a_hosts_own_inertia() -> laravel::Result<()> {
    let app = with_host_inertia();
    let version = admin_version(&app).await;

    let visit = app
        .get("/admin/login")
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .await;
    visit.assert_ok();
    assert_eq!(visit.json()["component"], "Login");

    let stale = app
        .get("/admin/login")
        .header("x-inertia", "true")
        .header("x-inertia-version", "old")
        .await;
    assert_eq!(stale.status().as_u16(), 409, "an old bundle is told to reload");

    let home = app.get("/home").await;
    home.assert_ok();
    assert!(home.text().contains("HOST ROOT"), "the host keeps its own root view");
    let host_visit = app
        .get("/home")
        .header("x-inertia", "true")
        .header("x-inertia-version", "host-9")
        .await;
    assert_eq!(host_visit.json()["component"], "Home");

    Ok(())
}

#[laravel::test]
async fn the_admin_path_and_name_can_be_changed() {
    let app = bare()
        .with_envs([("ADMIN_PATH", "site/panel"), ("ADMIN_NAME", "Acme Desk")])
        .create();

    app.get("/admin/login").await.assert_not_found();
    app.get("/site/panel").await.assert_redirect_to("/site/panel/login");
    let page = app.get("/site/panel/login").await;
    page.assert_ok();
    assert!(page.text().contains("\"name\":\"Acme Desk\""));
    assert!(page.text().contains("\"root\":\"\\/site\\/panel\""));
}

#[laravel::test]
async fn a_path_that_is_not_plain_stops_the_application_from_starting() {
    for path in ["/", "../x", "a b", "admin?x", "a//b"] {
        let booted = bare().with_env("ADMIN_PATH", path).create().boot().await;
        assert!(booted.is_err(), "`{path}` was accepted");
    }

    // An empty variable is an unset one, so the admin stays at its default path.
    let app = bare().with_env("ADMIN_PATH", "").create();
    app.get("/admin/login").await.assert_ok();
}

#[laravel::test]
async fn a_network_of_the_sites_own_that_cannot_be_read_stops_the_application_from_starting() {
    let start = async |networks: &str| bare().with_env("ADMIN_NETWORKS_INSIDE", networks).create().boot().await;
    for networks in ["203.0.113.0/33", "203.0.113.0/24, office"] {
        let Err(error) = start(networks).await else {
            panic!("`{networks}` was accepted");
        };
        assert!(error.to_string().contains("ADMIN_NETWORKS_INSIDE names `"), "{error}");
    }
    for networks in ["", "203.0.113.0/24, 2001:db8:1::/48"] {
        assert!(start(networks).await.is_ok(), "`{networks}` was refused");
    }
}
