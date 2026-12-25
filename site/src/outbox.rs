//! A mailer that puts the site's mail in a file, a line of JSON each: `MAIL_MAILER=outbox`. The
//! browser tests read it. The file has links and words in it that open accounts, so it is for a
//! machine nobody else uses.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

use laravel::mail::{Email, SentMessage, Transport};
use otwdesign_admin::mail::MailCheck;
use serde_json::json;

/// The mailer's name.
pub const MAILER: &str = "outbox";

/// The file, in the application's own folder.
fn file() -> PathBuf {
    laravel::config().app.base_path.join("storage/app/outbox.jsonl")
}

#[derive(Clone, Copy)]
pub struct Outbox;

impl Transport for Outbox {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let mut outbox = OpenOptions::new().create(true).append(true).open(file())?;
        for to in email.to() {
            let line = json!({
                "to": to.email(),
                "subject": email.subject(),
                "text": email.text(),
                "html": email.html(),
            });
            // One write for a line, so that two at a time don't run into each other.
            outbox.write_all(format!("{line}\n").as_bytes())?;
        }

        Ok(SentMessage::default())
    }
}

/// Mail reaches people once somebody reads the file, who makes it for that. Until then this site is
/// one whose mail reaches nobody.
impl MailCheck for Outbox {
    async fn reaches_people(&self) -> laravel::Result<bool> {
        Ok(file().exists())
    }
}
