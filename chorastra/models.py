"""Remaining quota for each paid model. Zero tokens: only official client observations or user-declared
data. Anything the client does not expose is marked as having no official data, never estimated.
"""
from __future__ import annotations

import subprocess
import time
from datetime import datetime, timezone

from . import adapters as ad, messages, term
from .pace import pace
from .router import _ts, quota_windows

DISPLAY_NAMES = {
    "codex": "Codex",
    "agy": "Gemini",
    "agy-claude": "Agy Claude",
    "claude": "Claude",
}


def display_name(provider: str) -> str:
    """Friendly Planetarium name for a provider."""
    return DISPLAY_NAMES.get(provider, provider)

NOTE_KEYS = {
    "claude": "models_note_claude",
    "codex": "models_note_codex",
}


def windows(store, provider: str, family: str | None, now: float | None = None) -> list[dict]:
    """Latest valid observation for each window (weekly, 5-hour, etc.) of the provider and family."""
    now = now or time.time()
    out = []
    for q in quota_windows(store, provider, family, now):
        name = (q["window"] or "cuota").split(" / ")[-1]
        name = {"weekly limit remaining": "semanal", "five hour limit remaining": "5 horas"}.get(name.strip().casefold(), name)
        prefix = (q["window"] or "").rpartition(" / ")[0].strip()
        if prefix and prefix.casefold() != provider.casefold() and prefix != family:
            name = f"{prefix} / {name}"
        out.append({"window": name, "remaining": q["remaining"], "resets_at": q["resets_at"], "left": left(q["resets_at"], now),
                    "age_min": round((now - q["observed_at"]) / 60), "source": q["source"],
                    "pace": pace(name, q["remaining"], _ts(q["resets_at"]) if q["resets_at"] else None, q["observed_at"], now)})
    return sorted(out, key=lambda w: w["window"] != "semanal")      # weekly first: it is the one that runs out


def fixed_cost(store, provider: str) -> dict | None:
    """Measured fixed input cost per call: median of (reported input − prompt/4) across real succeeded
    attempts. This is what the client adds on its own (agent instructions, tools). Excludes attempts with
    images (whose cost is not fixed) and, if the client switched to lean mode, uses only attempts since then;
    until new ones exist, earlier attempts are used and marked `regime: anterior`."""
    import statistics
    from .usage import LEAN_SINCE
    rows = store.query("SELECT a.prompt_chars, a.started_at, json_extract(a.usage,'$.input_total') i FROM attempts a "
                       "JOIN tasks t ON t.id=a.task_id WHERE a.provider=? AND a.status='succeeded' AND a.simulated=0 "
                       "AND t.kind!='agent' "
                       "AND a.prompt_chars IS NOT NULL AND json_extract(a.usage,'$.input_total') IS NOT NULL "
                       "AND json_extract(t.meta,'$.images') IS NULL", (provider,))
    if not rows:
        return None
    since, regime = LEAN_SINCE.get(provider), None
    if since:
        lean = [r for r in rows if (r["started_at"] or 0) >= since]
        rows, regime = (lean, "liviano") if lean else (rows, "anterior")
    return {"tokens": round(statistics.median(r["i"] - r["prompt_chars"] / 4 for r in rows)), "n": len(rows),
            "regime": regime}


def overview(store, cfg) -> list[dict]:
    rows = []
    rules = cfg.get("model_defaults") or {}
    for name, x in ad.registry(cfg).items():
        if not x.commercial:
            continue
        rule = rules.get(name) or {}
        default = rule.get("*")
        if hasattr(x, "model_base"):
            default = f"{ad.AGY_ALIASES.get(default, default or x.model_base)}-<esfuerzo>"
        rows.append({"provider": name, "family": x.family or name, "installed": x.available(),
                     "default_model": default or "elección del cliente",
                     "windows": windows(store, x.account_key, x.family),
                     "note": messages.text(NOTE_KEYS[name]) if name in NOTE_KEYS else None,
                     "fixed": fixed_cost(store, name)})
    return rows


def agy_models() -> dict[str, list[str]]:
    """`agy models` (zero tokens) grouped by quota family."""
    r = subprocess.run([ad.native_exe("agy"), "models"], capture_output=True, text=True, encoding="utf-8",
                       errors="replace", timeout=60, stdin=subprocess.DEVNULL)
    fams: dict[str, list[str]] = {}
    for line in r.stdout.splitlines():
        mid = line.split("\t")[0].strip()
        if not mid or " " in mid:
            continue
        fam = "Claude and GPT models (-p agy-claude)" if mid.startswith(("claude-", "gpt-")) else "Gemini Models (-p agy)"
        fams.setdefault(fam, []).append(mid)
    return fams


def left(iso: str | None, now: float | None = None) -> str | None:
    """Time until reset: '2 d 3 h', '4 h 12 min', '35 min'."""
    t = _ts(iso) if iso else None
    if t is None:
        return None
    s = max(0, int(t - (now or time.time())))
    d, h, m = s // 86400, s % 86400 // 3600, s % 3600 // 60
    return f"{d} d {h} h" if d else (f"{h} h {m} min" if h else f"{m} min")


def format_reset(iso: str | None, cfg=None, now: float | None = None) -> str | None:
    """Format reset time concisely: '21:46' within 24 h, or '20 Dec' / '20 dic' further out."""
    if not iso:
        return None
    ts = _ts(iso)
    if ts is None:
        return iso
    ref = time.time() if now is None else now
    lt = time.localtime(ts)
    if abs(ts - ref) < 86400:
        return time.strftime("%H:%M", lt)
    months = messages.text("cli_months_short", cfg).split(",")
    mon = months[lt.tm_mon - 1] if 1 <= lt.tm_mon <= len(months) else time.strftime("%b", lt)
    return f"{lt.tm_mday} {mon}"


def short_window_label(name: str, cfg=None) -> str:
    """Map canonical window names to concise Planetarium labels ('5 h', 'week' / 'semana')."""
    raw = (name or "").split(" / ")[-1].strip()
    prefix = (name or "").rpartition(" / ")[0].strip()
    key = {
        "semanal": "cli_win_week_short",
        "weekly limit remaining": "cli_win_week_short",
        "5 horas": "cli_win_five_short",
        "five hour limit remaining": "cli_win_five_short",
        "cuota": "cli_quota_word",
    }.get(raw.casefold())
    label = messages.text(key, cfg) if key else raw
    return f"{prefix} / {label}" if prefix else label


def ordered_windows(wins: list[dict]) -> list[dict]:
    """Order windows for visual display: 5-hour window first, then weekly, then any extras."""
    def rank(w: dict) -> tuple[int, str]:
        name = (w.get("window") or "").casefold()
        if "5 horas" in name or "five hour" in name:
            return (0, name)
        if name == "semanal" or name == "weekly limit remaining":
            return (1, name)
        return (2, name)
    return sorted(wins, key=rank)


def format_window_line(w: dict, theme: term.Theme, cfg=None, *, reserve: float = 5.0, now: float | None = None) -> str:
    """Format one quota bar + percentage + short window name + optional reset time."""
    meter = theme.quota_meter(w["remaining"], reserve=reserve)
    wlabel = theme.style(short_window_label(w["window"], cfg), "muted")
    reset_s = format_reset(w.get("resets_at"), cfg, now=now)
    if reset_s:
        reset_part = theme.dot() + theme.style(messages.text("cli_resets_short", cfg, when=reset_s), "muted")
    else:
        reset_part = ""
    return f"{meter}  {wlabel}{reset_part}"


def pace_text(w: dict, cfg=None, now: float | None = None) -> str:
    """Whether the window lasts until it renews, in a few words; empty when there is nothing useful to say."""
    p = w.get("pace") or {}
    if "out_at" in p:
        when = format_reset(datetime.fromtimestamp(p["out_at"], timezone.utc).isoformat(), cfg, now=now)
        return messages.text("cli_pace_out", cfg, when=when)
    if w.get("window") == "semanal" and p.get("left_at_reset", 0) >= 25:
        return messages.text("cli_pace_left", cfg, pct=p["left_at_reset"])
    return ""


def render(
    rows: list[dict],
    cfg=None,
    *,
    theme: term.Theme | None = None,
    reserve_pct: float = 5.0,
    families: dict[str, list[str]] | None = None,
) -> str:
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    lines = [
        th.header(t("cli_models_title"), t("cli_zero_tokens")),
        "",
        th.section(t("cli_section_paid")),
    ]
    installed = 0
    allow_comm = cfg.get("allow_commercial") if isinstance(cfg, dict) else None
    prov_cfgs = (cfg.get("providers") or {}) if isinstance(cfg, dict) else {}
    for r in rows:
        wins = ordered_windows(r.get("windows") or [])
        is_inst = r.get("installed", True)
        if is_inst:
            installed += 1
        prov_enabled = prov_cfgs.get(r["provider"], {}).get("enabled", True) is True if prov_cfgs else True
        paid_disabled = (allow_comm is False) or (not prov_enabled)
        low = any(w["remaining"] < reserve_pct for w in wins)
        if not is_inst:
            icon = th.icon("off")
            name_color = "muted"
        elif low or paid_disabled:
            icon = th.icon("warn")
            name_color = "cream"
        else:
            icon = th.icon("paid")
            name_color = "cream"
        name = display_name(r["provider"])
        if wins:
            lines.append(th.item(icon, name, format_window_line(wins[0], th, cfg, reserve=reserve_pct), name_color=name_color))
            for extra in wins[1:]:
                lines.append(th.subitem(format_window_line(extra, th, cfg, reserve=reserve_pct)))
            for w in wins:
                note = pace_text(w, cfg)
                if note:
                    lines.extend(th.wrap(f"{short_window_label(w['window'], cfg)}: {note}", indent=17,
                                         color="warn" if "out_at" in w["pace"] else "muted"))
            if paid_disabled:
                lines.extend(th.wrap(t("paid_disabled"), indent=17, color="warn"))
        else:
            if not is_inst:
                status = th.style(t("cli_models_not_installed"), "muted")
            elif paid_disabled:
                status = th.style(t("paid_disabled"), "warn")
            else:
                status = th.style(t("models_no_obs"), "muted")
            lines.append(th.item(icon, name, status, name_color=name_color))

        default_model = (
            t("cli_model_client_choice")
            if r["default_model"] == "elección del cliente"
            else r["default_model"].replace("<esfuerzo>", t("models_effort_placeholder"))
        )
        meta_parts = [t("cli_models_default_short", model=default_model)]
        if r.get("fixed"):
            meta_parts.append(t("cli_models_fixed_short", tokens=r["fixed"]["tokens"], n=r["fixed"]["n"]))
        lines.extend(th.wrap(f" {th.sym('dot')} ".join(meta_parts), indent=17, color="muted"))

        note_key = NOTE_KEYS.get(r["provider"])
        note = t(note_key) if note_key else r.get("note")
        if note:
            lines.extend(th.wrap(note, indent=17, color="faint"))

    if families:
        lines.append("")
        lines.append(th.section(t("cli_section_families")))
        for fam, ms in families.items():
            lines.extend(th.wrap(fam, indent=2, color="cream"))
            lines.extend(th.wrap(", ".join(ms), indent=4, color="muted"))

    lines.append("")
    summary_left = th.style(t("cli_models_summary", installed=installed, total=len(rows)), "cream")
    summary_right = th.style(t("cli_models_refresh_hint"), "muted")
    lines.extend(th.summary_lines(f"{summary_left}  {th.style(th.sym('dot'), 'faint')}  {summary_right}"))
    return "\n".join(lines)
