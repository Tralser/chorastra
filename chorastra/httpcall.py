"""Local HTTP call subprocess (loopback). Killing this process closes the connection and cancels.
No inherited proxies or redirects: the prompt can only reach the specified local port."""
import http.client
import json
import sys
import time
import urllib.error
import urllib.request
from urllib.parse import urlparse

from . import messages

LOOPBACK = ("127.0.0.1", "localhost", "::1")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise urllib.error.HTTPError(req.full_url, code, messages.text("err_http_redirect", url=newurl), headers, fp)


def fail(msg, cls, rc=1):
    print(json.dumps({"error": msg, "error_class": cls}, ensure_ascii=False))
    return rc


def user_message(p: dict) -> dict:
    """Ollama receives images as `images` (base64); OpenAI style (Strata), as image_url parts."""
    images = p.get("images") or []
    if not images:
        return {"role": "user", "content": p["prompt"]}
    if p["style"] == "ollama":
        return {"role": "user", "content": p["prompt"], "images": [i["b64"] for i in images]}
    parts = [{"type": "image_url", "image_url": {"url": f"data:{i['mime']};base64,{i['b64']}"}} for i in images]
    return {"role": "user", "content": parts + [{"type": "text", "text": p["prompt"]}]}


def main():
    p = json.loads(sys.stdin.read())
    u = urlparse(p["url"])
    if u.scheme != "http" or u.hostname not in LOOPBACK:
        return fail(messages.text("err_http_remote", scheme=u.scheme, host=u.hostname), "policy", 2)
    stream = bool(p.get("stream"))
    body = {"model": p["model"], "messages": [user_message(p)], "stream": stream}
    if p["style"] == "ollama":
        body["think"] = False
    elif stream:
        body["stream_options"] = {"include_usage": True}
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    req = urllib.request.Request(p["url"], json.dumps(body).encode(), {"Content-Type": "application/json"})
    t0 = time.time()
    try:
        with opener.open(req, timeout=600) as r:
            if stream:
                out, data = leer_stream(r, p["style"])
            else:
                data = json.loads(r.read())
                out = None
    except urllib.error.HTTPError as e:
        return fail(f"HTTP {e.code}: {e.read(500).decode('utf-8', 'replace')}", "rate_limited" if e.code == 429 else "provider_error")
    except (urllib.error.URLError, ConnectionError, TimeoutError) as e:
        return fail(messages.text("err_http_down", detail=e), "unavailable")
    except (http.client.HTTPException, json.JSONDecodeError, OSError) as e:
        return fail(messages.text("err_http_answer", kind=type(e).__name__, detail=e), "parse_error")
    try:
        if p["style"] == "ollama":
            out = data["message"]["content"] if out is None else out
            usage = {"input_total": data.get("prompt_eval_count"), "output": data.get("eval_count"),
                     "local_seconds": round(time.time() - t0, 3), "coverage": "native"}
        else:
            out = data["choices"][0]["message"]["content"] if out is None else out
            uu = data.get("usage") or {}
            usage = {"input_total": uu.get("prompt_tokens"), "output": uu.get("completion_tokens"),
                     "local_seconds": round(time.time() - t0, 3), "coverage": "native" if uu else "none"}
    except (KeyError, IndexError, TypeError) as e:
        return fail(f"Formato inesperado: {type(e).__name__}: {e}", "parse_error")
    print(json.dumps({"output": out, "usage": usage}, ensure_ascii=False))
    return 0


def delta(text: str) -> None:
    """Output each chunk immediately on its own line so the UI can display it as it arrives."""
    if text:
        print(json.dumps({"delta": text}, ensure_ascii=False), flush=True)


def leer_stream(r, style: str) -> tuple[str, dict]:
    """Reads NDJSON (Ollama) or SSE (OpenAI-compatible). Returns the full text and the last object with usage."""
    parts, last = [], {}
    for raw in r:
        line = raw.decode("utf-8", "replace").strip()
        if style != "ollama":
            if not line.startswith("data:"):
                continue
            line = line[5:].strip()
            if line == "[DONE]":
                break
        if not line:
            continue
        ev = json.loads(line)
        if not isinstance(ev, dict):
            continue
        if ev.get("error"):
            raise http.client.HTTPException(messages.text("err_http_server", detail=str(ev['error'])[:300]))
        if style == "ollama":
            piece = (ev.get("message") or {}).get("content") or ""
            if ev.get("done"):
                last = ev
        else:
            ch = ev.get("choices") or []
            piece = ((ch[0].get("delta") or {}).get("content") or "") if ch and isinstance(ch[0], dict) else ""
            if ev.get("usage"):
                last = ev
        parts.append(piece)
        delta(piece)
    return "".join(parts), last


if __name__ == "__main__":
    sys.exit(main())
