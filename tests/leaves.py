"""Signing out on two copies of the site, as only a real connection shows it.

    python3 -I tests/leaves.py postgres|mysql|mariadb

tests/links.sh starts the two copies on 127.0.0.1:8765 and 8766. Somebody signs out while something else holds their
account, closes the page as they press, or presses with the token of a session that is over, over plain HTTP under a name.
Their session has to be over on both copies, whoever signed out has to know what is left, and what they are told to do has
to help. A third copy, which this script starts on 8767, is killed as they press: whoever it answered is signed out, and whoever
it didn't was told nothing and signs out by pressing again. It exits 1 if anything is otherwise.
"""
import http.client
import http.cookiejar
import pathlib
import re
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

DATABASE = sys.argv[1]
PORTS = [8765, 8766, 8767]
COPIES = [f"http://127.0.0.1:{port}" for port in PORTS]
HERE = pathlib.Path(__file__).resolve().parent.parent
PASSWORD = re.search(r"export const PASSWORD = '([^']+)'", (HERE / "playwright.config.ts").read_text()).group(1)
CLIENT = {
    "postgres": ["docker", "exec", "-i", "admin-tests-postgres-1", "psql", "-U", "postgres", "-d", "admin_e2e", "-tAq"],
    "mysql": ["docker", "exec", "-i", "admin-tests-mysql-1", "mysql", "-uroot", "-N", "admin_e2e"],
    "mariadb": ["docker", "exec", "-i", "admin-tests-mariadb-1", "mariadb", "-uroot", "-N", "admin_e2e"],
}[DATABASE]
EMAIL = "cara@example.test"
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


def raw(headers, waits=30):
    """What a sign-out on the first copy is answered, sent with `headers` alone. With no time to wait nobody reads it."""
    connection = http.client.HTTPConnection("127.0.0.1", PORTS[0], timeout=30)
    connection.request("POST", "/admin/logout", body="", headers=headers)
    time.sleep(0.05)
    status = connection.getresponse().status if waits else None
    connection.close()

    return status


def cookies(jar):
    return "; ".join(f"{cookie.name}={cookie.value}" for cookie in jar)


def as_before(browser, copy):
    """Whether whoever kept a copy of the browser's session cookie is in, on `copy`."""
    return Browser(copy, [cookie for cookie in browser.jar if cookie.name != "remember_web"]).is_in()


elsewhere = Browser(0).signs_in(remember=True).remembers()
print(f"The account is held while its person signs out, on {DATABASE}")
time.sleep(1.1)  # the browser's token says when it was given, to the second: in the same one both browsers have the same
here = Browser(0).signs_in(remember=True)
kept = Browser(0, list(here.jar))
with Held():
    began = time.monotonic()
    status = here.send("/admin/logout", {})
    expect(status == 503 and time.monotonic() - began < 3, f"the sign-out is answered with what is so: {status}")
    expect("Your session in this browser is ended." in here.said, "whoever signed out is told")
    expect(not here.remembers() and not here.is_in(), "this browser is signed out")
    expect(not as_before(kept, 0) and not as_before(kept, 1), "and so is whoever has a copy of its session, on both copies")
expect(Browser(0, elsewhere).is_in(), "another browser that remembers them is let in still, as they were told")
again = Browser(0).signs_in()
expect(again.send("/admin/logout", {}) == 302, "signing in and out again is answered as ever")
expect(not Browser(1, elsewhere).is_in(), "and no browser remembers them any more")

print(f"Whoever signs out closes the page as they press, on {DATABASE}")
here = Browser(0).signs_in()
with Held():
    raw({"Cookie": cookies(here.jar), "Origin": COPIES[0], "Sec-Fetch-Site": "same-origin"}, waits=0)
    time.sleep(2)
    expect(not as_before(here, 1), "they are signed out all the same")

print(f"The session is over, and the browser has its token still, on {DATABASE}")
here = Browser(0).signs_in(remember=True)
stale = {"Cookie": cookies(here.remembers()), "Host": "intranet.test", "X-XSRF-TOKEN": "of another session"}
expect(raw(stale | {"Origin": "http://elsewhere.test"}) == 403, "another site's page signs nobody out")
expect(raw(stale) == 403, "nor does one that doesn't say whose it is")
expect(Browser(0, here.remembers()).is_in(), "so the browser is let in still")
expect(raw(stale | {"Origin": "http://intranet.test"}) == 302, "a page of this site's does")
expect(not Browser(0, here.remembers()).is_in(), "and the browser isn't remembered any more")

print(f"A copy is killed as somebody signs out of it, on {DATABASE}")
answered = 0
for after in [1, 2, 3, 4, 5, 6, 8, 10, 15, 30]:
    with socket.socket() as port:
        assert port.connect_ex(("127.0.0.1", PORTS[2])) != 0, f"something listens on {PORTS[2]} already"
    here = Browser(0).signs_in(remember=True)
    copy = subprocess.Popen([HERE / "e2e/serve.sh", "copy", str(PORTS[2])], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(200):
            with socket.socket() as port:
                if port.connect_ex(("127.0.0.1", PORTS[2])) == 0:
                    break
            time.sleep(0.05)
        # The first request to a copy asks the cache whether it keeps a count, and is slower.
        assert Browser(2, list(here.jar)).is_in(), "the third copy lets them in"
        pressed = http.client.HTTPConnection("127.0.0.1", PORTS[2], timeout=5)
        pressed.request("POST", "/admin/logout", body="", headers={
            "Cookie": cookies(here.jar), "Origin": COPIES[2], "Sec-Fetch-Site": "same-origin"})
        time.sleep(after / 1000)
    finally:
        copy.kill()
        copy.wait()
    try:
        status = pressed.getresponse().status
    except OSError:
        status = None
    pressed.close()
    if status == 302:
        answered += 1
        expect(not as_before(here, 1) and not Browser(1, here.remembers()).is_in(), f"killed {after} ms after: answered, and signed out")
        continue
    expect(status is None, f"killed {after} ms after: no answer ({status})")
    again = Browser(0, list(here.jar))
    expect(again.send("/admin/logout", {}) == 302 or not again.is_in(), "they press again")
    expect(not as_before(here, 1), "and are signed out")
print(f"  {answered} of 10 were answered before it")

sys.exit(1 if WRONG else 0)
