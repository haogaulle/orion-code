"""Offline adapter contract checks. Run with python -m unittest discover plugins/im."""
from pathlib import Path
import json
import os
import subprocess
import sys
import tempfile
import unittest

from bridge import DeliveryError, frame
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
        self.assertEqual(adapter.send(dict(ROUTE, chatId="7"), "choose", [{"handle": "abc", "label": "A"}]), "73")
        self.assertEqual(calls[0][1]["reply_markup"]["inline_keyboard"][0][0]["callback_data"], "abc")

        for route in (dict(ROUTE, chatType="group", chatId="-7"), dict(ROUTE, chatId="-7")):
            with self.assertRaises(DeliveryError):
                adapter.send(route, "blocked", [])
        self.assertEqual(len(calls), 1)

    def test_stdio_delivery_and_ack(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = dict(os.environ, HOME=tmp, USERPROFILE=tmp, PYTHONUTF8="1", OC_INSTALLATION_ID=INSTANCE)
            root = Path(tmp) / ".orion-code" / "mock" / INSTANCE
            root.mkdir(parents=True)
            (root / "1.in").write_text("@group /oc new inspect", encoding="utf8")
            (root / "2.in").write_text("/oc pair abcdef", encoding="utf8")
            with subprocess.Popen([sys.executable, str(ROOT / "mock.py")], env=env,
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf8") as proc:
                try:
                    def read():
                        event = json.loads(proc.stdout.readline())
                        self.assertEqual(event["installationId"], INSTANCE)
                        return event

                    def send(kind, **body):
                        print(json.dumps(frame(INSTANCE, kind, body, "host1")), file=proc.stdin, flush=True)

                    hello = read()
                    self.assertEqual(hello["type"], "plugin.hello")
                    self.assertEqual(hello["body"]["features"], [])
                    send("host.welcome", features=["groups", "group_control"], maxTextBytes=4096)
                    event = read()
                    self.assertEqual(event["body"]["text"], "/oc pair abcdef")
                    self.assertEqual(event["body"]["route"], ROUTE)
                    self.assertNotIn("mentioned", event["body"])
                    send("event.ack", forId=event["id"], status="accepted")
                    send("message.send", route=ROUTE, text="任务 T1")
                    delivered = read()
                    self.assertEqual(delivered["type"], "delivery.ok")
                    send("message.send", route=ROUTE, text="任务 T1")
                    self.assertEqual(delivered["body"], read()["body"])
                    send("message.send", route=dict(ROUTE, chatType="group"), text="blocked")
                    self.assertEqual(read()["body"]["code"], "forbidden")
                    self.assertEqual((root / "messages.jsonl").read_text(encoding="utf8").splitlines(), ['"任务 T1"'])
                finally:
                    proc.terminate()
                    proc.wait(timeout=5)

    def test_telegram_group_mentions(self):
        msg = {"message_id": 8, "chat": {"type": "supergroup", "id": -9},
               "from": {"id": 42, "is_bot": False}, "text": "/oc@MyBot inbox"}
        for text in ["/oc@MyBot inbox", "@MyBot /oc pair abcdef", "/oc inbox"]:
            self.assertIsNone(inbound({"message": dict(msg, text=text)}, "bot1"))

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
        self.assertIsNone(group)

    def test_slack_delivery_offline(self):
        from unittest.mock import Mock
        from slack_adapter import Slack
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
            adapter.send(dict(route, chatType="group", chatId="C7"), "task", [])
        self.assertEqual(adapter.web.chat_postMessage.call_count, 1)
