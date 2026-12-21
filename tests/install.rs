//! `admin:install` beside roles and permissions the application already has.

mod common;

use common::*;
use laravel::db;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::{ACCESS_ADMIN, ADMINISTRATOR, EDITOR, LIST_USERS, SUBSCRIBER};
use otwdesign_admin::{AlreadyThere, Existing, Installed};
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

/// What the installer found of the application's own, from its refusal.
fn theirs(refused: &laravel::Error) -> &AlreadyThere {
    refused
        .downcast_ref::<AlreadyThere>()
        .unwrap_or_else(|| panic!("another failure: {refused}"))
}

/// The permission the installer leaves to say it has been here.
const MARK: &str = "otwdesign_admin_installed";

async fn account_with_role(name: &str, role: &str) -> laravel::Result<Account> {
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
    let theirs = theirs(&refused);
    assert_eq!(theirs.roles, [ADMINISTRATOR, EDITOR]);
    assert!(theirs.permissions.is_empty(), "{theirs:?}");
    let said = refused.to_string();
    assert!(said.contains("roles named `administrator`, `editor`, and"), "{said}");
    assert!(said.contains("--adopt-existing"), "{said}");
    assert!(said.contains("--installed-before"), "{said}");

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
    assert!(told.contains("--adopt-existing"), "{told}");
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

    let adopted = app.command("admin:install --adopt-existing").await;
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
    assert_eq!(theirs(&refused).roles, [SUBSCRIBER]);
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
            assert!(refused.downcast_ref::<AlreadyThere>().is_none(), "{refused}");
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

/// An application whose own `administrator` role holds its own permission named `access_admin`
/// looks, by those two names, as an installed admin would. It is still the application's.
#[laravel::test(app = create)]
async fn roles_and_permissions_that_look_like_an_install_are_still_the_applications(
    app: Application,
) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    registrar.find_or_create_permission(ACCESS_ADMIN, "web").await?;
    for name in [ADMINISTRATOR, EDITOR, SUBSCRIBER] {
        registrar.find_or_create_role(name, "web", None).await?;
    }
    let role = registrar.find_role(ADMINISTRATOR, "web", None).await?;
    registrar.role(&role).await?.give_permissions_to([ACCESS_ADMIN]).await?;
    let before = rows().await?;

    let refused = otwdesign_admin::install().await.expect_err("installing went ahead");
    let found = theirs(&refused);
    assert_eq!(found.roles, [ADMINISTRATOR, EDITOR, SUBSCRIBER]);
    assert_eq!(found.permissions, [ACCESS_ADMIN]);
    let said = refused.to_string();
    assert!(
        said.contains("roles named `administrator`, `editor`, `subscriber` and permissions named `access_admin`,"),
        "{said}"
    );
    assert_eq!(rows().await?, before);
    assert_eq!(held_by_role(ADMINISTRATOR).await?, [ACCESS_ADMIN]);
    app.command("admin:install").await.assert_failed();
    assert_eq!(rows().await?, before);

    Ok(())
}

/// A permission of the application's own under a capability's name would let its holders into
/// the admin, whatever their role is called.
#[laravel::test(app = create)]
async fn permissions_the_application_already_has_are_not_taken_for_capabilities(
    app: Application,
) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let support = registrar.find_or_create_role("support", "web", None).await?;
    for name in [ACCESS_ADMIN, LIST_USERS] {
        registrar.find_or_create_permission(name, "web").await?;
    }
    registrar
        .role(&support)
        .await?
        .give_permissions_to([ACCESS_ADMIN, LIST_USERS])
        .await?;
    let agent = account_with_role("Agent", "support").await?;
    let before = rows().await?;

    let refused = otwdesign_admin::install().await.expect_err("installing went ahead");
    let found = theirs(&refused);
    assert!(found.roles.is_empty(), "{found:?}");
    assert_eq!(found.permissions, [ACCESS_ADMIN, LIST_USERS]);
    let said = refused.to_string();
    assert!(
        said.contains("hold permissions named `access_admin`, `list_users`, and"),
        "{said}"
    );
    assert_eq!(rows().await?, before);

    // Told to, the installer takes them for the admin's capabilities, and its own roles get
    // theirs as on any first install: the admin's editor can enter.
    otwdesign_admin::install_with(Existing::Adopt).await?;
    assert!(held_by_role(EDITOR).await?.contains(&ACCESS_ADMIN.to_owned()));
    assert!(held_by_role(ADMINISTRATOR).await?.contains(&LIST_USERS.to_owned()));
    app.get("/admin").acting_as(&agent).await.assert_ok();
    assert_eq!(otwdesign_admin::install().await?, Installed::default());

    Ok(())
}

/// The installer's mark is a permission nobody holds and no screen shows.
#[laravel::test(app = create)]
async fn the_installers_mark_is_held_by_nobody_and_shown_nowhere(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;

    assert_eq!(
        db::table("permissions")
            .filter(db::col("name").eq(MARK))
            .count()
            .await?,
        1
    );
    for (role, _) in otwdesign_admin::capability::BUILT_IN_ROLES {
        assert!(!held_by_role(role).await?.contains(&MARK.to_owned()), "{role}");
    }
    let session = enter(&app, "Ada").await;
    for page in ["/admin/roles", "/admin/roles/new", "/admin/users", "/admin/users/new"] {
        let shown = app.get(page).with_cookies_from(&session).await;
        shown.assert_ok();
        assert!(!shown.text().contains(MARK), "{page}");
    }

    Ok(())
}

/// Without the mark, what is there is not known to be the admin's, however complete it looks.
/// This is also where an application that installed an earlier version stands.
#[laravel::test(app = create)]
async fn without_the_mark_nothing_is_taken_for_an_earlier_install(_app: Application) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    db::table("permissions")
        .filter(db::col("name").eq(MARK))
        .delete()
        .await?;
    laravel::resolve::<PermissionRegistrar>()
        .await?
        .forget_cached_permissions()
        .await?;
    let before = rows().await?;

    let refused = otwdesign_admin::install().await.expect_err("installing went ahead");
    let found = theirs(&refused);
    assert_eq!(found.roles.len(), 5, "{found:?}");
    assert!(found.permissions.contains(&ACCESS_ADMIN.to_owned()), "{found:?}");
    assert_eq!(rows().await?, before);

    // Adopting says they are the admin's, and leaves the mark.
    assert_eq!(
        otwdesign_admin::install_with(Existing::Adopt).await?,
        Installed::default()
    );
    assert_eq!(otwdesign_admin::install().await?, Installed::default());

    Ok(())
}

/// After an install, a permission under a capability's name that the Administrator role doesn't
/// hold was not made by the installer: every install gives that role every capability.
#[laravel::test(app = create)]
async fn after_an_install_a_permission_the_administrator_lacks_is_the_applications(
    _app: Application,
) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let administrator = registrar.find_role(ADMINISTRATOR, "web", None).await?;
    registrar
        .role(&administrator)
        .await?
        .revoke_permission_to("list_accounts")
        .await?;
    let before = rows().await?;

    let refused = otwdesign_admin::install().await.expect_err("installing went ahead");
    let found = theirs(&refused);
    assert!(found.roles.is_empty(), "{found:?}");
    assert_eq!(found.permissions, ["list_accounts"]);
    assert_eq!(rows().await?, before);

    otwdesign_admin::install_with(Existing::Adopt).await?;
    assert!(held_by_role(ADMINISTRATOR).await?.contains(&"list_accounts".to_owned()));

    Ok(())
}

/// An application that installed a version of the admin from before the mark has the admin's
/// roles and capabilities and no mark. Told so, the installer leaves all of it as it is, what
/// the Roles screen changed since included, and leaves the mark.
#[laravel::test(app = create)]
async fn an_install_from_before_the_mark_is_left_as_it_is(app: Application) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    // As the Roles screen does: subscribers may no longer enter.
    let subscriber = registrar.find_role(SUBSCRIBER, "web", None).await?;
    registrar
        .role(&subscriber)
        .await?
        .revoke_permission_to(ACCESS_ADMIN)
        .await?;
    db::table("permissions")
        .filter(db::col("name").eq(MARK))
        .delete()
        .await?;
    registrar.forget_cached_permissions().await?;
    let before = rows().await?;

    // Plainly asked, the installer can't tell, and says both ways on.
    let refused = otwdesign_admin::install().await.expect_err("installing went ahead");
    assert!(refused.to_string().contains("--installed-before"), "{refused}");
    assert_eq!(rows().await?, before);

    assert_eq!(
        otwdesign_admin::install_with(Existing::InstalledBefore).await?,
        Installed::default()
    );
    let (roles, permissions, grants) = rows().await?;
    assert_eq!(
        (roles, permissions, grants),
        (before.0, before.1 + 1, before.2),
        "the mark and nothing else"
    );
    assert!(
        !held_by_role(SUBSCRIBER).await?.contains(&ACCESS_ADMIN.to_owned()),
        "what the Roles screen took away was given back"
    );
    assert_eq!(otwdesign_admin::install().await?, Installed::default());

    // The console says the same, and won't take both words at once.
    db::table("permissions")
        .filter(db::col("name").eq(MARK))
        .delete()
        .await?;
    registrar.forget_cached_permissions().await?;
    app.command("admin:install").await.assert_failed();
    app.command("admin:install --adopt-existing --installed-before")
        .await
        .assert_failed();
    app.command("admin:install --installed-before")
        .await
        .assert_successful();
    assert!(!held_by_role(SUBSCRIBER).await?.contains(&ACCESS_ADMIN.to_owned()));
    app.command("admin:install").await.assert_successful();

    Ok(())
}

/// MySQL and MariaDB read `Access_Admin` as `access_admin`, and would read another spelling of
/// the installer's mark as the mark. Neither is taken for the admin's own, told to adopt or not.
#[laravel::test(app = create)]
async fn a_permission_or_a_mark_under_another_spelling_is_never_taken_for_the_admins(
    _app: Application,
) -> laravel::Result<()> {
    let one_name = matches!(database().0.as_str(), "mysql" | "mariadb");
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;

    for respelled in ["Access_Admin", "OTWDESIGN_ADMIN_INSTALLED"] {
        registrar.find_or_create_permission(respelled, "web").await?;
        let before = rows().await?;
        for existing in [Existing::Refuse, Existing::Adopt, Existing::InstalledBefore] {
            let installed = otwdesign_admin::install_with(existing).await;
            if one_name {
                let refused = installed.expect_err("installing went ahead");
                assert!(refused.to_string().contains(&format!("`{respelled}`")), "{refused}");
                assert!(refused.downcast_ref::<AlreadyThere>().is_none(), "{refused}");
                assert_eq!(rows().await?, before, "{respelled}");
            }
        }
        db::table("permissions")
            .filter(db::col("name").eq(respelled))
            .delete()
            .await?;
        registrar.forget_cached_permissions().await?;
    }

    Ok(())
}

/// The refusal names two flags. The one for an earlier install, said of roles that are the
/// application's own, changes nothing: the tables don't look like an install.
#[laravel::test(app = create)]
async fn the_word_for_an_earlier_install_is_not_taken_of_the_applications_own_roles(
    app: Application,
) -> laravel::Result<()> {
    the_shops_own_roles().await?;
    let before = rows().await?;

    let refused = otwdesign_admin::install_with(Existing::InstalledBefore)
        .await
        .expect_err("installing went ahead");
    assert!(refused.to_string().contains("this isn't one"), "{refused}");
    assert!(refused.to_string().contains("--adopt-existing"), "{refused}");
    assert_eq!(rows().await?, before);
    assert_eq!(held_by_role(ADMINISTRATOR).await?, ["open_the_till"]);
    app.command("admin:install --installed-before").await.assert_failed();
    assert_eq!(rows().await?, before);

    // All five names taken by the application, and still no install: its administrator can't
    // enter the admin.
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    for (name, _) in otwdesign_admin::capability::BUILT_IN_ROLES {
        registrar.find_or_create_role(name, "web", None).await?;
    }
    let before = rows().await?;
    let refused = otwdesign_admin::install_with(Existing::InstalledBefore)
        .await
        .expect_err("installing went ahead");
    assert!(refused.to_string().contains("this isn't one"), "{refused}");
    assert_eq!(rows().await?, before);

    Ok(())
}

#[laravel::test(app = create)]
async fn the_word_for_an_earlier_install_is_not_taken_of_a_clean_application(_app: Application) -> laravel::Result<()> {
    let before = rows().await?;

    let refused = otwdesign_admin::install_with(Existing::InstalledBefore)
        .await
        .expect_err("installing went ahead");
    assert!(refused.to_string().contains("this isn't one"), "{refused}");
    assert_eq!(rows().await?, before);
    // The plain install is the one for it.
    assert_eq!(otwdesign_admin::install().await?.roles, 5);

    Ok(())
}
