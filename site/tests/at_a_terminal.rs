//! The two commands that ask for a password, at a real terminal: a pseudo-terminal, with a shell on it that starts the
//! program as a person does. What the terminal shows is read whole, and so is how it stands afterwards.
#![cfg(unix)]

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};

/// Letters that nothing else on the screen has.
const PASSWORD: &str = "QXZJKVWQQZXJWVKKXJQZVWJX";
const NEW_PASSWORD: &str = "admin:new-password ada@example.test";
const FIRST_ADMIN: &str = "admin:first-admin";

/// A folder to run the application in, with its settings and a database, and Ada in it where `with_ada`.
fn a_site(with_ada: bool) -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir_all(folder.path().join("storage/app")).expect("its storage");
    std::fs::write(
        folder.path().join(".env"),
        "APP_NAME=Site\nAPP_ENV=production\nAPP_KEY=\nAPP_DEBUG=false\nLOG_CHANNEL=stderr\nLOG_LEVEL=error\n\
         DB_CONNECTION=sqlite\nDATABASE_URL=sqlite://storage/app/site.sqlite?mode=rwc\nSESSION_DRIVER=database\n\
         CACHE_STORE=database\nQUEUE_CONNECTION=sync\nMAIL_MAILER=log\nBCRYPT_ROUNDS=4\n",
    )
    .expect("its settings");
    let mut lines = vec![
        &["key:generate", "--force"][..],
        &["migrate", "--force"],
        &["admin:install"],
    ];
    if with_ada {
        lines.push(&["admin:first-admin"]);
    }
    for line in lines {
        let ran = Command::new(env!("CARGO_BIN_EXE_admin-site"))
            .args(line)
            .current_dir(folder.path())
            .env_clear()
            .env("ADMIN_FIRST_NAME", "Ada Admin")
            .env("ADMIN_FIRST_EMAIL", "ada@example.test")
            .env("ADMIN_FIRST_PASSWORD", "example-only-password-1")
            .stdin(Stdio::null())
            .output()
            .expect("the program ran");
        assert!(ran.status.success(), "{line:?}: {ran:?}");
    }

    folder
}

/// A terminal with a shell on it, which runs one command, then says how it ended, how the terminal stands, and what is still
/// there to be read by whoever reads next.
struct Terminal {
    keys: pty_process::blocking::Pty,
    shell: std::process::Child,
    shown: Receiver<Vec<u8>>,
    screen: String,
    /// How far it was read when the last words were waited for.
    read: usize,
}

impl Terminal {
    fn with(folder: &Path, command: &str) -> Self {
        let (keys, screen) = pty_process::blocking::open().expect("a pseudo-terminal");
        keys.resize(pty_process::Size::new(40, 160)).expect("its size");
        // The shell outlives a Ctrl-C, as the one that a person types at does, and none disturbs what it says at the end: on
        // Linux a Ctrl-C throws away what was written and not read yet, unless the terminal is told not to.
        let shell = pty_process::blocking::Command::new("/bin/sh")
            .arg("-c")
            .arg(format!(
                "trap : INT; sh -c 'echo \"begins as $$.\"; exec \"{}\" {command}'; ended=$?; trap '' INT; stty noflsh; \
                 echo \"ended with $ended\"; stty -a; stty -icanon min 0 time 1; \
                 echo \"left over: [$(dd bs=200 count=1 2>/dev/null)]\"; echo over",
                env!("CARGO_BIN_EXE_admin-site"),
            ))
            .current_dir(folder)
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("TERM", "xterm")
            .spawn(screen)
            .expect("a shell");
        let mut reads = std::fs::File::from(rustix::io::dup(&keys).expect("a second handle"));
        let (sender, shown) = channel();
        std::thread::spawn(move || {
            let mut piece = [0; 4096];
            while let Ok(read @ 1..) = reads.read(&mut piece) {
                if sender.send(piece[..read].to_vec()).is_err() {
                    break;
                }
            }
        });

        let mut terminal = Self {
            keys,
            shell,
            shown,
            screen: String::new(),
            read: 0,
        };
        // From then on a Ctrl-C is the program's, and not the shell's.
        terminal.shows("begins as ");
        terminal.shows(".");

        terminal
    }

    /// What is typed or pasted, in one piece.
    fn sends(&mut self, keys: &str) {
        self.keys.write_all(keys.as_bytes()).expect("the keys");
    }

    /// The password as a paste arrives: in pieces, so that some are there while the program is busy with the ones before. Sent
    /// in one, it is there while the program waits for its next key, which is the one moment that shows nothing by itself.
    fn pastes_the_password(&mut self, round: u64) {
        for piece in PASSWORD.as_bytes().chunks(4) {
            self.sends(str::from_utf8(piece).expect("letters"));
            std::thread::sleep(Duration::from_micros(round * 20));
        }
    }

    /// The same with keys after each letter that would end or stop the program at another time, and say nothing here.
    fn pastes_the_password_and_signals(&mut self, round: u64) {
        for letter in PASSWORD.chars() {
            self.sends(&format!("{letter}\u{1c}\u{1a}"));
            std::thread::sleep(Duration::from_micros(round * 20));
        }
    }

    /// Reads on until `words` are shown, behind those that were waited for before.
    fn shows(&mut self, words: &str) {
        let until = Instant::now() + Duration::from_secs(30);
        let at = loop {
            if let Some(at) = self.screen[self.read..].find(words) {
                break at;
            }
            let left = until.saturating_duration_since(Instant::now());
            let piece = self.shown.recv_timeout(left);
            let piece = piece.unwrap_or_else(|_| panic!("{words:?} isn't shown: {}", self.screen));
            self.screen.push_str(&String::from_utf8_lossy(&piece));
        };
        self.read += at + words.len();
    }

    /// As a deploy tells it, or whoever shuts the machine down.
    fn is_told_to_end(&self) {
        let (_, program) = self.screen.split_once("begins as ").expect("its number");
        let (program, _) = program.split_once('.').expect("its end");
        let program = program.parse().ok().and_then(Pid::from_raw).expect("a number");
        kill_process(program, Signal::TERM).expect("the program is there");
    }

    /// Everything the terminal has shown, once the shell is done, and whether it echoes and Ctrl-C is a signal again.
    fn ends(mut self) -> String {
        self.shows("\nover");
        self.shell.wait().expect("the shell ended");
        // A Ctrl-C that comes late is shown as well, and may stand right before a word.
        let shown = self.screen.replace("^C", " ");
        for word in ["echo", "icanon", "isig", "icrnl", "opost"] {
            let stands = shown.split_whitespace().any(|shown| shown == word);
            assert!(stands, "the terminal is left without {word}: {}", self.screen);
        }

        self.screen
    }
}

/// Holds for any three letters of the password in a row, and not for the whole of it: what is shown of it is a part.
fn has_nothing_of_the_password(screen: &str) {
    for at in 0..=PASSWORD.len() - 3 {
        let piece = &PASSWORD[at..at + 3];
        assert!(!screen.contains(piece), "{piece} can be read: {screen}");
    }
}

#[test]
fn a_password_that_is_pasted_can_be_read_nowhere_on_the_terminal() {
    // More than once: whether a piece comes in between is a matter of moments.
    for round in 0..8 {
        a_new_password_is_set(|terminal| terminal.pastes_the_password(round));
    }
}

#[test]
fn what_would_end_the_program_at_another_time_is_a_key_of_a_paste() {
    for round in 0..8 {
        a_new_password_is_set(|terminal| terminal.pastes_the_password_and_signals(round));
    }
}

fn a_new_password_is_set(answers: impl Fn(&mut Terminal)) {
    let folder = a_site(true);
    let mut terminal = Terminal::with(folder.path(), NEW_PASSWORD);
    for question in ["Choose a new password for ada@example.test", "The same password again"] {
        terminal.shows(question);
        answers(&mut terminal);
        terminal.sends("\r");
    }
    let screen = terminal.ends();
    assert!(screen.contains("The user 1 has the new password."), "{screen}");
    assert!(screen.contains("ended with 0"), "{screen}");
    has_nothing_of_the_password(&screen);
    let marks = screen.split(|shown| shown != '▪').map(|row| row.chars().count());
    assert_eq!(marks.max(), Some(PASSWORD.len()), "a mark for each letter: {screen}");
}

#[test]
fn nor_can_the_first_administrators() {
    for round in 0..8 {
        let folder = a_site(false);
        let mut terminal = Terminal::with(folder.path(), FIRST_ADMIN);
        for (question, answer) in [
            ("The administrator's name", "Ada Admin\r"),
            ("Their email address", "ada@example.test\r"),
        ] {
            terminal.shows(question);
            terminal.sends(answer);
        }
        for question in ["Choose a password", "The same password again"] {
            terminal.shows(question);
            terminal.pastes_the_password(round);
            terminal.sends("\r");
        }
        let screen = terminal.ends();
        assert!(screen.contains("ended with 0"), "{screen}");
        has_nothing_of_the_password(&screen);
    }
}

#[test]
fn the_terminal_is_as_it_was_after_every_other_end() {
    let folder = a_site(true);
    let first = "Choose a new password for ada@example.test";
    // Ctrl-C at a question, in the middle of a paste, and at the second question. What came behind it goes to nobody.
    for (keys, ends) in [
        ("\u{3}", "ended with 130"),
        ("QXZJKVW\u{3}QQZXJWVKKXJQ", "ended with 130"),
        ("\u{1b}", "ended with 130"),
    ] {
        let mut terminal = Terminal::with(folder.path(), NEW_PASSWORD);
        terminal.shows(first);
        terminal.sends(keys);
        let screen = terminal.ends();
        assert!(
            screen.contains(ends) && screen.contains("left over: []"),
            "{keys:?}: {screen}"
        );
        has_nothing_of_the_password(&screen);
    }
    for (second, ends) in [
        ("\u{3}", "ended with 130"),
        ("another one\r", "The two passwords differ."),
    ] {
        let mut terminal = Terminal::with(folder.path(), NEW_PASSWORD);
        terminal.shows(first);
        terminal.sends(PASSWORD);
        terminal.sends("\r");
        terminal.shows("The same password again");
        terminal.sends(second);
        let screen = terminal.ends();
        assert!(screen.contains(ends), "{second:?}: {screen}");
        has_nothing_of_the_password(&screen);
    }
}

#[test]
fn a_ctrl_c_at_any_moment_leaves_the_terminal_as_it_was() {
    let folder = a_site(true);
    // While the program starts, while it begins to ask, and at the question.
    for moment in (0..200).step_by(10) {
        let mut terminal = Terminal::with(folder.path(), NEW_PASSWORD);
        std::thread::sleep(Duration::from_millis(moment));
        terminal.sends("\u{3}");
        let screen = terminal.ends();
        assert!(screen.contains("ended with 130"), "after {moment} ms: {screen}");
    }
    // Both answers in one paste, and then while they are read, and while the password is set.
    for moment in (0..100).step_by(10) {
        let mut terminal = Terminal::with(folder.path(), NEW_PASSWORD);
        terminal.shows("Choose a new password for ada@example.test");
        terminal.sends(&format!("{PASSWORD}\r{PASSWORD}\r"));
        std::thread::sleep(Duration::from_millis(moment));
        terminal.sends("\u{3}");
        let screen = terminal.ends();
        assert!(
            screen.contains("ended with 130") || screen.contains("ended with 0"),
            "after {moment} ms: {screen}"
        );
        has_nothing_of_the_password(&screen);
    }
}

#[test]
fn a_program_that_is_told_to_end_gives_the_terminal_back_first() {
    let folder = a_site(true);
    // While it waits for a key, and while it reads a paste: the library sets the terminal anew for each key of one.
    for (typed, moments) in [(String::new(), 1), (PASSWORD.repeat(2), 32)] {
        for moment in 0..moments {
            let mut terminal = Terminal::with(folder.path(), NEW_PASSWORD);
            terminal.shows("Choose a new password for ada@example.test");
            terminal.sends(&typed);
            std::thread::sleep(Duration::from_micros(moment * 125));
            terminal.is_told_to_end();
            let screen = terminal.ends();
            assert!(screen.contains("ended with 143"), "{screen}");
            has_nothing_of_the_password(&screen);
        }
    }
}
