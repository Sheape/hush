#!/usr/bin/env python3
"""A stand-in for `opencode serve`. The text of a prompt says how it behaves."""
import base64, itertools, json, os, queue, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

OLD = os.environ.get("FAKE_OLD")
if OLD and "--stdio" in sys.argv:
    print("USAGE\n  opencode serve [flags]\n\nERROR\n  Unrecognized flag: --stdio in command opencode serve")
    sys.exit(1)

ROOT, CHILD = "ses_root", "ses_child"
LOGIN = "Basic " + base64.b64encode(("opencode:" + os.environ["OPENCODE_PASSWORD"]).encode()).decode()
count = itertools.count(100)
listeners, active, messages, lock = [], set(), [], threading.RLock()
woken = []  # Reports of stopped subagents that the root has yet to start on.
held = []  # What to do when the next prompt comes, before taking it.
QUIRKS = os.environ.get("FAKE_QUIRKS", "")
log = open(os.environ["FAKE_LOG"], "a")


def send(kind, session=ROOT, **data):
    """Events are about a session unless the name starts with a slash."""
    kind = kind[1:] if kind[0] == "/" else "session." + kind
    for l in list(listeners):
        l.put({"type": kind, "data": {"sessionID": session, **data}})


def start(session=ROOT):
    active.add(session)
    send("execution.started", session)


def end(how="succeeded", session=ROOT, **data):
    if session in active:
        active.discard(session)
        send("execution." + how, session, **data)


def say(text, message="msg_1"):
    send("text.started", assistantMessageID=message, ordinal=0)
    send("text.delta", assistantMessageID=message, ordinal=0, delta=text)
    send("text.ended", assistantMessageID=message, ordinal=0, text=text)


def shell(session=ROOT):
    at = {"assistantMessageID": "msg_1", "id": "call_1"}
    send("tool.input.started", session, name="shell", **at)
    send("tool.called", session, input={"command": "git status && ls"}, **at)
    send("/permission.asked", session, id="per_1", action="shell", resources=["git status", "ls"],
         save=["git *"], source={"type": "tool", "messageID": "msg_1", "id": "call_1"})


def behave(text, message):
    with lock:
        send("inbox.enqueued", inboxID=message, item={"type": "user"})
        start()
        while woken:
            send("inbox.delivered", inboxID=woken.pop())
        send("inbox.delivered", inboxID=message)
    if text == "hello":
        say("hi")
        end()
    elif text == "ask":
        shell()
    elif text == "form":
        fields = [{"key": "q0", "type": "string", "title": "T", "description": "Which?", "custom": True,
                   "options": [{"value": "v1", "label": "One"}, {"value": "v2", "label": "Two"}]}]
        for l in list(listeners):
            l.put({"type": "form.created", "data": {"form": {"id": "frm_1", "sessionID": ROOT, "fields": fields}}})
    elif text == "crash":
        send("text.started", assistantMessageID="msg_1", ordinal=0)
        send("text.delta", assistantMessageID="msg_1", ordinal=0, delta="partial")
        time.sleep(0.2)
        print("out of cheese", file=sys.stderr, flush=True)
        os._exit(7)
    elif text == "flood":
        send("text.started", assistantMessageID="msg_1", ordinal=0)
        for n in range(20000):
            send("text.delta", assistantMessageID="msg_1", ordinal=0, delta="x")
        end()
    elif text == "drop":
        send("text.started", assistantMessageID="msg_1", ordinal=0)
        send("text.delta", assistantMessageID="msg_1", ordinal=0, delta="first")
        messages.append({"id": "msg_1", "type": "assistant", "time": {"completed": 1},
                         "model": {"providerID": "acme", "id": "m1"},
                         "tokens": {"input": 5, "output": 1, "reasoning": 0, "cache": {"read": 0, "write": 0}},
                         "content": [{"type": "text", "text": "first and last"}]})
        active.discard(ROOT)
        for l in list(listeners):
            l.put(None)
    elif text == "child":
        send("created", CHILD, parentID=ROOT, title="Look around", agent="explore")
        start(CHILD)
        if "background" in QUIRKS:
            end()
    elif text == "stranger":
        shell("ses_other")
        end()
    # Anything else hangs.


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def reply(self, status, body=None):
        out = b"" if body is None else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    def events(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        mine = queue.Queue()
        mine.put({"type": "server.connected", "data": {}})
        listeners.append(mine)
        while (event := mine.get()) is not None:
            self.wfile.write(b"data: " + json.dumps(event).encode() + b"\n\n")
            self.wfile.flush()
            if mine.empty():
                with open(os.environ["FAKE_LOG"] + ".idle", "w") as f:
                    f.write(str(event["type"]))
        listeners.remove(mine)
        self.close_connection = True

    def interrupt(self, session):
        running = session in active and "deaf" not in QUIRKS
        self.reply(200, {"interrupted": running})
        if not running:
            return
        end("interrupted", session, reason="user")
        if session == CHILD and ROOT not in active:
            if "crossed" in QUIRKS:
                return held.append(self.wake)
            self.wake()

    def wake(self):
        send("inbox.enqueued", inboxID="msg_8",
             item={"type": "synthetic", "payload": {"metadata": {"childID": CHILD}}})
        if "slow" in QUIRKS:
            return woken.append("msg_8")
        start()
        if "crossed" in QUIRKS:
            return end("interrupted", reason="user")
        send("step.started", assistantMessageID="msg_9", model={"providerID": "acme", "id": "m1"})

    def handle_any(self):
        size = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(size)) if size else None
        path = self.path.split("?")[0]
        if self.headers.get("Authorization") != LOGIN:
            return self.reply(401, {"_tag": "UnauthorizedError"})
        if self.command != "GET":
            with lock:
                log.write(json.dumps([self.command, self.path, body]) + "\n")
                log.flush()
        if path == "/api/event":
            return self.events()
        if path == "/api/info":
            return self.reply(200, {"version": "2.9.9"})
        if path == "/api/session/active":
            return self.reply(200, {"data": {s: {"type": "running"} for s in active}})
        lists = {
            "/api/agent": [
                {"id": a, "permissions": [{"action": "*", "resource": "*", "effect": "allow"}] + (
                    [{"action": "edit", "resource": "*", "effect": "deny"}] if a != "build" else [])}
                for a in ["build", "plan", "explore"]],
            "/api/model": [{"id": "m1", "providerID": p, "name": "M1", "variants": [{"id": "low"}],
                            "limit": {"context": 1000}} for p in ["acme", "anthropic", "claude-agent"]],
            "/api/model/default": {"id": "m1", "providerID": "acme"},
            "/api/integration": [{"id": "anthropic", "connections": [{"type": "credential", "method": "oauth"}]}],
            "/api/plugin": [],
            "/api/mcp": [{"name": "hush", "status": {"status": "connected"}},
                         {"name": "bad", "status": {"status": "failed", "error": "no such program"}}],
        }
        if path in lists:
            return self.reply(200, {"data": lists[path]})
        if path.endswith("/model") and body["model"]["id"] == "refused":
            return self.reply(400, {"_tag": "InvalidRequestError"})
        if path.endswith("/model") and body["model"]["id"] == "lost":
            self.close_connection = True
            return
        if path.endswith("/prompt"):
            if body["text"] == "refuse":
                return self.reply(404, {"_tag": "LocationNotFoundError"})
            while held:
                held.pop()()
            message = f"msg_{next(count)}"
            self.reply(200, {"data": {"id": message}})
            return threading.Thread(target=behave, args=(body["text"], message), daemon=True).start()
        if path.endswith("/interrupt"):
            with lock:
                return self.interrupt(path.split("/")[3])
        if "/permission/" in path:
            self.reply(204)
            session = path.split("/")[3]
            send("/permission.replied", session, requestID="per_1", reply=body["decision"])
            at = {"assistantMessageID": "msg_1", "id": "call_1"}
            if body["decision"] == "reject":
                send("tool.failed", session, error={"type": "permission.rejected", "message": body["message"]}, **at)
            else:
                send("tool.success", session, content=[{"type": "text", "text": "clean"}], metadata={"exit": 0}, **at)
            return end(session=session) if session == ROOT else None
        if "/form/" in path:
            self.reply(204)
            kind = "form.replied" if self.command == "POST" else "form.cancelled"
            send("/" + kind, id="frm_1")
            return end()
        if path.endswith("/message"):
            return self.reply(200, {"data": messages})
        if path.endswith("/permission") or path.endswith("/form"):
            return self.reply(200, {"data": []})
        if path == "/api/session/ses_gone":
            return self.reply(404, {"_tag": "SessionNotFoundError"})
        if path.startswith("/api/session"):
            known = {"id": ROOT, "outcome": "succeeded", "model": {"providerID": "acme", "id": "m1"},
                     "location": {"directory": os.getcwd()}}
            return self.reply(200, {"data": known})
        self.reply(404, {"_tag": "NotFound"})

    do_GET = do_POST = do_PATCH = do_DELETE = handle_any


server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
server.daemon_threads = True
url = "http://127.0.0.1:%d" % server.server_port
print("server listening on " + url if OLD else json.dumps({"url": url}), flush=True)
threading.Thread(target=server.serve_forever, daemon=True).start()
if OLD:
    time.sleep(600)
sys.stdin.read()
