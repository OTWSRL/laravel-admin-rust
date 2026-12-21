use laravel::console::{Console, command};
use laravel::model::create;
use otwdesign_admin::capability::{ADMINISTRATOR, EDITOR, SUBSCRIBER};
use spatie_permission::HasRoles;

use crate::models::Account;

/// Create the browser tests' accounts, with the password in E2E_PASSWORD. Ada is an
/// administrator, Cara an editor and Dev a subscriber; the others have no role.
#[command("e2e:seed")]
async fn seed(console: &mut Console) -> laravel::Result<()> {
    let password = std::env::var("E2E_PASSWORD")
        .ok()
        .filter(|password| !password.is_empty())
        .ok_or_else(|| laravel::Error::msg("Set E2E_PASSWORD to the password the test accounts should have"))?;

    otwdesign_admin::install().await?;
    for (name, email, role) in [
        ("Ada Admin", "admin@example.test", Some(ADMINISTRATOR)),
        ("Bob Reader", "reader@example.test", None),
        ("Cara Cole", "cara@example.test", Some(EDITOR)),
        ("Dev Das", "dev@example.test", Some(SUBSCRIBER)),
        ("Eli Evans", "eli@example.test", None),
        ("Fay Fox", "fay@example.test", None),
        ("Gus Gray", "gus@example.test", None),
        ("Hana Hill", "hana@example.test", None),
    ] {
        if Account::query()
            .filter(Account::email.eq(email))
            .first()
            .await?
            .is_some()
        {
            continue;
        }
        let account = create!(Account {
            name: name,
            email: email,
            password: password.as_str(),
            staff: role == Some(ADMINISTRATOR)
        })
        .await?;
        if let Some(role) = role {
            account.assign_role(role).await?;
        }
        console.line(format!("Created {email}"));
    }

    Ok(())
}
