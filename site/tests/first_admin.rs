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
    a_new_site_on("sqlite", "sqlite://storage/app/site.sqlite?mode=rwc")
}

/// The same on the database at `url`, which is emptied.
fn a_new_site_on(connection: &str, url: &str) -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir_all(folder.path().join("storage/app")).expect("its storage");
    std::fs::write(
        folder.path().join(".env"),
        format!(
            "APP_NAME=Site\nAPP_ENV=production\nAPP_KEY=\nAPP_DEBUG=false\nLOG_CHANNEL=stderr\nLOG_LEVEL=info\n\
             DB_CONNECTION={connection}\nDATABASE_URL={url}\nSESSION_DRIVER=database\n\
             CACHE_STORE=database\nQUEUE_CONNECTION=sync\nMAIL_MAILER=log\nBCRYPT_ROUNDS=4\n"
        ),
    )
    .expect("its settings");
    for line in [
        &["key:generate", "--force"][..],
        &["migrate:fresh", "--force"],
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

/// The server the Rust tests run on, when `ADMIN_TEST_DATABASE_URL` names one: its connection
/// and the address of the database beside the tests' own that the browser tests' application
/// runs on, `admin_e2e`. That one is emptied by whatever runs on it, as `e2e/serve.sh` empties
/// it, so nothing else is taken: the tests' database must be `admin_tests` on this machine, or
/// the answer is `None`.
fn the_server_under_test() -> Option<(String, String)> {
    let url = std::env::var("ADMIN_TEST_DATABASE_URL").ok()?;
    let (scheme, rest) = url.split_once("://")?;
    let (at, database) = rest.rsplit_once('/')?;
    let host = at.rsplit_once('@').map_or(at, |(_, host)| host);
    let local = host.starts_with("127.0.0.1:") || host.starts_with("localhost:");
    if database != "admin_tests" || !local {
        return None;
    }
    let connection = if scheme == "postgresql" { "postgres" } else { scheme };

    Some((connection.to_owned(), format!("{scheme}://{at}/admin_e2e")))
}

/// Several runs started together make one administrator. On SQLite, which lets one writer in at
/// a time, and on the server the tests run on when they run on one: there the runs really meet,
/// and only the lock the command takes puts them one after another.
#[test]
fn runs_at_the_same_moment_make_one_administrator() {
    let folder = match the_server_under_test() {
        Some((connection, url)) => a_new_site_on(&connection, &url),
        None => a_new_site(),
    };
    let running: Vec<_> = (0..8)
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

/// The password is the person's own, character for character. The framework's reading of a
/// setting takes a pair of quotes off a value and takes `null` for nothing; a password set in
/// the environment is read past that, as it is.
#[test]
fn a_password_in_the_environment_is_taken_as_it_is_set() {
    let given = |password: &'static str| {
        [
            ("ADMIN_FIRST_NAME", "Ada Admin"),
            ("ADMIN_FIRST_EMAIL", "ada@example.test"),
            ("ADMIN_FIRST_PASSWORD", password),
        ]
    };
    // Eight characters, two of them quotes: a password, where the quotes taken off would leave
    // six and a refusal.
    let folder = a_new_site();
    let ran = site(folder.path(), &["admin:first-admin"], &given("\"aaaaaa\""));
    assert!(ran.status.success(), "{}", said(&ran));
    assert!(said(&ran).contains("The administrator was created"), "{}", said(&ran));

    // Words the framework reads as nothing are passwords like any other, held to the same
    // rule: these are too short, and are said to be, not said to be missing.
    for word in ["null", "(null)", "empty", "(empty)"] {
        let folder = a_new_site();
        let ran = site(folder.path(), &["admin:first-admin"], &given(word));
        let told = said(&ran).split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(ran.status.code(), Some(1), "{word}: {told}");
        assert!(
            told.contains("Password must be at least 8 characters."),
            "{word}: {told}"
        );
        assert!(!told.contains("is not set"), "{word}: {told}");
    }

    // Set to nothing at all, it is not set.
    let folder = a_new_site();
    let ran = site(folder.path(), &["admin:first-admin"], &given(""));
    let told = said(&ran).split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(ran.status.code(), Some(1), "{told}");
    assert!(told.contains("ADMIN_FIRST_PASSWORD is not set"), "{told}");
}
