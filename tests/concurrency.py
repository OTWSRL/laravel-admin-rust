"""Two administrators changing users at the same moment, on a database server.

Every change to users and roles takes one lock and reads again behind it. Nothing but two real
requests on a real server shows that lock working, so this sends them: each round sets a state
up, sends two requests at once, and looks at what the database holds afterwards.

    python3 tests/concurrency.py <site url> '<command that runs one SQL statement>' [rounds]

It runs against the browser tests' application (e2e/serve.sh) and exits 1 if any round ends
wrong. `./test-all.sh` runs it on PostgreSQL, MySQL and MariaDB.
"""
import http.cookiejar
import json
import pathlib
import re
import shlex
import subprocess
import sys
import threading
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

    return urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()), NoRedirect)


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
    sql("delete from cache")
    session = client()
    call(session, "GET", "/admin/login")
    status = call(session, "POST", "/admin/login", {"email": email, "password": PASSWORD})
    assert status in (302, 303), (email, status)
    return session


def save(session, user, name, email, role, answers, key):
    answers[key] = call(session, "PUT", f"/admin/users/{user}/edit", {
        "values[name]": name, "values[email]": email, "values[password]": "", "values[role]": role,
        "values[current_password]": "",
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
    """Roles still held under the id of an account that is gone."""
    return int(one("select count(*) from model_has_roles m where not exists "
                   "(select 1 from accounts a where a.id = m.model_id)"))


def there(user):
    return one(f"select count(*) from accounts where id = {user}") == "1"


ADA, CARA, GUS = 1, 3, 7
PEOPLE = {ADA: ("Ada Admin", "admin@example.test"), CARA: ("Cara Cole", "cara@example.test"),
          GUS: ("Gus Gray", "gus@example.test")}
MODEL = one("select model_type from model_has_roles where model_id = 1")


def set_role(user, role):
    sql(f"delete from model_has_roles where model_id = {user}")
    if role:
        sql(f"insert into model_has_roles (role_id, model_type, model_id) "
            f"select id, '{MODEL}', {user} from roles where name = '{role}'")


def put_back(user):
    if not there(user):
        name, email = PEOPLE[user]
        source = CARA if user == ADA else ADA
        sql(f"insert into accounts (id, name, email, password, staff) "
            f"select {user}, '{name}', '{email}', password, staff from accounts where id = {source}")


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

wrong, landed, refused = 0, 0, 0
for _ in range(ROUNDS):
    put_back(GUS)
    set_role(ADA, "administrator"), set_role(CARA, "administrator"), set_role(GUS, None)
    answers = {}
    together(lambda: save(ada, CARA, *PEOPLE[CARA], "subscriber", answers, "demote"),
             lambda: save(cara, GUS, *PEOPLE[GUS], "editor", answers, "change"))
    if answers["change"] == 403:
        refused += 1
        wrong += roles_of(GUS) != []
    else:
        landed += 1
        wrong += roles_of(GUS) != ["editor"]
check(f"An administrator is demoted while changing someone else ({landed} changes landed first, {refused} were "
      f"refused): refused means nothing written", wrong, ROUNDS)

put_back(ADA), put_back(CARA), put_back(GUS)
set_role(ADA, "administrator"), set_role(CARA, "editor"), set_role(GUS, None)
sys.exit(1 if failures else 0)
