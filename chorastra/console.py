"""Interactive Planetarium terminal console (standard library only)."""
from __future__ import annotations

import contextlib
from dataclasses import dataclass, field
import difflib
import json
from pathlib import Path
import shlex
import sys
import threading
import time

from . import adapters as ad
from . import access, messages, term
from .policy import PolicyError, load_config

MODES = ("chat", "council", "audit", "plan", "agent")
DATA_LEVELS = ("public", "synthetic", "personal", "work")
QUOTA_IDLE_S = 900              # stop reading quotas this long after the last message
_STREAM_TAIL_BYTES = 2_000_000
_YES_TOKENS = frozenset({"y", "yes", "s", "si", "sí"})
_MODE_ALIASES = {"agente": "agent", "consilio": "council", "consejo": "council", "auditoria": "audit",
                 "auditoría": "audit"}

# (section, ((command, argument, description, needs free text), ...)). Drives /help and the suggestions menu.
COMMANDS = (
    ("console_help_sec_talk", (
        ("/mode", "", "console_help_mode", False),
        ("/p", "", "console_help_provider", False),
        ("/model", "", "console_help_model", False),
        ("/auditor", "", "console_help_auditor", False),
        ("/new", "", "console_help_new", False),
        ("/session", "", "console_help_session", False),
        ("/project", "", "console_help_project", False),
        ("/data", "", "console_help_data", False),
        ("/estimate", "<q>", "console_help_estimate", True),
    )),
    ("console_help_sec_agent", (
        ("/folder", "", "console_help_folder", False),
        ("/run", "", "console_help_plan_run", False),
        ("/changes", "", "console_help_changes", False),
        ("/apply", "", "console_help_apply", False),
        ("/undo", "", "console_help_undo", False),
    )),
    ("console_help_sec_inspect", (
        ("/check", "", "console_help_check", False),
        ("/models", "", "console_help_models", False),
        ("/quota", "", "console_help_quota", False),
        ("/usage", "", "console_help_usage", False),
        ("/brief", "", "console_help_brief", False),
        ("/memory", "", "console_help_memory", False),
        ("/list", "", "console_help_list", False),
        ("/show", "", "console_help_show", False),
    )),
    ("console_help_sec_ui", (
        ("/help", "", "console_help_help", False),
        ("/setup", "", "console_help_setup", False),
        ("/lang", "", "console_help_lang", False),
        ("/clear", "", "console_help_clear", False),
        ("/exit", "", "console_help_exit", False),
    )),
)
_KEYS_HELP = (("Shift+Tab", "console_key_mode"), ("/", "console_key_commands"), ("@", "console_key_mention"),
              ("Ctrl+Enter", "console_key_newline"), ("Esc", "console_key_esc"), ("Ctrl+C", "console_key_exit"))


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


def _default_providers(cfg: dict) -> list[str]:
    from .local_models import profiles
    rows = profiles(cfg)
    return [rows[0]["name"]] if rows else ["auto"]


def _mode_label(mode: str, cfg: dict) -> str:
    return messages.text(f"console_mode_{mode}", cfg)


def _provider_label(name: str) -> str:
    from .models import display_name
    return display_name(name)


def _providers_label(providers: list[str]) -> str:
    return ", ".join(map(_provider_label, providers)) or "auto"


def _provider_display(state: ConsoleState, cfg: dict) -> str:
    from .local_models import profiles
    base = _providers_label(state.providers)
    model = state.model
    if not model and len(state.providers) == 1:
        model = {p["name"]: p["model"] for p in profiles(cfg)}.get(state.providers[0])
    return f"{base} ({model})" if model else base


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
        label = display_name(name)
        state = access.known_state(name)
        if state in (access.SIGNED_OUT, access.NO_PLAN):
            parts.append(f"{th.icon('off')} {th.style(label, 'muted')} {th.style(messages.text(f'access_{state}', cfg), 'faint')}")
            continue
        any_ready = True
        wins = windows(store, name, getattr(adapter, "family", None))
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


def quota_row(store, cfg: dict, names, th: term.Theme) -> str:
    """What is left of each plan, window by window: `Claude 74% 5 h, 96% week`. Empty without readings."""
    from .models import display_name, short_window_label, windows
    reserve = float(cfg.get("quota_reserve_pct", 5))
    parts = []
    for name, family in names:
        state = access.known_state(name)
        if state in (access.SIGNED_OUT, access.NO_PLAN):
            parts.append(th.style(f"{display_name(name)} {messages.text(f'access_{state}', cfg)}", "faint"))
            continue
        left = []
        for w in windows(store, name, family):
            pct = float(w["remaining"])
            tone = th.quota_tone(pct, reserve=reserve)
            left.append(th.style(f"{pct:.0f}%", "cream" if tone == "cyan" else tone) + " "
                        + th.style(short_window_label(w["window"], cfg), "faint"))
        if left:
            parts.append(th.style(display_name(name), "muted") + " " + th.style(", ", "faint").join(left))
    return th.dot().join(parts)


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
    """Draw the Chorastra orbit: a ring, its core, and one bright planet (14 cells by 7 rows)."""
    if not th.unicode_ok:
        return [
            "    .-----.   ",
            "  .'       " + th.style("O", "brass_bright", bold=True) + "  ",
            " /           \\",
            "|      " + th.style("@", "cream", bold=True) + "      ",
            " \\           /",
            "  '.       .' ",
            "    '-----'   ",
        ]
    size, center = 28, 13.5
    planet = (center + 8.9, center - 8.9)
    bits = ((0x01, 0x08), (0x02, 0x10), (0x04, 0x20), (0x40, 0x80))
    rows = []
    for cy in range(size // 4):
        row = []
        for cx in range(size // 2):
            mask, tone = 0, "brass"
            for dy in range(4):
                for dx in range(2):
                    x, y = cx * 2 + dx, cy * 4 + dy
                    to_planet = ((x - planet[0]) ** 2 + (y - planet[1]) ** 2) ** 0.5
                    radius = ((x - center) ** 2 + (y - center) ** 2) ** 0.5
                    if to_planet <= 3.3:
                        mask |= bits[dy][dx]
                        tone = "brass_bright"
                    elif to_planet > 5.2 and (abs(radius - 12.4) <= 0.9 or radius <= 3.4):
                        mask |= bits[dy][dx]
                        tone = "cream" if radius <= 3.4 else tone
            row.append(th.style(chr(0x2800 + mask), tone) if mask else " ")
        rows.append("".join(row))
    return rows


def render_banner(state: ConsoleState, cfg: dict, store, *, theme: term.Theme | None = None) -> str:
    """Render the opening view: orbit, ready models, and where the conversation is (0 tokens, instant)."""
    from .version import project_version
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    paid, paid_ready = _paid_summary(store, cfg, th)
    local, local_ready = _local_summary(cfg, th)
    label_w = 2 + max(term.visible_len(t(k)) for k in ("local_label", "console_label_paid", "console_label_project",
                                                      "console_label_folder"))

    def fact(key: str, value: str) -> str:
        name = t(key)
        return th.style(name, "muted") + " " * (label_w - term.visible_len(name)) + value

    folder = th.style(state.folder, "cream") if state.folder else th.style(t("console_no_folder"), "faint")
    where = th.style(state.project, "cream", bold=True) + th.dot() + th.style(state.session, "muted")
    facts = [
        th.style("Chorastra", "brass_bright", bold=True) + "  " + th.style(project_version() or "", "faint"),
        th.style(t("console_banner_tagline"), "muted"),
        "",
        fact("local_label", local),
        fact("console_label_paid", paid),
        fact("console_label_project", where),
        fact("console_label_folder", folder),
    ]
    width = min(th.width - 1, 100)
    if width >= 64:
        rows = [f"  {art}   {text}" for art, text in zip(_orbit_emblem(th), facts)]
    else:
        rows = [f"  {text}" for text in facts]
    lines = ["", *(th.truncate(row.rstrip(), width) for row in rows), ""]
    if paid_ready or local_ready:
        lines.extend(th.wrap(t("console_ready_tip"), indent=2, color="muted"))
    else:
        lines.extend(th.summary_lines(t("console_setup_tip"), color="warn"))
    return "\n".join(lines)


def render_help_box(cfg: dict, *, theme: term.Theme | None = None) -> str:
    """Render the keys and grouped commands."""
    th = term.current() if theme is None else theme
    t = lambda key: messages.text(key, cfg)

    def row(name: str, desc: str) -> list[str]:
        return th.wrap_item(" ", name, t(desc), name_width=12, name_color="cyan", detail_color="cream")

    lines = ["", th.section(t("console_help_keys"))]
    for key, desc in _KEYS_HELP:
        lines.extend(row(key, desc))
    for section, rows in COMMANDS:
        lines.extend(["", th.section(t(section))])
        for cmd, arg, desc, _ in rows:
            lines.extend(row(f"{cmd} {arg}".strip(), desc))
    return "\n".join(lines)


def format_prompt(state: ConsoleState, cfg: dict, *, theme: term.Theme | None = None) -> str:
    """Build the one-line prompt used when the interactive editor is unavailable."""
    th = term.current() if theme is None else theme
    parts = [th.style(f"{state.project}/{state.session}", "muted"), th.style(_mode_label(state.mode, cfg), "brass"),
             th.style(_providers_label(state.providers), "cyan")]
    return f"  {th.dot().join(parts)} {th.style(th.sym('chevron'), 'brass_bright', bold=True)} "


def _attempt_footer(att: dict, cfg: dict, th: term.Theme) -> str:
    from .cli_tasks import status_label
    parts = [] if att.get("status") == "succeeded" else [status_label(att.get("status"), cfg)]
    if att.get("duration_s") is not None:
        parts.append(f"{float(att['duration_s']):.1f} s")
    usage = json.loads(att.get("usage") or "{}")
    if usage.get("input_total") is not None or usage.get("output") is not None:
        parts.append(messages.text("console_usage_in_out", cfg, input=int(usage.get("input_total") or 0),
                                   output=int(usage.get("output") or 0)))
    return f" {th.sym('dot')} ".join(parts)


def _stream_single_attempt(store, tid: str, aid: str, adapter, model: str | None, prompt: str, home: Path, cfg: dict,
                           a, *, opts: dict | None = None, stream=None, theme: term.Theme | None = None,
                           keys=None) -> tuple[dict, list[dict]]:
    """Run one attempt while showing its answer live. Esc or Ctrl+C cancels it."""
    from .cli_tasks import _attempt_error_hint
    from .runner import run_task
    from .tui import LiveAnswer

    out = sys.stdout if stream is None else stream
    th = term.current(out) if theme is None else theme
    live = bool(hasattr(out, "isatty") and out.isatty() and th.color_mode != "none")
    can_stream = ad.supports_streaming(adapter)
    stream_path = home / "runs" / aid / "stream.jsonl"
    done = threading.Event()
    box: dict = {}

    def work():
        try:
            box["result"] = run_task(store, tid, [(aid, adapter, model)], prompt, home / "runs",
                                     timeout_s=getattr(a, "timeout", None) or cfg["timeout_s"],
                                     opts=opts or {"effort": getattr(a, "effort", None)})
        except BaseException as exc:
            box["error"] = exc
        finally:
            done.set()

    def received() -> str:
        if not (can_stream and stream_path.is_file()):
            return ""
        try:
            with stream_path.open("rb") as fh:
                size = fh.seek(0, 2)
                fh.seek(max(0, size - _STREAM_TAIL_BYTES))
                return adapter.partial(fh.read().decode("utf-8", "replace"))
        except OSError:
            return ""

    icon = th.icon("paid" if adapter.commercial else "local")
    out.write(f"\n  {icon} {th.style(_provider_label(adapter.name), 'brass_bright', bold=True)}\n")
    answer = LiveAnswer(out, th, live=live)
    shown, started = "", time.monotonic()
    worker = threading.Thread(target=work, daemon=True)
    worker.start()
    try:
        with (keys.watch() if keys else contextlib.nullcontext()) as watch:
            while not done.wait(0.08):
                text = received()
                fresh = text[len(shown):] if text.startswith(shown) else ""
                shown += fresh
                parts = [messages.text("console_writing" if shown else "console_thinking", cfg),
                         f"{int(time.monotonic() - started)} s"]
                if keys:
                    parts.append(messages.text("console_esc_cancels", cfg))
                if live or fresh:
                    answer.write(fresh, f"  {th.spinner()} " + th.style(f" {th.sym('dot')} ".join(parts), "muted"))
                if watch is not None and watch.escaped():
                    raise KeyboardInterrupt
    except KeyboardInterrupt:
        store.request_cancel(tid)
        answer.finish()
        worker.join(timeout=2.5)
        out.write(f"\n  {th.style(messages.text('console_cancelled', cfg), 'warn')}\n")
        out.flush()
        return store.task(tid)

    if "error" in box:
        answer.finish()
        raise box["error"]
    task, attempts = box["result"]
    att = next((r for r in attempts if r["id"] == aid), attempts[-1] if attempts else {})
    # The saved answer completes the stream; if they differ, whatever the stream still holds does.
    final = att.get("output") or ""
    final = final if final.startswith(shown) else received()
    if final.startswith(shown):
        answer.write(final[len(shown):])
    answer.finish()
    if att.get("status") == "succeeded" and not answer.wrote:
        out.write(f"  {th.style(messages.text('console_stream_empty', cfg), 'muted')}\n")
    if att.get("status") != "succeeded":
        hint = _attempt_error_hint(tid, adapter.name, att.get("error_class"), att.get("error") or "", cfg)
        text = hint or f"[{att.get('error_class')}] {att.get('error') or ''}".strip()
        out.write("\n".join(th.wrap(text, indent=2, color="warn" if hint else "error")) + "\n")
    out.write(f"\n  {th.style(_attempt_footer(att, cfg, th), 'faint')}\n")
    out.flush()
    return task, attempts


def _latest_task_id(store, kind: str | None = None) -> str | None:
    rows = store.query("SELECT id FROM tasks WHERE ? IS NULL OR kind=? ORDER BY created_at DESC, rowid DESC LIMIT 1",
                       (kind, kind))
    return rows[0]["id"] if rows else None


class Console:
    """One console: its state, the commands it runs, and the interactive widgets when a terminal is available."""

    def __init__(self, home: Path, store, cfg: dict, state: ConsoleState, *, theme: term.Theme | None = None,
                 input_fn=input, interactive: bool = False):
        self.home, self.store, self.state = home, store, state
        self.input_fn = input_fn
        self.keys = self.editor = self.quota = None
        self.quota_names: list[tuple[str, str | None]] = []
        self._quota_row = (-10.0, "")
        self._theme = theme
        self._load(cfg)
        if interactive:
            from . import tui
            self.keys = tui.Keys(sys.stdout)
            self.editor = tui.LineEditor(self.keys, sys.stdout, lambda: self.th, complete=self.suggest)
            rows = store.query("SELECT objective, max(created_at) at FROM tasks WHERE json_extract(meta,'$.project')=? "
                               "AND kind IN ('ask','council') GROUP BY objective ORDER BY at DESC LIMIT 50",
                               (state.project,))
            self.editor.history = [r["objective"] for r in reversed(rows)]

    # --- live quota ---
    def start_quota(self) -> None:
        """Keep the plan quotas current in the background while the console is in use (0 tokens)."""
        from .quota_refresh import LectorCuotas, lectores
        from .policy import database_path
        from .store import Store
        every = self.cfg.get("quota_auto_s", 300)
        if not every or self.cfg.get("allow_commercial") is not True:
            return
        registry = {name: a for name, a in ad.registry(self.cfg).items()
                    if (self.cfg.get("providers") or {}).get(name, {}).get("enabled") is not False}
        readers, db = lectores(registry), database_path(self.home)
        self.quota_names = [(n, getattr(registry[n], "family", None)) for n in ("claude", "codex", "agy") if n in readers]
        self.quota = LectorCuotas(lambda: Store(db), readers, intervalo=every, latido=QUOTA_IDLE_S)
        self.quota.latir()
        self.quota.start()

    def quota_text(self) -> str:
        """The quota row, read from the local database at most every two seconds."""
        if not self.quota:
            return ""
        now = time.monotonic()
        if now - self._quota_row[0] > 2:
            self._quota_row = (now, quota_row(self.store, self.cfg, self.quota_names, self.th))
        return self._quota_row[1]

    @property
    def th(self) -> term.Theme:
        return self._theme or term.current(sys.stdout)

    def _load(self, cfg: dict) -> None:
        from .cli_help import build_parser, install_argparse_translator
        self.cfg = cfg
        lang = messages.language(cfg)
        install_argparse_translator(lang)
        self.parser = build_parser(messages.catalog(lang))

    def t(self, key: str, **kw) -> str:
        return messages.text(key, self.cfg, **kw)

    def say(self, key: str, *, color: str = "cream", icon: str = "local", **kw) -> None:
        print("\n".join(self.th.wrap(f"{self.th.sym(icon)} {self.t(key, **kw)}", indent=2, subindent=4, color=color)))

    def warn(self, key: str, **kw) -> None:
        self.say(key, color="warn", icon="warn", **kw)

    def cli(self, *argv: str, **extra) -> int:
        """Run a regular CLI command inside the console."""
        ns = self.parser.parse_args([str(x) for x in argv])
        for name, value in extra.items():
            setattr(ns, name, value)
        return ns.fn(ns) or 0

    # --- choosing instead of typing ---
    def pick(self, title: str, choices, *, current: str | None = None, many=None):
        from . import tui
        if self.keys is None or not choices:
            return None
        hint = self.t("console_pick_many_hint" if many is not None else "console_pick_hint")
        return tui.pick(self.keys, sys.stdout, self.th, title, choices, hint=hint, current=current, many=many)

    def ask_text(self, title: str) -> str | None:
        if self.editor is None:
            return None
        self.editor.complete, saved = (lambda _text, _cursor: None), self.editor.complete
        try:
            text = self.editor.read(status=lambda: (self.th.style(self.t("console_text_hint"), "faint"), ""),
                                    placeholder=title, remember=False)
        finally:
            self.editor.complete = saved
        return text.strip() if text else None

    def confirm(self, question: str, yes: str) -> bool:
        if self.keys is not None:
            from .tui import Choice
            return self.pick(self.t(question), [Choice("yes", self.t(yes)), Choice("no", self.t("console_not_now"))]) == "yes"
        try:
            return self.input_fn(f"  {self.t(question)} {self.t('console_yes_no')} ").strip().lower() in _YES_TOKENS
        except (EOFError, KeyboardInterrupt):
            return False

    def provider_choices(self, *, auto: bool = True) -> list:
        from .local_models import profiles
        from .tui import Choice
        rows = [Choice("auto", "auto", self.t("console_auto_detail"))] if auto else []
        rows += [Choice(p["name"], p["name"], f"{p['model']} {self.th.sym('dot')} {self.t('console_free')}")
                 for p in profiles(self.cfg)]
        if self.cfg.get("allow_commercial") is True:
            for name, adapter in ad.registry(self.cfg).items():
                enabled = (self.cfg.get("providers") or {}).get(name, {}).get("enabled") is not False
                if adapter.commercial and enabled and adapter.available():
                    rows.append(Choice(name, _provider_label(name), self.t("console_your_plan")))
        return rows

    def pick_providers(self, *, many: bool = False) -> bool:
        s = self.state
        chosen = self.pick(self.t("console_pick_council" if many else "console_pick_provider"),
                           self.provider_choices(auto=not many), current=s.providers[0],
                           many=[p for p in s.providers if p != "auto"] if many else None)
        if not chosen:
            return False
        if many and len(chosen) < 2:
            self.warn("console_need_two_providers")
            return False
        s.providers, s.model = (chosen if many else [chosen]), None
        return True

    def pick_folder(self) -> bool:
        from .policy import is_protected
        from .tui import Choice
        rows = self.store.query("SELECT json_extract(meta,'$.workcopy.folder') f, max(created_at) at FROM tasks "
                                "WHERE kind='agent' AND f IS NOT NULL GROUP BY f ORDER BY at DESC LIMIT 20")
        known = dict.fromkeys([str(Path.cwd()), *(r["f"] for r in rows)])
        folders = [f for f in known if Path(f).is_dir() and not is_protected(Path(f))][:8]
        chosen = self.pick(self.t("console_pick_folder"), [*(Choice(f, Path(f).name or f, f) for f in folders),
                                                           Choice("\0type", self.t("console_other_folder"))],
                           current=self.state.folder)
        if chosen == "\0type":
            chosen = self.ask_text(self.t("console_type_folder"))
        return bool(chosen) and self.set_folder(chosen)

    def set_folder(self, raw: str) -> bool:
        path = Path(raw.strip().strip('"')).expanduser().resolve()
        if not path.is_dir():
            self.warn("console_folder_missing", folder=str(path))
            return False
        self.state.folder = str(path)
        self.say("console_set_folder", folder=self.state.folder)
        return True

    def suggest(self, text: str, cursor: int):
        """Return suggestions for a slash command, its argument, or an `@` mention."""
        from .tui import Choice, Menu
        before = text[:cursor]
        if before.startswith("/") and "\n" not in before:
            cmd, space, arg = before.partition(" ")
            if not space:
                rows = [(c, d, more) for _, group in COMMANDS for c, _, d, more in group]
                q = cmd[1:].lower()
                hits = [r for r in rows if r[0][1:].startswith(q)] + [r for r in rows if q and q in r[0][2:]]
                return Menu(0, [Choice(c, c, self.t(d), more) for c, d, more in dict.fromkeys(hits)])
            values = {"/mode": [(m, _mode_label(m, self.cfg)) for m in MODES], "/data": [(d, "") for d in DATA_LEVELS],
                      "/lang": [("en", "English"), ("es", "Español")]}.get(cmd, [])
            return Menu(len(cmd) + 1, [Choice(v, v, d) for v, d in values if v.startswith(arg.lower())])
        word = before[max(before.rfind(" "), before.rfind("\n")) + 1:]
        if word.startswith("@"):
            from .mentions import list_mention_candidates
            rows = list_mention_candidates(Path(self.state.folder) if self.state.folder else None, word, self.cfg)
            return Menu(cursor - len(word), [Choice(r["value"], r["label"], r["desc"]) for r in rows])
        return None

    def cycle_mode(self) -> None:
        self.state.mode = MODES[(MODES.index(self.state.mode) + 1) % len(MODES)]

    def status(self) -> tuple[str, ...]:
        """The rows under the prompt: where the conversation goes and what is left of each plan."""
        th, s = self.th, self.state
        parts = [th.style(_mode_label(s.mode, self.cfg), "brass_bright", bold=True),
                 th.style(_provider_display(s, self.cfg), "cyan"), th.style(f"{s.project}/{s.session}", "muted")]
        if s.folder:
            parts.append(th.style(Path(s.folder).name, "muted"))
        quota = self.quota_text()
        return th.dot().join(parts), th.style(self.t("console_status_hint"), "faint"), *([quota] if quota else [])

    # --- sending work ---
    def ask_argv(self, prompt: str, *extra: str, providers: list[str] | None = None) -> list[str]:
        s, chosen = self.state, providers or self.state.providers
        argv = ["ask", "--project", s.project, "--session", s.session, "--data", s.data, *extra]
        for name in chosen:
            argv += ["-p", name]
        if s.model and len(chosen) == 1 and chosen[0] != "auto":
            argv += ["-m", s.model]
        if s.folder:
            argv += ["--repo", s.folder]
        return [*argv, "--", prompt]

    def prepare(self, mode: str) -> bool:
        """Ask for whatever the mode still needs. Returns False when the user backs out."""
        s = self.state
        if mode == "council" and len(s.providers) < 2 and s.providers != ["auto"]:
            if self.keys is None:
                self.warn("console_need_two_providers")
                return False
            if not self.pick_providers(many=True):
                return False
        if mode == "audit" and not s.auditor:
            s.auditor = self.pick(self.t("console_pick_auditor"),
                                  [c for c in self.provider_choices(auto=False) if c.value not in s.providers])
            if not s.auditor:
                self.warn("console_need_auditor")
                return False
        if mode == "agent":
            if not s.folder and not self.pick_folder():
                self.warn("console_need_folder")
                return False
            if s.providers[0] == "auto" and self.keys is not None and (
                    not self.pick_providers() or s.providers[0] == "auto"):
                self.warn("console_need_agent_provider")
                return False
        return True

    def send(self, text: str, mode: str | None = None) -> None:
        """Send one message in the given or current mode, then offer the next step."""
        mode = mode or self.state.mode
        if not self.prepare(mode):
            return
        s, before = self.state, _latest_task_id(self.store)
        if mode == "chat" and self.keys is not None:
            from .cli_ask import cmd_ask
            ns = self.parser.parse_args(self.ask_argv(text))
            ns.quiet = True
            cmd_ask(ns, stream_runner=lambda *a, **kw: _stream_single_attempt(*a, keys=self.keys, **kw))
        elif mode in ("chat", "council", "audit"):
            providers = ["auto", "2"] if mode == "council" and s.providers == ["auto"] else None
            extra = ["--auditor", s.auditor] if mode == "audit" else []
            self.cli(*self.ask_argv(text, *extra, providers=providers), quiet=self.keys is not None)
        elif mode == "plan":
            argv = ["plan", "--project", s.project, "--session", s.session, "--data", s.data]
            if s.folder:
                argv += ["--folder", s.folder]
            if s.providers[0] != "auto":
                argv += ["--chain", s.providers[0], "--executors", ",".join(s.providers)]
            self.cli(*argv, "--", text, quiet=self.keys is not None)
        else:
            self.run_agent(text)
        after = _latest_task_id(self.store)
        if not after or after == before:
            return
        s.last_task = after
        if mode == "plan":
            s.last_plan_task = after
            self.offer_plan(after)
        elif mode == "agent":
            s.last_agent_task = after
            self.offer_changes(after)
        else:
            self.mention_notes()

    def run_agent(self, text: str) -> None:
        from . import permissions
        s = self.state
        argv = ["agent", "--project", s.project, "--session", s.session, "--data", s.data,
                "-p", s.providers[0] if s.providers[0] != "auto" else "claude"]
        if s.model:
            argv += ["-m", s.model]
        if self.keys is not None and not permissions.writes(permissions.get(self.home, s.project)["modo"]):
            from .tui import Choice
            chosen = self.pick(self.t("console_agent_access"), [
                Choice("edit", self.t("console_agent_edit"), self.t("console_agent_edit_detail")),
                Choice("plan", self.t("console_agent_look"), self.t("console_agent_look_detail"))])
            if not chosen:
                return
            argv += ["--mode", chosen]
        self.cli(*argv, "--", s.folder, text, quiet=self.keys is not None)

    def offer_changes(self, tid: str) -> None:
        """After an agent finished: apply, keep for later, or throw the copy away."""
        from . import agent, workcopy
        task, _ = self.store.task(tid)
        if not task or task["status"] != "completed":
            return
        if not workcopy.changes(agent.info_of(self.store, tid, self.cfg, home=self.home)):
            return
        if self.keys is None:
            print("\n".join(self.th.summary_lines(self.t("console_hint_agent_done", task=tid), color="muted")))
            return
        from .tui import Choice
        print()
        chosen = self.pick(self.t("console_changes_ready"), [
            Choice("apply", self.t("console_apply_now"), self.state.folder or ""),
            Choice("keep", self.t("console_keep"), self.t("console_keep_detail")),
            Choice("discard", self.t("console_discard"), self.t("console_discard_detail"))])
        if chosen in ("apply", "discard"):
            self.cli(chosen, tid, "--yes")
        else:
            self.say("console_kept", color="muted")

    def offer_plan(self, tid: str) -> None:
        """After a plan is ready: run it or leave it for later, showing what would be skipped or spent."""
        from . import orchestrator
        task, _ = self.store.task(tid)
        steps = (json.loads((task or {}).get("meta") or "{}").get("plan") or {}).get("pasos") or []
        valid = [p for p in steps if p.get("valido")]
        if not valid:
            return
        if self.keys is None:
            print("\n".join(self.th.summary_lines(self.t("console_hint_plan_done", task=tid), color="muted")))
            return
        from .tui import Choice
        argv = ["plan", "run", tid, "--yes"]
        label = self.t("console_run_plan", count=len(valid))
        if len(valid) < len(steps):
            argv.append("--skip-invalid")
            label = self.t("console_run_valid", count=len(valid), skipped=len(steps) - len(valid))
        spend = orchestrator.plan_spend_warnings(self.store, self.cfg, self.home, tid, None, self.state.folder)
        for line in spend:
            print("\n".join(self.th.wrap(line, indent=2, color="warn")))
        if spend:
            argv.append("--confirm-spend")
        if self.state.folder:
            argv += ["--folder", self.state.folder]
        print()
        if self.pick(self.t("console_plan_ready"), [
                Choice("run", label, self.t("console_run_spends") if spend else ""),
                Choice("later", self.t("console_not_now"))]) != "run":
            self.say("console_plan_kept", color="muted")
            return
        self.cli(*argv)
        copy = json.loads(self.store.task(tid)[0]["meta"])
        done = [r.get("task_id") for r in copy.get("step_results") or [] if r.get("task_id")]
        agents = [i for i in done if (self.store.task(i)[0] or {}).get("kind") == "agent"]
        if agents:
            self.state.last_agent_task = agents[-1]
            self.offer_changes(agents[-1])

    def _proposed(self) -> list[dict]:
        return self.store.query("SELECT id, kind, text FROM notes WHERE state='proposed' AND project=? ORDER BY id",
                                (self.state.project,))

    def mention_notes(self) -> None:
        """Say, without interrupting, that answers proposed something to remember."""
        rows = self._proposed() if self.keys is not None else []
        if rows:
            print(f"  {self.th.style(messages.plural('console_notes_waiting', len(rows), self.cfg), 'faint')}")

    def review_notes(self) -> None:
        """Go through the proposed notes one by one."""
        from .tui import Choice
        for row in self._proposed():
            chosen = self.pick(row["text"], [Choice("active", self.t("console_remember")),
                                             Choice("rejected", self.t("console_forget"))])
            if not chosen:
                return
            with self.store.tx() as c:
                c.execute("UPDATE notes SET state=? WHERE id=? AND state='proposed'", (chosen, row["id"]))

    # --- commands ---
    def command(self, line: str) -> bool:
        """Run one slash command. Returns False to leave the console."""
        cmd, _, tail = line.partition(" ")
        cmd, tail = cmd.lower(), tail.strip()
        try:
            args = [a.strip('"') for a in shlex.split(tail, posix=False)]
        except ValueError as exc:
            self.say("console_err_generic", color="error", icon="error", error=str(exc))
            return True
        name = {"quit": "exit", "q": "exit", "?": "help", "cls": "clear", "status": "check",
                "provider": "p"}.get(cmd[1:], cmd[1:])
        if name == "exit":
            self.say("console_bye", color="muted", icon="brand")
            return False
        if name in ("ask", "council", "audit", "plan", "agent"):
            if name == "plan" and args and args[0].lower() in ("run", "ejecutar"):
                self._cmd_run(args[1:], tail)
            elif tail:
                self.send(tail, "chat" if name == "ask" else name)
            else:
                self.warn("console_need_prompt", cmd=cmd)
            return True
        handler = getattr(self, f"_cmd_{name}", None)
        if handler is None:
            close = difflib.get_close_matches(cmd, [c for _, group in COMMANDS for c, *_ in group], 1, 0.5)
            if close:
                self.warn("console_unknown_close", cmd=cmd, close=close[0])
            else:
                self.warn("console_unknown_cmd", cmd=cmd)
            return True
        handler(args, tail)
        return True

    def _cmd_help(self, _args, _tail):
        print(render_help_box(self.cfg, theme=self.th))

    def _cmd_clear(self, _args, _tail):
        sys.stdout.write(self.th.clear_screen())
        print(render_banner(self.state, self.cfg, self.store, theme=self.th))

    def _cmd_check(self, _args, _tail):
        self.cli("check")

    def _cmd_models(self, _args, _tail):
        self.cli("models")

    def _cmd_setup(self, _args, _tail):
        self.cli("setup", "--check")

    def _cmd_quota(self, args, _tail):
        self.cli("quota", *(["--refresh"] if args[:1] == ["refresh"] else []))

    def _cmd_usage(self, args, _tail):
        self.cli("usage", *(["--days", args[0]] if args else []))

    def _cmd_list(self, args, _tail):
        self.cli("list", *(["-n", args[0]] if args else []))

    def _cmd_brief(self, args, _tail):
        update = bool(args) and args[0].lower() in ("update", "actualizar")
        self.cli("brief", self.state.project, "update" if update else "view")

    def _cmd_memory(self, _args, tail):
        if self.keys is not None:
            self.review_notes()
        self.cli("memory", "brief", tail or self.state.project, "--project", self.state.project)

    def _cmd_show(self, args, _tail):
        tid = args[0] if args else self.state.last_task
        if not args and self.keys is not None:
            from .tui import Choice
            rows = self.store.query("SELECT id, kind, objective FROM tasks ORDER BY created_at DESC LIMIT 30")
            tid = self.pick(self.t("console_pick_task"), [
                Choice(r["id"], " ".join(r["objective"].split())[:60], r["kind"]) for r in rows])
            if tid is None and rows:
                return
        if tid:
            self.cli("show", tid)
        else:
            self.warn("console_need_task")

    def _cmd_mode(self, args, _tail):
        if args:
            want = args[0].lower()
        elif self.keys is None:
            self.say("console_set_mode", mode=_mode_label(self.state.mode, self.cfg))
            return
        else:
            from .tui import Choice
            want = self.pick(self.t("console_pick_mode"), [
                Choice(m, _mode_label(m, self.cfg), self.t(f"console_mode_{m}_detail")) for m in MODES],
                current=self.state.mode)
            if want is None:
                return
        want = _MODE_ALIASES.get(want, want)
        if want not in MODES:
            self.warn("console_invalid_mode")
            return
        self.state.mode = want
        self.say("console_set_mode", mode=_mode_label(want, self.cfg))

    def _cmd_p(self, args, _tail):
        names = [x for x in " ".join(args).replace(",", " ").split() if x]
        if not names:
            if self.keys is not None and not self.pick_providers(many=self.state.mode == "council"):
                return
        else:
            known = {"auto", "fake", *ad.registry(self.cfg)}
            for n, name in enumerate(names):
                if name.split(":")[0] not in known and not (n and names[0] == "auto" and name.isdigit()):
                    close = difflib.get_close_matches(name, known - {"fake"}, 1, 0.4)
                    self.warn("console_unknown_provider", name=name, close=close[0] if close else "auto")
                    return
            self.state.providers, self.state.model = names, None
        self.say("console_set_provider", provider=_provider_display(self.state, self.cfg))

    def _cmd_model(self, args, _tail):
        name = args[0] if args else self.ask_text(self.t("console_type_model"))
        if name:
            self.state.model = None if name.lower() in ("default", "none", "off", "auto") else name
        self.say("console_set_model", model=self.state.model or self.t("console_model_default"))

    def _cmd_auditor(self, args, _tail):
        name = args[0] if args else self.pick(self.t("console_pick_auditor"), self.provider_choices(auto=False),
                                              current=self.state.auditor)
        if name:
            self.state.auditor = None if name.lower() in ("off", "none", "apagado") else name
        self.say("console_set_auditor", auditor=self.state.auditor or self.t("console_auditor_off"))

    def _valid(self, name: str) -> str:
        from .sessions import valid
        if not valid(name):
            raise PolicyError(self.t("cli_err_invalid_project_or_session"))
        return name

    def _cmd_project(self, args, _tail):
        name = args[0] if args else None
        if name is None and self.keys is not None:
            from .sessions import listing
            from .tui import Choice
            folder = self.home / "proyectos"
            names = [r["project"] for r in listing(self.store) if r["project"]]
            names += sorted(p.name for p in folder.iterdir() if p.is_dir()) if folder.is_dir() else []
            name = self.pick(self.t("console_pick_project"), [
                *(Choice(n, n) for n in dict.fromkeys([*names, "general"])),
                Choice("\0new", self.t("console_new_project"))], current=self.state.project)
            if name == "\0new":
                name = self.ask_text(self.t("console_type_project"))
            if name is None:
                return
        if name and name != self.state.project:
            self.state.project, self.state.session, self.state.folder = self._valid(name), "main", None
        self.say("console_set_project", project=self.state.project)

    def _cmd_session(self, args, _tail):
        name = args[0] if args else None
        if name is None and self.keys is not None:
            from .sessions import listing
            from .tui import Choice
            rows = [r for r in listing(self.store) if r["project"] == self.state.project]
            name = self.pick(self.t("console_pick_session"), [
                *(Choice(r["session"], " ".join(r["title"].split())[:48], r["session"]) for r in rows),
                Choice("\0new", self.t("console_new_chat"))], current=self.state.session)
            if name is None:
                return
            if name == "\0new":
                self._cmd_new([], "")
                return
        if name:
            self.state.session = self._valid(name)
        self.say("console_set_session", session=self.state.session)

    def _cmd_new(self, args, _tail):
        self.state.session = self._valid(args[0] if args else time.strftime("chat-%Y%m%d-%H%M%S"))
        self.say("console_new_session", project=self.state.project, session=self.state.session)

    def _cmd_folder(self, _args, tail):
        if tail.lower() in ("off", "none", "clear"):
            self.state.folder = None
            self.say("console_folder_cleared", color="muted", icon="off")
        elif tail:
            self.set_folder(tail)
        elif self.keys is not None:
            self.pick_folder()
        else:
            self.say("console_set_folder", folder=self.state.folder or self.t("console_no_folder"))

    def _cmd_data(self, args, _tail):
        value = args[0].lower() if args else self.state.data
        if not args and self.keys is not None:
            from .tui import Choice
            value = self.pick(self.t("console_pick_data"), [
                Choice(d, d, self.t(f"console_data_{d}")) for d in DATA_LEVELS], current=self.state.data)
            if value is None:
                return
        if value not in DATA_LEVELS:
            self.warn("console_invalid_data")
            return
        self.state.data = value
        self.say("console_set_data", data=value)

    def _cmd_lang(self, args, _tail):
        lang = args[0].lower() if args else messages.language(self.cfg)
        if not args and self.keys is not None:
            from .tui import Choice
            lang = self.pick(self.t("console_pick_language"), [Choice("en", "English"), Choice("es", "Español")],
                             current=lang)
            if lang is None:
                return
        if lang not in ("en", "es"):
            raise PolicyError(self.t("cli_settings_err_language", value=lang))
        from . import provider_setup
        provider_setup.configure_language(self.home, lang)
        self._load(load_config(self.home))
        self.say("console_lang_changed", lang=lang)

    def _cmd_estimate(self, _args, tail):
        if tail:
            self.cli(*self.ask_argv(tail, "--estimate"))
        else:
            self.warn("console_need_prompt", cmd="/estimate")

    def _cmd_changes(self, args, _tail):
        tid = args[0] if args else self.state.last_agent_task or _latest_task_id(self.store, "agent")
        if tid:
            self.cli("changes", tid)
        else:
            self.warn("console_need_task")

    def _cmd_run(self, args, _tail):
        tid = args[0] if args else self.state.last_plan_task or _latest_task_id(self.store, "plan")
        if not tid:
            self.warn("console_need_task")
        elif self.keys is None:
            self.cli("plan", "run", tid, *args[1:])
        else:
            self.cli("show", tid)
            self.offer_plan(tid)

    def _cmd_apply(self, args, _tail):
        tid = next((x for x in args if not x.startswith("-")), None) or self.state.last_agent_task
        if not tid:
            self.warn("console_need_task")
            return
        self._gated("apply", [tid, *(x for x in args if x != tid)], "console_confirm_apply", "console_apply_now")

    def _cmd_undo(self, args, _tail):
        self._gated("undo", list(args), "console_confirm_undo", "console_undo_now")

    def _gated(self, name: str, args: list[str], question: str, yes: str) -> None:
        """Preview a change to real files and only do it after an explicit yes."""
        if self.cli(name, *args) == 3 and "--yes" not in args:
            if self.confirm(question, yes):
                self.cli(name, *args, "--yes")
            else:
                self.say("console_aborted", color="muted", icon="off")

    # --- loop ---
    def read(self) -> str | None:
        """Read one message, from the editor or from plain input."""
        th = self.th
        if self.quota:
            self.quota.latir()
        if self.editor is not None:
            print()
            text = self.editor.read(status=self.status, placeholder=self.t("console_placeholder"),
                                    on_backtab=self.cycle_mode)
            if text and text != "/clear":
                chev = th.style(th.sym("chevron"), "brass_bright", bold=True)
                rows = [row for line in text.split("\n") for row in th.wrap_plain(line, min(th.width - 6, 96), bold=True)]
                print("\n".join(f"  {chev if n == 0 else ' '} {row}" for n, row in enumerate(rows)))
            return text
        tty = sys.stdin.isatty() and sys.stdout.isatty()
        lines: list[str] = []
        prompt = format_prompt(self.state, self.cfg, theme=th) if tty else ""
        while True:
            try:
                lines.append(self.input_fn(prompt))
            except EOFError:
                return "\n".join(lines) if lines else None
            if not lines[-1].endswith("\\"):
                return "\n".join(lines)
            lines[-1] = lines[-1][:-1]
            prompt = f"  {th.sym('ellipsis')} " if tty else ""

    def loop(self) -> int:
        """Run until the user leaves."""
        print(render_banner(self.state, self.cfg, self.store, theme=self.th))
        while True:
            try:
                text = self.read()
                if text is None:
                    self.say("console_bye", color="muted", icon="brand")
                    return 0
                text = text.strip()
                if text.startswith("/"):
                    if not self.command(text):
                        return 0
                elif text:
                    self.send(text)
            except PolicyError as exc:
                th = term.current(sys.stderr)
                rows = th.wrap_item(th.icon("error"), self.t("cli_rejected_word"), str(exc), name_width=9,
                                    name_color="error", detail_color="cream")
                print("\n".join(rows), file=sys.stderr)
            except SystemExit:
                pass                            # a command reported wrong arguments; the console stays open
            except KeyboardInterrupt:
                print()
                self.warn("console_cancelled")
            except Exception as exc:
                self.say("console_err_generic", color="error", icon="error", error=str(exc))


def _remembered(home: Path) -> dict:
    """Return the project, mode, providers, and folder used last time, if they are still usable."""
    from .sessions import valid
    try:
        saved = json.loads((home / "console.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    if not isinstance(saved, dict):
        return {}
    known = {"auto", *ad.registry(load_config(home))}
    out: dict = {}
    if isinstance(saved.get("project"), str) and valid(saved["project"]):
        out["project"] = saved["project"]
    if saved.get("mode") in MODES:
        out["mode"] = saved["mode"]
    names = saved.get("providers")
    if isinstance(names, list) and names and all(isinstance(n, str) and n in known for n in names):
        out["providers"] = names
    if isinstance(saved.get("folder"), str) and Path(saved["folder"]).is_dir():
        out["folder"] = saved["folder"]
    return out


def _remember(home: Path, state: ConsoleState) -> None:
    keep = {k: getattr(state, k) for k in ("project", "mode", "providers", "folder")}
    with contextlib.suppress(OSError):
        (home / "console.json").write_text(json.dumps(keep, ensure_ascii=False, indent=2), encoding="utf-8")


def run_console(initial: ConsoleState | None = None, *, input_fn=input) -> int:
    """Open the console, with the interactive editor when both ends are a real terminal."""
    from .cli_common import ctx
    home, store, cfg = ctx()
    interactive = (input_fn is input and sys.stdin.isatty() and sys.stdout.isatty()
                   and term.current(sys.stdout).color_mode != "none")
    state = initial or ConsoleState(providers=_default_providers(cfg))
    console = Console(home, store, cfg, state, input_fn=input_fn, interactive=interactive)
    try:
        if interactive:
            console.start_quota()
        return console.loop()
    finally:
        if console.quota:
            console.quota.parar.set()
        if interactive:
            _remember(home, state)


def cmd_console(args) -> int:
    """CLI handler for `chorastra console`."""
    from .cli_common import ctx
    from .sessions import valid
    home, _, cfg = ctx()
    saved = _remembered(home)
    project = args.project or saved.get("project") or "general"
    session = args.session or "main"
    if not (valid(project) and valid(session)):
        raise PolicyError(messages.text("cli_err_invalid_project_or_session", cfg))
    folder = args.folder or (saved.get("folder") if project == saved.get("project") else None)
    if folder:
        path = Path(folder).expanduser().resolve()
        if not path.is_dir():
            raise PolicyError(messages.text("console_folder_missing", cfg, folder=str(path)))
        folder = str(path)
    return run_console(ConsoleState(
        project=project, session=session, mode=args.mode or saved.get("mode") or "chat", folder=folder,
        providers=list(args.provider or []) or saved.get("providers") or _default_providers(cfg),
    ))
