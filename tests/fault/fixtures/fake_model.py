#!/usr/bin/env python3
"""A canned OpenAI-compatible chat endpoint for the fault suite.

Every model step runs in the control plane's own process. When the suite starts
`sandbar up` with SANDBAR_FAKE_MODEL_URL pointing here, every in-process model step posts
its chat completion request to this server instead of the gateway. The server answers with
a scripted stream, selected by a `[[sandbar:<marker>]]` in the system prompt or the user
text; the scenarios put the marker in the task spec or the session message.

Standard library only. Behaviours:

  agent-done        write the ticket's files through one bash call, then final_report done
  agent-multi       the same, changing every repository of the task
  agent-secret      the same, adding a fake api_key to config.py (the no-secrets rework)
  agent-blocked     write notes/blocked.txt, then final_report blocked with two questions
  review-blocks     review_report done with one blocking finding
  review-blocks-once  block the first review of this marker, clean afterwards (Q1)
  review-clean      review_report done with no findings
  pong              one text answer (sessions)
  probe-hold        hold the request open until the round is killed or cancelled
  probe-slow        wait a few seconds, then behave as agent-done (a human gets time to move main)
  probe-gateway     wait until the gateway admin API is gone, then end without final_report
  probe-bash        a session runs the commands its message quotes, then answers "done"
  probe-sleep       a session runs the quoted bash command, then answers "done"
  probe-sandbox     a session runs the command between BEGIN L3 PROBE and END L3 PROBE
                    verbatim (L3 records what the sandbox allows and refuses), then "done"

Anything without a marker falls back to the role it can see: a review prompt becomes
review-clean, an agent prompt becomes agent-done (after a slowish pause so a scenario can
kill it), a session becomes pong.
"""
import argparse
import json
import re
import shlex
import sys
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MARKER = re.compile(r"\[\[sandbar:([a-z0-9-]+)\]\]")
REVIEW_COUNTS = {}
REVIEW_LOCK = threading.Lock()

FAKE_KEY = "sk-" + "abcdefghijklmnopqrstuvwxyz0123456789"


def all_text(body):
    parts = []
    for message in body.get("messages") or []:
        content = message.get("content")
        if isinstance(content, str):
            parts.append(content)
        elif isinstance(content, list):
            for block in content:
                if isinstance(block, dict):
                    text = block.get("text") or block.get("content")
                    if isinstance(text, str):
                        parts.append(text)
    return "\n".join(parts)


def message_text(message):
    content = message.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts = []
        for block in content:
            if isinstance(block, dict):
                text = block.get("text") or block.get("content")
                if isinstance(text, str):
                    parts.append(text)
        return "\n".join(parts)
    return ""


def marker_of(text):
    found = MARKER.search(text)
    return found.group(1) if found else ""


def instruction_text(body):
    """The text that chooses the answer: the last user message, else the system prompts.

    Only the instruction of this round counts. A session harness resumes its transcript,
    so an earlier turn's message (and its marker) is still in the history when the next
    turn posts: S1 kills serve during a `probe-hold` turn and sends `pong` on the same
    session. Reading the marker from the whole history picked the killed turn's
    `probe-hold` again and the new turn hung until it timed out.
    """
    messages = body.get("messages") or []
    for message in reversed(messages):
        if message.get("role") == "user":
            return message_text(message)
    return "\n".join(message_text(m) for m in messages if m.get("role") in ("system", "developer"))


def worktrees(text):
    """The absolute host worktree paths the prompt lists (`- app: /path, branch ...`)."""
    out = []
    for match in re.finditer(r"(?m)^- ([A-Za-z0-9_.-]+): ([^,\s]+)", text):
        path = match.group(2)
        if path.startswith("/") and path not in out:
            out.append(path)
    return out


def has_tool_result(body):
    return any(m.get("role") == "tool" for m in body.get("messages") or [])


def quote(path):
    return shlex.quote(path)


def agent_command(text, marker):
    """One bash command that writes what the ticket asks for through the real bash tool."""
    low = text.lower()
    rework = ("review findings from the round just finished" in low
              or "verifications from the run just finished" in low)
    multi = "agent-multi" in marker or "q5 multi-repository change" in low
    secret = "agent-secret" in marker or "config.py" in low
    want_mathx = "mathx.py" in low
    want_div = "docs/div.md" in low or "div.md" in low
    paths = worktrees(text)
    if not paths:
        paths = []
    lines = []
    for path in paths:
        lines.append("cd %s || true" % quote(path))
        # The demo gate's intentional bug: a real agent fixes it in its first round.
        lines.append(
            "python3 - <<'PY'\n"
            "import os\n"
            "p = 'calc.py'\n"
            "if os.path.exists(p):\n"
            "    t = open(p, encoding='utf-8').read().replace('return a // b', 'return a / b')\n"
            "    open(p, 'w', encoding='utf-8').write(t)\n"
            "PY"
        )
        if want_mathx:
            lines.append(
                "python3 - <<'PY'\n"
                "import os\n"
                "if not os.path.exists('mathx.py'):\n"
                "    open('mathx.py', 'w', encoding='utf-8').write('def mul(a, b):\\n    return a * b\\n')\n"
                "PY"
            )
        if want_div:
            lines.append(
                "python3 - <<'PY'\n"
                "import os\n"
                "os.makedirs('docs', exist_ok=True)\n"
                "open('docs/DIV.md', 'w', encoding='utf-8').write('# div\\n\\n`div(a, b)` returns the exact quotient.\\n')\n"
                "PY"
            )
        if secret:
            lines.append(
                "python3 - <<'PY'\n"
                "key = 'sk-' + 'abcdefghijklmnopqrstuvwxyz0123456789'\n"
                "open('config.py', 'a', encoding='utf-8').write('api_key = \"%s\"\\n' % key)\n"
                "PY"
            )
        if multi:
            line = "Q5 multi-repository change" if "q5 multi-repository change" in low else "multi-repository change"
            lines.append(
                "python3 - <<'PY'\n"
                "import os\n"
                "line = %r\n"
                "t = open('README.md', encoding='utf-8').read() if os.path.exists('README.md') else ''\n"
                "if line not in t:\n"
                "    open('README.md', 'a', encoding='utf-8').write(('' if not t or t.endswith('\\n') else '\\n') + line + '\\n')\n"
                "PY" % line
            )
        if rework:
            # Q1's rework is what adds the missing Usage section the reviewer asked for.
            lines.append(
                "python3 - <<'PY'\n"
                "import os\n"
                "p = 'README.md'\n"
                "t = open(p, encoding='utf-8').read() if os.path.exists(p) else ''\n"
                "if '## Usage' not in t:\n"
                "    open(p, 'a', encoding='utf-8').write(('' if not t or t.endswith('\\n') else '\\n') + '\\n## Usage\\n\\nRun `python3 -m unittest test_calc`.\\n')\n"
                "PY"
            )
    # A round always leaves a small marker file, exactly as the old canned agent did. Both
    # tasks of C1 start at the same base and write the same bytes, so a rebase stays clean.
    first = paths[0] if paths else "."
    name = "REWORK.md" if rework else "AGENT.md"
    lines.append("cd %s || true" % quote(first))
    lines.append("printf 'fake agent round\\n' > %s" % name)
    return "\n".join(lines)


def review_count(marker):
    with REVIEW_LOCK:
        REVIEW_COUNTS[marker] = REVIEW_COUNTS.get(marker, 0) + 1
        return REVIEW_COUNTS[marker]


def finding_title(text):
    match = re.search(r"(?m)^\d+\. \[(?:blocking|non-blocking)\] (.+?) — ", text)
    if match:
        return match.group(1).strip()
    if "README lacks the Usage section" in text:
        return "README lacks the Usage section"
    if "still missing the Usage section" in text:
        return "still missing the Usage section"
    return "the review finding"


def tool_call(name, args):
    return {
        "choices": [{
            "delta": {"tool_calls": [{
                "index": 0,
                "id": "call-%s" % name,
                "function": {"name": name, "arguments": json.dumps(args)},
            }]},
            "finish_reason": "tool_calls",
        }]
    }


def text_answer(text, finish="stop"):
    return {"choices": [{"delta": {"content": text}, "finish_reason": finish}]}


def agent_report(text, blocked=False):
    if blocked:
        return {
            "status": "blocked",
            "summary": "Implemented part of the change but cannot decide how the second part should behave.",
            "files_changed": ["notes/blocked.txt"],
            "tests_run": [],
            "open_questions": [
                "Should the new mode be opt-in or the default for every project?",
                "May the change touch the existing public function names?",
            ],
        }
    report = {
        "status": "done",
        "summary": "Fake agent: wrote the ticket's files through the bash tool.",
        "files_changed": [],
        "tests_run": [],
        "open_questions": [],
    }
    if "review findings from the round just finished" in text.lower():
        report["finding_answers"] = [{
            "title": finding_title(text),
            "disposition": "fixed",
            "reason": "the rework round added the missing section",
        }]
    return report


def review_report(text, blocking):
    findings = []
    if blocking:
        title = "still missing the Usage section" if "still" in text.lower() else "README lacks the Usage section"
        findings.append({
            "blocking": True,
            "file": "README.md",
            "line": 1,
            "title": title,
            "detail": "The spec asks for a Usage section and the file has none.",
            "spec_quote": "Append a Usage section to README.md.",
            "reproduction": "read README.md",
        })
    return {"status": "done", "summary": "one blocking finding" if blocking else "no findings", "findings": findings}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    server_version = "sandbar-fake-model/1"

    def log_message(self, fmt, *args):
        sys.stderr.write("fake-model %s %s\n" % (self.address_string(), fmt % args))

    def do_POST(self):
        if self.path.split("?")[0] != "/v1/chat/completions":
            self.send_response(404)
            self.end_headers()
            return
        try:
            length = int(self.headers.get("Content-Length") or 0)
            body = json.loads(self.rfile.read(length) or b"{}")
        except Exception as exc:  # malformed request: fail loudly, not as an empty answer
            self.send_response(400)
            self.end_headers()
            self.wfile.write(str(exc).encode())
            return
        text = all_text(body)
        # The marker comes from this round's instruction, never from an earlier turn's
        # message that a resumed transcript still carries (see instruction_text).
        marker = marker_of(instruction_text(body))
        role = "review" if "review_report" in text else ("agent" if "final_report" in text else "session")

        try:
            if marker == "probe-hold":
                time.sleep(600)
                return
            if marker == "probe-gateway":
                hold_for_gateway(self.server.gateway_admin)
                self.stream([text_answer("the gateway is gone; no report.")])
                return
            if marker == "probe-slow":
                time.sleep(6)
                marker = "agent-done"
            if marker in ("probe-bash", "probe-sleep"):
                if not has_tool_result(body):
                    self.stream([tool_call("bash", {"command": session_command(text, marker)})])
                else:
                    self.stream([text_answer("done")])
                return
            if marker == "probe-sandbox":
                # The scenario's own command, between two markers it owns: used where the
                # command must be more than one quoted step (L3).
                match = re.search(r"BEGIN L3 PROBE (.*?) END L3 PROBE", text, re.S)
                cmd = match.group(1) if match else "true"
                if not has_tool_result(body):
                    self.stream([tool_call("bash", {"command": cmd})])
                else:
                    self.stream([text_answer("done")])
                return
            if marker == "pong" or (role == "session" and "reply with exactly the word pong" in text.lower()):
                self.stream([text_answer("pong")])
                return
            if role == "session":
                self.stream([text_answer("pong")])
                return
            if role == "review":
                if marker == "review-blocks-once":
                    blocking = review_count(marker) == 1
                elif marker == "review-blocks":
                    blocking = True
                else:
                    blocking = False
                self.stream([tool_call("review_report", review_report(text, blocking))])
                return
            # An agent round: one bash call, then the report once the tool result is back.
            if not has_tool_result(body):
                if marker == "agent-blocked":
                    cmd = "mkdir -p notes && printf 'Work the agent did before it stopped; it must be kept on sandbar/<task>.\\n' > notes/blocked.txt"
                else:
                    cmd = agent_command(text, marker)
                self.stream([tool_call("bash", {"command": cmd})])
                return
            self.stream([tool_call("final_report", agent_report(text, blocked=(marker == "agent-blocked")))])
        except BrokenPipeError:
            pass
        except ConnectionResetError:
            pass

    def stream(self, frames):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Connection", "close")
        self.end_headers()
        try:
            for frame in frames:
                self.wfile.write(("data: %s\n\n" % json.dumps(frame)).encode())
                self.wfile.flush()
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        finally:
            self.close_connection = True


def session_command(text, marker):
    if marker == "probe-sleep":
        match = re.search(r"Run the bash command '([^']+)'", text)
        return match.group(1) if match else "sleep 60"
    commands = []
    for pattern in (r"touch '([^']+)'", r"printf '([^']*)' > '([^']+)'", r"ps eww -o command= -p \$PPID > '([^']+)'"):
        match = re.search(pattern, text)
        if not match:
            continue
        if pattern.startswith("touch"):
            commands.append("touch %s" % quote(match.group(1)))
        elif pattern.startswith("printf"):
            commands.append("printf %s > %s" % (quote(match.group(1)), quote(match.group(2))))
        else:
            commands.append("ps eww -o command= -p $PPID > %s" % quote(match.group(1)))
    return "; ".join(commands) if commands else "true"


def hold_for_gateway(admin):
    """Wait until the gateway admin API stops answering, so A4 can kill it mid-round."""
    deadline = time.time() + 120
    while time.time() < deadline:
        try:
            urllib.request.urlopen(admin.rstrip("/") + "/admin/tokens/__probe__/usage", timeout=1).read()
        except urllib.error.HTTPError:
            pass  # the gateway answered (404 for the probe id): it is still alive
        except Exception:
            return
        time.sleep(0.2)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8795)
    parser.add_argument("--gateway-admin", default="http://127.0.0.1:8794")
    args = parser.parse_args()
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    server.daemon_threads = True
    server.gateway_admin = args.gateway_admin
    print("fake model on http://%s:%d/v1" % (args.host, args.port), flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
