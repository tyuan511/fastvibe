#!/usr/bin/env python3
"""Offline side-question transport peer. The scenario is local to its fixture directory."""
import json
import sys
from pathlib import Path


def read():
    return json.loads(input())


def send(**frame):
    print(json.dumps(frame), flush=True)


def note(method, **params):
    send(method=method, params=params)


scenario = Path("scenario").read_text()
if "app-server" in sys.argv:
    init = read()
    assert init["method"] == "initialize"
    send(id=init["id"], result={})
    assert read()["method"] == "initialized"
    start = read()
    params = start["params"]
    assert params["sandbox"] == "read-only" and params["approvalPolicy"] == "never"
    assert params["ephemeral"] and params["config"]["features.multi_agent"] is False
    if scenario == "unbound":
        assert start["method"] == "thread/start" and "threadId" not in params
    else:
        assert start["method"] == "thread/fork" and params["threadId"] == "parent" and params["excludeTurns"]
    send(id=start["id"], result={"thread": {"id": "parent" if scenario == "collision" else "child"}})
    turn = read()
    assert scenario != "collision"
    assert turn["method"] == "turn/start" and turn["params"]["threadId"] == "child"
    assert "earlier answer" in turn["params"]["input"][0]["text"]
    send(id="tool-request", method="item/tool/call", params={"threadId":"child"})
    denied = read()
    assert denied["id"] == "tool-request" and "error" in denied
    send(id=turn["id"], result={"turn":{"id":"right"}})
    scope = dict(threadId="child",turnId="right")
    note("turn/completed", threadId="parent", turn={"id":"right","status":"completed"})
    note("item/agentMessage/delta",threadId="parent",turnId="right",itemId="irrelevant",delta="private main text")
    note("item/agentMessage/delta",threadId="child",turnId="old",itemId="irrelevant",delta="wrong turn")
    note("item/started",**scope,item={"type":"commandExecution","commandActions":[{"type":"read","name":"README.md"}]})
    note("thread/tokenUsage/updated",**scope,tokenUsage={"last":{"inputTokens":7,"outputTokens":4}})
    note("item/agentMessage/delta",**scope,itemId="one",delta="partial")
    note("item/completed",**scope,item={"type":"agentMessage","id":"one","text":"first answer"})
    note("item/completed",**scope,item={"type":"agentMessage","id":"two","text":"second paragraph"})
    note("turn/completed",threadId="child",turn={"id":"right","status":"completed"})
else:
    args = sys.argv[1:]
    assert args[args.index("--tools")+1] == "" and "--strict-mcp-config" in args
    assert "--no-session-persistence" in args
    assert args[args.index("--resume")+1] == "parent" and "--fork-session" in args
    init = read()
    assert init["request"]["subtype"] == "initialize"
    send(type="control_response",response={"subtype":"success","request_id":init["request_id"],"response":{}})
    ask = read()
    assert ask["type"] == "control_request" and ask["request"]["subtype"] == "side_question"
    assert ask["request"]["history"] == [{"question":"earlier","response":"earlier answer"}]
    send(type="assistant",message={"content":[{"type":"text","text":"main transcript"}]})
    send(type="control_response",response={"subtype":"success","request_id":"foreign","response":{"response":"ignore this"}})
    send(type="control_request",request_id="tool-request",request={"subtype":"can_use_tool"})
    denied=read()
    assert denied["response"]["request_id"] == "tool-request" and denied["response"]["subtype"] == "error"
    send(type="control_response",response={"subtype":"success","request_id":ask["request_id"],"response":{"response":"first answer\n\nsecond paragraph","synthetic":scenario=="synthetic"}})
