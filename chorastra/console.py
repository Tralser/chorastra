"""Interactive Planetarium terminal console (Hermes/Ollama-style REPL, stdlib only)."""
from __future__ import annotations

from dataclasses import dataclass, field
import json
from pathlib import Path
import shlex
import sys
import threading
import time

try:  # Optional on Windows; provides arrow-key history on POSIX terminals.
    import readline  # noqa: F401
except ImportError:
    readline = None

from . import adapters as ad
from . import messages, term
from .policy import PolicyError, load_config, state_home

MODES = ("chat", "council", "audit", "plan", "agent")
DATA_LEVELS = ("public", "synthetic", "personal", "work")
_PAID_PROVIDERS = ("codex", "claude", "agy", "agy-claude")
_STREAM_TAIL_BYTES = 2_000_000
_YES_TOKENS = frozenset({"y", "yes", "s", "si", "sí"})


@dataclass
class ConsoleState:
    project: str = "general"
    session: str = "main"
    mode: str = "chat"
    providers: list[str] = field(default_factory=lambda: ["auto"])
    model: str | None = None
    auditor: str | None = None
    folder: str | None = None
    data: str = "personal"
    last_task: str | None = None
    last_agent_task: str | None = None
    last_plan_task: str | None = None


class ConsoleStreamer:
    """Incrementally write streaming text while hiding uppercase `MEMORIA(` lines outside fences."""

    def __init__(self, stream, theme: term.Theme, *, indent: str = "  "):
        self.stream = stream
        self.theme = theme
        self.indent = indent
        self.emitted_any = False
        self._at_line_start = True
        self._ends_with_nl = True
        self._in_fence = False
        self._fence_char = ""
        self._fence_len = 0
        self._line_buf = ""
        self._decided = False
        self._suppress = False

    def _raw_write(self, text: str) -> None:
        if not text:
            return
        safe = self.theme.safe(text)
        self.stream.write(safe)
        self.stream.flush()
        self.emitted_any = True
        self._ends_with_nl = safe.endswith("\n")

    def _emit_prefix_if_needed(self) -> None:
        if self._at_line_start:
            self._raw_write(self.indent)
            self._at_line_start = False

    def _check_fence_toggle(self, stripped: str) -> None:
        ch = stripped[0] if stripped else ""
        if ch not in ("`", "~"):
            return
        count = len(stripped) - len(stripped.lstrip(ch))
        if count < 3:
            return
        rest = stripped[count:].strip()
        if not self._in_fence:
            self._in_fence = True
            self._fence_char = ch
            self._fence_len = count
        elif ch == self._fence_char and count >= self._fence_len and not rest:
            self._in_fence = False
            self._fence_char = ""
            self._fence_len = 0

    def _normalize_probe(self, text: str) -> str:
        s = text.lstrip()
        while s and s[0] in ("-", "*", "+", ">", "`", "_"):
            if s.startswith(("- ", "* ", "+ ", "> ")):
                s = s[2:].lstrip()
            elif s.startswith(("**", "__")):
                s = s[2:].lstrip()
            elif s.startswith(("`", "*", "_")):
                s = s[1:].lstrip()
            elif s in ("-", "*", "+", ">"):
                return ""
            else:
                break
        return s

    def _decide_prefix(self) -> bool:
        stripped = self._line_buf.lstrip()
        if not stripped:
            return False
        probe = self._normalize_probe(stripped)
        if not probe:
            # Wait past leading bullet/quote/emphasis markers before deciding.
            if len(stripped) < 16:
                return False
        if not self._in_fence and probe.startswith("MEMORIA("):
            self._suppress = True
            self._decided = True
            return True
        # Wait briefly if the prefix could still turn into `MEMORIA(` or a fence marker.
        if not self._in_fence and probe and "MEMORIA(".startswith(probe) and len(probe) < 8:
            return False
        if stripped[0] in ("`", "~") and len(stripped) < 4:
            return False
        self._decided = True
        self._suppress = False
        self._check_fence_toggle(stripped)
        self._emit_prefix_if_needed()
        self._raw_write(self._line_buf)
        self._line_buf = ""
        return True

    def write(self, chunk: str) -> None:
        if not chunk:
            return
        for ch in chunk:
            if ch == "\r":
                continue
            if ch == "\n":
                if not self._decided:
                    stripped = self._line_buf.lstrip()
                    probe = self._normalize_probe(stripped)
                    if not self._in_fence and probe.startswith("MEMORIA("):
                        self._suppress = True
                    else:
                        self._check_fence_toggle(stripped)
                        if self._line_buf:
                            self._emit_prefix_if_needed()
                            self._raw_write(self._line_buf)
                if not self._suppress:
                    self._raw_write("\n")
                self._line_buf = ""
                self._decided = False
                self._suppress = False
                self._at_line_start = True
                continue
            if self._decided:
                if not self._suppress:
                    self._emit_prefix_if_needed()
                    self._raw_write(ch)
            else:
                self._line_buf += ch
                self._decide_prefix()

    def finish(self) -> None:
        if not self._decided and self._line_buf:
            stripped = self._line_buf.lstrip()
            probe = self._normalize_probe(stripped)
            if not (not self._in_fence and probe.startswith("MEMORIA(")):
                self._emit_prefix_if_needed()
                self._raw_write(self._line_buf)
                self._suppress = False
        self._line_buf = ""
        if self.emitted_any and not self._ends_with_nl:
            self._raw_write("\n")


def _default_providers(cfg: dict) -> list[str]:
    from .local_models import profiles
    local_rows = profiles(cfg)
    if local_rows:
        return [local_rows[0]["name"]]
    if cfg.get("allow_commercial") is True:
        return ["auto"]
    return ["auto"]


def _mode_label(mode: str, cfg: dict) -> str:
    keys = {
        "chat": "chat",
        "council": "console_mode_council",
        "audit": "console_mode_audit",
        "plan": "plan",
        "agent": "console_mode_agent",
    }
    return messages.text(keys[mode], cfg).lower() if mode in keys else mode


def _providers_label(providers: list[str]) -> str:
    if not providers:
        return "auto"
    if providers[0] == "auto" and len(providers) > 1:
        return " ".join(providers)
    return ", ".join(providers)


def _provider_display(state: ConsoleState, cfg: dict) -> str:
    from .local_models import profiles
    base = _providers_label(state.providers)
    if state.model:
        return f"{base} ({state.model})"
    if len(state.providers) == 1:
        prof_map = {p["name"]: p["model"] for p in profiles(cfg)}
        if state.providers[0] in prof_map:
            return f"{state.providers[0]} ({prof_map[state.providers[0]]})"
    return base


def _paid_summary(store, cfg: dict, th: term.Theme) -> tuple[str, bool]:
    """Read-only 0-token summary of paid clients reusing models.windows (no subprocesses)."""
    from .models import display_name, windows
    if cfg.get("allow_commercial") is not True:
        return th.style(messages.text("console_no_paid_enabled", cfg), "muted"), False
    reg = ad.registry(cfg)
    prov_cfgs = cfg.get("providers") or {}
    parts: list[str] = []
    any_ready = False
    for name in ("codex", "claude", "agy"):
        adapter = reg.get(name)
        if not adapter or not adapter.available():
            continue
        if (prov_cfgs.get(name) or {}).get("enabled") is False:
            continue
        any_ready = True
        wins = windows(store, name, getattr(adapter, "family", None))
        label = display_name(name)
        if wins:
            # Show the tightest remaining window so limits stand out immediately.
            pct = round(min(float(w["remaining"]) for w in wins))
            tone = th.quota_tone(pct, reserve=float(cfg.get("quota_reserve_pct", 5)))
            icon = th.icon("paid" if tone == "cyan" else "warn")
            parts.append(f"{icon} {th.style(label, 'cream')} {th.style(f'{pct}%', tone)}")
        else:
            parts.append(f"{th.icon('paid')} {th.style(label, 'cream')}")
    if not parts:
        return th.style(messages.text("console_no_paid_ready", cfg), "muted"), False
    return f" {th.style(th.sym('dot'), 'faint')} ".join(parts), any_ready


def _local_summary(cfg: dict, th: term.Theme) -> tuple[str, bool]:
    """Instant config-only summary of configured local model profiles (no network blocking)."""
    from .local_models import profiles
    rows = profiles(cfg)
    if not rows:
        return th.style(messages.text("console_no_local", cfg), "muted"), False
    shown = rows[:3]
    parts = [f"{th.icon('local')} {th.style(r['name'], 'cream')}" for r in shown]
    if len(rows) > 3:
        parts.append(th.style(f"+{len(rows) - 3}", "muted"))
    return f" {th.style(th.sym('dot'), 'faint')} ".join(parts), True


def _orbit_emblem(th: term.Theme) -> list[str]:
    """Symmetric 5-line astrolabe emblem inspired by the Chorastra orbit SVG (width 19)."""
    if not th.unicode_ok:
        return [
            th.style("  .            *   ", "faint"),
            th.style("    +--------", "brass") + th.style("o", "brass_bright", bold=True) + th.style("+    ", "brass"),
            th.style("    |    ", "brass") + th.style("*", "cream", bold=True) + th.style("    |    ", "brass"),
            th.style("    +---------+    ", "brass"),
            th.style("  *       .        ", "faint"),
        ]
    return [
        th.style("  ·    .     *     ", "faint"),
        (
            "    "
            + th.style("╭────────", "brass")
            + th.style("●", "brass_bright", bold=True)
            + th.style("╮", "brass")
            + "    "
        ),
        (
            "    "
            + th.style("│", "brass")
            + "    "
            + th.style("◉", "cyan", bold=True)
            + "    "
            + th.style("│", "brass")
            + "    "
        ),
        "    " + th.style("╰─────────╯", "brass") + "    ",
        th.style("  *       ·     .  ", "faint"),
    ]


def render_banner(
    state: ConsoleState,
    cfg: dict,
    store,
    *,
    theme: term.Theme | None = None,
) -> str:
    """Render the Hermes/Ollama-inspired Planetarium opening frame (0 tokens, instant)."""
    from .version import project_version
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    ver = project_version()
    brand_title = f"{th.icon('brand')} {th.style('Chorastra', 'brass_bright', bold=True)}"
    if ver:
        brand_title += " " + th.style(f"v{ver}", "muted")

    paid_str, paid_ready = _paid_summary(store, cfg, th)
    local_str, local_ready = _local_summary(cfg, th)
    dot_sp = f" {th.style(th.sym('dot'), 'faint')} "
    hints = dot_sp.join(th.style(tok, "muted") for tok in ("/help", "/mode", "/p", "/check", "/exit"))

    lbl_w = 11
    def info_row(label_key: str, val: str) -> str:
        lbl = t(label_key)
        pad = " " * max(1, lbl_w - term.visible_len(lbl))
        return f"{th.style(lbl, 'muted')}{pad}{val}"

    proj_val = f"{th.style(state.project, 'cream', bold=True)}{th.dot()}{th.style(state.session, 'muted')}"
    mode_val = th.style(_mode_label(state.mode, cfg), "brass")
    prov_val = th.style(_provider_display(state, cfg), "cyan")

    right_rows = [
        info_row("console_label_project", proj_val),
        info_row("console_label_mode", mode_val),
        info_row("console_label_provider", prov_val),
        info_row("console_label_paid", paid_str),
        info_row("local_label", local_str),
    ]
    if state.folder:
        folder_name = Path(state.folder).name or state.folder
        right_rows.append(info_row("console_label_folder", th.style(folder_name, "cream")))
    right_rows.append(info_row("console_label_commands", hints))

    outer_max = min(th.width, 84)
    if outer_max >= 74:
        art = _orbit_emblem(th)
        if len(right_rows) > len(art):
            art = art + [" " * 19] * (len(right_rows) - len(art))
        elif len(art) > len(right_rows):
            right_rows = right_rows + [""] * (len(art) - len(right_rows))
        body = [f"{a}  {r}" for a, r in zip(art, right_rows)]
        tag_right = t("console_banner_tagline")
    else:
        body = list(right_rows)
        tag_right = ""

    lines = th.box(body, title=brand_title, right=tag_right, indent=2, max_width=outer_max)
    if not (paid_ready or local_ready):
        tip = t("console_setup_tip")
        lines.extend(["", *th.summary_lines(tip, color="warn")])
    else:
        lines.extend(["", *th.wrap(t("console_ready_tip"), indent=2, color="muted")])
    return "\n".join(lines)


def render_help_box(cfg: dict, *, theme: term.Theme | None = None) -> str:
    """Render grouped slash commands inside a clean Planetarium frame."""
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    groups = (
        ("console_help_sec_talk", (
            ("/mode [m]", "console_help_mode"),
            ("/p <name...>", "console_help_provider"),
            ("/model [id]", "console_help_model"),
            ("/auditor [p]", "console_help_auditor"),
            ("/project [p]", "console_help_project"),
            ("/session [s]", "console_help_session"),
            ("/new [s]", "console_help_new"),
            ("/data <lvl>", "console_help_data"),
            ("/estimate <q>", "console_help_estimate"),
        )),
        ("console_help_sec_inspect", (
            ("/check", "console_help_check"),
            ("/models", "console_help_models"),
            ("/quota", "console_help_quota"),
            ("/usage", "console_help_usage"),
            ("/brief [upd]", "console_help_brief"),
            ("/memory [q]", "console_help_memory"),
            ("/list [n]", "console_help_list"),
            ("/show <task>", "console_help_show"),
        )),
        ("console_help_sec_agent", (
            ("/folder <dir>", "console_help_folder"),
            ("/changes [id]", "console_help_changes"),
            ("/apply [id]", "console_help_apply"),
            ("/undo [id]", "console_help_undo"),
            ("/plan run <id>", "console_help_plan_run"),
        )),
        ("console_help_sec_ui", (
            ("/setup", "console_help_setup"),
            ("/lang en|es", "console_help_lang"),
            ("/clear", "console_help_clear"),
            ("/exit", "console_help_exit"),
        )),
    )
    outer_max = min(th.width, 84)
    inner = max(20, outer_max - 2 - 4)
    cmd_w = 16
    body: list[str] = []
    for gi, (sec_key, rows) in enumerate(groups):
        if gi > 0:
            body.append("")
        body.append(th.style(t(sec_key), "brass", bold=True))
        for cmd_s, desc_key in rows:
            desc = t(desc_key)
            pad = " " * max(1, cmd_w - len(cmd_s))
            avail = inner - cmd_w
            if avail >= 22:
                import textwrap
                chunks = textwrap.wrap(th.safe(desc), width=avail, break_long_words=True, break_on_hyphens=False) or [""]
                body.append(f"{th.style(cmd_s, 'cyan')}{pad}{th.style(chunks[0], 'cream')}")
                for extra in chunks[1:]:
                    body.append(f"{' ' * cmd_w}{th.style(extra, 'cream')}")
            else:
                body.append(th.style(cmd_s, "cyan"))
                body.append("  " + th.style(th.truncate(desc, max(8, inner - 2)), "muted"))
    body.extend(["", th.style(t("console_help_multiline"), "muted")])
    return "\n".join(th.box(body, title=t("console_help_title"), indent=2, max_width=outer_max))


def format_prompt(state: ConsoleState, cfg: dict, *, theme: term.Theme | None = None) -> str:
    """Build the compact Planetarium interactive prompt string."""
    th = term.current() if theme is None else theme
    loc = f"{state.project}/{state.session}"
    mode_lbl = _mode_label(state.mode, cfg)
    prov_lbl = _providers_label(state.providers)
    chev = th.sym("chevron")
    if th.color_mode == "none":
        return f"  {loc} {th.sym('dot')} {mode_lbl} {th.sym('dot')} {prov_lbl} {chev} "
    return (
        f"  {th.style(loc, 'muted')}"
        f"{th.dot()}"
        f"{th.style(mode_lbl, 'brass')}"
        f"{th.dot()}"
        f"{th.style(prov_lbl, 'cyan')}"
        f" {th.style(chev, 'brass_bright', bold=True)} "
    )


def _format_attempt_footer(att: dict, cfg: dict, th: term.Theme) -> str:
    from .cli_tasks import status_label
    parts: list[str] = [status_label(att.get("status"), cfg)]
    if att.get("duration_s") is not None:
        parts.append(f"{att['duration_s']}s")
    usage = json.loads(att.get("usage") or "{}")
    if usage.get("input_total") is not None or usage.get("output") is not None:
        parts.append(messages.text(
            "console_usage_in_out",
            cfg,
            input=int(usage.get("input_total") or 0),
            output=int(usage.get("output") or 0),
        ))
    return f" {th.sym('dot')} ".join(parts)


def _stream_single_attempt(
    store,
    tid: str,
    aid: str,
    adapter,
    model: str | None,
    prompt: str,
    home: Path,
    cfg: dict,
    a,
    *,
    opts: dict | None = None,
    stream=None,
    theme: term.Theme | None = None,
) -> tuple[dict, list[dict]]:
    """Run one attempt while streaming deltas live from stream.jsonl and handling Ctrl+C cancel."""
    from .cli_tasks import _attempt_error_hint
    from .memory import strip_memory_lines
    from .models import display_name
    from .runner import run_task

    out_stream = sys.stdout if stream is None else stream
    th = term.current(out_stream) if theme is None else theme
    is_tty = bool(hasattr(out_stream, "isatty") and out_stream.isatty() and not th.plain)
    can_stream = ad.supports_streaming(adapter)
    label = display_name(adapter.name)
    icon_name = "paid" if adapter.commercial else "local"
    stream_path = home / "runs" / aid / "stream.jsonl"
    done = threading.Event()
    box: dict = {}
    run_opts = opts or {"effort": getattr(a, "effort", None)}

    def _worker():
        try:
            box["result"] = run_task(
                store, tid, [(aid, adapter, model)], prompt, home / "runs",
                timeout_s=getattr(a, "timeout", None) or cfg["timeout_s"],
                opts=run_opts,
            )
        except BaseException as exc:
            box["error"] = exc
        finally:
            done.set()

    worker = threading.Thread(target=_worker, daemon=True)
    worker.start()

    prog = term.Progress(th, stream=out_stream) if is_tty else None
    streamer = ConsoleStreamer(out_stream, th, indent="  ")
    header_printed = False
    last_len = 0
    t0 = time.monotonic()

    try:
        while not done.is_set():
            if can_stream and stream_path.is_file():
                try:
                    with stream_path.open("rb") as fh:
                        size = fh.seek(0, 2)
                        fh.seek(max(0, size - _STREAM_TAIL_BYTES))
                        raw = fh.read().decode("utf-8", "replace")
                    partial = adapter.partial(raw)
                except OSError:
                    partial = ""
                if len(partial) > last_len:
                    if not header_printed:
                        if prog is not None:
                            prog.clear()
                        out_stream.write(f"\n  {th.icon(icon_name)} {th.style(label, 'brass_bright', bold=True)}\n")
                        out_stream.flush()
                        header_printed = True
                    streamer.write(partial[last_len:])
                    last_len = len(partial)
            if not header_printed and prog is not None:
                secs = max(0, int(time.monotonic() - t0))
                elapsed = messages.text("cli_progress_elapsed", cfg, secs=secs)
                st_key = "cli_progress_waiting" if can_stream else "cli_progress_waiting_full"
                prog.update(prog.format_line(label, elapsed, messages.text(st_key, cfg)))
            done.wait(0.06 if can_stream else 0.2)
    except KeyboardInterrupt:
        store.request_cancel(tid)
        if prog is not None:
            prog.clear()
        if streamer.emitted_any:
            streamer.finish()
        worker.join(timeout=2.5)
        out_stream.write(f"\n  {th.icon('warn')} {th.style(messages.text('console_cancelled', cfg), 'warn')}\n")
        out_stream.flush()
        return store.task(tid)

    worker.join(timeout=1.0)
    if prog is not None and not header_printed:
        prog.clear()
    if "error" in box:
        raise box["error"]
    task, attempts = box["result"]
    att = next((r for r in attempts if r["id"] == aid), attempts[-1] if attempts else {})

    # Flush any final streamed delta written right before the worker finished.
    final_text = strip_memory_lines(att.get("output") or "")
    if header_printed:
        if stream_path.is_file() and can_stream:
            try:
                raw = stream_path.read_bytes()[-_STREAM_TAIL_BYTES:].decode("utf-8", "replace")
                partial = adapter.partial(raw)
                if len(partial) > last_len:
                    streamer.write(partial[last_len:])
            except OSError:
                pass
        streamer.finish()
    else:
        out_stream.write(f"\n  {th.icon(icon_name)} {th.style(label, 'brass_bright', bold=True)}\n")
        if final_text:
            out_stream.write(th.markdown(final_text, indent=2) + "\n")
        elif att.get("status") == "succeeded":
            out_stream.write(f"  {th.style(messages.text('console_stream_empty', cfg), 'muted')}\n")
        out_stream.flush()

    if att.get("status") != "succeeded":
        hint = _attempt_error_hint(tid, adapter.name, att.get("error_class"), att.get("error") or "", cfg)
        err_msg = hint or f"[{att.get('error_class')}] {att.get('error') or ''}".strip()
        for line in th.wrap(err_msg, indent=2, color="warn" if hint else "error"):
            out_stream.write(line + "\n")
    footer = _format_attempt_footer(att, cfg, th)
    out_stream.write(f"  {th.style(footer, 'faint')}\n\n")
    out_stream.flush()
    return task, attempts


def _confirm_prompt(prompt_text: str, *, input_fn=input) -> bool:
    try:
        answer = input_fn(prompt_text).strip().lower()
    except (EOFError, KeyboardInterrupt):
        return False
    return answer in _YES_TOKENS


def _latest_task_id(store, kind: str | None = None) -> str | None:
    if kind:
        rows = store.query("SELECT id FROM tasks WHERE kind=? ORDER BY created_at DESC LIMIT 1", (kind,))
    else:
        rows = store.query("SELECT id FROM tasks ORDER BY created_at DESC LIMIT 1")
    return rows[0]["id"] if rows else None


def _dispatch_cli(parser, argv: list[str], *, ask_stream=None) -> int:
    ns = parser.parse_args(argv)
    if ask_stream is not None and getattr(ns, "cmd", None) == "ask":
        return ask_stream(ns) or 0
    return ns.fn(ns) or 0


def _ask_argv_for_state(state: ConsoleState, prompt: str, *, providers: list[str] | None = None,
                        auditor: str | None = None, estimate: bool = False) -> list[str]:
    argv = ["ask", prompt, "--project", state.project, "--session", state.session, "--data", state.data]
    chosen = state.providers if providers is None else providers
    for prov in chosen:
        argv.extend(["-p", prov])
    if state.model and len(chosen) == 1 and chosen[0] != "auto":
        argv.extend(["-m", state.model])
    if state.folder:
        argv.extend(["--repo", state.folder])
    if auditor:
        argv.extend(["--auditor", auditor])
    if estimate:
        argv.append("--estimate")
    return argv


def _say(th: term.Theme, key: str, cfg: dict, *, color: str = "cream", icon: str | None = None, **kw) -> None:
    msg = messages.text(key, cfg, **kw)
    if icon:
        for line in th.wrap_item(th.icon(icon), "", msg, name_width=0, detail_color=color):
            print(line)
    else:
        for line in th.wrap(msg, indent=2, color=color):
            print(line)


def _run_prompt(
    text: str,
    state: ConsoleState,
    parser,
    store,
    cfg: dict,
    th: term.Theme,
    *,
    mode_override: str | None = None,
) -> None:
    from .cli_ask import cmd_ask
    mode = mode_override or state.mode
    if mode == "chat":
        before = _latest_task_id(store)
        use_stream = sys.stdout.isatty() and not th.plain
        stream_fn = (lambda ns: cmd_ask(ns, stream_runner=_stream_single_attempt)) if use_stream else None
        argv = _ask_argv_for_state(state, text)
        _dispatch_cli(parser, argv, ask_stream=stream_fn)
        after = _latest_task_id(store)
        if after and after != before:
            state.last_task = after
        return

    if mode == "council":
        provs = state.providers
        if len(provs) < 2 and not (len(provs) == 1 and provs[0] == "auto"):
            _say(th, "console_need_two_providers", cfg, color="warn", icon="warn")
            return
        if provs == ["auto"]:
            provs = ["auto", "2"]
        before = _latest_task_id(store)
        _dispatch_cli(parser, _ask_argv_for_state(state, text, providers=provs))
        after = _latest_task_id(store)
        if after and after != before:
            state.last_task = after
        return

    if mode == "audit":
        if not state.auditor:
            _say(th, "console_need_auditor", cfg, color="warn", icon="warn")
            return
        before = _latest_task_id(store)
        _dispatch_cli(parser, _ask_argv_for_state(state, text, auditor=state.auditor))
        after = _latest_task_id(store)
        if after and after != before:
            state.last_task = after
        return

    if mode == "plan":
        before = _latest_task_id(store, "plan")
        argv = ["plan", text, "--project", state.project, "--session", state.session, "--data", state.data]
        if state.folder:
            argv.extend(["--folder", state.folder])
        if len(state.providers) >= 1 and state.providers[0] != "auto":
            argv.extend(["--chain", state.providers[0], "--executors", ",".join(state.providers)])
        rc = _dispatch_cli(parser, argv)
        after = _latest_task_id(store, "plan")
        if after and after != before:
            state.last_plan_task = after
            state.last_task = after
            if rc == 0:
                print("\n".join(th.summary_lines(messages.text("console_hint_plan_done", cfg, task=after), color="muted")))
        return

    if mode == "agent":
        if not state.folder:
            _say(th, "console_need_folder", cfg, color="warn", icon="warn")
            return
        before = _latest_task_id(store, "agent")
        prov = state.providers[0] if state.providers and state.providers[0] != "auto" else "claude"
        argv = ["agent", state.folder, text, "-p", prov, "--project", state.project,
                "--session", state.session, "--data", state.data]
        if state.model:
            argv.extend(["-m", state.model])
        rc = _dispatch_cli(parser, argv)
        after = _latest_task_id(store, "agent")
        if after and after != before:
            state.last_agent_task = after
            state.last_task = after
            if rc == 0:
                print("\n".join(th.summary_lines(messages.text("console_hint_agent_done", cfg, task=after), color="muted")))


def handle_slash(
    line: str,
    state: ConsoleState,
    parser,
    home: Path,
    store,
    cfg: dict,
    th: term.Theme,
    *,
    input_fn=input,
) -> tuple[bool, dict, object]:
    """Handle one slash command. Returns (keep_running, cfg, parser)."""
    from .cli_help import build_parser, install_argparse_translator
    try:
        parts = shlex.split(line)
    except ValueError as exc:
        _say(th, "console_err_generic", cfg, color="error", icon="error", error=str(exc))
        return True, cfg, parser
    if not parts:
        return True, cfg, parser
    cmd = parts[0].lower()
    args = parts[1:]
    raw_tail = line[len(parts[0]):].strip()

    if cmd in ("/exit", "/quit", "/q"):
        _say(th, "console_bye", cfg, color="muted", icon="brand")
        return False, cfg, parser
    if cmd in ("/help", "/?"):
        print(render_help_box(cfg, theme=th))
        return True, cfg, parser
    if cmd in ("/clear", "/cls"):
        seq = th.clear_screen()
        if seq:
            sys.stdout.write(seq)
            sys.stdout.flush()
        print(render_banner(state, cfg, store, theme=th))
        return True, cfg, parser
    if cmd in ("/check", "/status"):
        _dispatch_cli(parser, ["check"])
        return True, cfg, parser
    if cmd == "/models":
        _dispatch_cli(parser, ["models"])
        return True, cfg, parser
    if cmd == "/quota":
        argv = ["quota"] + (["--refresh"] if args and args[0].lower() == "refresh" else [])
        _dispatch_cli(parser, argv)
        return True, cfg, parser
    if cmd == "/usage":
        argv = ["usage"] + (["--days", args[0]] if args else [])
        _dispatch_cli(parser, argv)
        return True, cfg, parser
    if cmd == "/setup":
        _dispatch_cli(parser, ["setup", "--check"])
        return True, cfg, parser
    if cmd == "/list":
        argv = ["list"] + (["-n", args[0]] if args else [])
        _dispatch_cli(parser, argv)
        return True, cfg, parser
    if cmd == "/show":
        tid = args[0] if args else state.last_task
        if not tid:
            _say(th, "console_need_task", cfg, color="warn", icon="warn")
        else:
            _dispatch_cli(parser, ["show", tid])
        return True, cfg, parser
    if cmd == "/brief":
        argv = ["brief", state.project] + (["update"] if args and args[0].lower() in ("update", "actualizar") else ["view"])
        _dispatch_cli(parser, argv)
        return True, cfg, parser
    if cmd == "/memory":
        _dispatch_cli(parser, ["memory", "brief", raw_tail or state.project, "--project", state.project])
        return True, cfg, parser
    if cmd == "/mode":
        if not args:
            _say(th, "console_status_brief", cfg, color="cream", icon="local",
                 project=state.project, session=state.session,
                 mode=_mode_label(state.mode, cfg), provider=_provider_display(state, cfg))
            return True, cfg, parser
        want = args[0].lower()
        mode_map = {"agente": "agent", "consilio": "council", "auditoria": "audit", "auditoría": "audit"}
        want = mode_map.get(want, want)
        if want not in MODES:
            _say(th, "console_invalid_mode", cfg, color="warn", icon="warn")
            return True, cfg, parser
        state.mode = want
        _say(th, "console_set_mode", cfg, color="cyan", icon="local", mode=_mode_label(want, cfg))
        return True, cfg, parser
    if cmd in ("/p", "/provider"):
        if not args:
            _say(th, "console_set_provider", cfg, color="cyan", icon="local", provider=_provider_display(state, cfg))
            return True, cfg, parser
        cleaned = [x.strip() for x in args if x.strip()]
        if not cleaned:
            _say(th, "console_err_provider_empty", cfg, color="warn", icon="warn")
            return True, cfg, parser
        state.providers = cleaned
        _say(th, "console_set_provider", cfg, color="cyan", icon="local", provider=_provider_display(state, cfg))
        return True, cfg, parser
    if cmd == "/model":
        if not args:
            _say(th, "console_set_model", cfg, color="cyan", icon="local",
                 model=state.model or messages.text("console_model_default", cfg))
            return True, cfg, parser
        val = args[0].strip()
        state.model = None if val.lower() in ("default", "none", "off", "auto") else val
        _say(th, "console_set_model", cfg, color="cyan", icon="local",
             model=state.model or messages.text("console_model_default", cfg))
        return True, cfg, parser
    if cmd == "/auditor":
        if not args:
            _say(th, "console_set_auditor", cfg, color="cyan", icon="local",
                 auditor=state.auditor or messages.text("console_auditor_off", cfg))
            return True, cfg, parser
        val = args[0].strip()
        state.auditor = None if val.lower() in ("off", "none", "apagado") else val
        _say(th, "console_set_auditor", cfg, color="cyan", icon="local",
             auditor=state.auditor or messages.text("console_auditor_off", cfg))
        return True, cfg, parser
    if cmd == "/project":
        if args:
            from .sessions import valid
            if not valid(args[0]):
                raise PolicyError(messages.text("cli_err_invalid_project_or_session", cfg))
            state.project = args[0]
        _say(th, "console_set_project", cfg, color="cyan", icon="local", project=state.project)
        return True, cfg, parser
    if cmd == "/session":
        if args:
            from .sessions import valid
            if not valid(args[0]):
                raise PolicyError(messages.text("cli_err_invalid_project_or_session", cfg))
            state.session = args[0]
        _say(th, "console_set_session", cfg, color="cyan", icon="local", session=state.session)
        return True, cfg, parser
    if cmd == "/new":
        from .sessions import valid
        name = args[0] if args else time.strftime("s-%H%M%S")
        if not valid(name):
            raise PolicyError(messages.text("cli_err_invalid_project_or_session", cfg))
        state.session = name
        _say(th, "console_new_session", cfg, color="cyan", icon="local", project=state.project, session=state.session)
        return True, cfg, parser
    if cmd == "/folder":
        if not args:
            shown = state.folder or messages.text("console_auditor_off", cfg)
            _say(th, "console_set_folder", cfg, color="cyan", icon="local", folder=shown)
            return True, cfg, parser
        if args[0].lower() in ("off", "none", "clear"):
            state.folder = None
            _say(th, "console_folder_cleared", cfg, color="muted", icon="off")
            return True, cfg, parser
        path = Path(raw_tail).expanduser().resolve()
        if not path.is_dir():
            _say(th, "console_folder_missing", cfg, color="warn", icon="warn", folder=str(path))
            return True, cfg, parser
        state.folder = str(path)
        _say(th, "console_set_folder", cfg, color="cyan", icon="local", folder=state.folder)
        return True, cfg, parser
    if cmd == "/data":
        if not args:
            _say(th, "console_set_data", cfg, color="cyan", icon="local", data=state.data)
            return True, cfg, parser
        val = args[0].lower()
        if val not in DATA_LEVELS:
            _say(th, "console_invalid_data", cfg, color="warn", icon="warn")
            return True, cfg, parser
        state.data = val
        _say(th, "console_set_data", cfg, color="cyan", icon="local", data=val)
        return True, cfg, parser
    if cmd == "/lang":
        if not args:
            _say(th, "console_lang_current", cfg, color="cyan", icon="local", lang=messages.language(cfg))
            return True, cfg, parser
        val = args[0].lower()
        if val not in ("en", "es"):
            raise PolicyError(messages.text("cli_settings_err_language", cfg, value=args[0]))
        from . import provider_setup
        provider_setup.configure_language(home, val)
        cfg = load_config(home)
        install_argparse_translator(val)
        parser = build_parser(messages.catalog(val))
        _say(th, "console_lang_changed", cfg, color="cyan", icon="local", lang=val)
        return True, cfg, parser
    if cmd == "/estimate":
        if not raw_tail:
            _say(th, "console_need_prompt", cfg, color="warn", icon="warn", cmd=cmd)
            return True, cfg, parser
        _dispatch_cli(parser, _ask_argv_for_state(state, raw_tail, estimate=True))
        return True, cfg, parser
    if cmd == "/changes":
        tid = args[0] if args else state.last_agent_task
        if not tid:
            _say(th, "console_need_task", cfg, color="warn", icon="warn")
            return True, cfg, parser
        _dispatch_cli(parser, ["changes", tid])
        return True, cfg, parser
    if cmd == "/apply":
        tid = next((x for x in args if not x.startswith("-")), None) or state.last_agent_task
        if not tid:
            _say(th, "console_need_task", cfg, color="warn", icon="warn")
            return True, cfg, parser
        has_yes = "--yes" in args
        extra = [x for x in args if x not in (tid, "--yes")]
        rc = _dispatch_cli(parser, ["apply", tid, *extra, *(["--yes"] if has_yes else [])])
        if rc == 3 and not has_yes:
            if _confirm_prompt("  " + messages.text("console_confirm_apply", cfg), input_fn=input_fn):
                _dispatch_cli(parser, ["apply", tid, *extra, "--yes"])
            else:
                _say(th, "console_aborted", cfg, color="muted", icon="off")
        return True, cfg, parser
    if cmd == "/undo":
        tid = next((x for x in args if not x.startswith("-")), None)
        has_yes = "--yes" in args
        argv = ["undo", *([tid] if tid else []), *(["--yes"] if has_yes else [])]
        rc = _dispatch_cli(parser, argv)
        if rc == 3 and not has_yes:
            if _confirm_prompt("  " + messages.text("console_confirm_undo", cfg), input_fn=input_fn):
                _dispatch_cli(parser, ["undo", *([tid] if tid else []), "--yes"])
            else:
                _say(th, "console_aborted", cfg, color="muted", icon="off")
        return True, cfg, parser
    if cmd in ("/ask", "/council", "/audit", "/plan", "/agent"):
        if cmd == "/plan" and args and args[0].lower() in ("run", "ejecutar"):
            _dispatch_cli(parser, ["plan", *args])
            return True, cfg, parser
        if not raw_tail:
            _say(th, "console_need_prompt", cfg, color="warn", icon="warn", cmd=cmd)
            return True, cfg, parser
        target_mode = "chat" if cmd == "/ask" else cmd[1:]
        _run_prompt(raw_tail, state, parser, store, cfg, th, mode_override=target_mode)
        return True, cfg, parser

    _say(th, "console_unknown_cmd", cfg, color="warn", icon="warn", cmd=cmd)
    return True, cfg, parser


def _read_logical_line(prompt_str: str, cont_str: str, *, input_fn=input) -> str | None:
    lines: list[str] = []
    cur_prompt = prompt_str
    while True:
        try:
            raw = input_fn(cur_prompt)
        except EOFError:
            return "\n".join(lines) if lines else None
        if raw.endswith("\\"):
            lines.append(raw[:-1])
            cur_prompt = cont_str
            continue
        lines.append(raw)
        return "\n".join(lines)


def run_console(
    initial: ConsoleState | None = None,
    *,
    input_fn=input,
) -> int:
    """Run the interactive Chorastra terminal console loop."""
    from .cli_common import ctx
    from .cli_help import build_parser, install_argparse_translator
    home, store, cfg = ctx()
    lang = messages.language(cfg)
    install_argparse_translator(lang)
    parser = build_parser(messages.catalog(lang))
    th = term.current(sys.stdout)
    state = initial or ConsoleState(providers=_default_providers(cfg))
    if not state.providers:
        state.providers = _default_providers(cfg)

    interactive = sys.stdin.isatty() and sys.stdout.isatty() and not th.plain
    print(render_banner(state, cfg, store, theme=th))
    print()

    while True:
        prompt_str = format_prompt(state, cfg, theme=th) if interactive else ""
        cont_str = f"  {th.style('...', 'faint')} {th.style(th.sym('chevron'), 'brass')} " if interactive else ""
        try:
            line = _read_logical_line(prompt_str, cont_str, input_fn=input_fn)
        except KeyboardInterrupt:
            print()
            _say(th, "console_ctrl_c_hint", cfg, color="muted", icon="warn")
            continue
        if line is None:
            if interactive:
                print()
            _say(th, "console_bye", cfg, color="muted", icon="brand")
            return 0
        stripped = line.strip()
        if not stripped:
            continue
        try:
            if stripped.startswith("/"):
                keep, cfg, parser = handle_slash(stripped, state, parser, home, store, cfg, th, input_fn=input_fn)
                if not keep:
                    return 0
            else:
                _run_prompt(stripped, state, parser, store, cfg, th)
        except PolicyError as exc:
            err_th = term.current(sys.stderr)
            for out_line in err_th.wrap_item(
                err_th.icon("error"), messages.text("cli_rejected_word", cfg), str(exc),
                name_width=9, name_color="error", detail_color="cream",
            ):
                print(out_line, file=sys.stderr)
        except SystemExit:
            # Subcommand argument errors exit(2); stay alive inside the console.
            pass
        except KeyboardInterrupt:
            print()
            _say(th, "console_cancelled", cfg, color="warn", icon="warn")
        except Exception as exc:
            _say(th, "console_err_generic", cfg, color="error", icon="error", error=str(exc))


def cmd_console(args) -> int:
    """CLI handler for `chorastra console`."""
    from .cli_common import ctx
    from .sessions import valid
    _, _, cfg = ctx()
    project = getattr(args, "project", None) or "general"
    session = getattr(args, "session", None) or "main"
    if not (valid(project) and valid(session)):
        raise PolicyError(messages.text("cli_err_invalid_project_or_session", cfg))
    folder_arg = getattr(args, "folder", None)
    resolved_folder: str | None = None
    if folder_arg:
        path = Path(folder_arg).expanduser().resolve()
        if not path.is_dir():
            raise PolicyError(messages.text("console_folder_missing", cfg, folder=str(path)))
        resolved_folder = str(path)
    providers = list(getattr(args, "provider", None) or []) or _default_providers(cfg)
    state = ConsoleState(
        project=project,
        session=session,
        mode=getattr(args, "mode", None) or "chat",
        providers=providers,
        folder=resolved_folder,
    )
    return run_console(state)
