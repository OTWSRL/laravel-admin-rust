//! `admin:first-admin` run as it is run for real: the application's own program, started with
//! nothing but a settings file and an environment, as a deploy starts it.

use std::path::Path;
use std::process::{Command, Output, Stdio};

/// A password nothing else uses, so that finding it anywhere means the program said it.
const MARKER: &str = "marker-51c9-from-the-environment";

const GIVEN: [(&str, &str); 3] = [
    ("ADMIN_FIRST_NAME", "Ada Admin"),
    ("ADMIN_FIRST_EMAIL", "ada@example.test"),
    ("ADMIN_FIRST_PASSWORD", MARKER),
];

/// A folder to run the application in, with its settings and an empty database.
fn a_new_site() -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir_all(folder.path().join("storage/app")).expect("its storage");
    std::fs::write(
        folder.path().join(".env"),
        "APP_NAME=Site\nAPP_ENV=production\nAPP_KEY=\nAPP_DEBUG=false\nLOG_CHANNEL=stderr\nLOG_LEVEL=info\n\
         DB_CONNECTION=sqlite\nDATABASE_URL=sqlite://storage/app/site.sqlite?mode=rwc\nSESSION_DRIVER=database\n\
         CACHE_STORE=database\nQUEUE_CONNECTION=sync\nMAIL_MAILER=log\nBCRYPT_ROUNDS=4\n",
    )
    .expect("its settings");
    for line in [
        &["key:generate", "--force"][..],
        &["migrate", "--force"],
        &["admin:install"],
    ] {
        let ran = site(folder.path(), line, &[]);
        assert!(ran.status.success(), "{line:?}: {}", said(&ran));
    }

    folder
}

fn program(folder: &Path, line: &[&str], given: &[(&str, &str)]) -> Command {
    let mut program = Command::new(env!("CARGO_BIN_EXE_admin-site"));
    program
        .args(line)
        .current_dir(folder)
        .env_clear()
        .envs(given.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    program
}

fn site(folder: &Path, line: &[&str], given: &[(&str, &str)]) -> Output {
    program(folder, line, given).output().expect("the program ran")
}

/// Everything a run wrote: what it printed, and its log, which goes to the same place.
fn said(ran: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    )
}

#[test]
fn the_password_is_read_from_the_environment_and_said_nowhere() {
    let folder = a_new_site();
    // Nothing of the password is on the command line: it has no word but the command's name.
    let line = ["admin:first-admin"];
    let ran = site(folder.path(), &line, &GIVEN);
    let told = said(&ran);
    assert!(ran.status.success(), "{told}");
    assert!(told.contains("The administrator was created"), "{told}");
    // The log names the user by id.
    assert!(
        told.contains("the first administrator was made from the console") && told.contains("user=1"),
        "{told}"
    );
    assert!(!told.contains(MARKER), "the password was printed or logged: {told}");
    assert!(
        !told.contains("ada@example.test"),
        "the address is in no line either: {told}"
    );
    // Nor in anything the run left in its folder, the database's hash apart.
    let settings = std::fs::read_to_string(folder.path().join(".env")).expect("the settings");
    assert!(!settings.contains(MARKER), "the password was written into the settings");
    let database = std::fs::read(folder.path().join("storage/app/site.sqlite")).expect("the database");
    assert!(
        !database.windows(MARKER.len()).any(|bytes| bytes == MARKER.as_bytes()),
        "the password is stored as typed"
    );

    // A second run, told of someone else, changes nothing and says why.
    let other = [
        ("ADMIN_FIRST_NAME", "Mallory"),
        ("ADMIN_FIRST_EMAIL", "mallory@example.test"),
        ("ADMIN_FIRST_PASSWORD", "another-password-9"),
    ];
    let again = site(folder.path(), &line, &other);
    assert!(again.status.success(), "{}", said(&again));
    assert!(said(&again).contains("already an administrator"), "{}", said(&again));
    let database = std::fs::read(folder.path().join("storage/app/site.sqlite")).expect("the database");
    assert!(
        !database.windows(7).any(|bytes| bytes == b"mallory"),
        "nobody was added"
    );

    // With no terminal and a setting missing it makes nobody, and says what it reads.
    let folder = a_new_site();
    let ran = site(folder.path(), &line, &GIVEN[..2]);
    assert_eq!(ran.status.code(), Some(1), "{}", said(&ran));
    let told = said(&ran).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(told.contains("ADMIN_FIRST_PASSWORD is not set"), "{told}");
}

#[test]
fn runs_at_the_same_moment_make_one_administrator() {
    let folder = a_new_site();
    let running: Vec<_> = (0..6)
        .map(|_| {
            program(folder.path(), &["admin:first-admin"], &GIVEN)
                .spawn()
                .expect("the program started")
        })
        .collect();
    let ended: Vec<Output> = running
        .into_iter()
        .map(|run| run.wait_with_output().expect("the program ended"))
        .collect();
    let told: Vec<String> = ended.iter().map(said).collect();
    let created = told
        .iter()
        .filter(|told| told.contains("The administrator was created"))
        .count();
    let found = told
        .iter()
        .filter(|told| told.contains("already an administrator"))
        .count();
    assert_eq!(created, 1, "{told:#?}");
    assert_eq!(created + found, ended.len(), "every other run found them: {told:#?}");
    assert!(ended.iter().all(|run| run.status.success()), "{told:#?}");
}
