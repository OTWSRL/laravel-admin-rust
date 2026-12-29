"""Two administrators changing users at the same moment, on a database server.

Every change to users and roles takes one lock and reads again behind it. Nothing but two real
requests on a real server shows that lock working, so this sends them: each round sets a state
up, sends two requests at once, and looks at what the database holds afterwards.

    python3 tests/concurrency.py <site url> '<command that runs one SQL statement>' [rounds]

It runs against the browser tests' application (e2e/serve.sh) and exits 1 if any round ends
wrong. `./test-all.sh` runs it on PostgreSQL, MySQL and MariaDB. With `ADMIN_E2E_LOG` naming the
file the application's log is written to, the last scenario also looks for the line a change leaves.

Nothing here is given a head start by the clock. Where a request has to arrive while a lock is held,
the session that holds it says when it has it, the server is asked whether the request has come to
wait for it, and only then is the lock let go: so "the request waited" is what the server said, on a
busy machine as on a quiet one. (Each used to get half a second, and on a busy machine the lock was
not yet taken when the request went: the check failed by its own clock.)
"""
import collections
import http.cookiejar
import json
import os
import pathlib
import queue
import re
import shlex
import socket
import struct
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

BASE = sys.argv[1]
SQL = shlex.split(sys.argv[2])
ROUNDS = int(sys.argv[3]) if len(sys.argv) > 3 else 40
CONFIG = pathlib.Path(__file__).resolve().parent.parent / "playwright.config.ts"
# The test accounts' password: it exists only in the throwaway database e2e/serve.sh creates.
PASSWORD = re.search(r"export const PASSWORD = '([^']+)'", CONFIG.read_text()).group(1)


def sql(statement):
    done = subprocess.run(SQL + [statement], capture_output=True, text=True, check=True)
    return [line for line in done.stdout.splitlines() if line.strip()]


def one(statement):
    return sql(statement)[0].strip()


def client():
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *args, **kwargs):
            return None

    jar = http.cookiejar.CookieJar()
    session = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar), NoRedirect)
    session.jar = jar
    return session


def hang_up(session, method, path, form, once):
    """Sends a request and leaves, once `once()` returns, without waiting for the answer, as a client whose
    connection drops does. The server stops that request's handler where it stands."""
    data = urllib.parse.urlencode(form, doseq=True).encode()
    request = urllib.request.Request(BASE + path, data=data, method=method)
    session.jar.add_cookie_header(request)
    address = urllib.parse.urlsplit(BASE)
    head = (f"{method} {path} HTTP/1.1\r\nHost: {address.netloc}\r\nOrigin: {BASE}\r\n"
            f"Sec-Fetch-Site: same-origin\r\nCookie: {request.get_header('Cookie')}\r\n"
            f"Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {len(data)}\r\n\r\n")
    connection = socket.create_connection((address.hostname, address.port))
    connection.sendall(head.encode() + data)
    once()
    # Closed at once, with nothing left to wait for: the server sees the connection reset.
    connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
    connection.close()


def call(session, method, path, form=None):
    data = urllib.parse.urlencode(form, doseq=True).encode() if form is not None else None
    request = urllib.request.Request(BASE + path, data=data, method=method)
    request.add_header("Sec-Fetch-Site", "same-origin")
    request.add_header("Origin", BASE)
    try:
        return session.open(request).status
    except urllib.error.HTTPError as error:
        return error.code


def login(email):
    # The sign-in limits are kept in the cache table, and these rounds sign in more often than a person does.
    # Signing in is also typing the password, which the Users screen asks for every quarter of an hour.
    sql("delete from cache")
    session = client()
    call(session, "GET", "/admin/login")
    status = call(session, "POST", "/admin/login", {"email": email, "password": PASSWORD})
    assert status in (302, 303), (email, status)
    return session


def save(session, user, name, email, role, answers, key):
    answers[key] = call(session, "PUT", f"/admin/users/{user}/edit", {
        "values[name]": name, "values[email]": email, "values[password]": "", "values[role]": role,
    })


def delete(session, ids, answers, key):
    answers[key] = call(session, "POST", "/admin/users/bulk", {"action": "delete", "ids[]": [str(i) for i in ids]})


def together(first, second):
    gate = threading.Barrier(2)

    def after_the_gate(work):
        gate.wait()
        work()

    threads = [threading.Thread(target=after_the_gate, args=(work,)) for work in (first, second)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()


def administrators():
    return int(one("select count(*) from model_has_roles m join roles r on r.id = m.role_id "
                   "join accounts a on a.id = m.model_id where r.name = 'administrator'"))


def roles_of(user):
    return sorted(sql(f"select r.name from model_has_roles m join roles r on r.id = m.role_id "
                      f"where m.model_id = {user}"))


def left_behind():
    """Roles still held under the id of one of this check's accounts that is gone. Rows under other ids are
    somebody else's leftovers, and no business of a round."""
    return int(one(f"select count(*) from model_has_roles m where m.model_id in ({ADA}, {CARA}, {GUS}) and not exists "
                   "(select 1 from accounts a where a.id = m.model_id)"))


def there(user):
    return one(f"select count(*) from accounts where id = {user}") == "1"


ADA, CARA, GUS = 1, 3, 7
PEOPLE = {ADA: ("Ada Admin", "admin@example.test"), CARA: ("Cara Cole", "cara@example.test"),
          GUS: ("Gus Gray", "gus@example.test")}
MODEL = one("select model_type from model_has_roles where model_id = 1")
# What an account that a round deleted is put back with. The hash is of the test password.
HASH, STAFF = one("select password from accounts where id = 1"), one("select staff from accounts where id = 1")
POSTGRES = "PostgreSQL" in one("select version()")


def set_role(user, role):
    sql(f"delete from model_has_roles where model_id = {user}")
    if role:
        sql(f"insert into model_has_roles (role_id, model_type, model_id) "
            f"select id, '{MODEL}', {user} from roles where name = '{role}'")


def put_back(user):
    """Puts a deleted account back, from what was read at the start: a round that ends wrong may have
    deleted every account there was to copy from."""
    if not there(user):
        name, email = PEOPLE[user]
        staff = STAFF if POSTGRES else ("1" if STAFF in ("1", "t", "true") else "0")
        sql(f"insert into accounts (id, name, email, password, staff) "
            f"values ({user}, '{name}', '{email}', '{HASH}', '{staff}')")


MANAGEMENT = "select id from roles where name = 'administrator' and guard_name = 'web' for update"


def a_session():
    """The command for a database session that stays open and takes statements as they are sent: the
    command that runs one statement, without its last word, with its input left open."""
    command = list(SQL)
    if command[-1] not in ("-c", "-e") or "exec" not in command:
        sys.exit("The command that runs SQL is `docker exec <container> <client> ... -c` (or `-e`): "
                 "a session of its own is started from it.")
    command.pop()
    command.insert(command.index("exec") + 1, "-i")
    # MySQL's and MariaDB's clients keep their answers back until they end unless told otherwise.
    return command + ([] if POSTGRES else ["-n"])


class Holder:
    """A database session of its own, in a transaction, that takes a lock and says when it has it.

    Each statement is followed by one that says a mark, and the session is read until the mark comes
    back: so whoever asked knows the statement has run, and a lock asked for is a lock held, however
    busy the machine is."""

    def __init__(self):
        self.session = subprocess.Popen(a_session(), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=subprocess.STDOUT, text=True, bufsize=1)
        self.said = queue.Queue()
        self.marks = 0
        threading.Thread(target=self._read, daemon=True).start()
        self.run("begin" if POSTGRES else "start transaction")

    def _read(self):
        for line in self.session.stdout:
            self.said.put(line.strip())
        self.said.put(None)

    def run(self, statement, wait=60):
        """Runs a statement and returns what the session said of it, once it has run."""
        self.marks += 1
        mark = f"mark-{os.getpid()}-{self.marks}"
        self.session.stdin.write(f"{statement};\nselect '{mark}';\n")
        self.session.stdin.flush()
        lines, until = [], time.monotonic() + wait
        while True:
            try:
                line = self.said.get(timeout=max(0.01, until - time.monotonic()))
            except queue.Empty:
                raise AssertionError(f"a database session did not answer in {wait}s: {statement}") from None
            assert line is not None and not line.startswith("ERROR"), \
                f"a database session was refused `{statement}`: {line or 'the session ended'}"
            if line == mark:
                return lines
            lines.append(line)

    def let_go(self):
        """Keeps what the session made, which gives its locks back, and ends it."""
        self.run("commit")
        try:
            self.session.stdin.close()
        except OSError:
            pass
        self.session.wait(timeout=30)


def held(*statements, lock=MANAGEMENT):
    """A session of its own that has taken `lock` and made `statements` behind it, not yet kept: as a
    change by someone else that is still being made. By default the lock is the one every change to
    users and roles takes; or it is the row a `lock` statement names. Returned once all of it is done."""
    holder = Holder()
    for statement in (lock, *statements):
        holder.run(statement)
    return holder


def role_changed_behind_the_lock(user, role=None):
    """Takes the lock every change to users and roles takes, takes the user's roles away behind it and
    gives them `role` if one is named, and goes on holding the lock."""
    give = [f"insert into model_has_roles (role_id, model_type, model_id) "
            f"select id, '{MODEL}', {user} from roles where name = '{role}'"] if role else []
    return held(f"delete from model_has_roles where model_id = {user}", *give)


def waiting_for_a_lock():
    """How many of the server's sessions on this database are waiting for a lock now, by its own account."""
    if POSTGRES:
        return int(one("select count(*) from pg_stat_activity "
                       "where datname = current_database() and wait_event_type = 'Lock'"))
    # MySQL and MariaDB answer this from a copy, made anew only when nobody has asked for a tenth of a second. Asked
    # more often, as on a quick machine, they say what they said first for as long as they are asked.
    time.sleep(0.15)
    return int(one("select count(*) from information_schema.innodb_trx t "
                   "join information_schema.processlist p on p.id = t.trx_mysql_thread_id "
                   "where t.trx_state = 'LOCK WAIT' and p.db = database()"))


def once_waiting(count=1, unless=lambda: False, wait=30):
    """Returns True once `count` sessions of the server are waiting for a lock. Returns False when
    `unless()` says there is nothing left to wait for (what was sent has been answered without
    waiting), or after `wait` seconds."""
    until = time.monotonic() + wait
    while waiting_for_a_lock() < count:
        if unless() or time.monotonic() > until:
            return False
        time.sleep(0.05)
    return True


def sent_while_held(holder, *sends, stand=None):
    """Sends every one of `sends` at once while `holder` holds its lock, lets the lock go once the
    server says that as many sessions wait for a lock as were sent, or `stand` of them, and returns whether each
    of them waited: it stood at the lock, and was answered only after the lock was let go. A request that is
    answered without coming to wait did not wait, however long it took."""
    ended = {}

    def sent(number, send):
        send()
        ended[number] = time.monotonic()

    senders = [threading.Thread(target=sent, args=(number, send)) for number, send in enumerate(sends)]
    for sender in senders:
        sender.start()
    stood = once_waiting(stand or len(sends), unless=lambda: not any(sender.is_alive() for sender in senders))
    let_go_at = time.monotonic()
    holder.let_go()
    for sender in senders:
        sender.join()
    return stood and all(at >= let_go_at for at in ended.values())


def shown(session, path):
    """What an admin page was given to show, read from the document that carries it."""
    document = session.open(urllib.request.Request(BASE + path)).read().decode()
    data = re.search(r'<script data-page="app" type="application/json">(.*?)</script>', document, re.S)
    return json.loads(data.group(1))["props"]


LOG = os.environ.get("ADMIN_E2E_LOG")
failures = []
checked = os.path.getsize(LOG) if LOG else 0


def check(scenario, wrong, rounds):
    """Says how the rounds of `scenario` ended, and for one that ended wrong what the application logged as a warning
    or an error meanwhile."""
    global checked
    print(f"{scenario}: {rounds} rounds, {wrong} ended wrong")
    if wrong:
        failures.append(scenario)
    if LOG:
        with open(LOG, "rb") as log:
            log.seek(checked)
            lines = log.read().decode(errors="replace").splitlines()
        checked = os.path.getsize(LOG)
        for line in [line for line in lines if " WARN " in line or " ERROR " in line][-12:] if wrong else []:
            print(f"    {line[:300]}")


set_role(CARA, "administrator")
ada, cara = login(PEOPLE[ADA][1]), login(PEOPLE[CARA][1])

wrong = 0
for _ in range(ROUNDS):
    set_role(ADA, "administrator"), set_role(CARA, "administrator")
    answers = {}
    together(lambda: save(ada, CARA, *PEOPLE[CARA], "subscriber", answers, "ada"),
             lambda: save(cara, ADA, *PEOPLE[ADA], "subscriber", answers, "cara"))
    wrong += administrators() != 1
check("Two administrators take the role from each other: one must remain", wrong, ROUNDS)

wrong, rounds = 0, max(ROUNDS // 4, 5)
for _ in range(rounds):
    set_role(ADA, "administrator"), set_role(CARA, "administrator")
    answers = {}
    together(lambda: delete(ada, [CARA], answers, "ada"), lambda: delete(cara, [ADA], answers, "cara"))
    wrong += administrators() != 1 or left_behind() != 0
    put_back(ADA), put_back(CARA)
    set_role(ADA, "administrator"), set_role(CARA, "administrator")
    ada, cara = login(PEOPLE[ADA][1]), login(PEOPLE[CARA][1])
check("Two administrators delete each other: one must remain, with no roles left for the other", wrong, rounds)

wrong, rounds = 0, max(ROUNDS // 2, 5)
for _ in range(rounds):
    put_back(GUS), set_role(GUS, None)
    answers = {}
    together(lambda: save(ada, GUS, *PEOPLE[GUS], "administrator", answers, "save"),
             lambda: delete(cara, [GUS], answers, "delete"))
    if there(GUS):
        wrong += roles_of(GUS) != ["administrator"]
    else:
        # Deleted after or before the save, never half of each: no role is left under the id.
        wrong += left_behind() != 0 or answers["save"] not in (302, 303, 404)
check("A user is made an administrator while being deleted: all of one, or all of the other", wrong, rounds)

wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    put_back(CARA), put_back(GUS)
    set_role(ADA, "administrator"), set_role(CARA, "editor"), set_role(GUS, "editor")
    ada = login(PEOPLE[ADA][1])
    answers = {}
    # Gus's own change holds his row, as a button on his Profile does, and takes a second lock after it. Ada deletes
    # Cara and Gus meanwhile, each in a change of its own. She must stand at his row with nothing of his done yet and
    # nothing of Cara's held any more: one of them would be undone as a deadlock otherwise.
    holder = held(lock=f"select id from accounts where id = {GUS} for update")
    sender = threading.Thread(target=lambda: delete(ada, [CARA, GUS], answers, "delete"))
    sender.start()
    stood = once_waiting(unless=lambda: not sender.is_alive())
    try:
        untouched = holder.run(f"select role_id from model_has_roles where model_id = {GUS} for update nowait") != []
    except AssertionError:
        untouched = False
    hers_is_over = not there(CARA)
    holder.let_go()
    sender.join()
    wrong += not (stood and untouched and hers_is_over) or answers["delete"] not in (302, 303) or there(CARA) or there(GUS)
put_back(CARA), put_back(GUS)
check("Two people are deleted while one of them changes something of their own: the first is gone, and nothing of the second",
      wrong, rounds)

wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    put_back(GUS)
    set_role(ADA, "administrator"), set_role(CARA, "administrator"), set_role(GUS, None)
    cara = login(PEOPLE[CARA][1])
    answers = {}
    # Cara's request arrives while the lock is held, as an administrator's: it passes every check made
    # before the lock. Behind the lock she is one no longer, and what she asked for must not happen.
    waited = sent_while_held(role_changed_behind_the_lock(CARA),
                             lambda: save(cara, GUS, *PEOPLE[GUS], "administrator", answers, "change"))
    # A request that didn't wait proves nothing about what it read behind the lock.
    wrong += answers["change"] != 403 or roles_of(GUS) != [] or not waited
check("An administrator loses the role while their change waits for the lock: the change is refused", wrong, rounds)

wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    put_back(GUS)
    set_role(ADA, "administrator"), set_role(GUS, "editor")
    ada = login(PEOPLE[ADA][1])
    # Ada's form shows Gus as an editor. While her save waits for the lock, someone makes him a subscriber.
    # Her form, saved as it was drawn, would make him an editor again: nothing of it may be saved.
    seen = shown(ada, f"/admin/users/{GUS}/edit")["seen"]
    waited = sent_while_held(role_changed_behind_the_lock(GUS, "subscriber"), lambda: call(
        ada, "PUT", f"/admin/users/{GUS}/edit", {
            "values[name]": "Gus Gray II", "values[email]": PEOPLE[GUS][1], "values[password]": "",
            "values[role]": "editor", "seen": seen,
        }))
    name = one(f"select name from accounts where id = {GUS}")
    wrong += roles_of(GUS) != ["subscriber"] or name != PEOPLE[GUS][0] or not waited
check("A user is changed while a save of an older form waits for the lock: nothing of the older form is saved",
      wrong, rounds)

CARAS_ROW = f"select id from accounts where id = {CARA} for update"

wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    put_back(CARA)
    set_role(CARA, "editor")
    sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")
    cara = login(PEOPLE[CARA][1])
    # Cara's own Profile form shows her name as it is. A Profile save holds her account's row. While hers waits
    # for it, a manager's change to her account lands. Her form, saved as it was drawn, would undo it: nothing
    # of it may be saved.
    seen = shown(cara, "/admin/profile")["seen"]
    waited = sent_while_held(
        held(f"update accounts set name = 'Cara by a manager' where id = {CARA}", lock=CARAS_ROW),
        lambda: call(cara, "PUT", "/admin/profile",
                     {"values[name]": "Cara by herself", "values[password]": "", "seen": seen}))
    wrong += one(f"select name from accounts where id = {CARA}") != "Cara by a manager" or not waited
check("A user's account is changed while a save of their own older Profile form waits for its row: nothing of "
      "the older form is saved", wrong, rounds)

wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")
    cara = login(PEOPLE[CARA][1])
    # Someone holds Cara's session. A manager resets her password to take it from them. A Profile save from that
    # session, already on its way, waits for her row and then finds the account is no longer the one it was let
    # in as: it must set nothing, and above all not the password.
    answers = {}
    waited = sent_while_held(
        held(f"update accounts set password = 'reset-by-a-manager' where id = {CARA}", lock=CARAS_ROW),
        lambda: answers.update(save=call(cara, "PUT", "/admin/profile", {
            "values[name]": "Cara the holder", "values[current_password]": json.dumps(PASSWORD),
            "values[password]": json.dumps("the-holders-own-1"),
        })))
    kept = one(f"select password from accounts where id = {CARA}") == "reset-by-a-manager"
    named = one(f"select name from accounts where id = {CARA}") == PEOPLE[CARA][0]
    wrong += answers["save"] != 403 or not kept or not named or not waited
check("A user's password is reset while a Profile save from a session of theirs waits: the save sets nothing",
      wrong, rounds)
sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")

wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    put_back(CARA)
    set_role(ADA, "administrator"), set_role(CARA, "editor")
    sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")
    ada = login(PEOPLE[ADA][1])
    # The other way round. Ada's form shows Cara's name as it is. While her save waits, Cara's own Profile save,
    # which holds Cara's row and not the lock on users and roles, lands. Ada's form, saved as it was drawn, would
    # undo it: nothing of it may be saved.
    seen = shown(ada, f"/admin/users/{CARA}/edit")["seen"]
    waited = sent_while_held(
        held(f"update accounts set name = 'Cara by herself' where id = {CARA}", lock=CARAS_ROW),
        lambda: call(ada, "PUT", f"/admin/users/{CARA}/edit", {
            "values[name]": "Cara by a manager", "values[email]": PEOPLE[CARA][1], "values[password]": "",
            "values[role]": "editor", "seen": seen,
        }))
    wrong += one(f"select name from accounts where id = {CARA}") != "Cara by herself" or not waited
check("A user changes their own account while a manager's save of an older form of it waits for its row: "
      "nothing of the older form is saved", wrong, rounds)
sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")

def lines_since(start, what):
    """How many lines saying `what` the application has logged since its log was `start` bytes long."""
    with open(LOG, "rb") as log:
        log.seek(start)
        return log.read().decode(errors="replace").count(what)


wrong, rounds = 0, max(ROUNDS // 8, 3)
for round_ in range(rounds):
    sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")
    cara = login(PEOPLE[CARA][1])
    start = os.path.getsize(LOG) if LOG else 0
    # Cara's save waits for her row, and her connection drops while it waits. A change the client could stop
    # by leaving is one it could also leave half done: made, and without the line that records it. So the
    # save is carried out all the same, once the row is free, and leaves its line.
    # The client leaves once the server says a session has come to wait for the row, and not before:
    # a client that left earlier would have cut a handler that had not yet begun the change.
    row, stood = held("select 1", lock=CARAS_ROW), {}
    hang_up(cara, "PUT", "/admin/profile", {"values[name]": f"Cara cut off {round_}", "values[password]": ""},
            lambda: stood.update(waiting=once_waiting()))
    row.let_go()
    made = False
    for _ in range(300):
        made = one(f"select name from accounts where id = {CARA}") == f"Cara cut off {round_}"
        if made and (not LOG or lines_since(start, "a user changed their own profile")):
            break
        time.sleep(0.1)
    wrong += not stood["waiting"] or not made
    wrong += LOG is not None and lines_since(start, "a user changed their own profile") != 1
check("A client hangs up while its save waits for a lock: the save is carried out and "
      + ("leaves its line in the log" if LOG else "(no log named: its line was not looked for)"), wrong, rounds)
sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")

wrong, rounds = 0, max(ROUNDS // 8, 3)
for round_ in range(rounds):
    put_back(GUS)
    for user in PEOPLE:
        set_role(user, "administrator")
    sql(f"delete from accounts where email like 'waiting-%'")
    sql(f"delete from roles where name like 'waiting-%'")
    spare = f"waiting-{round_}-spare"
    sql(f"insert into roles (name, guard_name) values ('{spare}', 'web')")
    spare_id = one(f"select id from roles where name = '{spare}'")
    # The same as above, for the three changes that add or delete: each waits for the lock as an
    # administrator's, is one no longer behind it, and must not be made. Each is somebody else's, since one
    # person's go one after another and only the first of them would stand at the lock.
    senders = [login(email) for _, email in PEOPLE.values()]
    asked = {
        "add a user": ("POST", "/admin/users", {
            "values[name]": "Waiting", "values[email]": f"waiting-{round_}@example.test",
            "values[password]": json.dumps(PASSWORD), "values[role]": "administrator"}),
        "add a role": ("POST", "/admin/roles", {"values[name]": f"waiting-{round_}", "values[can_access_admin]": "1"}),
        "delete a role": ("POST", "/admin/roles/bulk", {"action": "delete", "ids[]": [spare_id]}),
    }
    answers = {}
    everybody = ", ".join(str(user) for user in PEOPLE)
    waited = sent_while_held(held(f"delete from model_has_roles where model_id in ({everybody})"), *[
        lambda key=key, request=request, sender=sender: answers.update({key: call(sender, *request)})
        for (key, request), sender in zip(asked.items(), senders)])
    made = (one(f"select count(*) from accounts where email = 'waiting-{round_}@example.test'") != "0"
            or one(f"select count(*) from roles where name = 'waiting-{round_}'") != "0"
            or one(f"select count(*) from roles where name = '{spare}'") != "1")
    wrong += made or any(answer != 403 for answer in answers.values()) or len(answers) != 3 or not waited
check("Three administrators lose the role while they add a user, add a role and delete a role: none is made",
      wrong, rounds)
sql("delete from accounts where email like 'waiting-%'")
sql("delete from roles where name like 'waiting-%'")
sql("delete from cache")

ADAS_ROW = f"select id from accounts where id = {ADA} for update"
GUSS_ROW = f"select id from accounts where id = {GUS} for update"
wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    put_back(GUS)
    set_role(ADA, "administrator"), set_role(GUS, None)
    sql(f"update accounts set password = '{HASH}' where id = {ADA}")
    theirs = login(PEOPLE[ADA][1])
    # Someone holds a session of Ada's and makes Gus an administrator with it. While that change waits for
    # Gus's row, Ada takes her account back with a new password on her own Profile, which holds her row and not
    # the lock on users and roles. The two must come one after the other: a reset that the waiting change lets
    # through, and then goes on regardless of, took nothing back.
    answers = {}
    row = held("select 1", lock=GUSS_ROW)
    change = threading.Thread(target=save, args=(theirs, GUS, *PEOPLE[GUS], "administrator", answers, "change"))
    sent = time.monotonic()
    change.start()
    # The change stands at Gus's row, by the server's account, before the reset is sent; and the reset
    # waited if the server then counts a second session waiting, for the row of Ada's the change holds.
    once_waiting(1, unless=lambda: not change.is_alive())
    reset = threading.Thread(target=sql, args=(f"update accounts set password = 'taken-back' where id = {ADA}",))
    reset.start()
    reset_waited = once_waiting(2, unless=lambda: not reset.is_alive())
    row.let_go()
    change.join()
    reset.join()
    made = roles_of(GUS) == ["administrator"]
    # Made before the reset, with the reset kept waiting for it, is in order. Made after a reset that went
    # straight through is not.
    taken_back = one(f"select password from accounts where id = {ADA}") == "taken-back"
    if (made and not reset_waited) or answers["change"] not in (302, 303, 403) or not taken_back:
        wrong += 1
        print(f"    made {made}, answered {answers['change']}, the reset waited {reset_waited}, taken back {taken_back}, "
              f"after {time.monotonic() - sent:.1f} s")
check("A manager takes their account back while a change from a session of theirs waits: the change is made "
      "first or not at all", wrong, rounds)
sql(f"update accounts set password = '{HASH}' where id = {ADA}")
set_role(GUS, None)

wrong, rounds = 0, 1
for _ in range(rounds):
    put_back(GUS)
    set_role(ADA, "administrator"), set_role(CARA, "administrator"), set_role(GUS, None)
    ada, cara = login(PEOPLE[ADA][1]), login(PEOPLE[CARA][1])
    # The lock on users and roles is held for a while, as by a change that takes long or by something outside
    # the admin. Changes that arrive meanwhile wait for it, and each waiting one holds a database connection.
    # One of each person's may: the rest are told after five seconds that there is no room, and have changed
    # nothing. So whoever sends many keeps no other manager out, the application keeps connections for everyone
    # else, and a visitor's page comes as quickly as ever.
    answers, ended = {}, {}
    lock = held("select 1")

    def send(number):
        answers[number] = call(cara if number == 12 else ada, "PUT", f"/admin/users/{GUS}/edit", {
            "values[name]": f"Gus {number}", "values[email]": PEOPLE[GUS][1], "values[password]": "",
            "values[role]": "editor",
        })
        ended[number] = time.monotonic()

    senders = [threading.Thread(target=send, args=(number,)) for number in range(13)]
    for sender in senders:
        sender.start()
    # "Meanwhile" is not seconds here: while the lock is still held, the server counts two sessions waiting
    # for it, eleven changes have their answer, and a visitor's page is asked for and answered. Only then is the
    # lock let go.
    until = time.monotonic() + 60
    while (waiting_for_a_lock() < 2 or len(ended) < 11) and time.monotonic() < until:
        time.sleep(0.05)
    stood = waiting_for_a_lock()
    visitor = call(client(), "GET", "/admin/login")
    # Whoever was refused is back at the form, and is told there that nothing was changed.
    told = "nothing was changed by this one" in ada.open(urllib.request.Request(BASE + f"/admin/users/{GUS}/edit")).read().decode()
    let_go_at = time.monotonic()
    lock.let_go()
    for sender in senders:
        sender.join()
    refused = [number for number in answers if ended[number] < let_go_at]
    made = [number for number in answers if ended[number] >= let_go_at]
    # One of each waited at the server and was made; the rest were refused; nothing else happened.
    wrong += len(made) != 2 or 12 not in made or len(refused) != 11 or stood != 2 or visitor != 200 or not told
    wrong += any(answer not in (302, 303) for answer in answers.values())
    wrong += one(f"select name from accounts where id = {GUS}") not in [f"Gus {number}" for number in made]
check("Twelve changes of one manager and one of another arrive while the lock is held: one of each waits and is made, "
      "the rest are refused while it is still held, and a visitor is served meanwhile", wrong, rounds)
sql(f"update accounts set name = '{PEOPLE[GUS][0]}' where id = {GUS}")
set_role(GUS, None)

wrong, rounds = 0, 2
for round_ in range(rounds):
    put_back(GUS)
    set_role(ADA, "administrator"), set_role(CARA, "administrator"), set_role(GUS, None)
    sql("delete from roles where name like 'beside-%'")
    ada, cara = login(PEOPLE[ADA][1]), login(PEOPLE[CARA][1])
    # Something outside the admin holds Gus's row and doesn't let go of it. Ada's change of him takes the lock
    # every such change takes, and waits for the row behind it. Giving up on that wait alone would leave the
    # statement at the server, with the lock: so its connection is ended there. Cara's change, which waits
    # for the lock, is made while Gus's row is held still, nothing waits any more, and Ada's isn't made later.
    row, answers = held("select 1", lock=GUSS_ROW), {}
    first = threading.Thread(target=save, args=(ada, GUS, "Gus held up", PEOPLE[GUS][1], "editor", answers, "first"))
    first.start()
    stood = once_waiting()
    answers["second"] = call(cara, "POST", "/admin/roles", {"values[name]": f"beside-{round_}"})
    first.join()
    left = waiting_for_a_lock()
    row.let_go()
    time.sleep(1)
    made = one(f"select count(*) from roles where name = 'beside-{round_}'") == "1"
    wrong += not stood or not made or left != 0
    wrong += answers["first"] != 504 or answers["second"] not in (302, 303)
    wrong += one(f"select name from accounts where id = {GUS}") == "Gus held up"
check("A change behind the lock waits for a row that is not let go: it is given up at the server too, and the "
      "next change is made meanwhile", wrong, rounds)
sql("delete from roles where name like 'beside-%'")

ROLE = one("select id from roles where name = 'author' and guard_name = 'web'")
PACKAGES = one("select id from permissions where name = 'list_packages' and guard_name = 'web'")
wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    set_role(ADA, "administrator")
    sql(f"delete from role_has_permissions where role_id = {ROLE} and permission_id = {PACKAGES}")
    sql(f"insert into role_has_permissions (permission_id, role_id) values ({PACKAGES}, {ROLE})")
    sql("delete from cache")
    ada = login(PEOPLE[ADA][1])
    # Ada's form shows the Author role holding a capability. While her save waits for the lock, another manager
    # takes it from the role. Her form, saved as it was drawn, would give it back: nothing of it may be saved.
    page = shown(ada, f"/admin/roles/{ROLE}/edit")
    ticked = {f"values[{key}]": value for key, value in page["values"].items() if key != "name"}
    waited = sent_while_held(
        # With the cache emptied, as Spatie empties it when a role changes: what roles hold is kept there.
        held(f"delete from role_has_permissions where role_id = {ROLE} and permission_id = {PACKAGES}",
             "delete from cache"),
        lambda: call(ada, "PUT", f"/admin/roles/{ROLE}/edit",
                     {**ticked, "values[name]": "author", "seen": page["seen"]}))
    still = one(f"select count(*) from role_has_permissions where role_id = {ROLE} and permission_id = {PACKAGES}")
    wrong += still != "0" or not waited
check("A capability is taken from a role while a save of an older form of that role waits for the lock: "
      "it is not given back", wrong, rounds)
sql("delete from cache")

DEV, HANA = 4, 8
EMAILS = {2: "reader@example.test", DEV: "dev@example.test", 5: "eli@example.test", 6: "fay@example.test",
          GUS: "gus@example.test", HANA: "hana@example.test"}


def flood(sessions, request, connections=24):
    """Sends `request` over and over on `connections` connections, shared out among `sessions`, until the
    returned `stop` is called, and returns once the flood is under way. `stop` gives back how often each
    answer came."""
    stopping, answers = threading.Event(), collections.Counter()

    def over_and_over(session):
        while not stopping.is_set():
            answers[call(session, *request)] += 1

    senders = [threading.Thread(target=over_and_over, args=(sessions[number % len(sessions)],))
               for number in range(connections)]
    for sender in senders:
        sender.start()
    # The flood is under way once it has had as many answers as it has connections: whoever sends beside
    # it is then sending beside it, and not before it began.
    until = time.monotonic() + 60
    while sum(answers.values()) < connections:
        assert time.monotonic() < until, "a flood had not got under way after a minute"
        time.sleep(0.02)

    def stop():
        stopping.set()
        for sender in senders:
            sender.join()
        return answers

    return stop


# Someone who may delete users and holds one capability less than the Administrator role does not manage.
sql("delete from roles where name = 'almost'")
sql("insert into roles (name, guard_name) values ('almost', 'web')")
sql("insert into role_has_permissions (permission_id, role_id) select p.id, r.id from permissions p, roles r "
    "where r.name = 'almost' and p.guard_name = 'web' and p.name <> 'list_packages' "
    "and p.id in (select permission_id from role_has_permissions h join roles a on a.id = h.role_id "
    "where a.name = 'administrator')")
wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    put_back(GUS), put_back(ADA)
    set_role(ADA, "administrator"), set_role(GUS, "almost"), set_role(HANA, None)
    sql("delete from cache")
    ada, gus = login(PEOPLE[ADA][1]), login(PEOPLE[GUS][1])
    # Gus's deletes are refused, as many as he sends. While he sends them on twenty-four connections, a manager
    # saves a user thirty times: a place for a change is taken only by someone who manages, so every one of the
    # manager's saves finds one.
    for door in ("/admin/users/bulk", "/admin/roles/bulk"):
        target = HANA if door == "/admin/users/bulk" else one("select id from roles where name = 'almost'")
        stop = flood([gus], ("POST", door, {"action": "delete", "ids[]": [str(target)]}))
        saves = collections.Counter(
            call(ada, "PUT", f"/admin/users/{HANA}/edit", {
                "values[name]": "Hana Hill", "values[email]": EMAILS[HANA], "values[password]": "",
                "values[role]": "_none"})
            for _ in range(30))
        refused = stop()
        wrong += set(saves) - {302, 303} != set() or set(refused) != {403} or not there(HANA)
        wrong += one("select count(*) from roles where name = 'almost'") != "1"
check("Someone who does not manage floods the bulk action of Users and of Roles: every one is refused, "
      "and a manager's thirty saves beside them are all made", wrong, rounds)
set_role(GUS, None)
sql("delete from roles where name = 'almost'")
sql("delete from cache")

wrong, rounds = 0, max(ROUNDS // 8, 3)
for round_ in range(rounds):
    sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")
    set_role(CARA, "editor")
    for user in EMAILS:
        set_role(user, "subscriber")
    sql("delete from cache")
    cara, theirs = login(PEOPLE[CARA][1]), [login(email) for email in EMAILS.values()]
    name = {"values[name]": "Flooding", "values[password]": ""}
    # One subscriber, then six, save their own profiles without end on twenty-four connections. An editor
    # saves hers thirty times beside them: each person has one save on its way at a time and the others of
    # theirs wait behind it, so hers is never refused.
    for crowd in (theirs[:1], theirs):
        stop = flood(crowd, ("PUT", "/admin/profile", name))
        saves = collections.Counter(
            call(cara, "PUT", "/admin/profile", {"values[name]": f"Cara {round_}", "values[password]": ""})
            for _ in range(30))
        stop()
        wrong += set(saves) - {302, 303} != set()
        wrong += one(f"select name from accounts where id = {CARA}") != f"Cara {round_}"
    # A second session of her own account does the same, as whoever holds a copy of her session could: her
    # own saves wait their turn behind its saves, and are made.
    stop = flood([login(PEOPLE[CARA][1])], ("PUT", "/admin/profile", name))
    saves = collections.Counter(
        call(cara, "PUT", "/admin/profile", {"values[name]": f"Cara herself {round_}", "values[password]": ""})
        for _ in range(30))
    stop()
    wrong += set(saves) - {302, 303} != set()
check("People flood the save of their own profile, one account and then six, and a second session of one's own "
      "account does: an editor's thirty saves beside each are all made", wrong, rounds)
sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")
sql("update accounts set name = 'Bob Reader' where id = 2")
sql("update accounts set name = 'Dev Das' where id = 4")
sql("update accounts set name = 'Eli Evans' where id = 5")
sql("update accounts set name = 'Fay Fox' where id = 6")
sql(f"update accounts set name = '{PEOPLE[GUS][0]}' where id = {GUS}")
sql("update accounts set name = 'Hana Hill' where id = 8")
for user in EMAILS:
    set_role(user, "subscriber" if user == DEV else None)
sql("delete from cache")

def press(session, path, values=None, password=None):
    """Presses a button of a package's section, as the page does: its status, and what it said."""
    body = json.dumps({"values": values or {}, **({"password": json.dumps(password)} if password else {})}).encode()
    request = urllib.request.Request(BASE + path, data=body, method="POST")
    for name, value in (("Content-Type", "application/json"), ("Accept", "application/json"),
                        ("Sec-Fetch-Site", "same-origin"), ("Origin", BASE)):
        request.add_header(name, value)
    try:
        with session.open(request) as answer:
            return answer.status, answer.read().decode()
    except urllib.error.HTTPError as error:
        return error.code, error.read().decode()


def has_a_word(session):
    return '"Remove"' in json.dumps(shown(session, "/admin/profile")["sections"])


WORD = "marmalade"
OWN, THEIRS = "/admin/profile/sections/watchword", f"/admin/users/{CARA}/sections/watchword"
set_role(ADA, "administrator"), set_role(CARA, "editor")
ada, cara = login(PEOPLE[ADA][1]), login(PEOPLE[CARA][1])
assert press(cara, f"{OWN}/set", {"word": WORD})[0] == 200, "Cara could not set her word"

# Twenty-four wrong codes at once at one account, from two sign-ins that wait: five are looked at. Each takes its
# place in the count before the step is asked, so no two of them read the same count. The right code is refused after
# them too. What was looked at is in the log, so without the log only the last part is checked.
wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    waiting = [login(PEOPLE[CARA][1]) for _ in range(2)]
    start = os.path.getsize(LOG) if LOG else 0

    def guess(number, code):
        return call(waiting[number % 2], "POST", "/admin/login/code", {"way": "word", "code": code})

    guesses = [threading.Thread(target=guess, args=(number, f"wrong-{number}")) for number in range(24)]
    for thread in guesses:
        thread.start()
    for thread in guesses:
        thread.join()
    looked_at = lines_since(start, "a wrong code was typed") if LOG else 5
    guess(0, WORD)
    if looked_at != 5 or call(waiting[0], "GET", "/admin") == 200:
        wrong += 1
        print(f"looked at: {looked_at}")
check("Twenty-four wrong codes at once at one account, from two sign-ins: five are looked at", wrong, rounds)

wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    set_role(ADA, "administrator")
    ada = login(PEOPLE[ADA][1])
    # Ada takes Cara's word away. While that waits for the lock, she stops being an administrator: it stays.
    answers = {}
    waited = sent_while_held(role_changed_behind_the_lock(ADA), lambda: answers.update(
        remove=press(ada, f"{THEIRS}/remove", password=PASSWORD)[0]))
    wrong += answers["remove"] != 403 or not waited or not has_a_word(cara)
check("An administrator loses the role while a change in a section of someone's waits: it is not made", wrong, rounds)
set_role(ADA, "administrator")

wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    sql(f"update accounts set password = '{HASH}' where id = {ADA}")
    theirs = login(PEOPLE[ADA][1])
    # Whoever holds a session of Ada's sets a word on her account. While that waits for her row, she takes the
    # account back with a new password: the word is not set.
    answers = {}
    waited = sent_while_held(
        held(f"update accounts set password = 'taken-back' where id = {ADA}", lock=ADAS_ROW),
        lambda: answers.update(set=press(theirs, f"{OWN}/set", {"word": WORD})[0]))
    sql(f"update accounts set password = '{HASH}' where id = {ADA}")
    wrong += answers["set"] != 403 or not waited or has_a_word(login(PEOPLE[ADA][1]))
check("Someone takes their account back while a change in a section of theirs waits: it is not made", wrong, rounds)

wrong, rounds = 0, max(ROUNDS // 8, 3)
# Cara's word is wanted at each of her sign-ins, so the second administrator here is Gus.
put_back(GUS), set_role(GUS, "administrator"), set_role(HANA, "subscriber")
sql("delete from cache")
hana = login(EMAILS[HANA])
for round_ in range(rounds):
    # Two administrators save a settings screen, each a form drawn before either: one is kept, and the other told so.
    savers = [login(PEOPLE[user][1]) for user in (ADA, GUS)]
    seen = [shown(session, "/admin/settings/reminders")["options"]["seen"] for session in savers]

    def remind(number):
        call(savers[number], "PUT", "/admin/settings/reminders", {
            "values[reminds]": "1", "values[every]": "other", "values[days]": str(10 + 2 * round_ + number),
            "seen": seen[number], "password": json.dumps(PASSWORD)})

    # One of them stands at the lock, and the other in line behind it, with no connection in hand.
    waited = sent_while_held(held("select 1"), lambda: remind(0), lambda: remind(1), stand=1)
    notices = [json.dumps(shown(session, "/admin/settings/reminders")) for session in savers]
    late = ["was changed after this form was opened" in notice for notice in notices]
    kept = ["Settings saved." in notice for notice in notices]
    wrong += sorted(late) != [False, True] or late == kept or not waited
    # While both stand behind the lock, which somebody else holds, people save their own profiles as ever.
    seen = [shown(session, "/admin/settings/reminders")["options"]["seen"] for session in savers]
    lock = held("select 1")
    sent = [threading.Thread(target=remind, args=(number,)) for number in (0, 1)]
    for sender in sent:
        sender.start()
    stood = once_waiting()
    time.sleep(0.5)
    name = f"Hana {round_}"
    answers = [call(hana, "PUT", "/admin/profile", {"values[name]": name, "values[password]": ""}) for _ in range(3)]
    wrong += not stood or waiting_for_a_lock() != 1 or set(answers) - {302, 303} != set()
    wrong += one(f"select name from accounts where id = {HANA}") != name
    lock.let_go()
    for sender in sent:
        sender.join()
check("Two saves of one settings screen at once: one is kept, and the other is told; while both wait for a lock, "
      "somebody saves their own profile", wrong, rounds)
set_role(GUS, None), set_role(HANA, None)
sql(f"update accounts set name = 'Hana Hill' where id = {HANA}")

assert press(ada, f"{THEIRS}/remove", password=PASSWORD)[0] == 200, "Cara's word could not be taken away"
sql("delete from cache")

# While this file is there, the example site's mailer says its mail reaches people, and writes it here.
OUTBOX = CONFIG.parent / "e2e" / ".run" / "storage" / "app" / "outbox.jsonl"
OUTBOX.touch()


def links():
    """The links that were mailed to Cara."""
    # Whole lines only: what stands behind the last newline is still being written, and may end inside a letter.
    mails = [json.loads(line) for line in OUTBOX.read_bytes().rpartition(b"\n")[0].splitlines()]
    return [found.group(1) for mail in mails if mail["to"] == PEOPLE[CARA][1]
            for found in [re.search(r"new-password#(\S+)", mail["text"])] if found]


def link():
    """Has one mailed to her, however lately there was another."""
    sql("delete from admin_password_links")
    before = len(links())
    call(client(), "POST", "/admin/login/lost-password", {"email": PEOPLE[CARA][1]})
    until = time.monotonic() + 15
    while len(links()) == before and time.monotonic() < until:
        time.sleep(0.05)
    assert len(links()) == before + 1, "no link was mailed to Cara"
    return links()[-1]


def set_by(secret):
    """What the page behind a link is told when it sets a password by it."""
    body = json.dumps({"link": secret, "password": json.dumps("what the link set")}).encode()
    request = urllib.request.Request(BASE + "/admin/login/new-password", data=body, method="POST")
    for name, value in (("Content-Type", "application/json"), ("Accept", "application/json"),
                        ("Sec-Fetch-Site", "same-origin"), ("Origin", BASE)):
        request.add_header(name, value)
    with client().open(request) as answer:
        return json.loads(answer.read())


# A link is looked at, and then her row is waited for. What was changed meanwhile ends it: the role that let her in,
# or the address it was mailed to.
for what, change in (("loses her role", f"delete from model_has_roles where model_id = {CARA}"),
                     ("is given another address", f"update accounts set email = 'cara.new@example.test' where id = {CARA}")):
    wrong, rounds = 0, max(ROUNDS // 8, 3)
    for _ in range(rounds):
        sql(f"update accounts set email = '{PEOPLE[CARA][1]}', password = '{HASH}' where id = {CARA}")
        set_role(CARA, "editor")
        secret, answers = link(), {}
        waited = sent_while_held(held(change, lock=CARAS_ROW), lambda: answers.update(set=set_by(secret)))
        kept = one(f"select password from accounts where id = {CARA}") == HASH
        wrong += answers["set"] != {"dead": True} or not kept or not waited
    check(f"Cara {what} while a link of hers waits for her row: it sets nothing", wrong, rounds)
sql(f"update accounts set email = '{PEOPLE[CARA][1]}' where id = {CARA}")
set_role(CARA, "editor")

OUTBOX.unlink()

put_back(ADA), put_back(CARA), put_back(GUS)
set_role(ADA, "administrator"), set_role(CARA, "editor"), set_role(GUS, None)
sys.exit(1 if failures else 0)
