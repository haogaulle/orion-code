"""Offline adapter contract checks. Run with python -m unittest discover plugins/im."""
from pathlib import Path
import json
import os
import subprocess
import sys
import tempfile
import unittest

from bridge import frame
from telegram import Telegram, inbound

ROOT = Path(__file__).resolve().parent
INSTANCE = "b" * 32
ROUTE = {"tenantId": "local", "chatId": "demo", "chatType": "direct"}


class AdapterTest(unittest.TestCase):
    def test_telegram_filters_and_identity(self):
        msg = {"message_id": 18, "chat": {"type": "private", "id": 7},
               "from": {"id": 7, "is_bot": False}, "text": "/oc inbox"}
        body = inbound({"message": msg}, "bot1")
        self.assertEqual((body["route"]["tenantId"], body["senderId"]), ("bot1", "7"))
        for change in [{"chat": {"type": "group", "id": 7}}, {"from": {"id": 8, "is_bot": False}},
                       {"from": {"id": 7, "is_bot": True}}, {"forward_origin": {}}, {"text": ""}]:
            self.assertIsNone(inbound({"message": dict(msg, **change)}, "bot1"))

    def test_telegram_actions_offline(self):
        adapter = Telegram.__new__(Telegram)
        adapter.tenant = "local"
        calls = []

        def call(method, **params):
            calls.append((method, params))
            return {"message_id": 73}

        adapter.call = call
        self.assertEqual(adapter.send(ROUTE, "choose", [{"handle": "abc", "label": "A"}]), "73")
        self.assertEqual(calls[0][1]["reply_markup"]["inline_keyboard"][0][0]["callback_data"], "abc")

    def test_stdio_delivery_and_ack(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = dict(os.environ, HOME=tmp, USERPROFILE=tmp, PYTHONUTF8="1", OC_INSTALLATION_ID=INSTANCE)
            root = Path(tmp) / ".orion-code" / "mock" / INSTANCE
            root.mkdir(parents=True)
            (root / "1.in").write_text("/oc inbox", encoding="utf8")
            with subprocess.Popen([sys.executable, str(ROOT / "mock.py")], env=env,
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf8") as proc:
                try:
                    def read():
                        event = json.loads(proc.stdout.readline())
                        self.assertEqual(event["installationId"], INSTANCE)
                        return event

                    def send(kind, **body):
                        print(json.dumps(frame(INSTANCE, kind, body, "host1")), file=proc.stdin, flush=True)

                    self.assertEqual(read()["type"], "plugin.hello")
                    send("host.welcome", features=[], maxTextBytes=4096)
                    event = read()
                    self.assertEqual(event["body"]["text"], "/oc inbox")
                    send("event.ack", forId=event["id"], status="accepted")
                    send("message.send", route=ROUTE, text="任务 T1")
                    delivered = read()
                    self.assertEqual(delivered["type"], "delivery.ok")
                    send("message.send", route=ROUTE, text="任务 T1")
                    self.assertEqual(delivered["body"], read()["body"])
                    self.assertEqual((root / "messages.jsonl").read_text(encoding="utf8").splitlines(), ['"任务 T1"'])
                finally:
                    proc.terminate()
                    proc.wait(timeout=5)
