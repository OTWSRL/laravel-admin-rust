//! A row that does not hold the text that was just written there is said in the log. The person
//! who wrote is told on the form; whoever runs the site reads it here, and each later writer is
//! turned away for the same reason.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use common::*;
use laravel::db;
use laravel::testing::prelude::*;
use otwdesign_admin::stored_as_written;

const SAID: &str = "A text was not stored as it was written";

#[laravel::test(app = create)]
async fn a_row_that_holds_another_text_is_said_once_a_minute_for_each_column(_app: Application) -> laravel::Result<()> {
    keep_the_log();
    account("Ada Lovelace", true).await?;
    let id: i64 = db::table("accounts").min("id").await?.expect("the account");
    let look = async |column: &'static str, text: &str| -> laravel::Result<bool> {
        db::transaction(async |tx| stored_as_written(tx, "accounts", column, "id", id, text).await).await
    };
    warned("");

    // What the row holds, and an empty text, which nothing can cut: yes, and nothing is said.
    assert!(look("name", "Ada Lovelace").await?);
    assert!(look("name", "").await?);
    assert!(warned(SAID).is_empty());

    // SQLite is asked nothing: it keeps what it is handed.
    let asked = on_a_server();
    for text in ["Ada", "Ada Lovelace ", "ada lovelace"] {
        assert_eq!(look("name", text).await?, !asked, "{text:?}");
    }
    let said = warned(SAID);
    assert_eq!(said.len(), usize::from(asked), "three looks at one column: {said:?}");
    // Another column is said beside it, inside the same minute.
    assert_eq!(look("email", "somebody else's").await?, !asked);
    let next = warned(SAID);
    assert_eq!(next.len(), usize::from(asked), "{next:?}");
    for (line, column) in said.iter().zip(["name"]).chain(next.iter().zip(["email"])) {
        assert!(
            line.contains("table=\"accounts\"") && line.contains(&format!("column=\"{column}\"")),
            "{line}"
        );
        // Nothing of the text that was sent, nor of the one the row holds.
        assert!(
            !line.to_lowercase().contains("lovelace") && !line.contains("somebody"),
            "{line}"
        );
    }

    Ok(())
}
