"""Direct chats and explicitly addressed groups. Run 'python telegram.py configure' once before connecting."""
import getpass
import json
import sys
import time
import urllib.error
import urllib.request

from bridge import DeliveryError, run

SERVICE = "orion-code.telegram"


def inbound(update, tenant, username=""):
    message = update.get("message", {})
    chat = message.get("chat", {})
    sender = message.get("from", {})
    text = message.get("text", "")
    group = chat.get("type") in ("group", "supergroup")
    if (sender.get("is_bot", True) or not text.strip() or "forward_origin" in message
            or "sender_chat" in message or not chat.get("id") or not sender.get("id")):
        return None
    if group:
        first, _, rest = text.strip().partition(" ")
        mention = "@" + username.lower()
        if not username or first.lower() not in (mention, "/oc" + mention) or not rest.strip():
            return None
        text = ("/oc " if first.startswith("/") else "") + rest.strip()
    elif chat.get("type") != "private" or chat["id"] != sender["id"]:
        return None
    return dict(route=dict(tenantId=tenant, chatType="group" if group else "direct", chatId=str(chat["id"])),
                senderId=str(sender["id"]), messageId=str(message["message_id"]), text=text, mentioned=group)


class Telegram:
    name = "telegram"
    features = ["actions", "groups"]

    def __init__(self, token):
        self.url = "https://api.telegram.org/bot" + token + "/"
        me = self.call("getMe")
        self.tenant, self.username = str(me["id"]), me["username"]

    def call(self, method, **params):
        req = urllib.request.Request(self.url + method, data=json.dumps(params).encode(),
                                     headers={"Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=35) as response:
                result = json.load(response)
            if not result.get("ok"):
                raise DeliveryError()
            return result["result"]
        except urllib.error.HTTPError as exc:
            if exc.code == 429:
                seconds = json.load(exc).get("parameters", {}).get("retry_after", 5)
                raise DeliveryError("rate_limited", min(86400000, max(1000, int(seconds)*1000))) from None
            if exc.code in (400, 401, 403, 409):
                raise DeliveryError("forbidden") from None
            raise DeliveryError() from None
        except (OSError, ValueError):
            raise DeliveryError() from None

    def poll(self, receive):
        offset = 0
        while True:
            try:
                batch = self.call("getUpdates", offset=offset, timeout=20, allowed_updates=["message", "callback_query"])
            except DeliveryError as exc:
                if exc.code == "forbidden":
                    raise
                time.sleep(exc.delay / 1000)
                continue
            for update in batch:
                event = f"{self.tenant}-{update['update_id']}"
                tap = update.get("callback_query")
                if tap:
                    try:
                        self.call("answerCallbackQuery", callback_query_id=tap["id"])
                    except DeliveryError:
                        pass
                    msg = tap.get("message", {})
                    chat, user = msg.get("chat", {}), tap.get("from", {})
                    if (chat.get("type") == "private" and chat.get("id") == user.get("id")
                            and not user.get("is_bot", True) and tap.get("data")):
                        receive(event, dict(route=dict(tenantId=self.tenant, chatType="direct", chatId=str(chat["id"])),
                                            senderId=str(user["id"]), messageId=str(msg["message_id"]),
                                            handle=tap["data"]), "interaction.received")
                else:
                    body = inbound(update, self.tenant, self.username)
                    if body:
                        receive(event, body)
                offset = update["update_id"] + 1

    def send(self, route, text, actions):
        if (route["tenantId"] != self.tenant or route["chatType"] not in ("direct", "group")
                or (route["chatType"] == "group" and actions)):
            raise DeliveryError("forbidden")
        options = {}
        if actions:
            options["reply_markup"] = {"inline_keyboard": [
                [{"text": a["label"], "callback_data": a["handle"]}] for a in actions]}
        return str(self.call("sendMessage", chat_id=route["chatId"], text=text, **options,
                             link_preview_options={"is_disabled": True})["message_id"])


if __name__ == "__main__":
    import keyring
    if sys.argv[1:] == ["configure"]:
        token = getpass.getpass("Telegram Bot token: ").strip()
        if not token:
            sys.exit(1)
        keyring.set_password(SERVICE, "default", token)
    else:
        try:
            token = keyring.get_password(SERVICE, "default")
            if not token:
                sys.exit(1)
            run(Telegram(token))
        except Exception:
            sys.exit(1)
