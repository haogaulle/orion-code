"""Small, OC IM v1 adapter runner. No OC paths or commands required."""
import json
import os
import sys
import threading
import uuid


def frame(installation, kind, body, event=None):
    return dict(v=1, type=kind, installationId=installation, id=event or uuid.uuid4().hex, body=body)


class DeliveryError(Exception):
    def __init__(self, code="delivery_unknown", delay=5000):
        self.code, self.delay = code, delay


def run(adapter):
    installation = os.environ["OC_INSTALLATION_ID"]
    lock = threading.Lock()
    pending = {}
    delivered = {}

    def emit(kind, body, event=None):
        with lock:
            print(json.dumps(frame(installation, kind, body, event), ensure_ascii=False), flush=True)

    emit("plugin.hello", dict(pluginId=adapter.name, pluginVersion="1.0", features=getattr(adapter, 'features', []), maxTextBytes=4096))
    welcome = json.loads(sys.stdin.readline())
    if (welcome["type"], welcome["v"], welcome["installationId"]) != ("host.welcome", 1, installation):
        return

    enabled = set(welcome["body"].get("features", [])) & set(getattr(adapter, "features", []))

    def receive(event, body, kind='message.received'):
        if body.get("route", {}).get("chatType") == "group":
            if "groups" not in enabled:
                return
            if "group_control" not in enabled and body.get("text", "").startswith(("/oc new ", "/oc ask ")):
                return
        # Do not move the platform cursor until OC commits the event.
        done = threading.Event()
        pending[event] = done
        try:
            while not done.is_set():
                emit(kind, body, event)
                done.wait(30)
        finally:
            pending.pop(event, None)

    def poll():
        try:
            adapter.poll(receive)
        except Exception:
            # An exception may contain a platform URL or private content.
            os._exit(1)

    threading.Thread(target=poll, daemon=True).start()
    for line in sys.stdin:
        msg = json.loads(line)
        if msg["installationId"] != installation or msg["v"] != 1:
            return
        body, kind = msg["body"], msg["type"]
        if kind in ("event.ack", "event.error"):
            if kind == "event.error" and body["code"] in ("busy", "unavailable", "rate_limited"):
                continue
            done = pending.get(body["forId"])
            if done:
                done.set()
        elif kind == "message.send":
            key = msg["id"]
            try:
                if key not in delivered:
                    delivered[key] = adapter.send(body["route"], body["text"], body.get("actions", []))
                emit("delivery.ok", dict(forId=key, messageId=delivered[key]))
                if len(delivered) > 2048:
                    delivered.pop(next(iter(delivered)))
            except DeliveryError as exc:
                emit("event.error", dict(forId=key, code=exc.code, retryAfterMs=exc.delay))
