//! What the example site adds to its admin beside screens of its own: a step after the password,
//! sections on Profile and Edit User, and a settings screen. None of them is what the admin was
//! made these places for, so this is how a stranger's package finds them.

use laravel::prelude::Application;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::{ADMINISTRATOR, EDITOR};
use serde_json::{Value, json};
use spatie_permission::HasRoles;

use app::models::Account;

const PASSWORD: &str = "example-only-password-1";

fn create() -> Application {
    app::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([("DB_CONNECTION", "sqlite"), ("DATABASE_URL", "sqlite::memory:")])
        .refresh_database()
        .create()
}

async fn account(name: &str, role: &str) -> laravel::Result<Account> {
    otwdesign_admin::install().await?;
    let account = laravel::model::create!(Account {
        name: name,
        email: format!("{}@example.test", name.to_lowercase()),
        password: PASSWORD,
        staff: false,
    })
    .await?;
    account.assign_role(role).await?;

    Ok(account)
}

async fn enter(app: &Application, account: &Account) -> TestResponse {
    app.post("/admin/login")
        .form([("email", account.email.as_str()), ("password", PASSWORD)])
        .await
}

async fn press(app: &Application, session: &TestResponse, path: &str, body: Value) -> TestResponse {
    app.post(path).json(body).with_cookies_from(session).await
}

/// The words, signatures and reminders are the process's own, so this is one test.
#[laravel::test(app = create)]
async fn the_example_s_own_step_sections_and_settings(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", ADMINISTRATOR).await?;
    let ben = account("Ben", EDITOR).await?;

    // Nobody has a watchword, so nobody is asked for one.
    let his = enter(&app, &ben).await;
    his.assert_redirect_to("/admin").assert_authenticated_as(&ben);
    let own = "/admin/profile/sections/watchword";
    let short = press(
        &app,
        &his,
        &format!("{own}/set"),
        json!({ "values": { "word": "short" } }),
    )
    .await;
    assert_eq!(short.status().as_u16(), 422);
    let set = press(
        &app,
        &his,
        &format!("{own}/set"),
        json!({ "values": { "word": "marmalade" } }),
    )
    .await;
    set.assert_ok();
    assert!(!set.text().contains("marmalade"));
    // He goes on in the session he set it in.
    app.get("/admin").with_cookies_from(&his).await.assert_ok();

    // The next sign-in asks for it.
    let next = enter(&app, &ben).await;
    next.assert_redirect_to("/admin/login/code").assert_guest();
    let code = |word: &str| {
        app.post("/admin/login/code")
            .form([("way", "word"), ("code", word)])
            .with_cookies_from(&next)
    };
    code("marmelade")
        .await
        .assert_redirect_to("/admin/login/code")
        .assert_guest();
    code("marmalade")
        .await
        .assert_redirect_to("/admin")
        .assert_authenticated_as(&ben);

    // He forgets it, and whoever manages users takes it away.
    let hers = enter(&app, &ada).await;
    let password = serde_json::to_string(PASSWORD)?;
    let theirs = format!("/admin/users/{}/sections/watchword", ben.id);
    let refused = press(
        &app,
        &hers,
        &format!("{theirs}/set"),
        json!({ "values": { "word": "another" } }),
    )
    .await;
    assert_eq!(refused.status().as_u16(), 404, "nobody sets one for somebody else");
    press(
        &app,
        &hers,
        &format!("{theirs}/remove"),
        json!({ "password": password }),
    )
    .await
    .assert_ok();
    enter(&app, &ben).await.assert_redirect_to("/admin");

    // A section that has nothing to do with signing in.
    let line = json!({ "values": { "line": "Yours, Ben" } });
    press(&app, &his, "/admin/profile/sections/signature/save", line)
        .await
        .assert_ok();
    let edit = app
        .get(format!("/admin/users/{}/edit", ben.id))
        .with_cookies_from(&hers)
        .await;
    edit.assert_see_html("Yours, Ben");

    // And a settings screen, which an editor doesn't open.
    let page = "/admin/settings/reminders";
    assert_eq!(app.get(page).with_cookies_from(&his).await.status().as_u16(), 403);
    app.get(page).with_cookies_from(&hers).await.assert_ok();

    Ok(())
}
