//! What the application's own program writes in its log about the setup the admin runs on, and
//! when: started as a deploy starts it, with a settings file, at the level a site that reads
//! warnings and errors keeps.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

/// The line that says the admin's own sign-in page is on.
const OWN_PAGE: &str = "people sign in at the admin's own page";

/// A port nothing listens on now.
fn a_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");

    listener.local_addr().expect("its address").port()
}

/// A folder to run the application in, with its settings and an empty database. The log goes
/// to the program's own output, warnings and errors only.
fn a_new_site(port: u16, cache: &str, more: &str) -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir_all(folder.path().join("storage/app")).expect("its storage");
    std::fs::write(
        folder.path().join(".env"),
        format!(
            "APP_NAME=Site\nAPP_ENV=production\nAPP_KEY=\nAPP_DEBUG=false\nAPP_URL=http://127.0.0.1:{port}\n\
             LOG_CHANNEL=stderr\nLOG_LEVEL=warn\nDB_CONNECTION=sqlite\n\
             DATABASE_URL=sqlite://storage/app/site.sqlite?mode=rwc\nSESSION_DRIVER=database\n\
             CACHE_STORE={cache}\nQUEUE_CONNECTION=sync\nMAIL_MAILER=log\nBCRYPT_ROUNDS=4\n{more}"
        ),
    )
    .expect("its settings");

    folder
}

fn program(folder: &Path, line: &[&str]) -> Command {
    let mut program = Command::new(env!("CARGO_BIN_EXE_admin-site"));
    program
        .args(line)
        .current_dir(folder)
        .env_clear()
        // Its watchword is a step after the password, and what is told of a site without one is
        // looked at here.
        .env("SITE_WATCHWORD", "off")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    program
}

/// Everything a run wrote: what it printed, and its log, which goes to the same place.
fn said(ran: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    )
}

/// Runs a console command to its end and hands back what it wrote.
fn command(folder: &Path, line: &[&str]) -> String {
    let ran = program(folder, line).output().expect("the program ran");
    let told = said(&ran);
    assert!(ran.status.success(), "{line:?}: {told}");

    told
}

/// A server that is stopped when it is dropped: a test that fails doesn't come to its own [`stopped`], and a program that
/// another one started runs on after that one's end.
struct Server(Option<Child>);

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(mut server) = self.0.take() {
            let _ = server.kill();
            let _ = server.wait();
        }
    }
}

/// Starts the server and waits until it listens.
fn serve(folder: &Path, port: u16) -> Server {
    let server = program(folder, &["serve", "--host", "127.0.0.1", "--port", &port.to_string()])
        .spawn()
        .expect("the server started");
    let server = Server(Some(server));
    for _ in 0..600 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return server;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the server never listened on {port}");
}

/// Asks the server for `path` and hands back the answer's status.
fn status_of(port: u16, path: &str) -> u16 {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the server answers");
    stream.set_read_timeout(Some(Duration::from_secs(30))).expect("a limit");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .expect("the request was sent");
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);

    answer
        .split_whitespace()
        .nth(1)
        .and_then(|status| status.parse().ok())
        .unwrap_or_else(|| panic!("no status in {answer:?}"))
}

/// One answer of a connection that stays open: its headers, with its body read as well.
fn answer_of(stream: &mut TcpStream) -> String {
    let mut headers = Vec::new();
    let mut byte = [0];
    while !headers.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).expect("an answer whose headers end");
        headers.push(byte[0]);
    }
    let headers = String::from_utf8(headers)
        .expect("headers in plain text")
        .to_lowercase();
    let length = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: ")?.parse().ok())
        .unwrap_or(0);
    stream.read_exact(&mut vec![0; length]).expect("its body");

    headers
}

/// Stops the server and hands back what it wrote.
fn stopped(mut server: Server) -> String {
    let mut server = server.0.take().expect("it runs until here");
    server.kill().expect("the server was stopped");

    said(&server.wait_with_output().expect("its output"))
}

fn times(told: &str, what: &str) -> usize {
    told.matches(what).count()
}

#[test]
fn a_server_says_once_which_sign_in_is_on_and_no_console_command_does() {
    let port = a_free_port();
    let folder = a_new_site(port, "memory", "");
    // No console command says it: each starts the whole application.
    for line in [
        &["key:generate", "--force"][..],
        &["migrate:fresh", "--force"],
        &["admin:install"],
        &["admin:first-admin", "--help"],
        &["migrate:status"],
    ] {
        let told = command(folder.path(), line);
        assert_eq!(times(&told, OWN_PAGE), 0, "{line:?}: {told}");
        assert_eq!(times(&told, "kept by each copy"), 0, "{line:?}: {told}");
    }

    // A server that nobody has asked for the admin has said nothing either.
    let server = serve(folder.path(), port);
    assert_eq!(status_of(port, "/"), 200);
    let told = stopped(server);
    assert_eq!(times(&told, OWN_PAGE), 0, "{told}");

    // The first request to the admin says it, as a warning, and no request after it: also
    // where the log keeps warnings and errors only.
    let server = serve(folder.path(), port);
    for path in ["/admin/login", "/admin/login", "/admin", "/admin/users", "/admin/login"] {
        let status = status_of(port, path);
        assert!(status == 200 || status == 302 || status == 409, "{path}: {status}");
    }
    let told = stopped(server);
    assert_eq!(times(&told, OWN_PAGE), 1, "{told}");
    assert_eq!(times(&told, "a password and nothing else"), 1, "{told}");
    assert_eq!(times(&told, "sets ADMIN_LOGIN to that page"), 1, "{told}");
    // The counts are in the process's own memory on this site: said once too.
    assert_eq!(times(&told, "counts are kept by each copy"), 1, "{told}");
    assert!(told.contains("WARN"), "written as a warning: {told}");
}

#[test]
fn with_a_sign_in_page_of_the_applications_own_there_is_no_warning() {
    let port = a_free_port();
    let folder = a_new_site(port, "database", "ADMIN_LOGIN=/login\n");
    for line in [&["key:generate", "--force"][..], &["migrate:fresh", "--force"]] {
        command(folder.path(), line);
    }
    let server = serve(folder.path(), port);
    // A guest is sent to the application's page, and the admin has no sign-in page.
    let status = status_of(port, "/admin");
    assert!(status == 302 || status == 409, "{status}");
    let told = stopped(server);
    assert_eq!(
        times(&told, "people sign in at"),
        0,
        "nothing to act on, so no warning: {told}"
    );
    assert_eq!(times(&told, "kept by each copy"), 0, "{told}");
    assert_eq!(times(&told, "switched off"), 0, "{told}");
}

/// A browser sends the form behind "Log Out" a moment after its headers. An answer that is given before that ends the
/// connection, and Safari loses it.
#[test]
fn a_sign_out_is_answered_once_its_form_has_come_or_doesnt() {
    let port = a_free_port();
    let folder = a_new_site(port, "memory", "");
    for line in [&["key:generate", "--force"][..], &["migrate:fresh", "--force"]] {
        command(folder.path(), line);
    }
    let server = serve(folder.path(), port);
    let logs_out = || {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the server answers");
        stream.set_nodelay(true).expect("each piece is sent as it is written");
        stream.set_read_timeout(Some(Duration::from_secs(30))).expect("a limit");
        write!(
            stream,
            "POST /admin/logout HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: same-origin\r\n\
             Content-Type: application/json\r\nContent-Length: 2\r\n\r\n"
        )
        .expect("the headers were sent");

        stream
    };

    let mut late = logs_out();
    std::thread::sleep(Duration::from_millis(200));
    late.write_all(b"{}").expect("the form was sent");
    let answer = answer_of(&mut late);
    assert!(answer.starts_with("http/1.1 302"), "{answer}");
    assert!(!answer.contains("connection: close"), "{answer}");
    // The connection is as good as before.
    write!(late, "GET /admin/login HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").expect("the next request was sent");
    assert!(answer_of(&mut late).starts_with("http/1.1 200"));

    // Where it never comes the answer does all the same, and the connection ends with it.
    let mut never = logs_out();
    let answer = answer_of(&mut never);
    assert!(answer.starts_with("http/1.1 302"), "{answer}");
    assert_eq!(never.read(&mut [0]).ok(), Some(0));
    stopped(server);
}
