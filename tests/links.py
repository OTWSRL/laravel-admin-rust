"""A link to a new password at the same moment as whatever else changes that password.

    python3 -I tests/links.py sqlite|postgres|mysql|mariadb

Two copies of the example site run on one database (tests/links.sh starts them). Each round puts one
account back as it was, sends what belongs to it several times at once over both copies, each from a
browser of its own, and looks at what was answered, mailed and stored. It exits 1 if any round ends
wrong.
"""
import concurrent.futures
import http.cookiejar
import json
import pathlib
import re
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

DATABASE = sys.argv[1]
COPIES = ["http://127.0.0.1:8765", "http://127.0.0.1:8766"]
HERE = pathlib.Path(__file__).resolve().parent.parent
RUN = HERE / "e2e" / ".run"
PASSWORD = re.search(r"export const PASSWORD = '([^']+)'", (HERE / "playwright.config.ts").read_text()).group(1)
# While this file is there, the example site's mailer says its mail reaches people, and writes it here.
OUTBOX = RUN / "storage" / "app" / "outbox.jsonl"
CLIENTS = {
    "postgres": ["docker", "exec", "admin-tests-postgres-1", "psql", "-U", "postgres", "-d", "admin_e2e", "-tAc"],
    "mysql": ["docker", "exec", "admin-tests-mysql-1", "mysql", "-uroot", "-N", "admin_e2e", "-e"],
    "mariadb": ["docker", "exec", "admin-tests-mariadb-1", "mariadb", "-uroot", "-N", "admin_e2e", "-e"],
}
LOST, NEW = "/admin/login/lost-password", "/admin/login/new-password"
# On SQLite one writes at a time, so there is less that can happen.
ROUNDS = 5 if DATABASE == "sqlite" else 12


def sql(statement):
    if DATABASE == "sqlite":
        import sqlite3

        with sqlite3.connect(RUN / "storage" / "app" / "e2e.sqlite", timeout=20) as database:
            return [str(row[0]) for row in database.execute(statement).fetchall()]
    done = subprocess.run(CLIENTS[DATABASE] + [statement], capture_output=True, text=True, check=True)

    return [line.strip() for line in done.stdout.splitlines() if line.strip()]


def one(statement):
    return sql(statement)[0]


class Browser:
    """One person's browser, on one copy of the site."""

    def __init__(self, copy):
        class NoRedirect(urllib.request.HTTPRedirectHandler):
            def redirect_request(self, *args, **kwargs):
                return None

        self.base = COPIES[copy % len(COPIES)]
        jar = urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar())
        self.session = urllib.request.build_opener(jar, NoRedirect)

    def send(self, path, form=None, body=None, method=None):
        data, headers = None, {"Sec-Fetch-Site": "same-origin", "Origin": self.base}
        if form is not None:
            data = urllib.parse.urlencode(form, doseq=True).encode()
        if body is not None:
            data = json.dumps(body).encode()
            headers |= {"Content-Type": "application/json", "Accept": "application/json"}
        request = urllib.request.Request(self.base + path, data=data, headers=headers, method=method)
        try:
            answer = self.session.open(request, timeout=60)
        except urllib.error.HTTPError as error:
            answer = error
        self.said = answer.read().decode()

        return answer.status, answer.headers.get("Location", "")

    def signs_in(self, email, password=PASSWORD):
        """Whether that password opens the admin."""
        # The sign-in limits are kept there, and these rounds try more passwords than people do.
        sql("delete from cache")
        self.send("/admin/login", {"email": email, "password": password})

        return self.send("/admin")[0] == 200

    def asks(self, email):
        return self.send(LOST, {"email": email})

    def sets(self, link, password):
        """What the page is told: that it is `set`, or that the link is `dead`."""
        status, _ = self.send(NEW, body={"link": link, "password": json.dumps(password)})
        if status != 200:
            return f"{status}: {self.said[:200]}"

        return {"to": "set", "dead": "dead"}.get(next(iter(json.loads(self.said))), self.said)


def mails(email, subject):
    """The mails that were sent to `email` with `subject` in their subject."""
    # Whole lines only: what stands behind the last newline is still being written, and may end inside a letter.
    lines = [json.loads(line) for line in OUTBOX.read_bytes().rpartition(b"\n")[0].splitlines()]

    return [line["text"] for line in lines if line["to"] == email and subject in line["subject"]]


def quiet(email, subject, at_least=0):
    """The same once `at_least` are there, and a moment later, for one too many: mail goes out beside the
    answer to a request."""
    until = time.time() + 15
    while len(mails(email, subject)) < at_least and time.time() < until:
        time.sleep(0.05)
    time.sleep(0.6)

    return mails(email, subject)


LINK, CHANGED = "Password reset", "Your password was changed"


def link(browser, email):
    """Asks for a link and opens the mail."""
    before = len(mails(email, LINK))
    browser.asks(email)
    sent = quiet(email, LINK, before + 1)
    if len(sent) != before + 1:
        sys.exit(f"{email} asked for a link once, and {len(sent) - before} mails came.")

    return re.search(r"new-password#(\S+)", sent[-1]).group(1)


def at_once(works):
    """Every one of `works` at the same moment, and what each gave."""
    gate = threading.Barrier(len(works))

    def after_the_gate(work):
        gate.wait()

        return work()

    with concurrent.futures.ThreadPoolExecutor(len(works)) as crowd:
        return list(crowd.map(after_the_gate, works))


FAILED = []


def check(right, what):
    if not right:
        FAILED.append(what)
        print(f"  WRONG: {what}", flush=True)


ADA, CARA = 1, 3
ADAS, CARAS = "admin@example.test", "cara@example.test"
HASH = one(f"select password from accounts where id = {CARA}")


def as_it_was():
    """Cara as she was seeded, with no link sent. The limits kept in the cache begin anew: these rounds ask
    more often than people do."""
    sql(f"update accounts set password = '{HASH}' where id = {CARA}")
    sql("delete from admin_password_links")
    sql("delete from cache")


def noted():
    """Whether it is noted that her password came by mail."""
    return sql(f"select user_id from admin_password_links where user_id = '{CARA}' and by_mail is not null "
               "and not by_mail_over") != []


def one_mail_however_many_ask():
    print("Ten browsers ask for one person at once: one mail", flush=True)
    for number in range(ROUNDS):
        as_it_was()
        before = len(mails(CARAS, LINK))
        # The case of the domain is nothing to a mail service, so it is one address with the other.
        asked = at_once([lambda copy=copy: Browser(copy).asks(CARAS if copy % 3 else "cara@EXAMPLE.test")
                         for copy in range(10)])
        check(len(set(asked)) == 1 and asked[0][0] in (302, 303), f"round {number}: the answers were {set(asked)}")
        sent = len(quiet(CARAS, LINK, before + 1)) - before
        check(sent == 1, f"round {number}: {sent} mails")


def one_link_sets_one_password():
    print("One link is used six times at once, with six passwords: one is set, and one mail tells of it", flush=True)
    for number in range(ROUNDS):
        as_it_was()
        secret = link(Browser(number), CARAS)
        before = len(mails(CARAS, CHANGED))
        answers = at_once([lambda copy=copy: Browser(copy).sets(secret, f"password number {copy}")
                           for copy in range(6)])
        won = [copy for copy, answer in enumerate(answers) if answer == "set"]
        check(sorted(answers) == ["dead"] * 5 + ["set"], f"round {number}: {answers}")
        opens = [copy for copy in range(6) if Browser(copy).signs_in(CARAS, f"password number {copy}")]
        check(opens == won, f"round {number}: {won} was told it is set, and {opens} opens")
        told = len(quiet(CARAS, CHANGED, before + 1)) - before
        check(told == 1, f"round {number}: told {told} times")


def two_links_set_one_password():
    print("Two links of one person are used at once: one is, and the other is over", flush=True)
    for number in range(ROUNDS):
        as_it_was()
        secrets = [link(Browser(number), CARAS)]
        sql("update admin_password_links set sent_at = 0")
        sql("delete from cache")
        # The end is in whole seconds, and two links of one second are one link.
        time.sleep(1)
        secrets.append(link(Browser(number), CARAS))
        check(secrets[0] != secrets[1], f"round {number}: one link twice")
        answers = at_once([lambda copy=copy: Browser(copy).sets(secrets[copy], f"password number {copy}")
                           for copy in range(2)])
        check(sorted(answers) == ["dead", "set"], f"round {number}: {answers}")


def the_password_a_manager_sets_stands():
    print("A manager sets a password while a link is used: the manager's is the one", flush=True)
    for number in range(ROUNDS):
        as_it_was()
        secret = link(Browser(number), CARAS)
        ada = Browser(number)
        check(ada.signs_in(ADAS), "Ada signs in")
        form = {"values[name]": "Cara Cole", "values[email]": CARAS, "values[role]": "editor",
                "values[password]": json.dumps("what the manager set")}
        by_link, by_ada = at_once([lambda: Browser(number + 1).sets(secret, "what the link set"),
                                   lambda: ada.send(f"/admin/users/{CARA}/edit", form, method="PUT")[0]])
        check(by_ada in (302, 303) and by_link in ("set", "dead"), f"round {number}: {by_ada}, {by_link}")
        check(Browser(number).signs_in(CARAS, "what the manager set"), f"round {number}: it doesn't open ({by_link})")
        check(not Browser(number).signs_in(CARAS, "what the link set"), f"round {number}: the link's opens")


def a_sign_in_ends_only_its_own_password():
    """The step after the password is told that a password came by mail until somebody signed in all the
    way with it. A sign-in with the one before, at this moment, is no such sign-in."""
    print("Somebody signs in with the old password while a link sets a new one: the note stays", flush=True)
    for number in range(ROUNDS):
        as_it_was()
        secret = link(Browser(number), CARAS)
        signs = [lambda copy=copy: Browser(copy).signs_in(CARAS) for copy in range(4)]
        answers = at_once([lambda: Browser(number).sets(secret, "what the link set")] + signs)
        check(answers[0] == "set", f"round {number}: {answers[0]}")
        time.sleep(0.4)
        check(noted(), f"round {number}: it is over ({answers[1:]})")
        check(Browser(number).signs_in(CARAS, "what the link set"), f"round {number}: it doesn't open")
        time.sleep(0.4)
        check(not noted(), f"round {number}: it isn't over after a sign-in")


OUTBOX.touch()
one_mail_however_many_ask()
one_link_sets_one_password()
two_links_set_one_password()
the_password_a_manager_sets_stands()
a_sign_in_ends_only_its_own_password()
as_it_was()
if FAILED:
    sys.exit(f"{len(FAILED)} of these ended wrong on {DATABASE}.")
print(f"Links to a new password hold on {DATABASE}.")
