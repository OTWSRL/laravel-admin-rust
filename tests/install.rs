//! `admin:install` beside roles the application already has.

mod common;

use common::*;
use laravel::db;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::{ACCESS_ADMIN, ADMINISTRATOR, EDITOR, SUBSCRIBER};
use otwdesign_admin::{Existing, Installed, RolesAlreadyThere};
use spatie_permission::{HasRoles, PermissionRegistrar};

/// What a command wrote, on one line: the console wraps what it prints.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How many roles and permissions Spatie's tables hold, and how many grants to roles.
async fn rows() -> laravel::Result<(u64, u64, u64)> {
    Ok((
        db::table("roles").count().await?,
        db::table("permissions").count().await?,
        db::table("role_has_permissions").count().await?,
    ))
}

/// The application's own roles, under names the admin would use: a shop's `administrator`, who
/// runs the till, and its `editor`. Each holds one harmless permission of the shop's.
async fn the_shops_own_roles() -> laravel::Result<Account> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    for name in [ADMINISTRATOR, EDITOR] {
        let role = registrar.find_or_create_role(name, "web", None).await?;
        registrar.find_or_create_permission("open_the_till", "web").await?;
        registrar
            .role(&role)
            .await?
            .give_permissions_to(["open_the_till"])
            .await?;
    }
    let clerk = laravel::model::create!(Account {
        name: "Clerk",
        email: "clerk@example.test",
        password: PASSWORD,
        staff: false,
    })
    .await?;
    clerk.assign_role(ADMINISTRATOR).await?;

    Ok(clerk)
}

#[laravel::test(app = create)]
async fn roles_the_application_already_has_are_not_handed_the_admin(app: Application) -> laravel::Result<()> {
    let clerk = the_shops_own_roles().await?;
    let before = rows().await?;

    let refused = otwdesign_admin::install().await.expect_err("installing went ahead");
    let theirs = refused
        .downcast_ref::<RolesAlreadyThere>()
        .unwrap_or_else(|| panic!("another failure: {refused}"));
    assert_eq!(theirs.0, [ADMINISTRATOR, EDITOR]);
    let said = refused.to_string();
    assert!(said.contains("`administrator`, `editor`"), "{said}");
    assert!(said.contains("--adopt-existing-roles"), "{said}");

    // Nothing was written: no role of the admin's, no capability, no grant.
    assert_eq!(rows().await?, before);
    assert_eq!(held_by_role(ADMINISTRATOR).await?, ["open_the_till"]);
    app.get("/admin").acting_as(&clerk).await.assert_forbidden();
    app.post("/admin/login")
        .from("/admin/login")
        .form([("email", clerk.email.as_str()), ("password", PASSWORD)])
        .await
        .assert_guest();

    // The same from the console, which says why and changes nothing.
    let command = app.command("admin:install").await;
    command.assert_failed();
    let told = one_line(&format!("{} {}", command.output(), command.error_output()));
    assert!(told.contains("`administrator`, `editor`"), "{told}");
    assert!(told.contains("--adopt-existing-roles"), "{told}");
    assert_eq!(rows().await?, before);
    app.get("/admin").acting_as(&clerk).await.assert_forbidden();

    Ok(())
}

#[laravel::test(app = create)]
async fn the_application_can_say_its_roles_are_the_admins(app: Application) -> laravel::Result<()> {
    let clerk = the_shops_own_roles().await?;

    let installed = otwdesign_admin::install_with(Existing::Adopt).await?;
    assert_eq!(installed.roles, 3, "the three roles that were missing");
    assert!(installed.capabilities > 0);
    let held = held_by_role(ADMINISTRATOR).await?;
    assert!(held.contains(&ACCESS_ADMIN.to_owned()) && held.contains(&"open_the_till".to_owned()));
    assert!(held_by_role(EDITOR).await?.contains(&ACCESS_ADMIN.to_owned()));
    app.get("/admin").acting_as(&clerk).await.assert_ok();

    // From here on the roles are the admin's, and installing again needs no word about them.
    assert_eq!(otwdesign_admin::install().await?, Installed::default());

    Ok(())
}

#[laravel::test(app = create)]
async fn the_console_command_adopts_roles_only_when_told_to(app: Application) -> laravel::Result<()> {
    the_shops_own_roles().await?;

    app.command("admin:install").await.assert_failed();
    assert_eq!(held_by_role(ADMINISTRATOR).await?, ["open_the_till"]);

    let adopted = app.command("admin:install --adopt-existing-roles").await;
    adopted.assert_successful();
    let told = one_line(&format!("{} {}", adopted.output(), adopted.error_output()));
    assert!(told.contains("3 roles and"), "{told}");
    assert!(held_by_role(ADMINISTRATOR).await?.contains(&ACCESS_ADMIN.to_owned()));
    app.command("admin:install").await.assert_successful();

    Ok(())
}

#[laravel::test(app = create)]
async fn installing_on_a_clean_application_and_again_needs_no_word(app: Application) -> laravel::Result<()> {
    let first = otwdesign_admin::install().await?;
    assert_eq!(first.roles, 5);
    assert!(first.capabilities >= 8);
    assert_eq!(otwdesign_admin::install().await?, Installed::default());
    app.command("admin:install").await.assert_successful();

    // A role the Roles screen or the application adds later, under a name of its own, is no
    // obstacle either.
    role_with("shop-manager", &[ACCESS_ADMIN]).await?;
    assert_eq!(otwdesign_admin::install().await?, Installed::default());

    Ok(())
}

/// One of the admin's names taken, the Administrator's free: still the application's own role.
#[laravel::test(app = create)]
async fn any_of_the_five_names_counts(_app: Application) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    registrar.find_or_create_role(SUBSCRIBER, "web", None).await?;
    let before = rows().await?;

    let refused = otwdesign_admin::install().await.expect_err("installing went ahead");
    assert_eq!(
        refused
            .downcast_ref::<RolesAlreadyThere>()
            .map(|theirs| theirs.0.clone()),
        Some(vec![SUBSCRIBER.to_owned()])
    );
    assert_eq!(rows().await?, before);

    Ok(())
}

/// MySQL and MariaDB read `Editor` as `editor`; PostgreSQL and SQLite read two names. Where it
/// is one name, the admin can't take that role for its own, with or without being told to:
/// it knows its roles by their exact names. Where it is two, the role is none of the admin's.
#[laravel::test(app = create)]
async fn a_role_under_another_spelling_is_never_taken_for_the_admins(_app: Application) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    registrar.find_or_create_role("Editor", "web", None).await?;
    let before = rows().await?;
    let one_name = matches!(database().0.as_str(), "mysql" | "mariadb");

    for existing in [Existing::Refuse, Existing::Adopt] {
        let installed = otwdesign_admin::install_with(existing).await;
        if one_name {
            let refused = installed.expect_err("installing went ahead");
            assert!(refused.to_string().contains("`Editor`"), "{refused}");
            assert!(refused.downcast_ref::<RolesAlreadyThere>().is_none(), "{refused}");
            assert_eq!(rows().await?, before);
        } else {
            installed?;
            let theirs = registrar.find_role("Editor", "web", None).await?;
            assert!(
                !registrar.role(&theirs).await?.has_permission_to(ACCESS_ADMIN).await?,
                "the application's own role was given a capability"
            );
        }
    }

    Ok(())
}
