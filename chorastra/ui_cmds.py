"""UI action catalog: every CLI subcommand that makes sense from the app, with its options validated here
before building argv. The page fetches it at GET /api/commands for the command palette (Ctrl+K) and a
generic form; POST /api/run executes it through the SAME CLI so policy is identical.

Rules:
- Never pass a string to a shell: argv is a list; options use `--flag=value` and positionals follow `--`,
  so a value starting with "-" is never parsed as an option.
- Anything that spends commercial quota or is irreversible (`risk`) returns a preview first: the CLI
  dry run (without --si), `ask --estimar`, or the estimate from usage.py; only the second POST with
  confirm=true adds the confirmation flag (`confirm`). The click is the approval, as in `aprobar-plan`.
- Excluded from the catalog, with reason: `ui` and `app` (they are this window), `settings`, `setup`,
  `template` (built into dedicated screens), `statusline` (Claude Code status bar), and `console`
  (interactive terminal console).
"""
from __future__ import annotations

import json
import os
import re
import shlex
import string
import subprocess
import sys
from pathlib import Path

from . import messages

P = "providers"                                  # as choices: the ones of the provider registry when it is served

# One entry per command. Each field: name (n), type (t), option flag (none for a positional), label key, required (req),
# and maybe its choices, how several are joined and the usual value (dflt). The Rust program reads the same file.
_TABLE = json.loads(Path(__file__).with_name("commands.json").read_text(encoding="utf-8"))
CATALOG = _TABLE["commands"]
EXCLUDED = _TABLE["excluded"]
BY_ID = {c["id"]: c for c in CATALOG}
BY_ID.update({old: BY_ID[new] for old, new in _TABLE["older_names"].items()})

# Same names accepted by the CLI for projects and sessions (sessions.valid), e.g. "2026-01-15 09:30";
# they start with a letter or digit, so they are never parsed as options, and pass in argv without a shell.
NAME_RE = re.compile(r"^[\w][\w .:-]{0,59}$", re.UNICODE)
TASK_RE = re.compile(r"^T-[A-Za-z0-9_-]{1,40}$")
ATT_RE = re.compile(r"^A-[A-Za-z0-9_-]{1,40}$")
CTRL_RE = re.compile(r"[\x00-\x08\x0b-\x1f\x7f]")


def _msg(lang: str | None) -> dict[str, str]:
    return messages.catalog(lang or messages.installation_language())


def _label(field: dict, tr: dict[str, str]) -> str:
    return tr.get(field["label"], field["label"])


def catalog(provider_names: list[str], lang: str | None = None) -> dict:
    """Catalog payload for the web page, with provider choices resolved. 0 tokens."""
    tr = _msg(lang)
    out = []
    for c in CATALOG:
        fields = [
            dict(
                f,
                label=_label(f, tr),
                choices=provider_names if f.get("choices") == P else f.get("choices"),
            ) if f.get("choices") == P else dict(f, label=_label(f, tr))
            for f in c["fields"]
        ]
        c = dict(
            c,
            group=tr.get(c["group"], c["group"]),
            title=tr.get(c["title"], c["title"]),
            help=tr.get(c["help"], c["help"]) if c["help"] else "",
            fields=fields,
        )
        c.pop("argv")
        out.append(c)
    return {"commands": out, "excluded": EXCLUDED}


def _text(v, field, tr: dict[str, str], limit=500):
    lbl = _label(field, tr)
    if not isinstance(v, str):
        raise ValueError(tr["cmd_err_text_expected"].format(label=lbl))
    v = v.strip()
    if len(v) > limit or CTRL_RE.search(v) or (limit <= 500 and ("\n" in v or "\t" in v)):
        raise ValueError(tr["cmd_err_text_invalid"].format(label=lbl))
    return v


def _value(field: dict, v, providers: set[str], tr: dict[str, str]):
    """Validate a field value and return it as a list of strings (empty = omitted)."""
    t = field["t"]
    lbl = _label(field, tr)
    if v is None or v == "" or v == [] or v is False:
        return []
    choices = field.get("choices")
    if choices == P:
        choices = sorted(providers)
    if t == "bool":
        if v is not True:
            raise ValueError(tr["cmd_err_bool_expected"].format(label=lbl))
        return [""]
    if t == "multi":
        items = v if isinstance(v, list) else str(v).splitlines()
        items = [_text(x, field, tr, 2000) for x in items if str(x).strip()]
        if len(items) > 12:
            raise ValueError(tr["cmd_err_too_many"].format(label=lbl))
        if choices is not None and any(x not in choices for x in items):
            raise ValueError(tr["cmd_err_invalid_choice"].format(label=lbl))
        if field["flag"] in ("--step", "--paso") and not all(x.isdigit() for x in items):
            raise ValueError(tr["cmd_err_steps_numbers"])
        return [field["join"].join(items)] if field.get("join") and items else items
    if t == "int":
        s = str(v).strip()
        if not s.isdigit() or int(s) > 10_000_000:
            raise ValueError(tr["cmd_err_int_expected"].format(label=lbl))
        return [s]
    if t == "area":
        return [_text(v, field, tr, 20000)]
    s = _text(v, field, tr)
    if t == "choice":
        if s not in (choices or []):
            raise ValueError(tr["cmd_err_invalid_choice"].format(label=lbl))
    elif t == "name":
        if not NAME_RE.match(s):
            raise ValueError(tr["cmd_err_invalid_name"].format(label=lbl))
    elif t == "task":
        if not TASK_RE.match(s):
            raise ValueError(tr["cmd_err_invalid_task"])
    elif t == "attempt":
        if not ATT_RE.match(s):
            raise ValueError(tr["cmd_err_invalid_attempt"])
    elif t == "folder":
        if not Path(s).is_dir():
            raise ValueError(tr["cmd_err_folder_missing"].format(label=lbl))
        s = str(Path(s).resolve())
    elif t == "words":
        try:
            words = shlex.split(s, posix=os.name != "nt")
        except ValueError:
            raise ValueError(tr["cmd_err_unclosed_quotes"].format(label=lbl))
        if not words or len(words) > 24:
            raise ValueError(tr["cmd_err_word_count"].format(label=lbl))
        return [w.strip('"') for w in words]
    return [s]


def needs_confirm(cmd: dict, args: dict) -> bool:
    if not cmd["risk"]:
        return False
    cond = cmd.get("risk_if")
    if not cond:
        return True
    v = args.get(cond[0])
    return bool(v) if cond[1] is True else v in cond[1]


def build(cmd_id: str, args, providers: set[str], confirmed: bool = False, extra: list[str] | None = None,
          lang: str | None = None) -> list[str]:
    """Full validated argv. Raises ValueError with a UI-facing message."""
    tr = _msg(lang)
    cmd = BY_ID.get(cmd_id)
    if not cmd:
        raise ValueError(tr["cmd_err_unknown_action"])
    if not isinstance(args, dict):
        raise ValueError(tr["cmd_err_args_object"])
    known = {f["n"] for f in cmd["fields"]}
    if set(args) - known:
        raise ValueError(tr["cmd_err_unknown_fields"].format(fields=", ".join(sorted(set(args) - known))))
    opts, pos, gap = [], [], False
    for f in cmd["fields"]:
        vals = _value(f, args.get(f["n"]), providers, tr)
        if f["req"] and not vals:
            raise ValueError(tr["cmd_err_missing"].format(label=_label(f, tr)))
        if f["flag"] is None:
            if vals and gap:
                raise ValueError(tr["cmd_err_missing_prev"].format(label=_label(f, tr)))
            gap = gap or not vals
            pos += vals
        else:
            for v in vals:
                opts.append(f["flag"] if f["t"] == "bool" else
                            f"{f['flag']}={v}" if f["flag"].startswith("--") else f"{f['flag']}{v}")
    if cmd["id"] == "plan" and pos and pos[0].split()[:1] in (["run"], ["ejecutar"]):
        raise ValueError(tr["cmd_err_plan_objective"])
    if cmd["id"] == "ask" and args.get("model") and len(args.get("provider") or []) != 1:
        raise ValueError(tr["cmd_err_model_single_provider"])
    if confirmed and cmd["confirm"]:
        opts.append(cmd["confirm"])
    opts += extra or []
    pos = cmd["argv"][1:] + pos             # "plan ejecutar", "note add", etc.: positional words placed after "--"
    return [sys.executable, "-B", "-m", "chorastra", cmd["argv"][0], *opts, *(["--", *pos] if pos else [])]


def estimate_text(store, cfg, home: Path, cmd: dict, args: dict) -> str:
    """Predicted cost without calling any provider (consumo.estimate): measured client fixed cost + prompt/4."""
    from . import adapters as ad
    from . import orchestration
    from .usage import estimate, render_estimate
    field, text_field = cmd.get("est") or (None, None)
    names = args.get(field) if field else None
    names = names if isinstance(names, list) else [names] if names else []
    if not names and cmd["id"] == "plan":
        names = orchestration.get(home, args.get("project") or "general")["cadena"][:1]
    reg = ad.registry(cfg)
    prompt_chars = len(str(args.get(text_field) or "")) + 2000
    if cmd["id"] == "follow" and args.get("tarea") and args.get("op") in ("critique", "synthesize"):
        t, att = store.task(args["tarea"])
        if t:
            from .stages import review_prompt
            try:
                prompt_chars = len(review_prompt(args["op"], t, att, with_context=not args.get("no_context")))
            except ValueError:
                pass
    rows = [estimate(store, reg[n], prompt_chars) for n in names if n in reg]
    if not rows:
        return messages.message(cfg, "cmd_est_by_rule")
    return render_estimate(rows, cfg)


def through(server, argv: list[str]) -> list[str]:
    """The same command for the program in front of the app, which starts faster. What it does not do, it hands over."""
    program = getattr(server, "program", None)
    if argv[1:4] == ["-B", "-m", "chorastra"] and program and os.path.isfile(program):
        return [program, *argv[4:]]
    return argv


def run_sync(argv: list[str], env: dict, cwd: Path, timeout: float = 60) -> dict:
    r = subprocess.run(argv, cwd=cwd, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       stdin=subprocess.DEVNULL, timeout=timeout, env=env,
                       creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    out = (r.stdout + ("\n" if r.stdout and r.stderr else "") + r.stderr).strip()
    return {"rc": r.returncode, "ok": r.returncode == 0, "out": out[-30000:]}


def list_dirs(path: str | None, lang: str | None = None) -> dict:
    """Folder picker: subdirectories of a local path, read-only and 0 tokens. Without a path, returns the user
    home directory and drive roots. Names starting with "." are skipped (config, not projects)."""
    tr = _msg(lang)
    base = Path(path).expanduser() if path else Path.home()
    if not base.is_dir():
        raise ValueError(tr["cmd_dir_missing"])
    base = base.resolve()
    from .policy import is_credential_path, is_protected
    if is_protected(base) or is_credential_path(base):
        raise ValueError(tr["sec_dir_protected"])
    try:
        dirs = sorted((e.name for e in os.scandir(base) if not e.name.startswith(".") and e.is_dir()),
                      key=str.lower)
    except OSError as e:
        raise ValueError(tr["cmd_dir_unreadable"].format(reason=e.strerror or e))
    roots = [f"{d}:\\" for d in string.ascii_uppercase if os.path.isdir(f"{d}:\\")] if os.name == "nt" else ["/"]
    return {"path": str(base), "parent": str(base.parent) if base.parent != base else None,
            "dirs": dirs[:500], "more": len(dirs) > 500, "home": str(Path.home()), "roots": roots}
