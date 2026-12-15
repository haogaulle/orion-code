"""Slack Socket Mode, one installation per workspace. See docs/main-bot.md."""
import getpass
import sys
import threading

from bridge import DeliveryError, run

SERVICE = "orion-code.slack"


def inbound(payload, team, bot):
    event = payload.get("event", {})
    user = event.get("user")
    channel = event.get("channel", "")
    text = event.get("text", "").strip()
    if (payload.get("team_id") != team or not payload.get("event_id") or not event.get("ts")
            or not channel or not user or user == bot or event.get("bot_id")
            or event.get("subtype") or event.get("attachments") or not text):
        return None
    group = event.get("type") == "app_mention"
    if group:
        prefix = f"<@{bot}>"
        if not text.startswith(prefix) or channel.startswith("D"):
            return None
        text = text[len(prefix):].lstrip(" ,，:")
    elif event.get("type") != "message" or event.get("channel_type") != "im" or not channel.startswith("D"):
        return None
    # Slack reserves commands beginning with '/' for installed slash commands.
    if text.startswith("oc "):
        text = "/" + text
    if not text:
        return None
    return dict(route=dict(tenantId=f"{team}:{bot}", chatId=channel, chatType="group" if group else "direct"),
                senderId=user, messageId=event["ts"], text=text, mentioned=group)


class Slack:
    name = "slack"
    features = ["groups"]

    def __init__(self, bot_token, app_token):
        from slack_sdk.web import WebClient
        from slack_sdk.socket_mode import SocketModeClient
        # The host owns retries. A lost response must not result in a second post.
        self.web = WebClient(token=bot_token, timeout=10, retry_handlers=[])
        identity = self.web.auth_test()
        self.team, self.bot = identity["team_id"], identity["user_id"]
        self.client = SocketModeClient(app_token=app_token, web_client=self.web, concurrency=1)

    def poll(self, receive):
        from slack_sdk.socket_mode.response import SocketModeResponse

        def listen(client, request):
            if request.type == "events_api":
                body = inbound(request.payload, self.team, self.bot)
                if body:
                    receive(request.payload["event_id"], body)
            if request.envelope_id:
                client.send_socket_mode_response(SocketModeResponse(envelope_id=request.envelope_id))

        self.client.socket_mode_request_listeners.append(listen)
        self.client.connect()
        threading.Event().wait()

    def send(self, route, text, actions):
        from slack_sdk.errors import SlackApiError
        direct = route["chatType"] == "direct"
        if (actions or route["tenantId"] != f"{self.team}:{self.bot}"
                or route["chatType"] not in ("group", "direct") or direct != route["chatId"].startswith("D")):
            raise DeliveryError("forbidden")
        try:
            resp = self.web.chat_postMessage(channel=route["chatId"], text=text, mrkdwn=False, parse="none",
                                             unfurl_links=False, unfurl_media=False)
            return resp["ts"]
        except SlackApiError as exc:
            if exc.response.status_code == 429:
                seconds = int(exc.response.headers.get("retry-after", "5"))
                raise DeliveryError("rate_limited", min(86400000, max(1000, seconds * 1000))) from None
            if exc.response.get("error") in ("invalid_auth", "missing_scope", "not_in_channel", "channel_not_found"):
                raise DeliveryError("forbidden") from None
            raise DeliveryError() from None
        except Exception:
            raise DeliveryError() from None


if __name__ == "__main__":
    import keyring
    if sys.argv[1:] == ["configure"]:
        bot = getpass.getpass("Bot token (xoxb): ").strip()
        app = getpass.getpass("App token (xapp): ").strip()
        if not bot.startswith("xoxb-") or not app.startswith("xapp-"):
            sys.exit(1)
        keyring.set_password(SERVICE, "bot", bot)
        keyring.set_password(SERVICE, "app", app)
    else:
        try:
            run(Slack(keyring.get_password(SERVICE, "bot"), keyring.get_password(SERVICE, "app")))
        except Exception:
            sys.exit(1)
