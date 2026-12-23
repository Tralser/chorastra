"""Direct adapters to official clients. None use Claw.

Each adapter produces a command (always a subprocess, so it can be canceled by killing the process tree)
and a parser that normalizes output, usage, and native ID. The prompt travels via stdin except in
Antigravity, whose print mode only accepts text as an argument.
"""
from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
from dataclasses import dataclass, field

from . import messages
from .images import b64, read_image

# Environment variables that would bill via API instead of using the authenticated client subscription.
BLOCKED_ENV = {"CODEX_API_KEY", "CODEX_ACCESS_TOKEN", "OPENAI_API_KEY", "OPENAI_BASE_URL", "OPENAI_API_BASE",
               "OPENAI_ORG_ID", "OPENAI_PROJECT", "AZURE_OPENAI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY",
               "GOOGLE_APPLICATION_CREDENTIALS", "GOOGLE_GENAI_USE_VERTEXAI", "GOOGLE_CLOUD_PROJECT",
               "GOOGLE_CLOUD_LOCATION", "GOOGLE_CLOUD_QUOTA_PROJECT", "GOOGLE_GEMINI_BASE_URL", "VERTEX_API_KEY",
               "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL", "CLAUDE_CODE_OAUTH_TOKEN",
               "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN", "GITHUB_TOKEN", "GH_TOKEN"}

RATE_LIMIT = re.compile(r"\b429\b|rate.?limit|usage.?limit|quota|too many requests|limit (?:reached|exceeded)"
                        r"|resource.?exhausted", re.I)
NO_PLAN = re.compile(r"usage_not_included|to use codex with your chatgpt plan|not included in your (?:current )?plan"
                     r"|does not have access to claude|no active subscription|subscription (?:has )?(?:expired|ended)", re.I)
SIGNED_OUT = re.compile(r"not logged in|not signed in|please run /login|401 unauthorized|authentication required"
                        r"|(?:access|refresh)[ _]token (?:has |was |could not be )?(?:expired|invalid|revoked|refreshed)", re.I)
POLICY_REFUSAL = re.compile(
    r"\b(?:content[ _-]policy|policy[ _-]violation|usage[ _-]policy|safety[ _-]filter|"
    r"prohibited[ _-]content|content[ _-]filter|blocked by (?:our |the )?safety|"
    r"moderation[ _-](?:block|flag)|violat(?:es|ed|ing) (?:our |the )?(?:usage |content )?"
    r"(?:policy|policies|terms|guidelines)|request (?:was )?refused|"
    r"refused (?:due to|by) (?:policy|safety)|"
    r"cannot (?:assist|help|fulfill) (?:with )?(?:this|that) request due to)\b|"
    r"finish_reason[\"']?\s*[:=]\s*[\"']?SAFETY",
    re.I,
)
AGY_ARG_LIMIT = 30000  # practical Windows command-line length limit (32,767)
AGY_MARGIN = 6000      # rules, omitted note, images, and Windows quoting added to the prompt
SAFE_ID_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}$")
ALLOWED_EFFORTS = frozenset({"none", "low", "medium", "high", "xhigh", "max"})


def validate_cli_token(value: str | None, field: str) -> str | None:
    """Reject identifiers (model, resume) that start with '-' or contain unsafe characters."""
    if value is None:
        return None
    if not isinstance(value, str) or not SAFE_ID_RE.match(value):
        raise ValueError(messages.text("err_invalid_field", field=field, value=value))
    return value


def validate_effort(effort: str | None) -> str | None:
    """Restrict reasoning effort to the documented closed set."""
    if effort is None:
        return None
    if not isinstance(effort, str) or effort not in ALLOWED_EFFORTS:
        raise ValueError(messages.text("err_effort", value=effort))
    return effort


@dataclass
class Result:
    ok: bool
    output: str = ""
    usage: dict = field(default_factory=dict)
    native_id: str | None = None
    error_class: str | None = None   # rate_limited | provider_error | parse_error | ...
    error: str | None = None


@dataclass
class Spec:
    argv: list[str]
    stdin: str | None
    env: dict
    cwd: str | None = None      # the agent works in its copy, not in the attempt directory
    live: bool = True           # the runner always streams stdout to stream.jsonl live


def clean_env(extra=None):
    env = {k: v for k, v in os.environ.items() if k.upper() not in BLOCKED_ENV}
    env.update({k: v for k, v in (extra or {}).items() if k.upper() not in BLOCKED_ENV})
    return env


# Official install locations, in case the process inherited an old PATH (e.g. launched from an
# app opened before installing the client). Native binaries only, never shims.
KNOWN_EXE = {"claude": [os.path.join(os.path.expanduser("~"), ".local", "bin", "claude.exe")]}


def find_exe(name: str) -> str | None:
    if sys.platform == "win32" and not os.path.dirname(name):
        # Fully qualified candidates suppress the implicit current-directory search.
        directories = (folder.strip('"') for folder in os.get_exec_path())
        path = next((found for folder in directories if os.path.isabs(folder)
                     and (found := shutil.which(os.path.join(folder, name)))), None)
    else:
        path = shutil.which(name)
    if path:
        return path
    return next((p for p in KNOWN_EXE.get(name, []) if os.path.isfile(p)), None)


def native_exe(name: str) -> str:
    """Resolve the executable and reject .cmd/.bat shims, which would pass the prompt through cmd.exe."""
    path = find_exe(name)
    if not path:
        from .provider_setup import CLIENTS

        if client := CLIENTS.get(name):
            raise ValueError(messages.text("cli_err_client_missing", provider=name, url=client[2]))
        raise ValueError(messages.text("cli_executable_missing", name=name))
    if path.lower().endswith((".cmd", ".bat")):
        raise ValueError(messages.text("cli_executable_shim", name=name, path=path))
    return path


def git_exe() -> str:
    """Keep Git lookup on Windows independent of the project directory."""
    if sys.platform != "win32":
        return "git"
    try:
        return native_exe("git")
    except ValueError as exc:
        raise FileNotFoundError(str(exc)) from exc


def validate_agy_argv(argv: list[str]) -> None:
    # Windows measures the complete, quoted command line in UTF-16 code units.
    if len(subprocess.list2cmdline(argv).encode("utf-16-le", errors="surrogatepass")) // 2 > AGY_ARG_LIMIT:
        raise ValueError(messages.text("cli_agy_command_too_long"))


def classify_failure(text: str) -> str:
    text = text or ""
    return ("policy_refusal" if POLICY_REFUSAL.search(text) else
            "no_plan" if NO_PLAN.search(text) else
            "rate_limited" if RATE_LIMIT.search(text) else
            "auth" if SIGNED_OUT.search(text) else "provider_error")


def json_lines(stdout: str):
    """JSON dict events from a JSONL stream, possibly truncated mid-line during live reading."""
    for line in stdout.splitlines():
        try:
            ev = json.loads(line)
        except ValueError:
            continue
        if isinstance(ev, dict):
            yield ev


def delta_text(stdout: str) -> str:
    """Accumulated text from {"delta": "…"} lines (streaming httpcall and fake)."""
    return "".join(str(ev["delta"]) for ev in json_lines(stdout) if isinstance(ev.get("delta"), str))



def tool_flags(provider, pedidas):
    from .tools import flags
    return flags(provider, pedidas)

class Adapter:
    name = "base"
    commercial = False
    simulated = False
    cloud_free = False      # free third-party cloud: public or synthetic data only (hard policy)
    family = None           # quota family within the client (agy: Gemini / Claude and GPT)
    vision = False          # accepts images; admit() rejects or the router excludes those that do not
    max_chars = None        # longest message it takes, with everything attached; None = no practical limit
    herramientas = None     # tools requested for this call (web, mcp:PATH); None = all off

    @property
    def account_key(self):  # account and quota are shared across variants of the same client (agy, agy-claude)
        return self.name

    def resolve_model(self, model, effort):
        """Model name to send; None means let the client choose."""
        return model or getattr(self, "default_model", None)

    def prepare(self, workdir) -> None:
        """Files the client needs in its working directory before starting (e.g. permissions)."""

    def available(self) -> bool:
        return True

    def spec(self, prompt: str, model: str | None, resume: str | None = None,
             effort: str | None = None) -> Spec:
        raise NotImplementedError

    def parse(self, stdout: str, stderr: str, rc: int) -> Result:
        raise NotImplementedError

    def partial(self, stdout: str) -> str:
        """Visible text from an in-progress output (stream.jsonl). Empty string without native streaming."""
        return ""


def supports_streaming(adapter) -> bool:
    """Return True when the adapter overrides `partial()` to expose incremental output."""
    return adapter is not None and type(adapter).partial is not Adapter.partial


CODEX_EFFORT = {"none": "minimal", "max": "xhigh"}   # common vocabulary -> Codex's


class Codex(Adapter):
    """`codex exec --json`: JSONL with thread.started / item.completed / turn.completed(usage)."""
    name, commercial, vision = "codex", True, True
    lean = True

    def available(self):
        return find_exe("codex") is not None

    def spec(self, prompt, model, resume=None, effort=None, images=None, *, permissions=None):
        validate_cli_token(model, "model")
        validate_cli_token(resume, "resume")
        validate_effort(effort)
        imgs = []
        for ref in images or []:     # codex reads the file itself (-i): verify the hash right before
            read_image(ref)
            imgs += ["-i", ref["path"]]
        if resume and imgs:
            raise ValueError(messages.text("err_codex_resume_images"))
        if resume:   # the thread keeps its original sandbox (read-only) and cache
            return Spec([native_exe("codex"), "exec", "resume", "--json", "--skip-git-repo-check",
                         "--ignore-user-config", *tool_flags("codex", self.herramientas), resume, "-"],
                        prompt, clean_env())
        approval, sandbox = permissions or ([], ["-s", "read-only"])
        argv = [native_exe("codex"), *approval, "exec", "--json", *sandbox, "--skip-git-repo-check",
                "--ignore-user-config", "-c", f"model_reasoning_effort={CODEX_EFFORT.get(effort, effort) or 'low'}",
                # chorastra attaches its own context; the repo's AGENTS.md (the attempt runs inside) is not loaded.
                "-c", "project_doc_max_bytes=0", *tool_flags("codex", self.herramientas)]   # web off unless requested
        if self.lean:    # disable features chorastra does not use (subagents, plugins, apps, system skills)
            from .usage import CODEX_LEAN_ARGS
            argv += CODEX_LEAN_ARGS
        if model:
            argv += ["-m", model]
        return Spec(argv + imgs + ["-"], prompt, clean_env())

    def parse(self, stdout, stderr, rc):
        texts, usage, tid, errors, completed = [], {}, None, [], False
        for line in stdout.splitlines():
            try:
                ev = json.loads(line)
            except json.JSONDecodeError:
                continue
            if not isinstance(ev, dict):
                continue
            t = ev.get("type")
            item = ev.get("item") if isinstance(ev.get("item"), dict) else {}
            if t == "thread.started":
                tid = ev.get("thread_id")
            elif t == "item.completed" and item.get("type") == "agent_message":
                texts.append(str(item.get("text", "")))
            elif t == "turn.completed":
                completed = True
                u = ev.get("usage") if isinstance(ev.get("usage"), dict) else {}
                inp, cached = u.get("input_tokens"), u.get("cached_input_tokens")
                usage = {"input_total": inp, "input_cached": cached,
                         "input_uncached": (inp - cached) if None not in (inp, cached) else None,
                         "cache_write": u.get("cache_write_input_tokens"), "output": u.get("output_tokens"),
                         "reasoning": u.get("reasoning_output_tokens"), "coverage": "native", "raw": u}
            elif t in ("turn.failed", "error"):
                errors.append(json.dumps(ev, ensure_ascii=False)[:2000])
        if rc == 0 and completed and texts and not errors:
            return Result(True, texts[-1], usage, tid)
        msg = "\n".join(errors) or (stderr[-2000:] + stdout[-1000:]) or "turn.completed ausente"
        cls = classify_failure(msg) if (rc or errors) else "parse_error"
        return Result(False, "\n".join(texts), usage, tid, cls, msg)

    def partial(self, stdout):      # codex exec --json has no deltas: full messages as they arrive
        out = []
        for ev in json_lines(stdout):
            item = ev.get("item") if isinstance(ev.get("item"), dict) else {}
            if ev.get("type") == "item.completed" and item.get("type") == "agent_message":
                out.append(str(item.get("text", "")))
        return "\n\n".join(out)


# agy does not report which model responded, so Chorastra always requests it explicitly and records it.
AGY_LEVELS = ("low", "medium", "high", "xhigh")
AGY_ALIASES = {"opus": "claude-opus-5-5", "sonnet": "claude-sonnet-5-5", "hydrogen": "gemini-4-hydrogen",
               "neon": "gemini-4-neon", "carbon": "gemini-4-carbon"}
AGY_NO_XHIGH = ("claude-", "gemini-4-carbon")


CLAUDE_ALIASES = ("sonnet", "opus", "haiku")     # aliases accepted by `claude --model`


def model_options(adapter: "Adapter") -> list[str]:
    """Models selectable in the UI. Empty if the provider is already a model (local) or its client chooses (Codex)."""
    if isinstance(adapter, Claude):
        return list(CLAUDE_ALIASES)
    base = getattr(adapter, "model_base", None)
    if base:
        family = base.split("-", 1)[0] + "-"
        return sorted({m for m in AGY_ALIASES.values() if m.startswith(family)})
    return []


def agy_model(base: str, effort: str | None) -> str:
    """Full agy model name: base + level. Preserved as-is if it already includes a level or is an orchestrator."""
    base = AGY_ALIASES.get(base, base)
    if base.rsplit("-", 1)[-1] in AGY_LEVELS or base.startswith("gemini-pro-orchestrator"):
        return base
    lvl = {"none": "low", "max": "xhigh"}.get(effort or "low", effort or "low")
    if lvl == "xhigh" and base.startswith(AGY_NO_XHIGH):
        lvl = "high"
    return f"{base}-{lvl}"


# In text mode agy runs in plan + sandbox without permissions. If the model attempts a command or file read,
# agy denies it and returns an empty response while still billing the full call. Asking explicitly avoided it
# in all audits that included this instruction.
AGY_TEXT_ONLY = ("\n\n[Chorastra] Respond with text only. Do not call tools, run commands, or open files. "
                 "Use the information in this message and state what is missing.")


class Antigravity(Adapter):
    """`agy -p --output-format json`: a single object with status, response, conversation_id, and usage."""
    name, commercial = "agy", True
    family, model_base = "Gemini Models", "gemini-4-hydrogen"
    max_chars = AGY_ARG_LIMIT - AGY_MARGIN      # the message travels on the command line
    account_key = "agy"

    def resolve_model(self, model, effort):
        return agy_model(model or self.model_base, effort)

    def available(self):
        return find_exe("agy") is not None

    def spec(self, prompt, model, resume=None, effort=None):
        validate_cli_token(model, "model")
        validate_cli_token(resume, "resume")
        validate_effort(effort)
        if "\x00" in prompt:
            raise ValueError(messages.text("err_prompt_null"))
        # A prompt starting with "/" or "-" would be parsed as a command or flag: prepend a neutral prefix.
        safe = ("Request:\n" + prompt) if prompt.lstrip()[:1] in ("/", "-") else prompt
        argv = [native_exe("agy"), "-p", safe + AGY_TEXT_ONLY, "--output-format", "json", "--mode", "plan",
                "--sandbox", "--settings", json.dumps({"useG1Credits": False}),
                "--model", self.resolve_model(model, effort)]
        if resume:
            argv += ["--conversation", resume]
        if effort:
            argv += ["--effort", effort]
        validate_agy_argv(argv)
        return Spec(argv, None, clean_env())

    def parse(self, stdout, stderr, rc):
        text = stdout.strip()
        data = None
        for candidate in (text, text.splitlines()[-1] if text else ""):
            try:
                data = json.loads(candidate)
                break
            except json.JSONDecodeError:
                continue
        if not isinstance(data, dict):
            cls = classify_failure(stdout + stderr) if rc else "parse_error"
            return Result(False, stdout[-2000:], {}, None, cls, (stderr or stdout or messages.text("err_empty_output"))[-2000:])
        u = data.get("usage") if isinstance(data.get("usage"), dict) else {}
        # Calibrated against local gen_metadata: input_tokens excludes cache; cache_read is separate.
        # When resuming a conversation, `agy -p` reports cumulative usage: chorastra subtracts the previous turn (cli).
        unc, cached = u.get("input_tokens"), u.get("cache_read_tokens")
        usage = {"input_total": None if unc is None else unc + (cached or 0), "input_cached": cached,
                 "input_uncached": unc, "output": u.get("output_tokens"), "reasoning": u.get("thinking_tokens"),
                 "coverage": "native", "raw": u}
        response = str(data.get("response") or "").strip()
        denied = data.get("denied_actions") or []
        ok = rc == 0 and data.get("status") == "SUCCESS" and bool(response)
        if ok:
            return Result(True, response, usage, data.get("conversation_id"))
        err = json.dumps(data, ensure_ascii=False)[:2500] + stderr[-1000:]
        # SUCCESS with an empty response is not success: usually a denied tool in non-interactive mode.
        cls = "denied_tool" if denied else ("empty_output" if rc == 0 and data.get("status") == "SUCCESS"
                                            else classify_failure(err))
        return Result(False, response, usage, data.get("conversation_id"), cls, err)


CLAUDE_WINDOWS = {"five_hour": "Five Hour Limit Remaining", "seven_day": "Weekly Limit Remaining",
                  "seven_day_opus": "Weekly Opus Limit Remaining", "seven_day_sonnet": "Weekly Sonnet Limit Remaining"}


def claude_rate_windows(events: list[dict]) -> list[dict]:
    """Subscription quota from `rate_limit_event` (stream-json). Only records entries with utilization;
    an event without a percentage (bare 'allowed') is not turned into fabricated data."""
    import datetime as dt
    found = {}
    for ev in events:
        info = ev.get("rate_limit_info") if isinstance(ev.get("rate_limit_info"), dict) else ev
        items = []
        if isinstance(info.get("unifiedWindows"), dict):
            items = [(k, w) for k, w in info["unifiedWindows"].items() if isinstance(w, dict)]
        elif info.get("rateLimitType"):
            items = [(info["rateLimitType"], info)]
        for key, w in items:
            util = w.get("utilization")
            if not isinstance(util, (int, float)):
                continue
            pct = util * 100 if util <= 1 else util
            reset = w.get("resetsAt")
            if isinstance(reset, (int, float)):
                reset = dt.datetime.fromtimestamp(reset, dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
            found[key] = {"window": f"Claude / {CLAUDE_WINDOWS.get(key, key)}", "remaining": round(100 - pct, 1),
                          "resets_at": reset if isinstance(reset, str) else None}
    return list(found.values())


def claude_user_message(prompt: str, images: list[dict]) -> str:
    """A stream-json `user` event with base64 images followed by the text (recommended order)."""
    blocks = [{"type": "image", "source": {"type": "base64", "media_type": r["mime"], "data": b64(r)}}
              for r in images]
    msg = {"type": "user", "message": {"role": "user", "content": blocks + [{"type": "text", "text": prompt}]}}
    return json.dumps(msg, ensure_ascii=False) + "\n"


class Claude(Adapter):
    """`claude -p --output-format json` (official Claude Code CLI, user subscription account).
    No tools (`--tools ""`) and no MCP servers: answers using the context attached by chorastra. The prompt
    travels via stdin (no command-line length limit). API keys are stripped from the environment: never bills by API."""
    name, commercial, vision = "claude", True, True
    NESTED = ("CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT")
    lean, system_prompt = True, None    # lean mode per call (consumo.claude_lean)

    def available(self):
        return find_exe("claude") is not None

    def spec(self, prompt, model, resume=None, effort=None, images=None):
        validate_cli_token(model, "model")
        validate_cli_token(resume, "resume")
        validate_effort(effort)
        # stream-json (+ --verbose, required) to receive rate_limit_event with subscription quota.
        # dontAsk denies whatever was not allowed. Plan mode did too, but it made Claude plan instead of answering.
        mode = "plan" if any(str(h).startswith("mcp:") for h in self.herramientas or ()) else "dontAsk"
        argv = [native_exe("claude"), "-p", "--output-format", "stream-json", "--verbose", "--permission-mode", mode,
                *tool_flags("claude", self.herramientas),     # --tools "" and no MCP, except requested tools
                "--include-partial-messages"]   # text deltas
        if images:   # with images, the user message goes via stdin as a stream-json event
            argv += ["--input-format", "stream-json"]
            prompt = claude_user_message(prompt, images)
        if model:
            argv += ["--model", model]
        if effort:
            argv += ["--effort", {"none": "low"}.get(effort, effort)]
        if resume:
            argv += ["--resume", resume]
        env = {k: v for k, v in clean_env().items() if k.upper() not in self.NESTED}
        if self.lean:
            from .usage import claude_lean
            claude_lean(argv, env, self.system_prompt)
        return Spec(argv, prompt, env)

    def parse(self, stdout, stderr, rc):
        data, rate_events = None, []
        try:                                          # single-object json output (legacy format)
            one = json.loads(stdout.strip())
            data = one if isinstance(one, dict) else None
        except json.JSONDecodeError:
            pass
        if data is None:                              # stream-json: one event per line
            for line in stdout.splitlines():
                try:
                    ev = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if isinstance(ev, dict) and ev.get("type") == "result":
                    data = ev
                elif isinstance(ev, dict) and ev.get("type") == "rate_limit_event":
                    rate_events.append(ev)
        if not isinstance(data, dict):
            cls = classify_failure(stdout + stderr) if rc else "parse_error"
            return Result(False, stdout[-2000:], {}, None, cls, (stderr or stdout or messages.text("err_empty_output"))[-2000:])
        u = data.get("usage") if isinstance(data.get("usage"), dict) else {}
        unc, cr, cc = u.get("input_tokens"), u.get("cache_read_input_tokens"), u.get("cache_creation_input_tokens")
        usage = {"input_total": None if unc is None else unc + (cr or 0) + (cc or 0), "input_cached": cr,
                 "input_uncached": None if unc is None else unc + (cc or 0), "cache_write": cc,
                 "output": u.get("output_tokens"),
                 "reasoning": (u.get("output_tokens_details") or {}).get("thinking_tokens"),
                 "cost_usd_reported": data.get("total_cost_usd"), "coverage": "native",
                 "models_used": sorted((data.get("modelUsage") or {}).keys()),   # requested alias may not apply
                 "quota_obs": claude_rate_windows(rate_events), "rate_events": len(rate_events),
                 "raw": {k: u.get(k) for k in ("input_tokens", "cache_read_input_tokens",
                                               "cache_creation_input_tokens", "output_tokens")}}
        result = str(data.get("result") or "").strip()
        ok = rc == 0 and data.get("is_error") is False and data.get("subtype") == "success" and bool(result)
        if ok:
            return Result(True, result, usage, data.get("session_id"))
        err = json.dumps({k: data.get(k) for k in ("subtype", "is_error", "result", "num_turns")},
                         ensure_ascii=False) + stderr[-800:]
        cls = ("no_plan" if NO_PLAN.search(result) else
               "auth" if re.search(r"not logged in|/login|authenticat", result, re.I) else
               "policy_refusal" if (data.get("subtype") == "refusal" or data.get("stop_reason") == "refusal"
                                    or POLICY_REFUSAL.search(result + "\n" + stderr)) else
               "rate_limited" if RATE_LIMIT.search(result + stderr) else
               "empty_output" if not result else "provider_error")
        return Result(False, "", usage, data.get("session_id"), cls, err)

    def partial(self, stdout):
        """`text_delta` deltas from --include-partial-messages; falls back to full `assistant` messages."""
        deltas, full = [], []
        for ev in json_lines(stdout):
            if ev.get("type") == "stream_event":
                e = ev.get("event") if isinstance(ev.get("event"), dict) else {}
                d = e.get("delta") if isinstance(e.get("delta"), dict) else {}
                if e.get("type") == "content_block_delta" and d.get("type") == "text_delta":
                    deltas.append(str(d.get("text", "")))
            elif ev.get("type") == "assistant":
                msg = ev.get("message") if isinstance(ev.get("message"), dict) else {}
                for b in msg.get("content") or []:
                    if isinstance(b, dict) and b.get("type") == "text":
                        full.append(str(b.get("text", "")))
        return "".join(deltas) or "\n\n".join(full)


class HttpLocal(Adapter):
    """Local models over loopback HTTP (native Ollama or Strata OpenAI-compatible)."""
    commercial = False

    def __init__(self, name, url, default_model, style, vision=False):
        self.name, self.url, self.default_model, self.style = name, url, default_model, style
        self.vision = vision     # for the default model; with -m another model, the server decides

    def spec(self, prompt, model, resume=None, effort=None, images=None):
        from .policy import PolicyError, owner_restrictions
        selected = model or self.default_model
        if selected.casefold() in owner_restrictions("excluded_local_models"):
            raise PolicyError(messages.text("err_model_excluded"))
        payload = {"url": self.url, "style": self.style, "model": selected, "prompt": prompt,
                   "stream": True}       # {"delta": ...} per line, with the final result on the last line
        if images:
            payload["images"] = [{"mime": r["mime"], "b64": b64(r)} for r in images]
        return Spec([sys.executable, "-B", "-m", "chorastra.httpcall"], json.dumps(payload), clean_env())

    def parse(self, stdout, stderr, rc):
        lines = [x for x in stdout.splitlines() if x.strip()]
        try:
            data = json.loads(lines[-1]) if lines else None      # with streaming, the result is the last line
        except json.JSONDecodeError:
            data = None
        if not isinstance(data, dict):
            return Result(False, "", {}, None, "parse_error", (stderr or stdout or messages.text("err_empty_output"))[-2000:])
        if rc != 0 or "error" in data or "output" not in data:
            return Result(False, "", {}, None, data.get("error_class", "provider_error"), str(data.get("error", stderr)))
        return Result(True, str(data["output"]), data.get("usage") or {}, None)

    def partial(self, stdout):
        return delta_text(stdout)


class Fake(Adapter):
    """Simulated provider for contract tests. Its attempts are marked simulated=1."""
    simulated = True

    def __init__(self, name="fake", behavior="ok", commercial=False, vision=True):
        self.name, self.behavior, self.commercial, self.vision = name, behavior, commercial, vision

    def spec(self, prompt, model, resume=None, effort=None, images=None):
        if images:   # verifies hashes like a real adapter and records them for tests
            prompt = f"[{len(images)} img {sum(len(read_image(r)) for r in images)} B] " + prompt
        return Spec([sys.executable, "-B", "-m", "chorastra.fake", self.behavior], prompt, clean_env())

    def parse(self, stdout, stderr, rc):
        if rc != 0:
            return Result(False, "", {}, None, classify_failure(stderr), stderr[-2000:])
        data = json.loads([x for x in stdout.splitlines() if x.strip()][-1])
        return Result(True, data["output"], data["usage"], data.get("id"))

    def partial(self, stdout):
        return delta_text(stdout)


class AntigravityClaude(Antigravity):
    """Claude (Sonnet/Opus) served by Antigravity: same account as agy, 'Claude and GPT models' quota."""
    name = "agy-claude"
    family, model_base = "Claude and GPT models", "claude-sonnet-5-5"

    def resolve_model(self, model, effort):
        m = agy_model(model or self.model_base, effort)
        if not m.startswith("claude-"):
            raise ValueError(messages.text("err_agy_claude_model", model=m))
        return m


def registry(config: dict | None = None) -> dict[str, Adapter]:
    from .local_models import profiles
    from .policy import owner_restrictions
    cfg = config or {}
    reg = {
        "codex": Codex(),
        "agy": Antigravity(),
        "agy-claude": AntigravityClaude(),
        "claude": Claude(),
    }
    blocked = owner_restrictions("excluded_local_models")
    reg.update((model["name"], HttpLocal(model["name"], model["url"], model["model"], model["style"], model["vision"]))
               for model in profiles(cfg) if model["model"].casefold() not in blocked)
    reg["claude"].lean = cfg.get("claude_lean", True) is not False
    reg["codex"].lean = cfg.get("codex_lean", True) is not False
    reg["claude"].system_prompt = cfg.get("claude_system_prompt") or None   # opt-in, pending measurement
    return reg
