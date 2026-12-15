"""Run with 'chat' in a second terminal. Only for local protocol testing."""
import json
import os
from pathlib import Path
import sys
import time
import uuid
from bridge import run


class Mock:
    name = "local-example"
    features = ["groups", "group_control"]

    def __init__(self, root):
        self.root = root
        root.mkdir(mode=0o700, parents=True, exist_ok=True)

    def poll(self, receive):
        while True:
            for path in sorted(self.root.glob("*.in")):
                text = path.read_text(encoding="utf8")
                group = text.startswith("@group ")
                receive(path.stem, dict(senderId="tester", messageId=path.stem,
                    route=dict(tenantId="local", chatId="room" if group else "demo", chatType="group" if group else "direct"),
                    mentioned=group, text=text[7:] if group else text))
                path.unlink(missing_ok=True)
            time.sleep(0.2)

    def send(self, route, text, actions):
        key = uuid.uuid4().hex
        print(json.dumps(("[群] " if route["chatType"] == "group" else "") + text, ensure_ascii=False), file=self.output, flush=True)
        return key

    def chat(self):
        import threading

        def display():
            with (self.root / "messages.jsonl").open("a+", encoding="utf8") as f:
                f.seek(0, 2)
                while True:
                    line = f.readline()
                    if line:
                        print("OC >", json.loads(line))
                    else:
                        time.sleep(0.2)

        threading.Thread(target=display, daemon=True).start()
        for text in sys.stdin:
            if text.strip():
                path = self.root / (str(time.time_ns()) + ".tmp")
                path.write_text(text.strip(), encoding="utf8")
                path.rename(path.with_suffix(".in"))


if __name__ == "__main__":
    instance = os.getenv("OC_INSTALLATION_ID") or sys.argv[2]
    if len(instance) != 32 or not all(c in "0123456789abcdef" for c in instance):
        sys.exit(1)
    mock = Mock(Path.home() / ".orion-code" / "mock" / instance)
    if sys.argv[1:2] == ["chat"]:
        mock.chat()
    else:
        with (mock.root / "messages.jsonl").open("a", encoding="utf8") as mock.output:
            run(mock)
