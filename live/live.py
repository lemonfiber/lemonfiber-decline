"""The service on a real media server: the page, the code, a decline, what the end of a window does to each account, and locks.

Run as `live.py <10.11.11|12.4|emby> <the service's program>`. Every account is read back from the server itself."""
import base64, hashlib, hmac, http.client, json, os, pathlib, random, re, secrets, signal, socket, ssl, subprocess, sys, threading, time, urllib.parse
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305
from server import EMBY, JELLYFIN_10, JELLYFIN_12, Server, docker, seen, started

KIND = sys.argv[1]
IMAGE, NATIVE = {"10.11.11": (JELLYFIN_10, "jellyfin"), "12.4": (JELLYFIN_12, "jellyfin"), "emby": (EMBY, "emby")}[KIND]
CONFIG, KEY, WRONG, SECRETS = pathlib.Path("/tmp/decline"), secrets.token_urlsafe(32), [], []
LOG, FAILED, TABLE = open("/tmp/decline.log", "w"), [], []
server, AWAY, SLOW, PASSED = Server(NATIVE), threading.Event(), [0], []


def held(what, ok, more=""):
    print(f"{'HELD' if ok else 'FAIL'} {KIND}: {what} {more}", flush=True)
    ok or FAILED.append(what)


def fresh():
    SECRETS.append(secrets.token_urlsafe(24))
    return SECRETS[-1]


def forwarded():
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "/tmp/tls.key", "-out", "/tmp/tls.crt", "-days", "2", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost"], check=True, capture_output=True)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain("/tmp/tls.crt", "/tmp/tls.key")
    listening = socket.create_server(("127.0.0.1", 8920))

    def carried(one, other, waiting, answers):
        try:
            while part := one.recv(65536):
                if answers and waiting.is_set():
                    waiting.clear()
                    PASSED.append(time.time())
                    time.sleep(SLOW[0])
                elif not answers:
                    waiting.set()
                other.sendall(part)
        except OSError:
            pass
        for end in (one, other):
            try:
                end.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def met(plain):
        if AWAY.is_set():
            return plain.close()
        try:
            inside = context.wrap_socket(plain, server_side=True)
            outside = socket.create_connection(("127.0.0.1", 18096))
        except OSError:
            return
        waiting = threading.Event()
        threading.Thread(target=carried, args=(inside, outside, waiting, False), daemon=True).start()
        carried(outside, inside, waiting, True)

    def answering():
        while True:
            threading.Thread(target=met, args=(listening.accept()[0],), daemon=True).start()

    threading.Thread(target=answering, daemon=True).start()
    return hashlib.sha256(ssl.PEM_cert_to_DER_cert(open("/tmp/tls.crt").read())).hexdigest()


def run():
    service = subprocess.Popen([sys.argv[2]], env={"LEMONFIBER_DECLINE_CONFIG": str(CONFIG)}, stdout=LOG, stderr=LOG)
    for _ in range(100):
        try:
            socket.create_connection(("127.0.0.1", 8081), 1).close()
            return service
        except OSError:
            time.sleep(0.1)
    raise SystemExit("the service never listened")


def asked(call, **body):
    line = http.client.HTTPConnection("127.0.0.1", 8081, timeout=200)
    line.request("POST", f"/lemonfiber/invite.decline/v1/{call}", json.dumps(body), {"Authorization": f"Bearer {KEY}", "Content-Type": "application/json", "Accept": "application/json"})
    got = line.getresponse()
    text = got.read().decode()
    if got.status != 200:
        raise SystemExit(f"{call} answered {got.status}: {text[:300]}")
    return json.loads(text)


def page(secret, act="", form=None):
    line = http.client.HTTPConnection("127.0.0.1", 8080, timeout=200)
    line.request("POST" if form is not None else "GET", f"/invitation/{secret}{act}", urllib.parse.urlencode(form or {}) if form is not None else None, {"Content-Type": "application/x-www-form-urlencoded"})
    got = line.getresponse()
    text = got.read().decode()
    return got.status, re.search(r"<h1>(.*?)</h1>", text, re.S).group(1) if "<h1>" in text else text[:80], dict(got.getheaders()), text


def sealed(secret, account, issued, word):
    bound = issued.to_bytes(8, "big") + account.encode()
    made = hmac.new(b"lemonfiber interim password 1", secret.encode(), hashlib.sha256).digest()
    key = hmac.new(made, bound + b"\x01", hashlib.sha256).digest()
    nonce = os.urandom(12)
    return base64.b64encode(nonce + ChaCha20Poly1305(key).encrypt(nonce, word.encode(), bound)).decode()


def handed():
    asked("apply_invitations", invitations={"claimed": "has-password" if NATIVE == "jellyfin" else "own-writes", "invitations": TABLE, "least": 12})


def offered(name, who, word, code=False, window=7200, keep=False, ahead=0):
    secret = fresh()
    time.sleep(1.2)
    issued = int(time.time()) + ahead
    row = {"token": hashlib.sha256(secret.encode()).hexdigest(), "account": who, "name": name, "issued": issued, "lapses": issued + window, "sealed": sealed(secret, who, issued, word), "code": code}
    TABLE.append({**row, "keep": True} if keep else row)
    handed()
    return secret


def invited(name, code=False, window=7200, ahead=0):
    word = secrets.token_hex(8) if code else fresh()
    SECRETS.append(word)
    who = server.made(name, word)
    return offered(name, who, word, code, window, ahead=ahead), word, who


def whole(who):
    """Everything the server answers of an account, each field by where it stands."""
    def flat(at, value):
        if isinstance(value, dict):
            return {k: v for name, one in value.items() for k, v in flat(f"{at}.{name}" if at else name, one).items()}
        return {at: value}
    said = server.user(who)
    return flat("", said) if isinstance(said, dict) else {}


def differing(before, after, but=()):
    return {k: (before.get(k), after.get(k)) for k in sorted(set(before) | set(after)) if before.get(k) != after.get(k) and k not in but}


def same(one, other):
    return one.replace("-", "").lower() == other.replace("-", "").lower()


def hold(pin, locks):
    asked("hold", key=server.key, pins=[pin], server={"native": NATIVE, "address": "https://localhost:8920", "locks": locks})
    held("whose locks it may take over is answered back", asked("held")["server"].get("locks") == locks, locks)


def opens(name, word, device="other"):
    return bool(server.signed(name, word, device)[1])


def until(done, most=40):
    began = time.time()
    while time.time() - began < most:
        if done():
            return round(time.time() - began, 1)
        time.sleep(0.5)
    return None


def policy(who):
    said = server.user(who)
    return said.get("Policy", {}) if isinstance(said, dict) else {}


def alive(token):
    return server.call("/Users/Me" if NATIVE == "jellyfin" else "/System/Info", token=token)[0] == 200


def the_page():
    secret, interim, who = invited("ana")
    status, title, headers, text = page(secret)
    seen("the page", (status, title))
    held("the page names who it is for, and says it isn't encrypted", status == 200 and 'value="ana"' in text and "not encrypted" in text)
    held("nobody keeps or names its address", headers.get("cache-control") == "no-store" and headers.get("referrer-policy") == "no-referrer")
    before = policy(who)
    chosen = fresh()
    seen("too short", page(secret, "/password", {"password": "short", "again": "short"})[1])
    held("a short password changes nothing", opens("ana", interim))
    said = page(secret, "/password", {"password": chosen, "again": chosen})
    seen("after choosing", said[1])
    held("choosing on the page sets it", opens("ana", chosen) and not opens("ana", interim))
    again = page(secret, "/password", {"password": fresh(), "again": SECRETS[-1]})
    held("the link is used after it", "used already" in again[1], again[1])
    held("the link's form is gone", "<form" not in page(secret)[3])
    until(lambda: policy(who).get("LoginAttemptsBeforeLockout") != -1)
    after = policy(who)
    seen("policy fields that differ after it all", {k: (before.get(k), after.get(k)) for k in sorted(set(before) | set(after)) if before.get(k) != after.get(k)})
    line = http.client.HTTPConnection("127.0.0.1", 8080, timeout=20)
    line.request("GET", "/decline/" + fresh())
    got = line.getresponse()
    held("a link of an older service says whom to ask", got.status == 404 and "ask whoever sent the invitation for a new one" in got.read().decode())
    answers = {page(one)[3] for one in (fresh(), "x", "%2e%2e")}
    held("unknown links are answered one and the same", len(answers) == 1)


def by_contract():
    secret, interim, who = invited("bea")
    chosen = fresh()
    held("a claim over the contract", asked("claim", secret=secret, password=chosen) == "claimed" and opens("bea", chosen))
    held("a second one is told it was used", asked("claim", secret=secret, password=fresh()) == "used" and opens("bea", chosen))


def the_code():
    secret, code, who = invited("cas", code=True)
    time.sleep(12)
    held("a code nobody used still opens", policy(who).get("IsDisabled") is False)
    television = server.signed("cas", code, "television")[1]
    held("the code opens the account", bool(television))
    seen("last sign-in, last activity", [server.user(who).get(k) for k in ("LastLoginDate", "LastActivityDate")])
    took = until(lambda: any(one["account"].replace("-", "") == who.replace("-", "") for one in asked("claims")["codes"]))
    held("its use is seen within fifteen seconds", took is not None and took <= 15, took)
    held("it opens nothing any more", not opens("cas", code))
    held("the television stays signed in", alive(television))
    for _ in range(8):
        opens("cas", "wrong")
    time.sleep(11)
    held("wrong passwords don't sign the television out", alive(television) and policy(who).get("IsDisabled") is False)
    chosen = fresh()
    said = page(secret, "/password", {"password": chosen, "again": chosen})
    held("the link still lets them choose", opens("cas", chosen), said[1])
    held("and the code stays dead", not opens("cas", code))


def after_a_silence():
    """The service reaches no media server for over a minute, and a code is used as soon as it does again."""
    _, code, who = invited("cem", code=True)
    time.sleep(12)
    AWAY.set()
    time.sleep(75)
    held("nothing is known of a server that is away", "the media server does not answer" in open("/tmp/decline.log").read())
    AWAY.clear()
    television = server.signed("cem", code, "television")[1]
    took = until(lambda: any(same(one["account"], who) for one in asked("claims")["codes"]), 90)
    held("a code used right after the server was away ends within fifteen seconds", bool(television) and took is not None and took <= 15, took)
    held("it opens nothing any more either, and the television stays signed in", not opens("cem", code) and alive(television))


def slowly():
    """The server takes half a second over each answer and a look about five: how long a used code goes on opening its account, also while somebody else chooses a password."""
    def ended(who):
        now = policy(who)
        return "InvalidAuthProvider" in str(now.get("AuthenticationProviderId")) or (now.get("LockedOutDate") or 0) > 3_000_000_000_000

    rows = len(TABLE)
    people = [(f"slow{number}", *invited(f"slow{number}", code=True)) for number in range(9)]
    choosing = [(f"beside{number}", invited(f"beside{number}")[0]) for number in range(3)]
    time.sleep(25)
    SLOW[0] = 0.5
    time.sleep(20)
    counted = len(PASSED)
    time.sleep(30)
    look = (len(PASSED) - counted) / 3 * SLOW[0]
    took = []
    for number, (name, _, code, who) in enumerate(people):
        time.sleep(random.uniform(0, 10))
        beside = number % 3 == 2
        if beside:
            _, link = choosing.pop()
            threading.Thread(target=page, args=(link, "/password", {"password": (word := fresh()), "again": word}), daemon=True).start()
            time.sleep(random.uniform(0, 6))
        began = time.time()
        server.signed(name, code, "television")
        until(lambda: ended(who), 60)
        took.append((beside, round(time.time() - began, 1), ended(who)))
    SLOW[0] = 0
    del TABLE[rows:]
    handed()
    seen("seconds one look takes, and of each used code: beside a claim, after how long it ended", (round(look, 1), took))
    held("the look measured is about the five seconds it may take", 4.5 <= look <= 6.5, look)
    held("at half a second an answer a used code ends within fifteen seconds", all(done and seconds <= 15 for _, seconds, done in took), max(seconds for _, seconds, _ in took))


def declined():
    secret, interim, who = invited("dora")
    session = server.signed("dora", interim, "phone")[1]
    said = page(secret, "/decline", {"x": "1"})
    held("a decline is told and recorded", "declined" in said[1].lower() and len(asked("refusals")) == 1, said[1])
    held("the account is off", policy(who).get("IsDisabled") is True and not opens("dora", interim))
    held("its session is over", not alive(session))
    held("choosing afterwards does nothing", asked("claim", secret=secret, password=fresh()) == "not-open" and policy(who).get("IsDisabled") is True)


def guessed():
    secret, interim, who = invited("eva")
    until(lambda: policy(who).get("LoginAttemptsBeforeLockout") == -1 or NATIVE == "emby", 15)
    for _ in range(25):
        opens("eva", "wrong")
    chosen = fresh()
    said = page(secret, "/password", {"password": chosen, "again": chosen})
    held("wrong passwords don't keep them from their link", opens("eva", chosen), said[1])


def let_go():
    secret, interim, who = invited("fay")
    chosen = fresh()
    body = urllib.parse.urlencode({"password": chosen, "again": chosen}).encode()
    line = socket.create_connection(("127.0.0.1", 8080))
    line.sendall(b"POST /invitation/%s/password HTTP/1.1\r\nHost: a\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: %d\r\n\r\n%s" % (secret.encode(), len(body), body))
    time.sleep(0.05)
    line.close()
    held("a browser that lets go leaves a finished claim", until(lambda: any(one["account"].replace("-", "") == who.replace("-", "") and one["finished"] for one in asked("claims")["claims"])) is not None and opens("fay", chosen))


def crowded():
    secret, interim, who = invited("ned")
    held_open = []
    for _ in range(40):
        try:
            line = socket.create_connection(("127.0.0.1", 8080), 2)
            line.sendall(b"POST /invitation/%s/password HTTP/1.1\r\nHost: a\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: 40\r\n\r\n" % secret.encode())
            held_open.append(line)
        except OSError:
            break
    began = time.time()

    def answers():
        try:
            return page(secret)[0] == 200
        except OSError:
            return False
        except http.client.HTTPException:
            return False
    took = until(answers, 60)
    held("forty callers that send nothing keep the page for ten seconds at most", took is not None and time.time() - began < 15, took)
    for line in held_open:
        line.close()


def stopped(service):
    secret, interim, who = invited("gus")
    chosen = fresh()
    body = urllib.parse.urlencode({"password": chosen, "again": chosen}).encode()
    line = socket.create_connection(("127.0.0.1", 8080))
    line.sendall(b"POST /invitation/%s/password HTTP/1.1\r\nHost: a\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: %d\r\n\r\n%s" % (secret.encode(), len(body), body))
    time.sleep(0.05)
    began = time.time()
    service.send_signal(signal.SIGTERM)
    ended = service.wait(60)
    held("a stop waits for a claim that was begun", opens("gus", chosen), (ended, round(time.time() - began, 1)))
    return run()


def came_to(who):
    return next((one["outcome"] for one in asked("lapses") if same(one["account"], who)), None)


def lapsed():
    window = 30
    secret, _, never = invited("hal", window=window)
    used, code, television_of = invited("ivy", code=True, window=window)
    time.sleep(1.2)
    television = server.signed("ivy", code, "television")[1]
    _, at_once, hasty = invited("ivo", code=True, window=window)
    server.signed("ivo", at_once, "television")
    seen("a code used at once: issued, last sign-in", (TABLE[-1]["issued"], server.user(hasty).get("LastLoginDate")))
    _, early, behind = invited("ila", code=True, window=window, ahead=20)
    server.signed("ila", early, "television")
    seen("a code used on a server whose clock runs behind: issued, last sign-in", (TABLE[-1]["issued"], server.user(behind).get("LastLoginDate")))
    hers = server.by_hand("mia", fresh())
    chosen_for_her = whole(hers)
    held("an account made by hand has the choices made for it", chosen_for_her.get("Policy.EnableAllFolders") is False and chosen_for_her.get("Configuration.SubtitleLanguagePreference") == "dut")
    been = server.by_hand("noa", own := fresh())
    held("somebody was in one of them", opens("noa", own))
    beside = server.by_hand("oda", fresh())
    chose, _, theirs = invited("pia", window=window)
    chosen = fresh()
    page(chose, "/password", {"password": chosen, "again": chosen})
    opens("pia", chosen)
    until(lambda: policy(theirs).get("LoginAttemptsBeforeLockout") != -1)
    before = {who: whole(who) for who in (beside, theirs)}
    links = [secret, used]
    for name, who in (("mia", hers), ("noa", been)):
        server.word(who, word := fresh())
        before[who] = whole(who)
        links.append(offered(name, who, word, window=window, keep=True))
    seen("last sign-in, last activity of each reset", [(before[who].get("LastLoginDate"), before[who].get("LastActivityDate")) for who in (hers, been)])
    held("nobody was ever in the one", not any(before[hers].get(one) for one in ("LastLoginDate", "LastActivityDate")))
    until(lambda: all(came_to(who) for who in (never, hers, been, theirs, television_of, hasty, behind)), 150)
    seen("what each came to", {name: came_to(who) for name, who in (("made for it, never used", never), ("made by hand, never used", hers), ("made by hand, used", been), ("chosen in time", theirs), ("its code used", television_of), ("its code used at once", hasty), ("its code used, clock behind", behind))})
    if NATIVE == "jellyfin":
        everybody = server.call("/Users", token=server.key)[1]
        held("one made for its invitation and never used is gone", came_to(never) == "removed" and server.call(f"/Users/{never}", token=server.key)[0] == 404 and not any(same(one["Id"], never) for one in everybody))
    else:
        held("one never used is off, since Emby does not tell that nobody chose a password", came_to(never) == "switched-off" and policy(never).get("IsDisabled") is True)
    for what, who in (("one made by hand and never used", hers), ("one made by hand that somebody was in", been)):
        until(lambda: set(differing(before[who], whole(who))) == {"Policy.IsDisabled"}, 150)
        left = differing(before[who], whole(who))
        held(f"{what} is there, off, and nothing else of it changed", came_to(who) == "switched-off" and left == {"Policy.IsDisabled": (False, True)}, left)
    left = differing(before[theirs], whole(theirs))
    held("one whose link was used in time is untouched", came_to(theirs) == {"left": {"why": "claimed"}} and not left and opens("pia", chosen), left)
    left = differing(before[beside], whole(beside))
    held("one nobody invited is untouched", not left, left)
    held("one whose code was used is left as it is", policy(television_of).get("IsDisabled") is False and alive(television) and not opens("ivy", code))
    for what, name, word, who in (("at once", "ivo", at_once, hasty), ("on a server whose clock runs behind", "ila", early, behind)):
        held(f"one whose code was used {what} is left as it is", came_to(who) == {"left": {"why": "claimed"}} and policy(who).get("IsDisabled") is False and not opens(name, word))
    held("the links are no longer open", all("no longer open" in page(one)[1] for one in links))


def numbered():
    """How many wrong passwords an account that was there before allows, once its invitation came to an end."""
    ended = {}
    for number, called in ((-1, "none"), (7, "seven")):
        for how in ("claimed", "lapsed", "declined"):
            name = f"{how}-{called}"
            who = server.by_hand(name, fresh(), number)
            server.word(who, word := fresh())
            before = whole(who)
            link = offered(name, who, word, window=30 if how == "lapsed" else 7200, keep=True)
            ended[name] = (number, how, who, before, link)
    seen("the numbers before", {name: before.get("Policy.LoginAttemptsBeforeLockout") for name, (_, _, _, before, _) in ended.items()})
    if NATIVE == "jellyfin":
        held("each allows any number while its invitation is open", until(lambda: all(policy(who).get("LoginAttemptsBeforeLockout") == -1 for _, how, who, _, _ in ended.values() if how != "lapsed")) is not None)
    for number, how, who, _, link in ended.values():
        if how == "claimed":
            page(link, "/password", {"password": (chosen := fresh()), "again": chosen})
        elif how == "declined":
            page(link, "/decline", {"x": "1"})
    recent = ("LastLoginDate", "LastActivityDate", "Policy.AuthenticationProviderId" if NATIVE == "emby" else "")

    def there_again(way):
        for name, (number, how, who, before, _) in ended.items():
            if (how == "claimed") != way:
                continue
            off = {} if way else {"Policy.IsDisabled": (False, True)}
            until(lambda: differing(before, whole(who), recent) == off, 400 if way else 90)
            time.sleep(11)
            left = differing(before, whole(who), recent)
            held(f"{name}: the number it had is there again and nothing else changed", left == off, (left, policy(who).get("LoginAttemptsBeforeLockout")))

    there_again(False)
    return lambda: there_again(True)


def taken_up_again():
    """An account that was there, its code used and never finished, offered again."""
    who = server.by_hand("uma", fresh(), 7)
    server.word(who, code := secrets.token_hex(8))
    offered("uma", who, code, code=True, keep=True)
    server.signed("uma", code, "television")
    until(lambda: not opens("uma", code), 30)
    provider = policy(who).get("AuthenticationProviderId")
    seen("while the first is open", (policy(who).get("LoginAttemptsBeforeLockout"), provider))
    TABLE.pop()
    handed()
    time.sleep(12)
    server.policy(who, AuthenticationProviderId="Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider")
    server.word(who, word := fresh())
    link = offered("uma", who, word, keep=True)
    time.sleep(12)
    page(link, "/password", {"password": (chosen := fresh()), "again": chosen})

    def seven():
        until(lambda: policy(who).get("LoginAttemptsBeforeLockout") == 7, 400)
        held("one offered again after an unfinished invitation has the number from before the first", policy(who).get("LoginAttemptsBeforeLockout") == 7 and opens("uma", chosen), policy(who).get("LoginAttemptsBeforeLockout"))

    return seven


def pressing(prefix, callers, most, stubborn):
    """What came of choosing while `callers` sign in with the code, each until it is refused, or on and on where `stubborn`."""
    found, calls = [], 0
    for number in range(most):
        name = f"{prefix}{number}"
        link, code, who = invited(name, code=True)
        going, sessions = threading.Event(), []
        going.set()

        def calling(device):
            while going.is_set():
                token = server.signed(name, code, device)[1]
                if token:
                    sessions.append(token)
                elif not stubborn:
                    return

        threads = [threading.Thread(target=calling, args=(f"caller{one}",)) for one in range(callers)]
        for one in threads:
            one.start()
        time.sleep(0.5 + number % 4)
        said = page(link, "/password", {"password": (chosen := fresh()), "again": chosen})[1]
        time.sleep(1)
        going.clear()
        for one in threads:
            one.join()
        calls += len(sessions)
        status, answer = server.call("/Users/AuthenticateByName", "POST", {"Username": name, "Pw": chosen}, device="other")
        opened = isinstance(answer, dict) and bool(answer.get("AccessToken"))
        took = 0 if opened else until(lambda: opens(name, chosen), 60)
        found.append({"said": said, "status": status, "opens after": took, "code": opens(name, code), "off": policy(who).get("IsDisabled"), "sessions": sum(alive(token) for token in sessions), "gone after": until(lambda: not any(alive(token) for token in sessions), 60)})
    seen(f"{prefix}: sign-ins with the code, and what came of each choice", (calls, found))
    return found


def pressed():
    """Others sign in with the one-time code all the while its person chooses a password."""
    for prefix, callers, most, stubborn in (("press", 3, 20, False), ("harass", 6, 8, True)):
        found = pressing(prefix, callers, most, stubborn)
        held(f"{prefix}: the code opens none any more", not any(one["code"] for one in found))
        late = 25 if stubborn and NATIVE == "emby" else 0
        held(f"{prefix}: no session of the code goes on" + (", or it ends at the next try" if late else ""), all(one["sessions"] == 0 or (late and one["said"] != "Your password is set" and one["gone after"] is not None) for one in found), [(one["sessions"], one["gone after"]) for one in found])
        held(f"{prefix}: what the page says of each is so", all(one["said"] == "Your password is set" or (late and one["said"] == "It is not certain that your password is set") for one in found), [one["said"] for one in found])
        held(f"{prefix}: every account is on afterwards", not any(one["off"] for one in found), [one["off"] for one in found])
        held(f"{prefix}: the chosen password opens every one", all(one["opens after"] is not None and one["opens after"] <= late for one in found), [one["opens after"] for one in found])


def waking():
    """Devices that were quiet for over a minute ask for something while their person chooses a password, and beside it the same change without the check: by an administrator's key, and by the person."""
    def with_devices(name, word):
        return [(server.signed(name, word, device := f"{name}-{one}")[1], device) for one in range(8)]

    people, bare = [], []
    for number in range(10):
        link, code, who = invited(name := f"wake{number}", code=True)
        people.append((name, link, code, with_devices(name, code)))
    for number in range(20):
        who = server.made(name := f"bare{number}", word := fresh())
        bare.append((name, who, word, with_devices(name, word)))
    time.sleep(75)

    def woken(devices, within, act):
        """What `act` answers, each device asking once within `within` seconds of it, before or after it reaches the server."""
        start = threading.Barrier(len(devices) + 1)

        def asks(token, device):
            start.wait()
            time.sleep(random.uniform(0, within))
            server.call("/Sessions/Capabilities/Full", "POST", {}, token=token, device=device)

        threads = [threading.Thread(target=asks, args=one) for one in devices]
        for one in threads:
            one.start()
        start.wait()
        time.sleep(random.uniform(0, within / 2))
        came = act()
        for one in threads:
            one.join()
        time.sleep(1)
        return came

    undone = {"key": 0, "person": 0}
    for number, (name, who, word, devices) in enumerate(bare):
        chosen = fresh()
        if number % 2:
            woken(devices, 0.03, lambda: server.word(who, chosen))
        else:
            own = server.signed(name, word, "choosing")[1]
            woken(devices, 0.03, lambda: server.call(f"/Users/{who}/Password", "POST", {"CurrentPw": word, "NewPw": chosen}, token=own, device="choosing"))
        undone["key" if number % 2 else "person"] += opens(name, word)
    if NATIVE == "jellyfin":
        numbers = []
        for number in range(10):
            who = server.made(name := f"policy{number}", word := fresh())
            numbers.append((who, with_devices(name, word)))
        time.sleep(75)
        back = 0
        for who, devices in numbers:
            woken(devices, 0.03, lambda: server.policy(who, LoginAttemptsBeforeLockout=9))
            back += policy(who).get("LoginAttemptsBeforeLockout") != 9
        seen("a number of wrong passwords, written 10 times by a key, that devices that woke put back", back)
    seen("the old password opened after, of 10 changes by a key and 10 by the person", undone)
    if NATIVE == "jellyfin":
        held("the devices of this case do undo a change that nobody looks after", sum(undone.values()) > 0, undone)
    came = []
    for name, link, code, devices in people:
        said = woken(devices, 0.6, lambda: page(link, "/password", {"password": (chosen := fresh()), "again": chosen})[1])
        came.append((said, opens(name, SECRETS[-1]), opens(name, code)))
    held("a password chosen while quiet devices wake opens every account, and the old one none", all(one == ("Your password is set", True, False) for one in came), came)


def settling():
    """How long wrong passwords lock nothing after a choice: until its person is in, and five minutes at most."""
    number, dates = "LoginAttemptsBeforeLockout", ("LastLoginDate", "LastActivityDate")
    who, words, chose = {}, {}, {}
    for name in ("in", "away", "tried"):
        link, _, who[name] = invited(f"settle-{name}")
        page(link, "/password", {"password": (chosen := fresh()), "again": chosen})
        words[name], chose[name] = chosen, time.time()
    at_first = {name: [server.user(one).get(date) for date in dates] for name, one in who.items()}
    for _ in range(12):
        opens("settle-tried", "wrong")
    held("wrong passwords move no date of a sign-in", [server.user(who["tried"]).get(date) for date in dates] == at_first["tried"], (at_first["tried"], [server.user(who["tried"]).get(date) for date in dates]))
    time.sleep(1)
    held("the one who signs in gets in", opens("settle-in", words["in"]))
    held("and a sign-in moves one", [server.user(who["in"]).get(date) for date in dates] != at_first["in"], (at_first["in"], [server.user(who["in"]).get(date) for date in dates]))
    if NATIVE == "emby":
        return settling_on_emby(who["tried"], words["tried"], chose["tried"])
    back = {}

    def looking():
        while len(back) < 2 and time.time() - chose["away"] < 420:
            for name in ("away", "tried"):
                if name not in back and policy(who[name]).get(number, -1) != -1:
                    back[name] = round(time.time() - chose[name], 1)
            time.sleep(1)

    watch = threading.Thread(target=looking)
    watch.start()
    took = until(lambda: policy(who["in"]).get(number) != -1, 30)
    held("once its person is in, an account has its number again", took is not None, took)
    time.sleep(15)
    held("until then wrong passwords lock nothing", all(policy(who[name]).get(number) == -1 for name in ("away", "tried")))

    def over():
        watch.join()
        for name in ("away", "tried"):
            held(f"{name}: five minutes after the choice the number is there again, and the password opens it", 290 < back.get(name, 0) < 340 and opens(f"settle-{name}", words[name]), back.get(name))

    return over


def settling_on_emby(who, word, chose):
    """Emby has no number to raise: a lock is lifted at the next look, for five minutes after the choice, and stands after."""
    lifted, stood = [], []

    def trying():
        while time.time() - chose < 440 and not stood:
            began = time.time()
            while not policy(who).get("LockedOutDate") and time.time() - began < 30:
                opens("settle-tried", "wrong")
            if not policy(who).get("LockedOutDate"):
                continue
            locked = time.time()
            took = until(lambda: not policy(who).get("LockedOutDate"), 40)
            (stood if took is None else lifted).append((round(locked - chose, 1), took))

    going = threading.Thread(target=trying)
    going.start()

    def over():
        going.join()
        held("within five minutes every lock is lifted within 25 seconds, up to the last", len(lifted) > 5 and all(took <= 25 for _, took in lifted) and 300 < lifted[-1][0], lifted)
        held("and one that comes later stands for the 40 seconds it was looked at", bool(stood) and 300 < stood[0][0] < 360, stood)
        locked = [server.signed("settle-tried", one)[0] for one in (word, "wrong")]
        held("a locked account answers its own password as it does a wrong one, and never that it is wrong", locked == [403, 403], locked)
        time.sleep(max(0, chose + stood[0][0] + 70 - time.time()))
        took = until(lambda: opens("settle-tried", word), 60)
        held("Emby lets it in again by itself, a minute after the lock, and the chosen password opens it", took is not None, (round(time.time() - chose - stood[0][0]), policy(who).get("LockedOutDate")))

    return over


def cut_off():
    """An account whose sessions were being ended as the service stopped: one that is off stays off and is told, until it is switched on by hand."""
    def told():
        try:
            return [one["account"] for one in asked("locks")["locks"]]
        except SystemExit:
            return None

    off, on = [(server.made(f"cut-{word}", fresh()), word) for word in ("off", "on")]
    server.policy(off[0], IsDisabled=True)
    record = CONFIG / "endings.json"
    record.write_text(json.dumps({"format": 1, "accounts": [{"account": who, "name": f"cut-{word}", "at": int(time.time()), "left": False} for who, word in (off, on)]}))
    record.chmod(0o600)
    time.sleep(13)
    held("an account whose ending was cut off stays off and is told, and one that is on is not", policy(off[0]).get("IsDisabled") is True and told() == [off[0]], told())
    server.policy(off[0], IsDisabled=False)
    time.sleep(13)
    held("once it is on again nothing is told", told() is None and not json.loads(record.read_text())["accounts"], told())


def beside():
    """What ends the sessions of one person leaves somebody else on the same device signed in."""
    names = {name: fresh() for name in ("una", "udo")}
    who = {name: server.made(name, word) for name, word in names.items()}
    tokens = {name: server.signed(name, word, "television")[1] for name, word in names.items()}
    own = server.signed("una", names["una"], "choosing")[1]
    status = server.call(f"/Users/{who['una']}/Password", "POST", {"CurrentPw": names["una"], "NewPw": names["una"]}, token=own, device="choosing")[0]
    left = {name: alive(token) for name, token in tokens.items()}
    seen("the same password set once more", (status, left, alive(own)))
    held("the same password set once more ends nobody else's session on that device", left["udo"], left)


def shut(name):
    for _ in range(7):
        opens(name, "wrong")


def locked(pin):
    recent = ("LastLoginDate", "LastActivityDate")
    words = {name: fresh() for name in ("kim", "lou", "pam", "max")}
    who = {name: server.by_hand(name, word) for name, word in words.items()}
    phone = server.signed("kim", words["kim"], "phone")[1]
    before = {name: whole(one) for name, one in who.items()}
    held("nothing is counted against anybody yet", all(one.get("Policy.InvalidLoginAttemptCount") == 0 for one in before.values()))

    def stands(name):
        return next((one["standing"] for one in asked("locks")["locks"] if same(one["account"], who[name])), None)

    shut("pam")
    held("where everybody's may be, a lock is taken over", until(lambda: stands("pam") == "held" and policy(who["pam"]).get("IsDisabled") is False) is not None)
    hold(pin, {"named": {"accounts": [who["kim"], who["lou"]]}})
    shut("max")
    untouched = whole(who["max"])
    held("the server locked the one not named", untouched.get("Policy.IsDisabled") is True, untouched.get("Policy.InvalidLoginAttemptCount"))
    began = time.time()
    shut("kim")
    took = until(lambda: stands("kim") == "held" and policy(who["kim"]).get("IsDisabled") is False)
    held("a lock of a named account is taken over", took is not None, took)
    held("no password opens it meanwhile, and the phone goes on", not opens("kim", words["kim"]) and alive(phone))
    shut("lou")
    until(lambda: policy(who["lou"]).get("IsDisabled") is False)
    server.policy(who["lou"], IsDisabled=True, InvalidLoginAttemptCount=0)
    until(lambda: stands("kim") == "lifted" and stands("pam") == "lifted", 1100)
    for name, what in (("kim", "a named account"), ("pam", "one named no longer")):
        left = differing(before[name], whole(who[name]), recent)
        held(f"after its time {what} is as it was before the lock", stands(name) == "lifted" and not left, (left, round(time.time() - began)))
        held(f"and its own password opens {name}'s again", opens(name, words[name]))
    left = differing(untouched, whole(who["max"]))
    held("nothing was written to the one not named", not left and stands("max") is None, left)
    until(lambda: stands("lou") == "left-off", 60)
    held("one switched off meanwhile stays off", policy(who["lou"]).get("IsDisabled") is True, stands("lou"))


def never_locked():
    """Jellyfin 10.11.11 counts wrong passwords and locks nobody for them."""
    who = server.by_hand("kim", word := fresh())
    phone = server.signed("kim", word, "phone")[1]
    before = whole(who)
    shut("kim")
    time.sleep(12)
    left = differing(before, whole(who), ("LastLoginDate", "LastActivityDate"))
    held("the server counts wrong passwords and locks nobody, and nothing is written", before.get("Policy.LoginAttemptsBeforeLockout") == 5 and left == {"Policy.InvalidLoginAttemptCount": (0, 7)}, left)
    held("no lock is told, the phone goes on and the password opens", not asked("locks")["locks"] and alive(phone) and opens("kim", word))


def main():
    started(IMAGE)
    seen("version", server.answers().get("Version"))
    server.first_run("owner", fresh())
    pin = forwarded()
    CONFIG.mkdir()
    (CONFIG / "lemonfiber.key").write_text(KEY)
    service = run()
    hold(pin, "everybody")
    for case in (the_page, by_contract, the_code, after_a_silence, slowly, declined, guessed, let_go, crowded):
        try:
            case()
        except Exception as why:
            held(case.__name__, False, repr(why))
    service = stopped(service)
    only = {"pressed": pressed}.get(sys.argv[3]) if len(sys.argv) > 3 else None
    later, cases = [], (only,) if only else {"10.11.11": (pressed, waking, settling, beside, lapsed, numbered, taken_up_again, never_locked), "12.4": (pressed, waking, settling, beside, lapsed, numbered, taken_up_again, lambda: locked(pin)), "emby": (pressed, waking, settling, beside, lapsed, numbered, cut_off)}[KIND]
    for case in cases:
        try:
            later.append(case())
        except Exception as why:
            held("a case that ran to its end", False, repr(why))
    for case in filter(callable, later):
        try:
            case()
        except Exception as why:
            held("a case that ran to its end", False, repr(why))
    LOG.flush()
    said = open("/tmp/decline.log").read()
    print("--- the service's own log\n" + said[-4000:] if not any(one in said for one in SECRETS + [server.key, KEY]) else "--- the log holds a secret and isn't shown", flush=True)
    held("no secret, password, code or key is in its log", not any(one in said for one in SECRETS + [server.key, KEY]))
    kept = {one.name: one.read_text() for one in CONFIG.iterdir() if one.name not in ("jellyfin.key", "lemonfiber.key")}
    held("nothing it stores holds one", not any(one in text for text in kept.values() for one in SECRETS + [server.key]), sorted(kept))
    held("what it stores is its own alone", all(one.stat().st_mode & 0o077 == 0 for one in CONFIG.iterdir() if one.name != "lemonfiber.key"))
    service.terminate()
    raise SystemExit(f"FAILED: {FAILED}" if FAILED else 0)


main()
