//! A user model whose sign-in id is another column than its key.
//!
//! The framework lets an application name the id a session carries (`#[auth(id)]`), and nothing
//! in a type says that it is the model's key: both can be integers. The admin reads a person's
//! row by key from the id their session carries, and Spatie keeps roles under that id. Where
//! the two are different numbers, one user's id is another user's key. Such a user is let in
//! nowhere and changes nothing, whoever's row their id names.

mod common;

use common::*;
use laravel::auth::{Authenticatable, RememberToken};
use laravel::db::{self, Builder};
use laravel::hash::PasswordHash;
use laravel::model::{self, create, model, update};
use laravel::testing::prelude::*;
use otwdesign_admin::capability::ADMINISTRATOR;
use otwdesign_admin::{AdminUser, NewUser, UserChanges};
use spatie_permission::HasRoles;

#[model(table = "members")]
#[derive(Authenticatable)]
struct Member {
    id: i64,
    #[auth(id)]
    number: i64,
    name: String,
    email: String,
    #[serde(skip)]
    password: PasswordHash,
    #[serde(skip)]
    remember_token: Option<RememberToken>,
}

impl AdminUser for Member {
    fn admin_name(&self) -> String {
        self.name.clone()
    }

    fn admin_email(&self) -> String {
        self.email.clone()
    }

    fn admin_users() -> Builder<Self> {
        Self::query()
    }

    /// The application's own way of numbering: the next user's number is the first user's key,
    /// so a user made here carries an id that is someone else's key.
    async fn admin_create(new: NewUser) -> laravel::Result<Self> {
        let first = Self::query()
            .order_by(Self::id)
            .first()
            .await?
            .map_or(0, |first| first.id);
        create!(Member {
            number: first,
            name: new.name,
            email: new.email,
            password: new.password,
        })
        .await
    }

    async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
        update!(self {
            name: changes.name,
            email: changes.email
        })
        .await?;
        if let Some(password) = changes.password {
            update!(self { password: password }).await?;
        }

        Ok(())
    }

    async fn admin_delete(self) -> laravel::Result<()> {
        self.delete().await
    }
}

fn members() -> Application {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Member>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Member>());
        })
        .with_envs([
            ("ADMIN_FIRST_NAME", "New Owner"),
            ("ADMIN_FIRST_EMAIL", "owner@example.test"),
            ("ADMIN_FIRST_PASSWORD", PASSWORD),
        ])
        .create()
}

async fn member(name: &str) -> laravel::Result<Member> {
    Ok(Member::query()
        .filter(Member::name.eq(name))
        .first()
        .await?
        .expect("the member is there"))
}

fn typed(password: &str) -> String {
    serde_json::to_string(password).unwrap()
}

/// Ada's id is Bob's key and Bob's id is Ada's key, and the two rows hold one stored password
/// hash, as two seeded accounts do: the hardest case, in which nothing about the row the admin
/// reads by key says it is somebody else's.
async fn crossed() -> laravel::Result<(Member, Member)> {
    otwdesign_admin::install().await?;
    let ada = create!(Member {
        number: 1_000_001,
        name: "Ada",
        email: "ada@example.test",
        password: PASSWORD,
    })
    .await?;
    let bob = create!(Member {
        number: ada.id,
        name: "Bob",
        email: "bob@example.test",
        password: ada.password.clone(),
    })
    .await?;
    let mut renumbered = ada;
    update!(renumbered { number: bob.id }).await?;
    let (ada, bob) = (member("Ada").await?, member("Bob").await?);
    assert_eq!((ada.auth_id(), bob.auth_id()), (bob.id, ada.id), "the ids cross");
    assert_eq!(ada.password.as_str(), bob.password.as_str(), "one stored hash");
    // Both hold the Administrator role, each under their own id, as Spatie keeps it.
    ada.assign_role(ADMINISTRATOR).await?;
    bob.assign_role(ADMINISTRATOR).await?;

    Ok((ada, bob))
}

#[laravel::test(app = members)]
async fn a_user_whose_id_is_not_their_key_is_let_in_nowhere(app: Application) -> laravel::Result<()> {
    let (ada, bob) = crossed().await?;

    // The admin's own sign-in page opens no session for them.
    let signed_in = app
        .post("/admin/login")
        .form([("email", "ada@example.test"), ("password", PASSWORD)])
        .await;
    app.get("/admin")
        .with_cookies_from(&signed_in)
        .await
        .assert_redirect_to("/admin/login");

    // Signed in by the application's own page, every door of the admin is closed to them, and
    // the row their id names, which is Bob's, is as it was.
    let profile = vec![
        ("values[name]", "Changed".to_owned()),
        ("values[email]", "ada@example.test".to_owned()),
        ("values[current_password]", typed(PASSWORD)),
        ("values[password]", typed("another long password")),
    ];
    let new_user = vec![
        ("values[name]", "Mallory".to_owned()),
        ("values[email]", "mallory@example.test".to_owned()),
        ("values[password]", typed("a long password")),
        ("values[role]", ADMINISTRATOR.to_owned()),
    ];
    let ticked = vec![("action", "delete".to_owned()), ("ids[]", bob.id.to_string())];
    for (door, answer) in [
        ("the dashboard", app.get("/admin").acting_as(&ada).await),
        ("the users", app.get("/admin/users").acting_as(&ada).await),
        ("their profile", app.get("/admin/profile").acting_as(&ada).await),
        (
            "a profile save",
            app.put("/admin/profile").acting_as(&ada).form(profile).await,
        ),
        (
            "a user added",
            app.post("/admin/users").acting_as(&ada).form(new_user).await,
        ),
        (
            "users ticked",
            app.post("/admin/users/bulk").acting_as(&ada).form(ticked).await,
        ),
        (
            "the password typed again",
            app.post("/admin/confirm")
                .acting_as(&ada)
                .form([("password", PASSWORD)])
                .await,
        ),
    ] {
        assert!(
            answer.status().is_client_error() || answer.status().is_server_error(),
            "{door}: {}",
            answer.status()
        );
    }
    let (ada_now, bob_now) = (member("Ada").await?, member("Bob").await?);
    assert_eq!((ada_now.name.as_str(), bob_now.name.as_str()), ("Ada", "Bob"));
    assert_eq!(ada_now.password.as_str(), ada.password.as_str());
    assert_eq!(bob_now.password.as_str(), bob.password.as_str());
    assert_eq!(Member::query().count().await?, 2);

    Ok(())
}

/// `admin:first-admin` makes nobody an administrator whose id is not their key. Here someone
/// already holds the Administrator role under their id, which is nobody's key, so the count of
/// holders by key finds none; and the user the command makes carries the first user's key as
/// their id, so the row read back for them is the first user's, who manages. The user is taken
/// back all the same, on every run.
#[laravel::test(app = members)]
async fn the_first_administrator_is_not_made_of_a_user_whose_id_is_not_their_key(
    app: Application,
) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let first = create!(Member {
        number: 1_000_001,
        name: "First",
        email: "first@example.test",
        password: PASSWORD,
    })
    .await?;
    first.assign_role(ADMINISTRATOR).await?;
    for _ in 0..2 {
        let ran = app.command("admin:first-admin").await;
        ran.assert_exit_code(1);
        let said = format!("{} {}", ran.output(), ran.error_output());
        assert!(said.contains("Nothing was created"), "{said}");
        assert_eq!(Member::query().count().await?, 1);
        assert_eq!(db::table("model_has_roles").count().await?, 1);
    }
    assert_eq!(member("First").await?.id, first.id);

    Ok(())
}
