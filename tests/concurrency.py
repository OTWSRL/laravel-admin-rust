"""Two administrators changing users at the same moment, on a database server.

Every change to users and roles takes one lock and reads again behind it. Nothing but two real
requests on a real server shows that lock working, so this sends them: each round sets a state
up, sends two requests at once, and looks at what the database holds afterwards.

    python3 tests/concurrency.py <site url> '<command that runs one SQL statement>' [rounds]

It runs against the browser tests' application (e2e/serve.sh) and exits 1 if any round ends
wrong. `./test-all.sh` runs it on PostgreSQL, MySQL and MariaDB. With `ADMIN_E2E_LOG` naming the
file the application's log is written to, the last scenario also looks for the line a change leaves.
"""
import collections
import http.cookiejar
import json
import os
import pathlib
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


def hang_up(session, method, path, form, after):
    """Sends a request and leaves `after` seconds later without waiting for the answer, as a client whose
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
    time.sleep(after)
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


def change_behind_the_lock(user, held, role=None):
    """Takes the lock every change to users and roles takes, takes the user's roles away behind it and gives
    them `role` if one is named, and holds the lock for `held` seconds: as a change by someone else that is
    still being made."""
    sleep = f"select pg_sleep({held})" if POSTGRES else f"select sleep({held})"
    begin = "begin" if POSTGRES else "start transaction"
    give = (f"insert into model_has_roles (role_id, model_type, model_id) "
            f"select id, '{MODEL}', {user} from roles where name = '{role}'; ") if role else ""
    sql(f"{begin}; select id from roles where name = 'administrator' and guard_name = 'web' for update; "
        f"delete from model_has_roles where model_id = {user}; {give}{sleep}; commit")


MANAGEMENT = "select id from roles where name = 'administrator' and guard_name = 'web' for update"


def write_behind_the_lock(statement, held, lock=MANAGEMENT):
    """Takes a lock, runs `statement` behind it, and holds the lock for `held` seconds: by default the lock
    every change to users and roles takes, or the row a `lock` statement names."""
    sleep = f"select pg_sleep({held})" if POSTGRES else f"select sleep({held})"
    begin = "begin" if POSTGRES else "start transaction"
    sql(f"{begin}; {lock}; {statement}; {sleep}; commit")


def shown(session, path):
    """What an admin page was given to show, read from the document that carries it."""
    document = session.open(urllib.request.Request(BASE + path)).read().decode()
    data = re.search(r'<script data-page="app" type="application/json">(.*?)</script>', document, re.S)
    return json.loads(data.group(1))["props"]


failures = []


def check(scenario, wrong, rounds):
    print(f"{scenario}: {rounds} rounds, {wrong} ended wrong")
    if wrong:
        failures.append(scenario)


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
    put_back(GUS)
    set_role(ADA, "administrator"), set_role(CARA, "administrator"), set_role(GUS, None)
    cara = login(PEOPLE[CARA][1])
    answers = {}
    # Cara's request arrives while the lock is held, as an administrator's: it passes every check made
    # before the lock. Behind the lock she is one no longer, and what she asked for must not happen.
    behind = threading.Thread(target=change_behind_the_lock, args=(CARA, 1.5))
    behind.start()
    time.sleep(0.5)
    began = time.monotonic()
    save(cara, GUS, *PEOPLE[GUS], "administrator", answers, "change")
    waited = time.monotonic() - began
    behind.join()
    # A request that didn't wait proves nothing about what it read behind the lock.
    wrong += answers["change"] != 403 or roles_of(GUS) != [] or waited < 0.5
check("An administrator loses the role while their change waits for the lock: the change is refused", wrong, rounds)

wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    put_back(GUS)
    set_role(ADA, "administrator"), set_role(GUS, "editor")
    ada = login(PEOPLE[ADA][1])
    # Ada's form shows Gus as an editor. While her save waits for the lock, someone makes him a subscriber.
    # Her form, saved as it was drawn, would make him an editor again: nothing of it may be saved.
    seen = shown(ada, f"/admin/users/{GUS}/edit")["seen"]
    behind = threading.Thread(target=change_behind_the_lock, args=(GUS, 1.5, "subscriber"))
    behind.start()
    time.sleep(0.5)
    began = time.monotonic()
    call(ada, "PUT", f"/admin/users/{GUS}/edit", {
        "values[name]": "Gus Gray II", "values[email]": PEOPLE[GUS][1], "values[password]": "",
        "values[role]": "editor", "seen": seen,
    })
    waited = time.monotonic() - began
    behind.join()
    name = one(f"select name from accounts where id = {GUS}")
    wrong += roles_of(GUS) != ["subscriber"] or name != PEOPLE[GUS][0] or waited < 0.5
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
    behind = threading.Thread(target=write_behind_the_lock, args=(
        f"update accounts set name = 'Cara by a manager' where id = {CARA}", 1.5, CARAS_ROW))
    behind.start()
    time.sleep(0.5)
    began = time.monotonic()
    call(cara, "PUT", "/admin/profile", {"values[name]": "Cara by herself", "values[password]": "", "seen": seen})
    waited = time.monotonic() - began
    behind.join()
    wrong += one(f"select name from accounts where id = {CARA}") != "Cara by a manager" or waited < 0.5
check("A user's account is changed while a save of their own older Profile form waits for its row: nothing of "
      "the older form is saved", wrong, rounds)

wrong, rounds = 0, max(ROUNDS // 8, 3)
for _ in range(rounds):
    sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")
    cara = login(PEOPLE[CARA][1])
    # Someone holds Cara's session. A manager resets her password to take it from them. A Profile save from that
    # session, already on its way, waits for her row and then finds the account is no longer the one it was let
    # in as: it must set nothing, and above all not the password.
    behind = threading.Thread(target=write_behind_the_lock, args=(
        f"update accounts set password = 'reset-by-a-manager' where id = {CARA}", 1.5, CARAS_ROW))
    behind.start()
    time.sleep(0.5)
    began = time.monotonic()
    answer = call(cara, "PUT", "/admin/profile", {
        "values[name]": "Cara the holder", "values[current_password]": json.dumps(PASSWORD),
        "values[password]": json.dumps("the-holders-own-1"),
    })
    waited = time.monotonic() - began
    behind.join()
    kept = one(f"select password from accounts where id = {CARA}") == "reset-by-a-manager"
    named = one(f"select name from accounts where id = {CARA}") == PEOPLE[CARA][0]
    wrong += answer != 403 or not kept or not named or waited < 0.5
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
    behind = threading.Thread(target=write_behind_the_lock, args=(
        f"update accounts set name = 'Cara by herself' where id = {CARA}", 1.5, CARAS_ROW))
    behind.start()
    time.sleep(0.5)
    began = time.monotonic()
    call(ada, "PUT", f"/admin/users/{CARA}/edit", {
        "values[name]": "Cara by a manager", "values[email]": PEOPLE[CARA][1], "values[password]": "",
        "values[role]": "editor", "seen": seen,
    })
    waited = time.monotonic() - began
    behind.join()
    wrong += one(f"select name from accounts where id = {CARA}") != "Cara by herself" or waited < 0.5
check("A user changes their own account while a manager's save of an older form of it waits for its row: "
      "nothing of the older form is saved", wrong, rounds)
sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")

LOG = os.environ.get("ADMIN_E2E_LOG")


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
    behind = threading.Thread(target=write_behind_the_lock, args=("select 1", 1.5, CARAS_ROW))
    behind.start()
    time.sleep(0.5)
    hang_up(cara, "PUT", "/admin/profile", {"values[name]": f"Cara cut off {round_}", "values[password]": ""}, 0.3)
    behind.join()
    made = False
    for _ in range(40):
        made = one(f"select name from accounts where id = {CARA}") == f"Cara cut off {round_}"
        if made and (not LOG or lines_since(start, "a user changed their own profile")):
            break
        time.sleep(0.1)
    wrong += not made or (LOG is not None and lines_since(start, "a user changed their own profile") != 1)
check("A client hangs up while its save waits for a lock: the save is carried out and "
      + ("leaves its line in the log" if LOG else "(no log named: its line was not looked for)"), wrong, rounds)
sql(f"update accounts set name = '{PEOPLE[CARA][0]}', password = '{HASH}' where id = {CARA}")

wrong, rounds = 0, max(ROUNDS // 8, 3)
for round_ in range(rounds):
    put_back(GUS)
    set_role(ADA, "administrator"), set_role(CARA, "administrator"), set_role(GUS, None)
    sql(f"delete from accounts where email like 'waiting-%'")
    sql(f"delete from roles where name like 'waiting-%'")
    spare = f"waiting-{round_}-spare"
    sql(f"insert into roles (name, guard_name) values ('{spare}', 'web')")
    spare_id = one(f"select id from roles where name = '{spare}'")
    cara = login(PEOPLE[CARA][1])
    # The same as above, for the three changes that add or delete: each waits for the lock as an
    # administrator's, is one no longer behind it, and must not be made.
    asked = {
        "add a user": ("POST", "/admin/users", {
            "values[name]": "Waiting", "values[email]": f"waiting-{round_}@example.test",
            "values[password]": json.dumps(PASSWORD), "values[role]": "administrator"}),
        "add a role": ("POST", "/admin/roles", {"values[name]": f"waiting-{round_}", "values[can_access_admin]": "1"}),
        "delete a role": ("POST", "/admin/roles/bulk", {"action": "delete", "ids[]": [spare_id]}),
    }
    answers = {}
    behind = threading.Thread(target=change_behind_the_lock, args=(CARA, 1.5))
    behind.start()
    time.sleep(0.5)
    began = time.monotonic()
    senders = [threading.Thread(target=lambda key=key, request=request: answers.update({key: call(cara, *request)}))
               for key, request in asked.items()]
    for sender in senders:
        sender.start()
    for sender in senders:
        sender.join()
    waited = time.monotonic() - began
    behind.join()
    made = (one(f"select count(*) from accounts where email = 'waiting-{round_}@example.test'") != "0"
            or one(f"select count(*) from roles where name = 'waiting-{round_}'") != "0"
            or one(f"select count(*) from roles where name = '{spare}'") != "1")
    wrong += made or any(answer != 403 for answer in answers.values()) or len(answers) != 3 or waited < 0.5
check("An administrator loses the role while they add a user, add a role and delete a role: none is made",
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
    holder = login(PEOPLE[ADA][1])
    # Someone holds a session of Ada's and makes Gus an administrator with it. While that change waits for
    # Gus's row, Ada takes her account back with a new password on her own Profile, which holds her row and not
    # the lock on users and roles. The two must come one after the other: a reset that the waiting change lets
    # through, and then goes on regardless of, took nothing back.
    answers, reset = {}, {}
    behind = threading.Thread(target=write_behind_the_lock, args=("select 1", 2.0, GUSS_ROW))
    behind.start()
    time.sleep(0.5)
    change = threading.Thread(target=save, args=(holder, GUS, *PEOPLE[GUS], "administrator", answers, "change"))
    change.start()
    time.sleep(0.5)
    began = time.monotonic()
    sql(f"update accounts set password = 'taken-back' where id = {ADA}")
    reset["waited"] = time.monotonic() - began
    change.join()
    behind.join()
    made = roles_of(GUS) == ["administrator"]
    # Made before the reset, with the reset kept waiting for it, is in order. Made after a reset that went
    # straight through is not.
    wrong += (made and reset["waited"] < 0.5) or answers["change"] not in (302, 303, 403)
    wrong += one(f"select password from accounts where id = {ADA}") != "taken-back"
check("A manager takes their account back while a change from a session of theirs waits: the change is made "
      "first or not at all", wrong, rounds)
sql(f"update accounts set password = '{HASH}' where id = {ADA}")
set_role(GUS, None)

wrong, rounds = 0, 1
for _ in range(rounds):
    put_back(GUS)
    set_role(ADA, "administrator"), set_role(GUS, None)
    ada = login(PEOPLE[ADA][1])
    # The lock on users and roles is held for a while, as by a change that takes long or by something outside
    # the admin. Changes that arrive meanwhile wait for it, and each waiting one holds a database connection.
    # Only a few may wait: the rest are told at once that there is no room, and have changed nothing. So the
    # application keeps connections for everyone else, and a visitor's page comes as quickly as ever.
    answers, took = {}, {}
    behind = threading.Thread(target=write_behind_the_lock, args=("select 1", 4.0))
    behind.start()
    time.sleep(0.5)

    def send(number):
        began = time.monotonic()
        answers[number] = call(ada, "PUT", f"/admin/users/{GUS}/edit", {
            "values[name]": f"Gus {number}", "values[email]": PEOPLE[GUS][1], "values[password]": "",
            "values[role]": "editor",
        })
        took[number] = time.monotonic() - began

    senders = [threading.Thread(target=send, args=(number,)) for number in range(12)]
    for sender in senders:
        sender.start()
    time.sleep(1.0)
    began = time.monotonic()
    visitor = call(client(), "GET", "/admin/login")
    visited = time.monotonic() - began
    for sender in senders:
        sender.join()
    behind.join()
    refused = [number for number, answer in answers.items() if answer == 503]
    made = [number for number, answer in answers.items() if answer in (302, 303)]
    # Three waited and were made; nine were refused without waiting; nothing else happened.
    wrong += len(made) != 3 or len(refused) != 9 or any(took[number] > 1.5 for number in refused)
    wrong += any(took[number] < 2.0 for number in made) or visitor != 200 or visited > 1.5
    wrong += one(f"select name from accounts where id = {GUS}") not in [f"Gus {number}" for number in made]
check("Twelve changes arrive while the lock is held: three wait and are made, nine are refused at once, "
      "and a visitor is served meanwhile", wrong, rounds)
sql(f"update accounts set name = '{PEOPLE[GUS][0]}' where id = {GUS}")
set_role(GUS, None)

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
    behind = threading.Thread(target=write_behind_the_lock, args=(
        # With the cache emptied, as Spatie empties it when a role changes: what roles hold is kept there.
        f"delete from role_has_permissions where role_id = {ROLE} and permission_id = {PACKAGES}; delete from cache",
        1.5))
    behind.start()
    time.sleep(0.5)
    began = time.monotonic()
    call(ada, "PUT", f"/admin/roles/{ROLE}/edit", {**ticked, "values[name]": "author", "seen": page["seen"]})
    waited = time.monotonic() - began
    behind.join()
    held = one(f"select count(*) from role_has_permissions where role_id = {ROLE} and permission_id = {PACKAGES}")
    wrong += held != "0" or waited < 0.5
check("A capability is taken from a role while a save of an older form of that role waits for the lock: "
      "it is not given back", wrong, rounds)
sql("delete from cache")

DEV, HANA = 4, 8
EMAILS = {2: "reader@example.test", DEV: "dev@example.test", 5: "eli@example.test", 6: "fay@example.test",
          GUS: "gus@example.test", HANA: "hana@example.test"}


def flood(sessions, request, connections=24):
    """Sends `request` over and over on `connections` connections, shared out among `sessions`, until the
    returned `stop` is called. `stop` gives back how often each answer came."""
    stopping, answers = threading.Event(), collections.Counter()

    def over_and_over(session):
        while not stopping.is_set():
            answers[call(session, *request)] += 1

    senders = [threading.Thread(target=over_and_over, args=(sessions[number % len(sessions)],))
               for number in range(connections)]
    for sender in senders:
        sender.start()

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
        time.sleep(0.3)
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
        time.sleep(0.3)
        saves = collections.Counter(
            call(cara, "PUT", "/admin/profile", {"values[name]": f"Cara {round_}", "values[password]": ""})
            for _ in range(30))
        stop()
        wrong += set(saves) - {302, 303} != set()
        wrong += one(f"select name from accounts where id = {CARA}") != f"Cara {round_}"
    # A second session of her own account does the same, as whoever holds a copy of her session could: her
    # own saves wait their turn behind its saves, and are made.
    stop = flood([login(PEOPLE[CARA][1])], ("PUT", "/admin/profile", name))
    time.sleep(0.3)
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

put_back(ADA), put_back(CARA), put_back(GUS)
set_role(ADA, "administrator"), set_role(CARA, "editor"), set_role(GUS, None)
sys.exit(1 if failures else 0)
