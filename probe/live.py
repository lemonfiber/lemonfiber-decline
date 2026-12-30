"""The personal link on a real media server: the page, the code, a decline, a lapse, a lost browser and a lock."""
import base64, hashlib, hmac, http.client, json, os, pathlib, re, secrets, signal, socket, ssl, subprocess, sys, threading, time, urllib.parse
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305
from server import EMBY, JELLYFIN_10, JELLYFIN_12, Server, docker, seen, started

KIND = sys.argv[1]
IMAGE, NATIVE = {"10.11.11": (JELLYFIN_10, "jellyfin"), "12.4": (JELLYFIN_12, "jellyfin"), "emby": (EMBY, "emby")}[KIND]
CONFIG, KEY, WRONG, SECRETS = pathlib.Path("/tmp/decline"), secrets.token_urlsafe(32), [], []
LOG, FAILED, TABLE = open("/tmp/decline.log", "w"), [], []
server = Server(NATIVE)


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

    def carried(one, other):
        try:
            while part := one.recv(65536):
                other.sendall(part)
        except OSError:
            pass
        for end in (one, other):
            try:
                end.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def met(plain):
        try:
            inside = context.wrap_socket(plain, server_side=True)
            outside = socket.create_connection(("127.0.0.1", 18096))
        except OSError:
            return
        threading.Thread(target=carried, args=(inside, outside), daemon=True).start()
        carried(outside, inside)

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


def invited(name, code=False, window=7200, back=0):
    secret, word = fresh(), secrets.token_hex(8) if code else fresh()
    SECRETS.append(word)
    who = server.made(name, word)
    time.sleep(1.2)
    issued = int(time.time()) - back
    TABLE.append({"token": hashlib.sha256(secret.encode()).hexdigest(), "account": who, "name": name, "issued": issued, "lapses": issued + back + window, "sealed": sealed(secret, who, issued, word), "code": code})
    handed()
    return secret, word, who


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
    after = policy(who)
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


def lapsed():
    secret, interim, who = invited("hal", window=20)
    used, code, whose = invited("ivy", code=True, window=20)
    offered = server.made("jan", interim)
    server.signed("jan", interim)
    time.sleep(1.2)
    issued, link = int(time.time()), fresh()
    TABLE.append({"token": hashlib.sha256(link.encode()).hexdigest(), "account": offered, "name": "jan", "issued": issued, "lapses": issued + 20, "sealed": sealed(link, offered, issued, interim), "code": False})
    handed()
    television = server.signed("ivy", code, "television")[1]
    until(lambda: len(asked("lapses")) >= 3, 60)
    seen("what the lapses came to", [(one.get("name"), one.get("outcome")) for one in asked("lapses")])
    held("nobody ever came: it is gone", server.call(f"/Users/{who}", token=server.key)[0] in (400, 404) if NATIVE == "jellyfin" else policy(who).get("IsDisabled") is not False, server.call(f"/Users/{who}", token=server.key)[0])
    held("offered again and not taken up: off and kept", policy(offered).get("IsDisabled") is True)
    held("the code was used: left as it is", policy(whose).get("IsDisabled") is False and alive(television) and not opens("ivy", code))
    held("the links are no longer open", all("no longer open" in page(one)[1] for one in (secret, used, link)))


def locked():
    who = server.made("kim", interim := fresh())
    server.policy(who, LoginAttemptsBeforeLockout=5)
    phone = server.signed("kim", interim, "phone")[1]
    for _ in range(7):
        opens("kim", "wrong")
    began = time.time()
    seen("locked by the server", policy(who).get("IsDisabled"))
    took = until(lambda: any(one["account"].replace("-", "") == who.replace("-", "") for one in asked("locks")["locks"]))
    held("a lock is taken over", took is not None and policy(who).get("IsDisabled") is False, took)
    held("no password opens it meanwhile, and the phone goes on", not opens("kim", interim) and alive(phone))
    off = server.made("lou", word := fresh())
    server.policy(off, LoginAttemptsBeforeLockout=5)
    for _ in range(7):
        opens("lou", "wrong")
    until(lambda: policy(off).get("IsDisabled") is False)
    server.policy(off, IsDisabled=True, InvalidLoginAttemptCount=0)
    until(lambda: opens("kim", interim), 1000)
    held("after a quarter of an hour the right one opens it", opens("kim", interim), round(time.time() - began))
    time.sleep(40)
    held("one switched off meanwhile stays off", policy(off).get("IsDisabled") is True, [(one["name"], one["standing"]) for one in asked("locks")["locks"]])


def main():
    started(IMAGE)
    seen("version", server.answers().get("Version"))
    server.first_run("owner", fresh())
    pin = forwarded()
    CONFIG.mkdir()
    (CONFIG / "lemonfiber.key").write_text(KEY)
    service = run()
    asked("hold", key=server.key, pins=[pin], server={"native": NATIVE, "address": "https://localhost:8920"})
    for case in (the_page, by_contract, the_code, declined, guessed, let_go, crowded):
        try:
            case()
        except Exception as why:
            held(case.__name__, False, repr(why))
    service = stopped(service)
    lapsed()
    KIND == "12.4" and locked()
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
