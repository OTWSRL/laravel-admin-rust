//! `admin:new-password` run as it is run for real: the application's own program, started with
//! nothing but a settings file and an environment.

use std::path::Path;
use std::process::{Command, Output, Stdio};

const BEFORE: &str = "example-only-password-1";
/// A password nothing else uses, so that finding it anywhere means the program said it.
const MARKER: &str = "marker-77ab-from-the-environment";
const FOR_ADA: [&str; 2] = ["admin:new-password", "ada@example.test"];

/// A folder to run the application in, with its settings, a database and Ada, its administrator.
fn a_site_with_ada() -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir_all(folder.path().join("storage/app")).expect("its storage");
    std::fs::write(
        folder.path().join(".env"),
        "APP_NAME=Site\nAPP_ENV=production\nAPP_KEY=\nAPP_DEBUG=false\nLOG_CHANNEL=stderr\nLOG_LEVEL=info\n\
         DB_CONNECTION=sqlite\nDATABASE_URL=sqlite://storage/app/site.sqlite?mode=rwc\nSESSION_DRIVER=database\n\
         CACHE_STORE=database\nQUEUE_CONNECTION=sync\nMAIL_MAILER=log\nBCRYPT_ROUNDS=4\n",
    )
    .expect("its settings");
    let ada = [
        ("ADMIN_FIRST_NAME", "Ada Admin"),
        ("ADMIN_FIRST_EMAIL", "ada@example.test"),
        ("ADMIN_FIRST_PASSWORD", BEFORE),
    ];
    for line in [
        &["key:generate", "--force"][..],
        &["migrate", "--force"],
        &["admin:install"],
        &["admin:first-admin"],
    ] {
        let ran = site(folder.path(), line, &ada);
        assert!(ran.status.success(), "{line:?}: {}", said(&ran));
    }

    folder
}

fn site(folder: &Path, line: &[&str], given: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_admin-site"))
        .args(line)
        .current_dir(folder)
        .env_clear()
        .envs(given.iter().copied())
        .stdin(Stdio::null())
        .output()
        .expect("the program ran")
}

/// Everything a run wrote, on one line: what it printed, and its log, which goes to the same place.
fn said(ran: &Output) -> String {
    let said = format!(
        "{}\n{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );

    said.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether the database holds `words` anywhere.
fn holds(folder: &Path, words: &str) -> bool {
    let database = std::fs::read(folder.join("storage/app/site.sqlite")).expect("the database");

    database.windows(words.len()).any(|bytes| bytes == words.as_bytes())
}

#[test]
fn the_password_is_read_from_the_environment_and_said_nowhere() {
    let folder = a_site_with_ada();
    let ran = site(folder.path(), &FOR_ADA, &[("ADMIN_NEW_PASSWORD", MARKER)]);
    let told = said(&ran);
    assert!(ran.status.success(), "{told}");
    assert!(told.contains("The user 1 has the new password."), "{told}");
    // The log names the user by id, and neither has the address.
    assert!(
        told.contains("a user's new password was set from the console") && told.contains("user=1"),
        "{told}"
    );
    assert!(!told.contains(MARKER), "the password was printed or logged: {told}");
    assert!(
        !told.contains("ada@example.test"),
        "the address is in no line either: {told}"
    );
    let settings = std::fs::read_to_string(folder.path().join(".env")).expect("the settings");
    assert!(!settings.contains(MARKER), "the password was written into the settings");
    assert!(!holds(folder.path(), MARKER), "the password is stored as typed");

    // With no terminal and nothing set it changes nothing, and says what it reads.
    let ran = site(folder.path(), &FOR_ADA, &[]);
    assert_eq!(ran.status.code(), Some(1));
    assert!(said(&ran).contains("ADMIN_NEW_PASSWORD is not set"), "{}", said(&ran));
}

/// The password is the person's own, character for character: quotes are part of it, and a word the framework
/// reads as nothing is a password like any other, held to the same rule.
#[test]
fn a_password_in_the_environment_is_taken_as_it_is_set() {
    let folder = a_site_with_ada();
    // Eight characters, two of them quotes: without the quotes it would be too short.
    let ran = site(folder.path(), &FOR_ADA, &[("ADMIN_NEW_PASSWORD", "\"aaaaaa\"")]);
    assert!(ran.status.success(), "{}", said(&ran));
    for word in ["null", "(null)", "empty"] {
        let ran = site(folder.path(), &FOR_ADA, &[("ADMIN_NEW_PASSWORD", word)]);
        assert_eq!(ran.status.code(), Some(1), "{word}: {}", said(&ran));
        assert!(
            said(&ran).contains("Password must be at least 8 characters."),
            "{word}: {}",
            said(&ran)
        );
    }
}
