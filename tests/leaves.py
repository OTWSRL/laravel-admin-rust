"""Signing out on a copy of the site while the account is held, and on one that ends before the sign-out is written on it.

    python3 -I tests/leaves.py postgres|mysql|mariadb <the copy on 8765> <the copy on 8766>

tests/links.sh starts the two copies, and names them by their process ids. This ends both. Something else holds the
account while somebody signs out, so what makes other browsers forget them is still to be written, and then the copy is
told to stop, or is killed. The session has to be over, whoever signed out has to know, and the log has to say it. It
exits 1 if anything is otherwise.
"""
import http.cookiejar
import os
import pathlib
import re
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

DATABASE, PROCESSES = sys.argv[1], [int(pid) for pid in sys.argv[2:4]]
PORTS = [8765, 8766]
COPIES = [f"http://127.0.0.1:{port}" for port in PORTS]
HERE = pathlib.Path(__file__).resolve().parent.parent
PASSWORD = re.search(r"export const PASSWORD = '([^']+)'", (HERE / "playwright.config.ts").read_text()).group(1)
CLIENT = {
    "postgres": ["docker", "exec", "-i", "admin-tests-postgres-1", "psql", "-U", "postgres", "-d", "admin_e2e", "-tAq"],
    "mysql": ["docker", "exec", "-i", "admin-tests-mysql-1", "mysql", "-uroot", "-N", "admin_e2e"],
    "mariadb": ["docker", "exec", "-i", "admin-tests-mariadb-1", "mariadb", "-uroot", "-N", "admin_e2e"],
}[DATABASE]
EMAIL = "cara@example.test"
# How long a copy that is told to stop may take, in seconds: what the framework gives it, and a little.
STOPS_WITHIN = 25
WRONG = []


def expect(so, what):
    print(f"  {'ok' if so else 'WRONG'}: {what}")
    if not so:
        WRONG.append(what)


def sql(statement):
    subprocess.run(CLIENT, input=statement + ";\n", capture_output=True, text=True, check=True)


class Held:
    """The account, as a transaction of something else holds it that wrote to it."""

    def __enter__(self):
        self.client = subprocess.Popen(CLIENT, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)
        self.client.stdin.write(f"begin; update accounts set name = name where email = '{EMAIL}';\n")
        self.client.stdin.flush()
        time.sleep(1)

    def __exit__(self, *_):
        self.client.stdin.write("rollback;\n")
        self.client.stdin.close()
        self.client.wait(timeout=20)


class Browser:
    def __init__(self, copy, cookies=()):
        class NoRedirect(urllib.request.HTTPRedirectHandler):
            def redirect_request(self, *args, **kwargs):
                return None

        self.base, self.jar = COPIES[copy], http.cookiejar.CookieJar()
        for cookie in cookies:
            self.jar.set_cookie(cookie)
        self.session = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.jar), NoRedirect)

    def send(self, path, form=None):
        data = None if form is None else urllib.parse.urlencode(form).encode()
        request = urllib.request.Request(
            self.base + path, data=data, headers={"Sec-Fetch-Site": "same-origin", "Origin": self.base})
        try:
            answer = self.session.open(request, timeout=60)
        except urllib.error.HTTPError as error:
            answer = error
        self.said = answer.read().decode()

        return answer.status

    def signs_in(self, remember=False):
        sql("delete from cache")
        self.send("/admin/login", {"email": EMAIL, "password": PASSWORD} | ({"remember": "1"} if remember else {}))
        assert self.is_in(), "the test's own sign-in failed"

        return self

    def is_in(self):
        return self.send("/admin") == 200

    def remembers(self):
        return [cookie for cookie in self.jar if cookie.name == "remember_web"]


def ends(process, within):
    """Whether the process is over in time. It is the shell's child, which waits for it later: until then it is a zombie."""
    until = time.monotonic() + within
    while time.monotonic() < until:
        state = subprocess.run(["ps", "-o", "stat=", "-p", str(process)], capture_output=True, text=True).stdout.strip()
        if state == "" or state.startswith("Z"):
            return True
        time.sleep(0.1)

    return False


def signs_out(copy, elsewhere):
    """Signs out on `copy` while the account is held, and gives what that copy logged from then on."""
    log = HERE / "target" / f"links-{PORTS[copy]}.log"
    before = log.stat().st_size
    here = Browser(copy).signs_in(remember=True)
    began = time.monotonic()
    status = here.send("/admin/logout", {})
    expect(status == 503 and time.monotonic() - began < 3, f"the sign-out is answered with what is so: {status}")
    expect("You are signed out in this browser. Other browsers that remember you may still be signed in" in here.said,
           "whoever signed out is told")
    expect(not here.remembers() and not here.is_in(), "this browser is signed out")
    expect(Browser(copy, elsewhere).is_in(), "another browser that remembers them is let in still")

    return lambda: log.read_bytes()[before:].decode()


elsewhere = Browser(0).signs_in(remember=True).remembers()
print(f"The account is free again after a few seconds, on {DATABASE}")
with Held():
    logged = signs_out(0, elsewhere)
    time.sleep(6)
written = lambda: [line for line in logged().splitlines() if "written on the account, and other browsers" in line]
until = time.monotonic() + 8
while not written() and time.monotonic() < until:
    time.sleep(0.1)
expect(len(written()) == 1, "the log says that it was written")
expect(not Browser(0, elsewhere).is_in(), "and that ends the other browser's sign-in")
# Each try is a task that the one before began. It isn't named in the log as that one's.
expect(all(line.count(":background") <= 2 for line in written()), f"in a line that doesn't grow with the tries: {written()}")

elsewhere = Browser(0).signs_in(remember=True).remembers()
print(f"A copy is told to stop while the account is held, on {DATABASE}")
with Held():
    logged = signs_out(1, elsewhere)
    os.kill(PROCESSES[1], signal.SIGTERM)
    expect(ends(PROCESSES[1], STOPS_WITHIN), "the copy stops in its time")
expect("it was never written on the account" in logged(), "the log says that it was never written")
expect(Browser(0, elsewhere).is_in(), "and that is so")
again = Browser(0).signs_in()
expect(again.send("/admin/logout", {}) == 302, "signing in and out again is answered as ever")
expect(not Browser(0, elsewhere).is_in(), "and ends the other browser's sign-in, as they were told")

elsewhere = Browser(0).signs_in(remember=True).remembers()
print(f"A copy is killed while the account is held, on {DATABASE}")
with Held():
    logged = signs_out(0, elsewhere)
    os.kill(PROCESSES[0], signal.SIGKILL)
    expect(ends(PROCESSES[0], STOPS_WITHIN), "the copy is gone")
expect("stay signed in until a line says that it was written" in logged(), "the log says what isn't written yet")
expect("written on the account, and other browsers" not in logged(), "and never that it was")

sys.exit(1 if WRONG else 0)
