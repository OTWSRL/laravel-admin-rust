//! A new password is hashed before the change that stores it begins: a hash is slow on purpose, and a change holds what
//! others wait for and has five seconds. And a form that is refused costs no hash.
//!
//! The rounds are those a site has, and this is a development build: a hash here takes as long as it does for whoever
//! starts with the admin. Each is seen as a pause between two statements.

mod common;
#[path = "common/post.rs"]
mod post;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use common::*;
use futures_util::future::{join, join_all};
use laravel::db;
use laravel::hash;
use laravel::model::update;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::{ADMINISTRATOR, EDITOR};
use post::*;
use spatie_permission::HasRoles;

const ROUNDS: &str = "12";
const NEXT: &str = "the next password";
/// Sets [`NEXT`] for Ada.
const FOR_ADA: &str = "admin:new-password --no-interaction ada@example.test";

/// They look at a clock, and each keeps a processor busy.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Every statement, and when it was through.
#[derive(Clone, Default)]
struct Statements(Arc<Mutex<Vec<(Instant, String)>>>);

/// What was hashed, or held against a hash.
#[derive(Debug, Default, PartialEq, Eq)]
struct Hashes {
    /// While a change was under way.
    in_a_change: usize,
    /// While none was.
    outside: usize,
}

impl Statements {
    fn listen() -> Self {
        let statements = Self::default();
        let seen = statements.clone();
        db::listen(move |query| {
            let mut seen = seen.0.lock().unwrap_or_else(PoisonError::into_inner);
            seen.push((Instant::now(), query.sql.to_uppercase()));
        });

        statements
    }

    /// Waits until as many statements were asked, or one that begins with `sql`.
    async fn until(&self, many: usize, sql: &str) {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(60) {
            {
                let ran = self.0.lock().unwrap_or_else(PoisonError::into_inner);
                if ran.len() >= many || ran.iter().any(|(_, ran)| ran.starts_with(sql)) {
                    return;
                }
            }
            laravel::task::sleep(Duration::from_millis(5)).await;
        }
        panic!("waited a minute for a {sql}");
    }

    /// When each statement that begins with `does` and names the accounts was through.
    fn on_the_accounts(&self, does: &str) -> Vec<Instant> {
        let ran = self.0.lock().unwrap_or_else(PoisonError::into_inner);

        ran.iter()
            .filter(|(_, sql)| sql.starts_with(does) && sql.contains("ACCOUNTS"))
            .map(|(at, _)| *at)
            .collect()
    }

    /// How many were asked before the first change began, since the last time the hashes were asked for.
    fn before_a_change(&self) -> usize {
        let ran = self.0.lock().unwrap_or_else(PoisonError::into_inner);

        ran.iter().position(|(_, sql)| begins(sql)).unwrap_or_else(|| ran.len())
    }

    /// The pauses of at least half a hash since the last time this was asked.
    fn hashes(&self, one: Duration) -> Hashes {
        let mut hashes = Hashes::default();
        let (mut last, mut changes) = (None::<Instant>, 0_usize);
        let ran = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        for (at, sql) in ran {
            if last.is_some_and(|last| at.duration_since(last) > one / 2) {
                if changes > 0 {
                    hashes.in_a_change += 1;
                } else {
                    hashes.outside += 1;
                }
            }
            last = Some(at);
            if begins(&sql) {
                changes += 1;
            } else if ["COMMIT", "RELEASE", "ROLLBACK"].iter().any(|end| sql.starts_with(end)) {
                changes = changes.saturating_sub(1);
            }
        }

        hashes
    }
}

/// On a server a test is a transaction itself, so a change in it is a savepoint there.
fn begins(sql: &str) -> bool {
    sql.starts_with("BEGIN") || sql.starts_with("SAVEPOINT")
}

const fn outside(outside: usize) -> Hashes {
    Hashes {
        in_a_change: 0,
        outside,
    }
}

async fn one_hash() -> laravel::Result<Duration> {
    let mut least = Duration::MAX;
    for _ in 0..2 {
        let began = Instant::now();
        hash::make(NEXT).await?;
        least = least.min(began.elapsed());
    }

    Ok(least)
}

fn host(post: &Post) -> Application {
    with_post(bare(), post)
        .with_env("BCRYPT_ROUNDS", ROUNDS)
        // A try at the current password is counted before it is looked at and forgotten after that. Counted in the database,
        // that stands between the look and the hash of the new one.
        .with_env("CACHE_STORE", "database")
        .with_envs([
            ("ADMIN_FIRST_NAME", "Ada"),
            ("ADMIN_FIRST_EMAIL", "ada@example.test"),
            ("ADMIN_FIRST_PASSWORD", PASSWORD),
            ("ADMIN_NEW_PASSWORD", NEXT),
        ])
        .create()
}

fn typed(password: &str) -> String {
    if password.is_empty() {
        return String::new();
    }

    serde_json::to_string(password).unwrap()
}

fn user_form<'a>(name: &'a str, email: &'a str, password: &'a str, role: &'a str) -> Vec<(&'static str, String)> {
    vec![
        ("values[name]", name.to_owned()),
        ("values[email]", email.to_owned()),
        ("values[password]", typed(password)),
        ("values[role]", role.to_owned()),
    ]
}

fn profile_form(name: &str) -> Vec<(&'static str, String)> {
    vec![
        ("values[name]", name.to_owned()),
        ("values[current_password]", typed(PASSWORD)),
        ("values[password]", typed(NEXT)),
    ]
}

async fn has(name: &str, password: &str) -> laravel::Result<bool> {
    Ok(hash::check(password, &named(name).await?.password).await)
}

async fn seen(app: &Application, session: &TestResponse, page: &str) -> String {
    let page = inertia(app, session, page).await;

    page["props"]["seen"]
        .as_str()
        .expect("what the form was drawn from")
        .to_owned()
}

/// Each form that sets a password, once: one hash, and no change under way meanwhile.
#[laravel::test]
async fn a_new_password_is_hashed_before_its_change_begins() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        let one = one_hash().await?;
        app.command("admin:install").await.assert_successful();
        let statements = Statements::listen();

        app.command("admin:first-admin").await.assert_successful();
        assert_eq!(statements.hashes(one), outside(1), "admin:first-admin");
        let mut ada = named("Ada").await?;
        assert!(has("Ada", PASSWORD).await?);

        statements.hashes(one);
        app.command(FOR_ADA).await.assert_successful();
        assert_eq!(statements.hashes(one), outside(1), "admin:new-password");
        assert!(has("Ada", NEXT).await?);
        update!(ada { password: PASSWORD }).await?;

        statements.hashes(one);
        let added = app
            .post("/admin/users")
            .acting_as(&ada)
            .with_session(typed_by(&ada))
            .form(user_form("Ben", "ben@example.test", PASSWORD, EDITOR))
            .await;
        added.assert_redirect_to("/admin/users");
        assert_eq!(statements.hashes(one), outside(1), "Add New User");
        let ben = named("Ben").await?;
        assert!(has("Ben", PASSWORD).await? && ben.has_role(EDITOR).await?);

        statements.hashes(one);
        let path = format!("/admin/users/{}/edit", ben.id);
        app.put(&path)
            .acting_as(&ada)
            .with_session(typed_by(&ada))
            .form(user_form("Ben", "ben@example.test", NEXT, EDITOR))
            .await
            .assert_redirect_to(&path);
        assert_eq!(statements.hashes(one), outside(1), "Edit User");
        assert!(has("Ben", NEXT).await?);

        statements.hashes(one);
        app.put(&path)
            .acting_as(&ada)
            .with_session(typed_by(&ada))
            .form(user_form("Ben", "ben@example.org", PASSWORD, ADMINISTRATOR))
            .await
            .assert_redirect_to(&path);
        assert_eq!(
            statements.hashes(one),
            outside(1),
            "Edit User, with another address and role"
        );
        assert!(has("Ben", PASSWORD).await? && named("Ben").await?.has_role(ADMINISTRATOR).await?);

        statements.hashes(one);
        app.put("/admin/profile")
            .acting_as(&ada)
            .with_session(typed_by(&ada))
            .form(profile_form("Ada"))
            .await
            .assert_redirect_to("/admin/profile");
        assert_eq!(
            statements.hashes(one),
            outside(2),
            "Profile, which looks at the current one first"
        );
        assert!(has("Ada", NEXT).await?);

        let secret = link_for(&app, &post, "ben@example.org").await.secret();
        statements.hashes(one);
        set(&app, &secret, "by the link").await.assert_ok();
        assert_eq!(statements.hashes(one), outside(1), "a link");
        assert!(has("Ben", "by the link").await?);

        Ok(())
    })
    .await
}

/// What only the change itself finds out, behind what it holds, ends it before anything is hashed.
#[laravel::test]
async fn a_form_that_is_refused_costs_no_hash() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        let one = one_hash().await?;
        let ada = account("Ada", true).await?;
        let statements = Statements::listen();

        app.command("admin:first-admin").await.assert_successful();
        assert_eq!(statements.hashes(one), outside(0), "there is an administrator");

        // Somebody who manages without being an administrator, over the last who is one.
        let all = held_by_role(ADMINISTRATOR).await?;
        role_with("keeper", &all.iter().map(String::as_str).collect::<Vec<_>>()).await?;
        let mut kim = account_as("Kim", "keeper").await?;
        let session = enter(&app, "Kim").await;
        let path = format!("/admin/users/{}/edit", ada.id);
        statements.hashes(one);
        let refused = app
            .put(&path)
            .with_cookies_from(&session)
            .form(user_form("Ada", "ada@example.test", NEXT, EDITOR))
            .await;
        assert_eq!(statements.hashes(one), outside(0), "the last administrator");
        let page = inertia(&app, &refused, &path).await;
        assert!(
            page["props"]["errors"]["role"].is_string(),
            "{}",
            page["props"]["errors"]
        );
        assert!(has("Ada", PASSWORD).await? && ada.has_role(ADMINISTRATOR).await?);

        let drawn = seen(&app, &session, "/admin/profile").await;
        update!(kim { name: "Kimberly" }).await?;
        let mut stale = profile_form("Kim");
        stale.push(("seen", drawn));
        statements.hashes(one);
        app.put("/admin/profile")
            .with_cookies_from(&session)
            .form(stale)
            .await
            .assert_redirect_to("/admin/profile");
        let looked_at = "a form drawn before, after the look at the current password";
        assert_eq!(statements.hashes(one), outside(1), "{looked_at}");
        assert!(has("Kimberly", PASSWORD).await?);

        // Many with one link stand in line, and each finds it used.
        let secret = link_for(&app, &post, "ada@example.test").await.secret();
        statements.hashes(one);
        let began = Instant::now();
        let answers = join_all((0..5).map(|_| set(&app, &secret, NEXT))).await;
        let took = began.elapsed();
        let dead = answers.iter().filter(|answer| answer.json()["dead"] == true).count();
        assert_eq!(dead, 4, "a link sets one password");
        let is_set = statements.on_the_accounts("UPDATE")[0].duration_since(began);
        assert!(
            took - is_set < is_set / 2,
            "the hash of one was through after {is_set:?}, and the other four after {took:?}"
        );
        assert!(has("Ada", NEXT).await?);

        Ok(())
    })
    .await
}

/// Nothing holds an account while its new password is hashed, so somebody else may change it meanwhile. What the request
/// read before that counts for nothing, whether the hash came first or the change looked first.
#[laravel::test]
async fn what_changes_while_a_password_is_hashed_counts() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        let one = one_hash().await?;
        let ada = account("Ada", true).await?;
        let mut ben = account_as("Ben", EDITOR).await?;
        let theirs = hash::make("somebody else's choice").await?;
        let secret = link_for(&app, &post, "ben@example.test").await.secret();
        let statements = Statements::listen();
        let path = format!("/admin/users/{}/edit", ben.id);
        let saves = async |password: &str, role: &str| {
            app.put(&path)
                .acting_as(&ada)
                .with_session(typed_by(&ada))
                .form(user_form("Ben", "ben@example.test", password, role))
                .await
        };

        // The link is looked at, and then the hash is made.
        looked_at(&app, &secret).await;
        let (looks, _) = (statements.before_a_change(), statements.hashes(one));
        let resets = async {
            statements.until(looks, "none").await;
            update!(ben { password: theirs }).await
        };
        let (answer, reset) = join(set(&app, &secret, NEXT), resets).await;
        reset?;
        assert_eq!(answer.json()["dead"], true, "the link was for the password before");
        assert!(has("Ben", "somebody else's choice").await?, "a reset is not undone");
        assert_eq!(statements.hashes(one).in_a_change, 0);

        // The same role: what the request reads before its change is all it looks at before the hash. And another, for
        // which the change finds out first whether it is made, and ends.
        saves("", EDITOR).await.assert_redirect_to(&path);
        let (looks, _) = (statements.before_a_change(), statements.hashes(one));
        for (role, many) in [(EDITOR, looks), (ADMINISTRATOR, usize::MAX)] {
            let leaves = async {
                statements.until(many, "ROLLBACK").await;
                named("Ada").await?.remove_role(ADMINISTRATOR).await
            };
            let (saved, left) = join(saves(NEXT, role), leaves).await;
            left?;
            saved.assert_forbidden();
            assert!(
                !has("Ben", NEXT).await?,
                "whoever manages no more changes nobody: {role}"
            );
            named("Ada").await?.assign_role(ADMINISTRATOR).await?;
            assert_eq!(statements.hashes(one).in_a_change, 0, "{role}");
        }

        // From the console, by the address that somebody has: once they have another, whoever ran it meant somebody
        // else.
        statements.hashes(one);
        app.command("admin:new-password --no-interaction nobody@example.test")
            .await
            .assert_exit_code(1);
        // The look for one that is there is a statement longer, and the hash comes right after it.
        let (looks, _) = (statements.before_a_change() + 1, statements.hashes(one));
        for moves in ["ada@example.org", "ada@example.test"] {
            let leaves = async {
                statements.until(looks, "none").await;
                let mut ada = named("Ada").await?;
                update!(ada { email: moves }).await
            };
            let (ran, left) = join(app.command(FOR_ADA).into_future(), leaves).await;
            left?;
            let is_theirs = moves == "ada@example.test";
            ran.assert_exit_code(u8::from(!is_theirs));
            assert_eq!(has("Ada", NEXT).await?, is_theirs, "{}", ran.error_output());
            // It had found her before, and that is what this is about.
            let meanwhile = ran.error_output().contains("since you began");
            assert_eq!(meanwhile, !is_theirs, "{}", ran.error_output());
            assert_eq!(statements.hashes(one).in_a_change, 0, "admin:new-password");
            if !is_theirs {
                let mut ada = named("Ada").await?;
                update!(ada {
                    email: "ada@example.test"
                })
                .await?;
                statements.hashes(one);
            }
        }

        Ok(())
    })
    .await
}

/// Changes to users go one after another behind one lock, and so did the hashes in them. Three may be on their way at once,
/// each somebody else's, and they still are hashed for one at a time.
#[laravel::test]
async fn managers_are_hashed_for_one_after_another() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        let mut managers = Vec::new();
        for name in ["Ada", "Eve", "Kim"] {
            managers.push(account(name, true).await?);
        }
        let statements = Statements::listen();
        let began = Instant::now();
        let adds = managers.iter().enumerate().map(|(nth, manager)| {
            let (name, email) = (format!("New {nth}"), format!("new{nth}@example.test"));
            let add = app
                .post("/admin/users")
                .acting_as(manager)
                .with_session(typed_by(manager))
                .form(user_form(&name, &email, NEXT, EDITOR));

            async move { add.await }
        });
        for added in join_all(adds).await {
            added.assert_redirect_to("/admin/users");
        }
        // One hash after another, and each is stored as it is there: a third of the time passes before the first is.
        let stored = statements.on_the_accounts("INSERT");
        assert_eq!(stored.len(), 3);
        let (first, last) = (stored[0].duration_since(began), stored[2].duration_since(began));
        assert!(
            first * 2 < last,
            "the first of three is stored after {first:?}, the last after {last:?}"
        );
        for nth in 0..3 {
            assert!(has(&format!("New {nth}"), NEXT).await?);
        }

        Ok(())
    })
    .await
}
