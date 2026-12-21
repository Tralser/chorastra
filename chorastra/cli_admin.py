"""Quota, model, local profile, note, memory, settings, report, UI/app, and handoff CLI commands."""
from __future__ import annotations

import json
import subprocess
import sys
import time
from pathlib import Path

from . import adapters as ad
from . import term
from .cli_common import (
    cfg_reserve,
    ctx,
    inside_clients,
    refresh_agy_safe,
)
from .messages import text as msg_text
from .policy import PolicyError, load_config, state_home


def render_quota(rows: list[dict], cfg=None, *, reserve_pct: float = 5.0, theme: term.Theme | None = None) -> str:
    """Render recorded quota observations in Planetarium style with bars and clean window labels."""
    from .models import display_name, format_reset, format_window_line, short_window_label
    th = term.current() if theme is None else theme
    lines = [th.header(msg_text("cli_quota_title", cfg), msg_text("cli_zero_tokens", cfg)), ""]
    if not rows:
        lines.append(th.item(th.icon("off"), msg_text("cli_quota_empty", cfg), name_width=1, name_color="muted"))
        return "\n".join(lines)
    unknown = msg_text("cli_unknown_word", cfg)
    state_keys = {"available": "cli_quota_state_available", "limited": "cli_quota_state_limited"}
    grouped: dict[str, list[dict]] = {}
    for q in rows:
        grouped.setdefault(q["provider"], []).append(q)
    for prov, items in grouped.items():
        label = display_name(prov)
        low = any(q["remaining"] is not None and q["unit"] == "%" and q["remaining"] < reserve_pct for q in items)
        limited = any(q["state"] == "limited" for q in items)
        icon = th.icon("warn") if (low or limited) else th.icon("paid")
        for idx, q in enumerate(items):
            if q["remaining"] is not None and (q["unit"] or "%") == "%":
                detail = format_window_line(
                    {"window": q["window"] or "cuota", "remaining": q["remaining"], "resets_at": q["resets_at"]},
                    th,
                    cfg,
                    reserve=reserve_pct,
                )
                if idx == 0:
                    lines.append(th.item(icon, label, detail))
                else:
                    lines.append(th.subitem(detail))
            else:
                wlabel = short_window_label(q["window"] or "cuota", cfg)
                rem = f"{q['remaining']}{q['unit'] or ''}" if q["remaining"] is not None else unknown
                qstate = msg_text(state_keys[q["state"]], cfg) if q["state"] in state_keys else q["state"]
                parts = [wlabel, qstate, rem]
                if q["resets_at"]:
                    parts.append(format_reset(q["resets_at"], cfg) or q["resets_at"])
                detail = f" {th.sym('dot')} ".join(parts)
                if idx == 0:
                    lines.extend(th.wrap_item(icon, label, detail, name_width=12, detail_color="muted"))
                else:
                    lines.extend(th.wrap(detail, indent=17, color="muted"))
    lines.append("")
    lines.extend(
        th.summary_lines(
            msg_text("cli_quota_summary", cfg, providers=len(grouped), windows=len(rows)),
            color="cream",
        )
    )
    return "\n".join(lines)


def cmd_quota(a):
    """Observe quota via official client mechanisms. Unexposed fields remain 'unknown'."""
    _, store, cfg = ctx()
    if a.action == "set":
        if a.provider is None or a.remaining is None:
            raise PolicyError(msg_text("cli_err_quota_usage", cfg))
        if not 0 <= a.remaining <= 100:
            raise PolicyError(msg_text("cli_err_quota_range", cfg))
        store.observe_quota(a.provider, "limited" if a.remaining <= cfg_reserve() else "available",
                            a.source, window=a.window, unit="%", remaining=a.remaining, resets_at=a.resets)
    if a.refresh:
        refresh_agy_safe(store)
        from .router import refresh_codex, ObservationError
        try:
            refresh_codex(store)
        except (ObservationError, OSError, subprocess.SubprocessError) as e:
            print(msg_text("cli_warn_codex_quota", cfg, error=e), file=sys.stderr)
    rows = store.query("SELECT provider, window, remaining, unit, resets_at, state, max(observed_at) o "
                       "FROM quota_obs GROUP BY provider, window ORDER BY provider, window")
    print(render_quota(rows, cfg, reserve_pct=cfg.get("quota_reserve_pct", 5), theme=term.current()))


def cmd_models(a):
    """Remaining quota for each paid model and which model each rule selects. No tokens."""
    from .models import overview, render, agy_models
    from . import term
    _, store, cfg = ctx()
    if a.refresh and ad.Antigravity().available():
        refresh_agy_safe(store)
    if a.refresh and ad.Codex().available():
        from .router import refresh_codex, ObservationError
        try:
            refresh_codex(store)
        except (ObservationError, OSError, subprocess.SubprocessError) as e:
            print(msg_text("cli_warn_codex_quota", cfg, error=e), file=sys.stderr)
    families = agy_models() if a.list and ad.Antigravity().available() else None
    print(render(overview(store, cfg), cfg, theme=term.current(),
                 reserve_pct=cfg.get("quota_reserve_pct", 5), families=families))


def _lm_discover(a, cfg, th, as_json: bool) -> int:
    from .local_models import discover_all, discover_url
    custom_url = None
    if getattr(a, "discover", None) and a.discover != "__ALL__":
        custom_url = a.discover
    elif getattr(a, "target", None):
        custom_url = a.target
    found = discover_url(custom_url, cfg=cfg) if custom_url else discover_all()
    if as_json:
        print(json.dumps(found, indent=2, ensure_ascii=False))
        return 0
    out = [th.header(msg_text("cli_local_models_discovered", cfg), msg_text("cli_zero_tokens", cfg)), ""]
    if not found:
        out.extend(th.wrap_item(th.icon("off"), "", msg_text("cli_local_models_discover_empty", cfg),
                                name_width=0, detail_color="muted"))
    else:
        for item in found:
            detail = f"{item['model']} {th.sym('dot')} {item['url']}"
            out.extend(th.wrap_item(th.icon("local"), item["label"], detail,
                                    name_width=10, name_color="cyan", detail_color="cream"))
        out.extend(["", *th.summary_lines(msg_text("cli_local_models_add_hint", cfg), color="muted")])
    print("\n".join(out))
    return 0


def _lm_add(a, home, cfg, th, as_json: bool) -> int:
    from .local_models import add_profile
    target = getattr(a, "target", None)
    if not target:
        raise PolicyError(msg_text("cli_local_models_err_need_model", cfg))
    entry = add_profile(
        home,
        target,
        name=getattr(a, "name", None),
        url=getattr(a, "url", None),
        style=getattr(a, "style", None),
        vision=bool(getattr(a, "vision", False)),
        cfg=cfg,
    )
    if as_json:
        print(json.dumps(entry, indent=2, ensure_ascii=False))
        return 0
    out = [
        th.header(msg_text("cli_local_models_title", cfg), entry["name"]),
        "",
        *th.wrap_item(
            th.icon("local"),
            entry["name"],
            msg_text("cli_local_models_added", cfg, name=entry["name"], model=entry["model"],
                     style=entry["style"], url=entry["url"]),
            name_width=12,
            name_color="cyan",
            detail_color="cream",
        ),
        "",
        *th.summary_lines(msg_text("cli_local_models_added_next", cfg, name=entry["name"]), color="muted"),
    ]
    print("\n".join(out))
    return 0


def _lm_remove(a, home, cfg, th, as_json: bool) -> int:
    from .local_models import remove_profile
    target = getattr(a, "target", None)
    if not target:
        raise PolicyError(msg_text("cli_local_models_err_need_name", cfg, action="remove"))
    removed = remove_profile(home, target, cfg=cfg)
    if as_json:
        print(json.dumps(removed, indent=2, ensure_ascii=False))
        return 0
    out = [
        th.header(msg_text("cli_local_models_title", cfg), removed["name"]),
        "",
        *th.summary_lines(msg_text("cli_local_models_removed", cfg, name=removed["name"]), color="cyan"),
    ]
    print("\n".join(out))
    return 0


def _lm_test(a, cfg, th, as_json: bool) -> int:
    from .local_models import test_profile
    target = getattr(a, "target", None)
    if not target:
        raise PolicyError(msg_text("cli_local_models_err_need_name", cfg, action="test"))
    res = test_profile(cfg, target)
    if as_json:
        print(json.dumps(res, indent=2, ensure_ascii=False))
        return 0 if res["ok"] else 1
    out = [th.header(msg_text("cli_local_models_test_title", cfg), res["name"]), ""]
    if res["ok"]:
        detail = msg_text("cli_local_models_test_ok", cfg, secs=res["elapsed_s"], reply=res["reply"])
        out.extend(th.wrap_item(th.icon("local"), res["name"], detail,
                                name_width=12, name_color="cyan", detail_color="cream"))
    else:
        detail = msg_text("cli_local_models_test_fail", cfg, secs=res["elapsed_s"], error=res["error"] or "")
        out.extend(th.wrap_item(th.icon("error"), res["name"], detail,
                                name_width=12, name_color="error", detail_color="warn"))
    print("\n".join(out))
    return 0 if res["ok"] else 1


def _lm_list(cfg, th, as_json: bool) -> int:
    from .local_models import profiles
    data = profiles(cfg)
    if as_json:
        print(json.dumps(data, indent=2, ensure_ascii=False))
        return 0
    out = [th.header(msg_text("cli_local_models_title", cfg), msg_text("cli_zero_tokens", cfg)), ""]
    if not data:
        out.append(th.item(th.icon("off"), msg_text("cli_local_models_empty", cfg), name_width=1, name_color="muted"))
        out.extend(["", *th.summary_lines(msg_text("cli_local_models_empty_hint", cfg), color="muted")])
    else:
        for entry in data:
            detail = f"{entry.get('model') or '-'} {th.sym('dot')} {entry.get('style') or '-'} {th.sym('dot')} {entry.get('url') or '-'}"
            out.extend(th.wrap_item(th.icon("local"), entry["name"], detail, name_width=12, name_color="cyan", detail_color="muted"))
    print("\n".join(out))
    return 0


def cmd_local_models(a):
    home, _, cfg = ctx()
    th = term.current()
    raw_action = (getattr(a, "action", None) or "").strip().lower()
    action_aliases = {
        "": "discover" if getattr(a, "discover", None) else "list",
        "list": "list",
        "listar": "list",
        "discover": "discover",
        "descubrir": "discover",
        "add": "add",
        "agregar": "add",
        "anadir": "add",
        "añadir": "add",
        "remove": "remove",
        "rm": "remove",
        "quitar": "remove",
        "test": "test",
        "probar": "test",
    }
    action = action_aliases.get(raw_action)
    if action is None:
        raise PolicyError(msg_text("cli_local_models_err_action", cfg, action=a.action))
    as_json = bool(getattr(a, "json", False))
    if action == "discover":
        return _lm_discover(a, cfg, th, as_json)
    if action == "add":
        return _lm_add(a, home, cfg, th, as_json)
    if action == "remove":
        return _lm_remove(a, home, cfg, th, as_json)
    if action == "test":
        return _lm_test(a, cfg, th, as_json)
    return _lm_list(cfg, th, as_json)


def cmd_note(a):
    from .memory import KINDS
    _, store, cfg = ctx()
    th = term.current()
    if a.action == "add":
        if a.kind not in KINDS or not a.text:
            raise PolicyError(msg_text("cli_err_note_usage", cfg, kinds="|".join(KINDS)))
        nid = store.add_note(a.kind, a.text, a.ref, project=a.project)
        print("\n".join([
            th.header(msg_text("cli_note_title", cfg), a.project),
            "",
            *th.summary_lines(msg_text("cli_note_added", cfg, id=nid), color="cyan"),
        ]))
    elif a.action == "close":
        ok = store.close_note(int(a.kind))
        print("\n".join([
            th.header(msg_text("cli_note_title", cfg), f"#{a.kind}"),
            "",
            *th.summary_lines(msg_text("cli_note_closed", cfg, id=a.kind) if ok else msg_text("cli_none_paren", cfg),
                              color="cyan" if ok else "muted"),
        ]))
    elif a.action == "show":
        closed = msg_text("cli_closed_suffix", cfg)
        kind_keys = {k: f"cli_memory_kind_{k}" for k in KINDS}
        state_keys = {"active": "cli_note_state_active", "proposed": "cli_note_state_proposed", "rejected": "cli_note_state_rejected"}
        rows = store.query("SELECT * FROM notes WHERE id=?", (int(a.kind),))
        out = [th.header(msg_text("cli_note_title", cfg), f"#{a.kind}"), ""]
        if not rows:
            out.append(th.item(th.icon("off"), msg_text("cli_none_paren", cfg), name_width=1, name_color="muted"))
        for n in rows:
            klabel = msg_text(kind_keys[n["kind"]], cfg).lower() if n["kind"] in kind_keys else n["kind"]
            slabel = msg_text(state_keys[n["state"]], cfg) if n["state"] in state_keys else n["state"]
            meta = f"{klabel} {th.sym('dot')} {n['project']} {th.sym('dot')} {slabel}{closed if n['closed_at'] else ''}"
            out.extend(th.wrap_item(th.status_icon(n["state"]), f"[{n['id']}]", meta, name_width=6, name_color="brass", detail_color="muted"))
            out.extend(th.wrap(n["text"], indent=4, color="cream"))
            if n["ref"]:
                out.extend(th.wrap(f"ref: {n['ref']}", indent=4, color="muted"))
        print("\n".join(out))
    else:
        kind_keys = {k: f"cli_memory_kind_{k}" for k in KINDS}
        rows = store.query("SELECT * FROM notes WHERE closed_at IS NULL AND state='active' AND project IN (?, 'global') "
                           "ORDER BY kind, id", (a.project,))
        out = [th.header(msg_text("cli_note_title", cfg), a.project), ""]
        if not rows:
            out.append(th.item(th.icon("off"), msg_text("cli_note_empty", cfg), name_width=1, name_color="muted"))
        for n in rows:
            klabel = msg_text(kind_keys[n["kind"]], cfg).lower() if n["kind"] in kind_keys else n["kind"]
            out.extend(th.wrap_item(th.icon("local"), f"[{n['id']}] {klabel}", n["text"], name_width=15, name_color="brass", detail_color="cream"))
        print("\n".join(out))


def cmd_local(a):
    """Keep a local launcher model running until Ctrl+C (long sessions: avoids reloading on every command)."""
    from .localserve import ensure_up
    _, _, cfg = ctx()
    th = term.current()
    x = ad.registry(cfg).get(a.name)
    if x is None:
        raise PolicyError(msg_text("cli_err_provider_missing", cfg, name=a.name))
    s = ensure_up(x, cfg)
    if not s:
        print("\n".join([
            th.header(msg_text("cli_local_title", cfg), a.name),
            "",
            *th.summary_lines(msg_text("cli_local_already_up", cfg, name=a.name), color="cyan"),
        ]))
        return 0
    print("\n".join([
        th.header(msg_text("cli_local_title", cfg), a.name),
        "",
        *th.wrap_item(th.icon("local"), a.name, msg_text("cli_local_running", cfg, name=a.name, address=s.address), name_width=10, detail_color="cyan"),
    ]))
    try:
        s.proc.wait()
    except KeyboardInterrupt:
        pass
    finally:
        s.close()
    return 0


def cmd_check(a):
    from .health import render_check
    from .provider_setup import inspect
    from . import term
    _, store, cfg = ctx()
    setup = inspect(store, cfg)
    text, rc = render_check(store, cfg, frozenset(inside_clients()), setup=setup, theme=term.current())
    print(text)
    return rc


def cmd_memory(a):
    from .memory import brief, render_brief
    _, store, cfg = ctx()
    th = term.current()
    if a.action == "brief":
        b = brief(store, a.project, a.task, a.budget, cfg=cfg)
        print(render_brief(b, a.project, cfg, theme=th))
    elif a.action == "pending":
        rows = store.query("SELECT * FROM notes WHERE state='proposed' ORDER BY id")
        out = [th.header(msg_text("cli_memory_pending_title", cfg), str(len(rows))), ""]
        for n in rows:
            out.extend(
                th.wrap_item(
                    th.icon("warn"),
                    f"[{n['id']}] {n['kind']}",
                    f"({n['project']}, {n['source']}) {n['text']}",
                    name_width=14,
                    name_color="brass",
                    detail_color="cream",
                )
            )
        if not rows:
            out.append(th.item(th.icon("off"), msg_text("cli_memory_no_proposals", cfg), name_width=1, name_color="muted"))
        print("\n".join(out))
    elif a.action in ("accept", "reject"):
        if not a.task:
            raise PolicyError(msg_text("cli_err_memory_usage", cfg, action=a.action))
        new = "active" if a.action == "accept" else "rejected"
        with store.tx() as c:
            n = c.execute("UPDATE notes SET state=? WHERE id=? AND state='proposed'", (new, int(a.task))).rowcount
        out = [
            th.header(msg_text("cli_memory_action_title", cfg), a.action),
            "",
            *th.summary_lines(msg_text("cli_memory_updated", cfg, count=n, state=new), color="cyan" if n else "muted"),
        ]
        print("\n".join(out))


_ACCOUNT_SOURCE_KEYS = {
    "primera observación: falta declarar la cuenta": "account_src_first",
    "huella asociada a la cuenta declarada": "account_src_linked",
    "ventana semanal renovada": "account_src_renewed",
    "la renovación semanal cambió antes de cumplirse: posible cambio de cuenta": "account_src_changed",
    "declarada por el usuario": "account_src_declared",
}


def cmd_account(a):
    """User-declared account label per provider. No credentials and no user system."""
    from .models import display_name
    _, store, cfg = ctx()
    th = term.current()
    out = [th.header(msg_text("cli_account_title", cfg), msg_text("cli_zero_tokens", cfg)), ""]
    if a.action == "set":
        if not (a.provider and a.label):
            raise PolicyError(msg_text("cli_err_account_usage", cfg))
        fp, cur = None, store.account(a.provider)
        if a.provider == "agy":
            acc = refresh_agy_safe(store) or {}
            fp = acc.get("fingerprint")
            cur = store.account("agy")
        if cur and cur["confirmed"] and cur["label"] == a.label and (fp is None or cur["fingerprint"] == fp):
            out.extend(th.wrap(msg_text("cli_account_unchanged", cfg, provider=a.provider, label=a.label), indent=2, color="muted"))
            out.append("")
        else:   # an account change resets observed quota: the previous one belonged to another account
            store.record_account(a.provider, a.label, fp, True, "declarada por el usuario")
    for prov in ("agy", "codex"):
        acc = store.account(prov)
        label = display_name(prov)
        if acc:
            confirmed = bool(acc["confirmed"])
            st = msg_text("cli_account_confirmed", cfg) if confirmed else msg_text("cli_account_unconfirmed", cfg)
            src_key = _ACCOUNT_SOURCE_KEYS.get(acc["source"])
            src = msg_text(src_key, cfg) if src_key else acc["source"]
            detail = f"{acc['label'] or '-'} {th.sym('dot')} {st} {th.sym('dot')} {src}"
            out.extend(th.wrap_item(th.icon("paid" if confirmed else "warn"), label, detail, name_width=10,
                                    detail_color="cyan" if confirmed else "warn"))
        else:
            undeclared = msg_text("cli_account_undeclared", cfg)
            hint = msg_text("cli_account_declare_hint", cfg, provider=prov)
            detail = f"{undeclared} {th.sym('dot')} {hint}"
            out.extend(th.wrap_item(th.icon("off"), label, detail, name_width=10, name_color="muted", detail_color="muted"))
    print("\n".join(out))


def _cmd_consumo_lazy(a):
    from .consumo import cmd as cmd_consumo
    return cmd_consumo(a)


def cmd_map(a):
    """Deterministic repository map (no inference)."""
    from .structure import build_map
    text = build_map(Path(a.repo or "."))
    if a.write:
        out = Path(a.write)
        out.write_text(text, encoding="utf-8")
        err_th = term.current(sys.stderr)
        for line in err_th.summary_lines(msg_text("cli_map_written", path=out, chars=len(text)), color="cyan"):
            print(line, file=sys.stderr)
    else:
        print(text)


def cmd_report(a):
    from .report import build, render as render_report
    _, store, cfg = ctx()
    days = a.days
    if a.since:      # count from the day real usage started, excluding build tests
        days = (time.time() - _date_ts(a.since)) / 86400
    rep = build(store, days)
    print(json.dumps(rep, ensure_ascii=False, indent=2) if a.json else render_report(rep, cfg, theme=term.current()))


def cmd_ui(a):
    from .ui import serve
    serve(a.port, open_browser=a.open)


def cmd_app(a):
    from . import app
    try:
        if a.shortcut is not None:
            folder = Path(a.shortcut) if a.shortcut else app.desktop()
            th = term.current()
            print("\n".join([
                th.header(msg_text("cli_app_title", cfg=None)),
                "",
                *th.summary_lines(msg_text("cli_shortcut_created", path=app.create_shortcut(folder, state_home())), color="cyan"),
            ]))
            return 0
        return app.run_app(a.port)
    except (SystemExit, OSError) as e:
        app.alert(str(e))
        return 1


def cmd_settings(a):
    """View global settings or update CLI/UI language (`chorastra settings language en|es`)."""
    from . import messages, provider_setup
    from .local_models import profiles
    home, _, cfg = ctx()
    th = term.current()
    key = (a.key or "").strip().lower()
    if key in ("language", "idioma"):
        if a.value is None:
            lang = messages.language(cfg)
            print("\n".join([
                th.header(msg_text("cli_settings_title", cfg), msg_text("cli_zero_tokens", cfg)),
                "",
                *th.kv(msg_text("cli_settings_label_language", cfg), lang, label_width=14, value_color="cyan"),
                "",
                *th.summary_lines(msg_text("cli_settings_language_hint", cfg), color="muted"),
            ]))
            return 0
        val = a.value.strip().lower()
        if val not in ("en", "es"):
            raise PolicyError(msg_text("cli_settings_err_language", cfg, value=a.value))
        provider_setup.configure_language(home, val)
        new_cfg = load_config(home)
        print("\n".join([
            th.header(msg_text("cli_settings_title", new_cfg), msg_text("cli_zero_tokens", new_cfg)),
            "",
            *th.summary_lines(msg_text("cli_settings_language_saved", new_cfg, language=val), color="cyan"),
        ]))
        return 0
    if key in ("auxiliary", "auxiliar"):
        from .ui_actions import set_auxiliary_model
        if a.value is None:
            aux = cfg.get("session_summarizer") or cfg.get("ficha_resumidor") or msg_text("cli_settings_disabled", cfg)
            print("\n".join([
                th.header(msg_text("cli_settings_title", cfg), msg_text("cli_zero_tokens", cfg)),
                "",
                *th.kv(msg_text("cli_settings_label_auxiliary", cfg), aux, label_width=16, value_color="cyan"),
                "",
                *th.summary_lines(msg_text("cli_settings_auxiliary_hint", cfg), color="muted"),
            ]))
            return 0
        try:
            chosen = set_auxiliary_model(home, cfg, a.value)
        except ValueError as exc:
            raise PolicyError(str(exc)) from exc
        new_cfg = load_config(home)
        shown = chosen or msg_text("cli_settings_disabled", new_cfg)
        print("\n".join([
            th.header(msg_text("cli_settings_title", new_cfg), msg_text("cli_zero_tokens", new_cfg)),
            "",
            *th.summary_lines(msg_text("cli_settings_auxiliary_saved", new_cfg, model=shown), color="cyan"),
        ]))
        return 0
    if key:
        raise PolicyError(msg_text("cli_settings_err_unknown", cfg, setting=a.key))
    lang = messages.language(cfg)
    enabled = msg_text("cli_settings_enabled", cfg)
    disabled = msg_text("cli_settings_disabled", cfg)
    aux = cfg.get("session_summarizer") or cfg.get("ficha_resumidor") or disabled
    out = [
        th.header(msg_text("cli_settings_title", cfg), msg_text("cli_zero_tokens", cfg)),
        "",
        *th.kv(msg_text("cli_settings_label_language", cfg), lang, label_width=16, value_color="cyan"),
        *th.kv(msg_text("cli_settings_label_auxiliary", cfg), aux, label_width=16, value_color="cyan" if cfg.get("session_summarizer") else "muted"),
        *th.kv(msg_text("cli_settings_label_paid", cfg), enabled if cfg.get("allow_commercial") else disabled, label_width=16, value_color="cream" if cfg.get("allow_commercial") else "muted"),
        *th.kv(msg_text("cli_settings_label_auto_paid", cfg), enabled if cfg.get("auto_commercial") else disabled, label_width=16, value_color="cream" if cfg.get("auto_commercial") else "muted"),
        *th.kv(msg_text("cli_settings_label_local", cfg), str(len(profiles(cfg))), label_width=16, value_color="cream"),
        *th.kv(msg_text("cli_settings_label_config", cfg), str(home / "config.json"), label_width=16, value_color="muted"),
        "",
        *th.summary_lines(msg_text("cli_settings_language_hint", cfg), color="muted"),
    ]
    print("\n".join(out))
    return 0


def cmd_handoff(a):
    from .handoff import render as render_handoff
    from .policy import checkout_root

    home, store, cfg = ctx()
    checkout = checkout_root()
    text = render_handoff(store, checkout or Path.cwd(), cfg=cfg)
    if a.write:
        folder = home
        if checkout is not None:
            private = checkout / "privado"
            folder = private if private.is_dir() else checkout
        path = folder / "RELEVO.md"
        path.write_text(text, encoding="utf-8")
        th = term.current()
        print("\n".join([
            th.header(msg_text("cli_handoff_title", cfg), msg_text("cli_zero_tokens", cfg)),
            "",
            *th.summary_lines(msg_text("cli_handoff_written", cfg, path=path), color="cyan"),
        ]))
    else:
        print(text)
