//! A site that reads from a copy of its database, where the copy hasn't heard yet of what was just
//! written. What decides whether somebody is asked for a code is read where it was written.

mod common;

use common::*;
use laravel::db::{self, col};
use laravel::prelude::*;
use laravel::testing::prelude::*;
use otwdesign_admin::Person;
use spatie_permission::HasRoles;

#[laravel::test]
async fn a_role_that_was_just_given_is_known_before_the_copy_has_heard_of_it() -> laravel::Result<()> {
    let folder = tempfile::tempdir()?;
    let file = |name: &str| format!("sqlite://{}?mode=rwc", folder.path().join(name).display());
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", "sqlite")
        .with_env("DATABASE_URL", file("written.sqlite"))
        .with_env("DB_READ_HOSTS", file("read.sqlite"))
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .create();
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        let eve = account("Eve", false).await?;
        let copy = folder.path().join("read.sqlite").display().to_string();
        db::default_connection()?
            .query("vacuum into ?")
            .bind(copy)
            .statement()
            .await?;

        eve.assign_role("administrator").await?;
        account("Late", false).await?;

        Ok::<_, laravel::Error>(())
    })
    .await?;

    // Another request, which has written nothing itself.
    app.scope(async || {
        let behind = db::table("model_has_roles").count().await?;
        assert_eq!(behind, 0, "what is read elsewhere hasn't heard of it");
        let written = |name: &'static str| {
            Account::query()
                .filter(Account::name.eq(name))
                .use_write_connection()
                .first_or_fail()
        };
        let administrator: i64 = db::table("roles")
            .filter(col("name").eq("administrator"))
            .use_write_connection()
            .value("id")
            .await?
            .expect("the role");
        let administrator = administrator.to_string();
        let eve = Person::of(&written("Eve").await?).await?;
        assert_eq!(eve.roles().await?, [administrator.as_str()]);
        let holding = Person::holding::<Account>(&[administrator], None, 10).await?;
        assert_eq!(holding.iter().map(Person::name).collect::<Vec<_>>(), ["Eve"]);
        assert!(Person::of(&written("Late").await?).await?.is_there().await?);

        Ok(())
    })
    .await
}
