#!/usr/bin/env python3
"""A language server that answers every request with fixed data. Used by the hub tests."""
import json
import sys


def read():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":")[1])
    return json.loads(sys.stdin.buffer.read(length))


def send(obj):
    body = json.dumps(obj).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


def rng(l1, c1, l2, c2):
    return {"start": {"line": l1, "character": c1}, "end": {"line": l2, "character": c2}}


while True:
    m = read()
    if m is None:
        break
    method, mid = m.get("method"), m.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"capabilities": {
            "hoverProvider": True, "definitionProvider": True, "renameProvider": True,
            "documentFormattingProvider": True, "codeActionProvider": True,
            "completionProvider": {"triggerCharacters": ["."]},
            "executeCommandProvider": {"commands": ["do"]},
            **({} if "--no-tokens" in sys.argv else {"semanticTokensProvider": {"legend": {"tokenTypes": ["keyword", "function"], "tokenModifiers": []}, "full": True}}),
        }}})
    elif method == "textDocument/didOpen":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": uri, "diagnostics": [{"range": rng(0, 1, 0, 3), "severity": 1, "message": "boom\nsecond line"}]}})
        # a request from the server: the client has to answer it
        send({"jsonrpc": "2.0", "id": 100, "method": "workspace/configuration", "params": {"items": [{}, {}]}})
        # work the server reports: a token is created, then it begins, moves on and ends
        send({"jsonrpc": "2.0", "id": 101, "method": "window/workDoneProgress/create", "params": {"token": "idx"}})
        send({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "idx", "value": {"kind": "begin", "title": "Indexing", "message": "1/2", "percentage": 50}}})
        send({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "idx", "value": {"kind": "report", "message": "2/2", "percentage": 100}}})
        send({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "idx", "value": {"kind": "end"}}})
    elif mid == 200 and method is None:
        ok = m.get("result", {}).get("applied") is True
        send({"jsonrpc": "2.0", "method": "window/showMessage", "params": {"type": 1, "message": "edit applied" if ok else "edit refused"}})
    elif mid == 101 and method is None:
        pass
    elif method == "workspace/executeCommand":
        args = m["params"].get("arguments") or []
        if m["params"]["command"] == "do" and args:
            send({"jsonrpc": "2.0", "id": 200, "method": "workspace/applyEdit", "params": {
                "label": "Do it", "edit": {"changes": {args[0]: [{"range": rng(0, 0, 0, 0), "newText": "// by command\n"}]}}}})
        send({"jsonrpc": "2.0", "id": mid, "result": None})
    elif mid == 100 and method is None:
        ok = m.get("result") == [None, None]
        send({"jsonrpc": "2.0", "method": "window/showMessage", "params": {"type": 1, "message": "configuration answered" if ok else "configuration wrong"}})
    elif method == "textDocument/hover":
        send({"jsonrpc": "2.0", "id": mid, "result": {"contents": {"kind": "markdown", "value": "```zz\nfn thing()\n```\nDoes a thing."}}})
    elif method == "textDocument/definition":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": mid, "result": [{"uri": uri, "range": rng(2, 4, 2, 9)}]})
    elif method == "textDocument/completion":
        send({"jsonrpc": "2.0", "id": mid, "result": {"isIncomplete": False, "items": [
            {"label": "beta", "kind": 3, "sortText": "2", "detail": "fn()"},
            {"label": "alpha", "kind": 6, "sortText": "1", "insertText": "alpha_x"},
            {"label": "snippet", "kind": 15, "sortText": "3", "insertText": "snip(${1:a}, ${2:b})", "insertTextFormat": 2},
            # like a postfix completion: the word becomes `wrap()`, and the text before it goes away
            {"label": "pf", "kind": 15, "sortText": "4", "filterText": "pf", "insertTextFormat": 2,
             "textEdit": {"range": rng(0, 9, 0, 11), "newText": "wrap($0)"},
             "additionalTextEdits": [{"range": rng(0, 0, 0, 9), "newText": ""}]},
        ]}})
    elif method == "textDocument/formatting":
        uri = m["params"]["textDocument"]["uri"]
        opts = m["params"]["options"]
        if "fails" in uri:
            send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32603, "message": "formatter crashed"}})
        elif "silent" in uri:
            pass  # never answers
        elif "opts" in uri:
            # reports what it was asked for
            text = "opts:%d:%s" % (opts["tabSize"], "spaces" if opts["insertSpaces"] else "tabs")
            send({"jsonrpc": "2.0", "id": mid, "result": [{"range": rng(0, 0, 0, 2), "newText": text}]})
        else:
            send({"jsonrpc": "2.0", "id": mid, "result": [{"range": rng(0, 0, 0, 2), "newText": "FORMATTED"}]})
    elif method == "textDocument/rename":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": mid, "result": {"documentChanges": [
            {"textDocument": {"uri": uri, "version": 1}, "edits": [{"range": rng(0, 0, 0, 1), "newText": m["params"]["newName"]}]}]}})
    elif method == "textDocument/codeAction":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": mid, "result": [
            {"title": "Fix it", "kind": "quickfix", "edit": {"changes": {uri: [{"range": rng(0, 0, 0, 0), "newText": "// fixed\n"}]}}},
            {"title": "Run a command", "command": {"title": "x", "command": "do", "arguments": [uri]}},
            {"title": "Client side", "command": {"title": "x", "command": "client.only"}},
            {"title": "Nothing to do", "kind": "refactor"},
        ]})
    elif method == "textDocument/semanticTokens/full":
        send({"jsonrpc": "2.0", "id": mid, "result": {"resultId": "1", "data": [0, 0, 2, 0, 0]}})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": mid, "result": None})
    elif method == "exit":
        break
