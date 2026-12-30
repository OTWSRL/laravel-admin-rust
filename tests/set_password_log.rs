//! What the log says of a password set from the console: whose it is, and never the password. One test, in a
//! file of its own: the log is the whole program's.

mod common;

use common::*;
use laravel::testing::prelude::*;

/// A password nothing else in the tests uses, so that finding it anywhere means it was said.
const MARKER: &str = "marker-7d2f-new-password";

#[laravel::test]
async fn a_password_set_from_the_console_is_in_no_line_of_the_log() -> laravel::Result<()> {
    keep_the_log();
    let too_long = format!("{MARKER}{}", "x".repeat(200));
    for (password, is_set) in [(MARKER, true), (&*too_long, false), ("marker-", false)] {
        let app = bare().with_env("ADMIN_NEW_PASSWORD", password).create();
        let ada = app.scope(async || account("Ada", true).await).await?;
        logged("");
        app.command("admin:new-password --no-interaction ada@example.test")
            .await
            .assert_exit_code(u8::from(!is_set));

        let lines = logged("");
        assert!(!lines.iter().any(|line| line.contains("marker-")), "{lines:?}");
        let told: Vec<_> = lines
            .iter()
            .filter(|line| line.contains("new password was set from the console"))
            .collect();
        assert_eq!(told.len(), usize::from(is_set), "{lines:?}");
        assert!(
            told.iter().all(|line| line.contains(&format!("user={}", ada.id))),
            "{told:?}"
        );
    }

    Ok(())
}
