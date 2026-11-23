#!/usr/bin/env python3
"""Deterministic stdio peer. No CLI account, network or model is used."""
import json
import sys
import time
from pathlib import Path


def send(value):
    print(json.dumps(value), flush=True)


def read():
    value = sys.stdin.readline()
    assert value, "host closed stdin while waiting for a response"
    return json.loads(value)


def note(method, params):
    send({"method": method, "params": params})


def request_information(session, codex):
    schema = {"type": "object", "required": ["days", "enabled"], "properties": {
        "days": {"title": "Working days", "type": "array", "items": {"anyOf": [
            {"const": "mon", "title": "Monday"}, {"const": "tue", "title": "Tuesday"}]}},
        "enabled": {"type": "boolean"},
        "extra": {"type": "string"},
        "credential": {"type": "string", "writeOnly": True}}}
    pages = [
        {"message": "Choose", "mode": "form", ("requestedSchema" if codex else "requested_schema"): schema},
        {"message": "Visit", "mode": "url", "url": "https://example.invalid/visit", "elicitation_id": "task"},
        {"message": "Decline", "mode": "url", "url": "https://example.invalid/skipped"},
    ]
    for index, params in enumerate(pages):
        params["serverName" if codex else "mcp_server_name"] = "calendar"
        if codex:
            send({"method":"mcpServer/elicitation/request", "id":index + 830, "params":params})
            result = read()
            assert result["id"] == index + 830
            body = result["result"]
        else:
            send({"type":"control_request", "request_id":str(index + 830),
                  "request":dict(params, subtype="elicitation")})
            result = read()["response"]
            assert result["request_id"] == str(index + 830) and result["subtype"] == "success"
            body = result["response"]
        expected = {"action": "decline" if index == 2 else "accept"}
        if index == 0:
            expected["content"] = {"days": ["tue", "mon"], "enabled": False, "credential": "PRIVATE_FORM_FIXTURE"}
        if codex:
            expected.setdefault("content", None)
            expected["_meta"] = None
        assert body == expected, body
    if not codex:
        send({"type": "system", "subtype":"elicitation_complete", "session_id":session,
              "mcp_server_name":"calendar", "elicitation_id":"task"})


def capture(start, turn):
    # Traces belong to a single temporary fixture.
    if Path("capture-wire").exists() or Path("capture-permissions").exists():
        Path("received.json").write_text(json.dumps({"argv": sys.argv[1:], "start": start, "turn": turn}))


def codex_steer(turn, scenario):
    send({"id": turn["id"], "result": {"turn": {"id": "turn"}}})
    scope = {"threadId": "root", "turnId": "turn"}
    note("hook/started", {**scope, "hookId": "ready-for-followup"})
    followup = read()
    assert followup["method"] == "turn/steer"
    assert followup["params"]["threadId"] == "root"
    assert followup["params"]["expectedTurnId"] == "turn"
    Path("received-steer.json").write_text(json.dumps(followup))
    if scenario == "steer-next":
        send({"id": followup["id"], "error": {"code": -32600, "message": "No active turn"}})
    else:
        item = {"id": "wire-followup", "type": "userMessage", "content": followup["params"]["input"]}
        note("item/started", {**scope, "item": item})
        send({"id": followup["id"], "result": {"turnId": "turn"}})
        note("item/completed", {**scope, "item": item})
    note("turn/completed", {"threadId": "root", "turn": {"id": "turn", "status": "completed"}})


def claude_steer(session_id):
    assert "--replay-user-messages" in sys.argv
    send({"type": "system", "subtype": "task_started", "session_id": session_id, "task_id": "ready-for-followup"})
    followup = read()
    assert followup["type"] == "user"
    assert followup["priority"] == "now" and followup["session_id"] == session_id
    assert followup["message"]["role"] == "user"
    Path("received-steer.json").write_text(json.dumps(followup))
    send(followup)
    send(followup)
    send({k: v for k, v in followup.items() if k != "uuid"})
    send({"type": "result", "subtype": "success", "is_error": False, "session_id": session_id})


def answer_context():
    query = read()
    assert query["type"] == "control_request" and query["request"] == {"subtype": "get_context_usage", "detail": "summary"}
    answer = {"model":"actual","totalTokens":80,"rawMaxTokens":200,"maxTokens":120,
              "categories":[{"name":"Free space","tokens":100},{"name":"Skills","tokens":25},
                            {"name":"Messages","tokens":40},{"name":"deferred","tokens":9,"isDeferred":True},
                            {"name":"Memory Files","tokens":15},{"name":"Autocompact buffer","tokens":20}],
              "memoryFiles":[{"path":str(Path.cwd() / "memory.md"),"tokens":15}],
              "mcpTools":[{"name":"disabled","tokens":3,"isLoaded":False}],
              "skills":{"skillFrontmatter":[{"name":"search","source":"local","tokens":25}]},
              "agents":[{"agentType":"review","tokens":7,"source":"plugin"}]}
    send({"type":"control_response","response":{"subtype":"success","request_id":query["request_id"],"response":answer}})


def check_question_reply(text):
    tag = "send_user_message_question_reply"
    assert text.startswith(f"<{tag}>\n") and text.endswith(f"\n</{tag}>")
    answers = json.loads(text[len(tag)+2:-(len(tag)+3)])
    assert len(answers) == 1
    assert json.loads(answers[0]["questionItemId"]) == ["request_user_input_async", "ask-1", 1]
    assert answers[0]["question"] == "Which checks?" and answers[0]["answer"] == "Tests"


def async_questions(turn, scenario):
    send({"id": turn["id"], "result": {"turn": {"id": "turn"}}})
    scope = {"turnId":"turn", "threadId":"root"}
    item = {"type":"agentMessage", "id":"ask-1", "delivery":"async", "text":"Where?",
            "questions":[{"title":"Where?"}, {"title":"Which checks?", "options":["Lint","Tests"]}]}
    note("item/started", {**scope, "item":item})
    note("item/completed", {**scope, "item":item})
    if scenario in ("async live", "async next"):
        call = read()
        assert call["method"] == "turn/steer" and call["params"]["expectedTurnId"] == "turn"
        check_question_reply(call["params"]["input"][0]["text"])
        if scenario == "async live":
            note("item/completed", {**scope,"item":{"type":"userMessage","id":"echo","content":call["params"]["input"]}})
            send({"id":call["id"], "result":{"turnId":"turn"}})
            note("item/completed", {**scope,"item":item})
        else:
            send({"id":call["id"], "error":{"code":-32600,"message":"No active turn"}})
    note("turn/completed", {"threadId":"root","turn":{"id":"turn","status":"completed"}})


def send_skills(call):
    assert [Path(cwd).resolve() for cwd in call["params"]["cwds"]] == [Path.cwd()]
    send({"id": call["id"], "result": {"data": [{"skills": [
        {"name": "fixture", "path": "/skills/fixture/SKILL.md", "shortDescription": "Fixture skill"},
        {"name": "hidden", "enabled": False},
    ]}]}})


if "app-server" in sys.argv:
    init = read()
    assert init["method"] == "initialize"
    send({"id": init["id"], "result": {}})
    assert read()["method"] == "initialized"
    start = read()
    if start["method"] == "account/rateLimits/read":
        assert Path("check-plan-usage").is_file()
        send({"id": 9876, "result": {}})
        send({"id": start["id"], "result": {"rateLimits": {"primary": {"usedPercent": 41}}}})
        sys.exit(0)
    if start["method"] == "skills/list":
        send_skills(start)
        sys.exit(0)
    if start["method"] == "model/list":
        send({"id": start["id"], "result": {
            "data": [{"id": "gpt-6.9-sol"}, {"id": "hidden", "hidden": True}],
            "nextCursor": "second",
        }})
        page = read()
        assert page["method"] == "model/list" and page["params"]["cursor"] == "second"
        send({"id": page["id"], "result": {
            "data": [{"id": "gpt-6.10-sol", "description": "Current family model"}],
            "nextCursor": None,
        }})
        sys.exit(0)
    assert init["params"]["capabilities"]["experimentalApi"]
    assert start["method"] in ("thread/start", "thread/resume")
    note("thread/started", {"thread": {"id": "root"}})
    send({"id": start["id"], "result": {"thread": {"id": "root"}, "model": "fake", "modelProvider": "openai"}})
    turn = read()
    if turn["method"] == "account/read":
        assert turn["params"] == {"refreshToken": False}
        mode = start["params"].get("model")
        account = None if mode == "gateway-test" else {"type": "chatgpt", "email":"cache-test@example.invalid"}
        send({"id":turn["id"],"result":{"account":account,"requiresOpenaiAuth":account is not None}})
        turn = read()
    capture(start, turn)
    if turn["method"] == "thread/name/set":
        send({"id": turn["id"], "result": {}})
        sys.exit(0)
    if turn["method"] == "skills/list":
        send_skills(turn)
        turn = read()
        capture(start, turn)
    if turn["method"] == "thread/settings/update":
        send({"id": turn["id"], "result": {}})
        turn = read()
        capture(start, turn)
        if turn["method"] == "thread/goal/set":
            note("thread/status/changed", {"threadId": "root", "status": {"type": "active"}})
            note("turn/started", {"threadId": "root", "turn": {"id": "turn", "status": "inProgress"}})
        assert turn["method"] in ("review/start", "thread/compact/start", "thread/goal/set")
        note("turn/completed", {"threadId": "root", "turn": {"id": "turn", "status": "completed"}})
        send({"id": turn["id"], "result": {"turn": {"id": "turn"}}})
        sys.exit(0)
    prompt = turn["params"]["input"][0].get("text", "")
    if prompt in ("Propose a plan", "Interrupt a plan"):
        send({"id": turn["id"], "result": {"turn": {"id": "planning"}}})
        scope = {"threadId": "root", "turnId": "planning"}
        note("item/plan/delta", {**scope, "itemId": "proposal", "delta": "# Plan\n\n1. Inspect the project."})
        note("item/completed", {**scope, "item": {"type": "plan", "id": "proposal", "text": ""}})
        note("item/completed", {**scope, "threadId": "child",
            "item": {"type": "plan", "id": "child-plan", "text": "Child plan"}})
        status = "interrupted" if prompt == "Interrupt a plan" else "completed"
        note("turn/completed", {"threadId": "root", "turn": {"id": "planning", "status": status}})
        sys.exit(0)
    if prompt == "request information":
        send({"id":turn["id"], "result":{"turn":{"id":"turn"}}})
        request_information("root", True)
        note("turn/completed", {"threadId":"root", "turn":{"id":"turn", "status":"completed"}})
        sys.exit(0)
    if prompt.startswith("async "):
        async_questions(turn, prompt)
        sys.exit(0)
    if prompt.startswith("<send_user_message_question_reply>"):
        assert start["method"] == "thread/resume" and start["params"]["threadId"] == "root"
        check_question_reply(prompt)
        send({"id": turn["id"], "result": {"turn":{"id":"reply"}}})
        note("item/completed", {"threadId":"root","turnId":"reply","item":{"type":"userMessage","id":"echo","content":turn["params"]["input"]}})
        note("turn/completed", {"threadId":"root","turn":{"id":"reply","status":"completed"}})
        sys.exit(0)
    if prompt == "measure speed":
        scope = {"threadId": "root", "turnId": "turn"}
        send({"id": turn["id"], "result": {"turn": {"id": "turn"}}})
        note("item/agentMessage/delta", {**scope, "itemId": "a", "delta": "Hello"})
        # Wait until the transport has observed the first chunk before timing the next one.
        send({"id": 781, "method": "item/tool/requestUserInput", "params": {**scope, "questions": [{"id": "q", "question": "Ready?"}]}})
        assert read()["id"] == 781
        time.sleep(0.65)
        usage = {"last": {"outputTokens": 100}, "total": {"totalTokens": 300}}
        note("thread/tokenUsage/updated", {"threadId": "child", "turnId": "other", "tokenUsage": {"last": {"outputTokens": 500}}})
        note("thread/tokenUsage/updated", {**scope, "tokenUsage": usage})
        note("thread/tokenUsage/updated", {**scope, "tokenUsage": usage})
        note("turn/completed", {"threadId": "root", "turn": {"id": "turn", "status": "completed"}})
        sys.exit(0)
    if prompt in ("steer-accepted", "steer-next"):
        codex_steer(turn, prompt)
        sys.exit(0)
    if prompt == "malformed":
        print("{not-json", flush=True)
        sys.exit(0)
    if prompt == "disconnect":
        sys.exit(0)
    # A server request with the SAME numeric ID as our outstanding RPC must
    # not be confused with the RPC's response. No turn ACK until it is answered.
    questions = [{"id": "q", "question": "Which?"}]
    if prompt in ("partial answers", "skip all"):
        questions.append({"id": "secret", "question": "Private?", "isSecret": True, "isOther": False, "options": []})
    send({"id": turn["id"], "method": "item/tool/requestUserInput", "params": {"threadId": "root", "questions": questions}})
    note("hook/started", {"threadId": "root", "hookId": "hook", "future": 42})
    if prompt == "stop":
        while sys.stdin.readline():
            pass
        sys.exit(0)
    answer = read()
    expected = {} if prompt == "skip all" else {"q": {"answers": ["yes"]}}
    assert answer == {"id": turn["id"], "result": {"answers": expected}}
    send({"id": turn["id"], "result": {"turn": {"id": "turn"}}})
    note("thread/started", {"thread": {"id": "child"}})
    note("item/agentMessage/delta", {"threadId": "child", "turnId": "other", "itemId": "child-message", "delta": "child"})
    note("warning", {"threadId": "child", "turnId": "other", "message": "Check the file"})
    note("turn/completed", {"threadId": "child", "turn": {"id": "other", "status": "completed"}})
    note("turn/completed", {"threadId": "root", "turn": {"id": "old-turn", "status": "failed"}})
    note("item/agentMessage/delta", {"threadId": "root", "turnId": "turn", "itemId": "m", "delta": "hello"})
    note("item/completed", {"threadId": "root", "turnId": "turn", "item": {"id": "m", "type": "agentMessage", "text": "hello"}})
    note("thread/tokenUsage/updated", {"threadId": "root", "turnId": "turn", "tokenUsage": {"total": {"inputTokens": 3, "outputTokens": 1}}})
    note("turn/completed", {"threadId": "root", "turn": {"id": "turn", "status": "completed"}})
else:
    assert "--input-format" in sys.argv
    init = read()
    assert init["request"]["subtype"] == "initialize"
    commands = [{"name": "fixture", "description": "Run fixture", "argumentHint": ["path"]}, {"name": "login"}, {"name": "fixture"}]
    send({"type": "control_response", "response": {"subtype": "success", "request_id": init["request_id"], "response": {"commands": commands}}})
    if "--no-session-persistence" in sys.argv:
        if Path("check-plan-usage").is_file():
            assert "--resume" not in sys.argv
            query = read()
            assert query["type"] == "control_request" and query["request"] == {"subtype": "get_usage", "skip_behaviors": True}
            send({"type": "control_response", "response": {"subtype": "success", "request_id": "other", "response": {}}})
            answer = {"rate_limits_available": True, "rate_limits": {"five_hour": {"utilization": 41}}}
            send({"type": "control_response", "response": {"subtype": "success", "request_id": query["request_id"], "response": answer}})
        if "--resume" in sys.argv:
            assert "--fork-session" in sys.argv and sys.argv[sys.argv.index("--resume")+1] == "claude-root"
            assert "--model" in sys.argv and sys.argv[sys.argv.index("--model")+1] == "chosen"
            answer_context()
        sys.exit(0)
    assert "--permission-prompt-tool" in sys.argv
    user = read()
    assert user["type"] == "user"
    capture(init, user)
    session_id = user["session_id"] or "claude-root"
    send({"type": "system", "subtype": "init", "session_id": session_id, "model": "fake"})
    content = user["message"]["content"]
    if content in ("Review Claude plan", "Build followup"):
        mode = sys.argv[sys.argv.index("--permission-mode") + 1]
        if content == "Review Claude plan":
            assert mode == "plan"
            send({"type": "control_request", "request_id": "review", "request": {
                "subtype": "can_use_tool", "tool_name": "ExitPlanMode",
                "tool_use_id": "submit-plan", "input": {"plan": "# Plan", "allowedPrompts": []}
            }})
            Path("plan-answer.json").write_text(json.dumps(read()))
        else:
            assert "--resume" in sys.argv
            Path("resumed-mode.txt").write_text(mode)
        send({"type": "result", "session_id": session_id, "subtype": "success", "is_error": False})
        sys.exit(0)
    if content == "request information":
        request_information(session_id, False)
        send({"type":"result", "session_id":session_id, "subtype":"success", "is_error":False})
        sys.exit(0)
    if content == "context report":
        first = read()
        assert first["request"]["subtype"] == "get_context_usage"
        send({"type":"control_response","response":{"subtype":"error","request_id":first["request_id"],"error":"Report unavailable"}})
        answer_context()
        send({"type":"result","subtype":"success","is_error":False,"session_id":session_id,"result":"Finished"})
        sys.exit(0)
    if content == "service error":
        def diagnostic(owner, text):
            send({"type": "assistant", "session_id": owner, "error": "authentication_failed",
                  "message": {"id": "internal", "model": "<synthetic>",
                              "content": [{"type": "text", "text": text}]}})
        diagnostic(session_id, "Not logged in · Please run /login")
        diagnostic("other-session", "A different account expired")
        send({"type": "result", "session_id": "other-session", "is_error": True, "result": "unrelated"})
        send({"type": "result", "session_id": session_id, "subtype": "error_during_execution",
              "is_error": True, "errors": []})
        sys.exit(0)
    if content == "measure speed":
        def stream(event, parent=None):
            send({"type": "stream_event", "session_id": session_id, "parent_tool_use_id": parent, "event": event})
        stream({"type": "message_start", "message": {"id": "a", "usage": {"output_tokens": 1}}})
        stream({"type": "message_start", "message": {"id": "child", "usage": {"cache_creation": {"ephemeral_1h_input_tokens": 800}}}}, "tool")
        send({"type": "control_request", "request_id": "ready", "request": {"subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": {"questions": [{"question": "Ready?"}]}}})
        assert read()["response"]["request_id"] == "ready"
        time.sleep(0.65)
        stream({"type": "message_delta", "usage": {"output_tokens": 500}}, "tool")
        stream({"type": "message_stop"}, "tool")
        stream({"type": "message_delta", "usage": {"output_tokens": 100}})
        stream({"type": "message_stop"})
        send({"type": "assistant", "session_id": session_id, "message": {"id": "a", "usage": {"output_tokens": 100, "cache_creation": {"ephemeral_5m_input_tokens": 75}}, "content": [{"type": "text", "text": "Hello"}]}})
        send({"type": "result", "subtype": "success", "usage": {"output_tokens": 600}})
        sys.exit(0)
    if content == "steer-accepted":
        claude_steer(session_id)
        sys.exit(0)
    if Path("capture-wire").exists():
        # Some SDK versions echo the caller's UUID, others echo only content.
        send(user)
        send({k: v for k, v in user.items() if k != "uuid"})
        # An external user image remains visible even if its bytes match a paste.
        image = next(b for b in user["message"]["content"] if b["type"] == "image")
        send({**user, "uuid": "external-input", "message": {"role": "user", "content": [image]}})
    questions = [{"question": "Which?"}]
    if content in ("partial answers", "skip all"):
        questions.append({"question": "Private?", "isSecret": True})
    send({"type": "control_request", "request_id": "q", "request": {"subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": {"questions": questions}}})
    send({"type": "system", "subtype": "task_started", "session_id": session_id, "task_id": "background", "description": "work"})
    answer = read()
    decision = answer["response"]["response"]
    if content == "skip all":
        assert decision["behavior"] == "deny" and "updatedInput" not in decision
    else:
        assert decision["behavior"] == "allow" and decision["updatedInput"]["answers"] == {"Which?": "yes"}
    send({"type": "assistant", "session_id": session_id, "message": {"id": "m", "content": [{"type": "text", "text": "hello"}]}})
    send({"type": "result", "subtype": "success", "is_error": False, "usage": {"input_tokens": 3, "output_tokens": 1}, "total_cost_usd": 0.01})
