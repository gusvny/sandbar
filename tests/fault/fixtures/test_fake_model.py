#!/usr/bin/env python3
"""Tests for the canned model server (tests/fault/fixtures/fake_model.py).

Run: python3 -m unittest discover -s tests/fault/fixtures -p 'test_*.py'

Each test starts the server on a free loopback port in a thread and posts chat
completion requests the way the control plane does. The request timeout is the
assertion: a request the server holds (`probe-hold`) never answers, so a wrong
marker choice shows up as a timeout, not as a wrong body.
"""
import importlib.util
import json
import pathlib
import threading
import time
import unittest
import urllib.error
import urllib.request

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("fake_model", HERE / "fake_model.py")
fake_model = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fake_model)

# Shorter than the control plane's own timeout: a held request fails the test in
# a few seconds instead of after the 600 s the server would sleep.
REQUEST_TIMEOUT = 5


class FakeModelTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = fake_model.ThreadingHTTPServer(("127.0.0.1", 0), fake_model.Handler)
        cls.server.daemon_threads = True
        cls.server.gateway_admin = "http://127.0.0.1:1"
        cls.url = "http://127.0.0.1:%d/v1/chat/completions" % cls.server.server_address[1]
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def post(self, messages):
        body = json.dumps({"model": "fake", "stream": True, "messages": messages}).encode()
        request = urllib.request.Request(self.url, data=body, headers={"Content-Type": "application/json"})
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        started = time.time()
        try:
            with opener.open(request, timeout=REQUEST_TIMEOUT) as response:
                return response.read().decode(), time.time() - started
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            self.fail("no answer within %ss: %r" % (REQUEST_TIMEOUT, exc))

    @staticmethod
    def frames(text):
        return [json.loads(line[6:]) for line in text.splitlines() if line.startswith("data: ") and line != "data: [DONE]"]

    def test_instruction_marker_selects_the_answer(self):
        # A task round: system prompt plus the spec as the only user message.
        out, _ = self.post([
            {"role": "system", "content": "You are the developer."},
            {"role": "user", "content": "[[sandbar:pong]] Reply with exactly the word pong and nothing else."},
        ])
        self.assertEqual(self.frames(out)[0]["choices"][0]["delta"]["content"], "pong")

    def test_earlier_turn_marker_is_history_not_instruction(self):
        # S1: serve is killed during a `probe-hold` turn; the next turn on the same
        # session resumes the transcript, so the killed turn's message is still in the
        # history when the `pong` turn posts. The server must answer the new turn.
        out, secs = self.post([
            {"role": "system", "content": "You are the developer of project s1."},
            {"role": "user", "content": "[[sandbar:probe-hold]] List every file in the repository, one per line."},
            {"role": "assistant", "content": ""},
            {"role": "user", "content": "[[sandbar:pong]] Reply with exactly the word pong and nothing else."},
        ])
        self.assertLess(secs, REQUEST_TIMEOUT)
        self.assertEqual(self.frames(out)[0]["choices"][0]["delta"]["content"], "pong")

    def test_hold_marker_in_the_last_message_still_holds(self):
        # The hold itself must survive the fix: a `probe-hold` instruction is held open.
        body = json.dumps({"messages": [{"role": "user", "content": "[[sandbar:probe-hold]] wait"}]}).encode()
        request = urllib.request.Request(self.url, data=body, headers={"Content-Type": "application/json"})
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with self.assertRaises((urllib.error.URLError, TimeoutError, OSError)):
            opener.open(request, timeout=2)

    def test_marker_in_blocks_and_in_a_later_turn_without_one(self):
        # Attachments: the user content is a list of blocks; the marker is in a text block.
        out, _ = self.post([
            {"role": "user", "content": [{"type": "text", "text": "[[sandbar:pong]] What colour is this image?"},
                                         {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}]},
        ])
        self.assertEqual(self.frames(out)[0]["choices"][0]["delta"]["content"], "pong")
        # A turn without a marker after a hold turn: the session default, not the old hold.
        out, secs = self.post([
            {"role": "user", "content": "[[sandbar:probe-hold]] wait"},
            {"role": "user", "content": "What colour is this image? Answer in one word."},
        ])
        self.assertLess(secs, REQUEST_TIMEOUT)
        self.assertEqual(self.frames(out)[0]["choices"][0]["delta"]["content"], "pong")


if __name__ == "__main__":
    unittest.main()
