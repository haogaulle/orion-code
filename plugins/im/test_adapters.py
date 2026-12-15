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

    def test_group_control_requires_welcome_and_replies_to_original_group(self):
        for features in (["groups"], ["groups", "group_control"]):
            with self.subTest(features=features), tempfile.TemporaryDirectory() as tmp:
                env = dict(os.environ, HOME=tmp, USERPROFILE=tmp, PYTHONUTF8="1", OC_INSTALLATION_ID=INSTANCE)
                root = Path(tmp) / ".orion-code" / "mock" / INSTANCE
                root.mkdir(parents=True)
                (root / "1.in").write_text("@group /oc new inspect", encoding="utf8")
                (root / "2.in").write_text("@group /oc inbox", encoding="utf8")
                with subprocess.Popen([sys.executable, str(ROOT / "mock.py")], env=env, stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, text=True, encoding="utf8") as proc:
                    try:
                        def emit(kind, **body):
                            print(json.dumps(frame(INSTANCE, kind, body)), file=proc.stdin, flush=True)

                        hello = json.loads(proc.stdout.readline())
                        self.assertIn("group_control", hello["body"]["features"])
                        emit("host.welcome", features=features, maxTextBytes=4096)
                        if "group_control" in features:
                            event = json.loads(proc.stdout.readline())
                            self.assertEqual(event["body"]["text"], "/oc new inspect")
                            self.assertTrue(event["body"]["mentioned"])
                            emit("event.ack", forId=event["id"], status="accepted")
                        inbox = json.loads(proc.stdout.readline())
                        self.assertEqual(inbox["body"]["text"], "/oc inbox")
                        self.assertEqual(inbox["body"]["route"]["chatType"], "group")
                        emit("event.ack", forId=inbox["id"], status="accepted")
                        emit("message.send", route=inbox["body"]["route"], text="T1 · 执行中")
                        self.assertEqual(json.loads(proc.stdout.readline())["type"], "delivery.ok")
                        self.assertEqual(json.loads((root / "messages.jsonl").read_text(encoding="utf8")), "[群] T1 · 执行中")
                    finally:
                        proc.terminate()
                        proc.wait(timeout=5)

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

    def test_telegram_group_mentions(self):
        msg = {"message_id": 8, "chat": {"type": "supergroup", "id": -9},
               "from": {"id": 42, "is_bot": False}, "text": "/oc@MyBot inbox"}
        body = inbound({"message": msg}, "bot1", "mybot")
        self.assertEqual((body["route"]["chatType"], body["text"], body["mentioned"]), ("group", "/oc inbox", True))
        for text in ["@other /oc inbox", "/oc inbox", "@mybot2 /oc inbox"]:
            self.assertIsNone(inbound({"message": dict(msg, text=text)}, "bot1", "mybot"))

    def test_slack_routes(self):
        from slack_adapter import inbound as parse
        msg = dict(ts="9.8", type="message", channel="D9", channel_type="im", user="U7", text="oc inbox")

        def event(**kwargs):
            return dict(team_id="T1", event_id="Ev1", event=dict(msg, **kwargs))

        dm = parse(event(), "T1", "U1")
        self.assertEqual(dm["route"], dict(chatType="direct", tenantId="T1:U1", chatId="D9"))
        self.assertEqual(dm["text"], "/oc inbox")
        self.assertIsNone(parse(event(), "T2", "U1"))
        for change in [dict(user="U1"), dict(bot_id="B"), dict(subtype="message_changed"),
                       dict(channel="G2"), dict(type="app_mention", channel="C7", text="<@other> oc inbox")]:
            self.assertIsNone(parse(event(**change), "T1", "U1"))
        group = parse(event(type="app_mention", channel="C7", text="<@U1> oc inbox"), "T1", "U1")
        self.assertTrue(group["mentioned"])
        self.assertEqual((group["route"]["chatType"], group["text"]), ("group", "/oc inbox"))

    def test_slack_delivery_offline(self):
        from unittest.mock import Mock
        from slack_adapter import Slack
        from bridge import DeliveryError
        try:
            import slack_sdk
        except ImportError:
            self.skipTest("requires slack_sdk")
        adapter = Slack.__new__(Slack)
        adapter.team, adapter.bot, adapter.web = "T1", "U1", Mock()
        adapter.web.chat_postMessage.return_value = {"ts": "9.7"}
        route = dict(tenantId="T1:U1", chatId="D9", chatType="direct")
        self.assertEqual(adapter.send(route, "task", []), "9.7")
        self.assertFalse(adapter.web.chat_postMessage.call_args.kwargs["mrkdwn"])
        with self.assertRaises(DeliveryError):
            adapter.send(dict(route, chatType="group"), "task", [])
        self.assertEqual(adapter.web.chat_postMessage.call_count, 1)
