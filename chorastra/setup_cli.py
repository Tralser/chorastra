"""Guided first-run setup assistant for the CLI (0 tokens, stdlib only)."""
from __future__ import annotations

import argparse
import json
import sys

from .policy import database_path
from . import messages, provider_setup, term
from .policy import load_config, state_home
from .store import Store

_CLIENT_NAMES = {"claude": "Claude", "codex": "Codex", "agy": "Gemini"}


def _nice_client(name: str) -> str:
    return _CLIENT_NAMES.get(name, name)


def _unconfigured_local(data: dict) -> list[dict]:
    configured = {(row.get("style"), row.get("model")) for row in data.get("local", [])}
    items = data.get("detected_local")
    if items is None:
        items = [
            {"engine": "ollama", "label": "Ollama", "style": "ollama", "model": m}
            for m in data.get("detected", [])
        ]
    return [item for item in items if (item.get("style"), item.get("model")) not in configured]


def next_step_message(data: dict, cfg: dict) -> str:
    """Return the single clearest next action for the user based on detected state."""
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    ready = data.get("ready") or []
    if ready:
        return t("cli_setup_next_ready", provider=ready[0])
    extra_local = _unconfigured_local(data)
    if extra_local:
        first = extra_local[0]
        if first.get("engine") == "ollama":
            return t("cli_setup_next_add_local", model=first["model"])
        return t("cli_local_models_add_hint")
    signed_in_off = [c for c in data.get("clients", []) if c["status"] == "ready" and not c["enabled"]]
    if signed_in_off:
        return t("cli_setup_next_enable_paid")
    signed_out = [c for c in data.get("clients", []) if c["status"] == "signed_out"]
    if signed_out:
        return t("cli_setup_next_login", cmd=signed_out[0]["login"])
    return t("cli_setup_next_install")


def render_setup(data: dict, cfg: dict, *, theme: term.Theme | None = None) -> str:
    """Render the Planetarium 3-step setup guide for 80 and 120 columns."""
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    lang_code = messages.language(cfg)
    lang_label = t("spanish" if lang_code == "es" else "english")
    ready = data.get("ready") or []
    if len(ready) == 1:
        badge = t("cli_setup_badge_ready_one")
    elif len(ready) > 1:
        badge = t("cli_setup_badge_ready_other", count=len(ready))
    else:
        badge = t("cli_setup_badge_needs")

    lines = [
        th.header(t("cli_setup_title"), badge),
        "",
        *th.wrap(t("cli_setup_intro"), indent=2, color="muted"),
        "",
        th.section(t("cli_setup_step1")),
        *th.wrap_item(
            th.icon("local"),
            t("language"),
            t("cli_setup_lang_current", lang=lang_label),
            name_width=10,
            name_color="cyan",
            detail_color="cream",
        ),
        "",
        th.section(t("cli_setup_step2")),
    ]

    local_rows = data.get("local") or []
    extra_local = _unconfigured_local(data)
    if not local_rows and not extra_local:
        lines.extend(th.wrap_item(
            th.icon("off"),
            "Local",
            t("cli_setup_ollama_none"),
            name_width=10,
            name_color="muted",
            detail_color="muted",
        ))
    else:
        for row in local_rows:
            ok = bool(row.get("ready"))
            detail = t("cli_setup_local_ready" if ok else "cli_setup_local_down", model=row.get("model", ""))
            lines.extend(th.wrap_item(
                th.icon("local" if ok else "warn"),
                row["name"],
                detail,
                name_width=14,
                name_color="cyan" if ok else "muted",
                detail_color="cream" if ok else "warn",
            ))
        for item in extra_local:
            model = item["model"]
            detail = (
                t("cli_setup_ollama_detected", model=model)
                if item.get("engine") == "ollama"
                else t("cli_setup_local_detected", engine=item.get("label", item.get("engine", "Local")), model=model)
            )
            lines.extend(th.wrap_item(
                th.icon("warn"),
                model,
                detail,
                name_width=14,
                name_color="brass",
                detail_color="cream",
            ))

    lines.extend(["", th.section(t("cli_setup_step3"))])
    for client in data.get("clients", []):
        cname = _nice_client(client["name"])
        st = client["status"]
        if st == "ready" and client.get("enabled"):
            icon, ncolor, dcolor = th.icon("paid"), "brass", "cream"
            detail = t("cli_setup_paid_ready")
        elif st == "ready":
            icon, ncolor, dcolor = th.icon("warn"), "brass", "warn"
            detail = t("cli_setup_paid_disabled")
        elif st == "signed_out":
            icon, ncolor, dcolor = th.icon("warn"), "muted", "cream"
            detail = t("cli_setup_paid_signed_out", cmd=client["login"])
        elif st == "no_plan":
            icon, ncolor, dcolor = th.icon("off"), "muted", "muted"
            detail = t("access_no_plan")
        elif st == "missing":
            icon, ncolor, dcolor = th.icon("off"), "muted", "muted"
            detail = t("cli_setup_paid_missing", url=client["install"])
        else:
            icon, ncolor, dcolor = th.icon("warn"), "muted", "muted"
            detail = t("cli_setup_paid_unknown")
        lines.extend(th.wrap_item(icon, cname, detail, name_width=10, name_color=ncolor, detail_color=dcolor))

    paid_note = t("cli_setup_paid_note_on" if data.get("allow_commercial") else "cli_setup_paid_note_off")
    lines.extend(["", *th.wrap(paid_note, indent=2, color="muted")])
    lines.extend(["", *th.summary_lines(next_step_message(data, cfg), color="cream")])
    return "\n".join(lines)


def _interactive_steps(home, store: Store, cfg: dict, data: dict, *, input_fn=input) -> tuple[dict, dict, bool]:
    """Run short choose-don't-type prompts when stdin is interactive."""
    changed = False
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    cur_lang = messages.language(cfg)
    cur_label = t("spanish" if cur_lang == "es" else "english")

    try:
        ans = input_fn(t("cli_setup_prompt_lang", current=cur_label)).strip().lower()
    except EOFError:
        return cfg, data, changed
    if ans in ("1", "en", "english"):
        if cur_lang != "en":
            provider_setup.configure_language(home, "en")
            cfg = load_config(home)
            changed = True
            print(messages.text("cli_setup_saved_lang", cfg, lang=messages.text("english", cfg)))
    elif ans in ("2", "es", "spanish", "español", "espanol"):
        if cur_lang != "es":
            provider_setup.configure_language(home, "es")
            cfg = load_config(home)
            changed = True
            print(messages.text("cli_setup_saved_lang", cfg, lang=messages.text("spanish", cfg)))
    elif ans:
        print(messages.text("cli_setup_invalid_choice", cfg))

    t = lambda key, **kw: messages.text(key, cfg, **kw)
    extra_ollama = [item["model"] for item in _unconfigured_local(data) if item.get("engine") == "ollama"]
    if extra_ollama:
        for idx, model in enumerate(extra_ollama, 1):
            print(f"  [{idx}] {model}")
        try:
            pick = input_fn(t("cli_setup_prompt_local", max=len(extra_ollama))).strip()
        except EOFError:
            pick = ""
        if pick:
            if pick.isascii() and pick.isdigit() and 1 <= int(pick) <= len(extra_ollama):
                chosen = extra_ollama[int(pick) - 1]
                prov = provider_setup.select_local(home, chosen)
                cfg = load_config(home)
                changed = True
                print(t("cli_setup_saved_local", provider=prov, model=chosen))
            else:
                print(t("cli_setup_invalid_choice"))

    signed_in_off = [c for c in data.get("clients", []) if c["status"] == "ready" and not c["enabled"]]
    if signed_in_off and not data.get("allow_commercial"):
        names = ", ".join(_nice_client(c["name"]) for c in signed_in_off)
        try:
            yn = input_fn(t("cli_setup_prompt_paid", names=names)).strip().lower()
        except EOFError:
            yn = ""
        if yn in ("y", "yes", "s", "si", "sí"):
            provider_setup.configure_paid(home, True)
            cfg = load_config(home)
            changed = True
            print(t("cli_setup_saved_paid"))

    if changed:
        data = provider_setup.inspect(store, cfg)
    return cfg, data, changed


def cmd_setup(args) -> int:
    """Inspect or interactively guide first-run Chorastra setup (0 tokens)."""
    home = state_home()
    store = Store(database_path(home))
    cfg = load_config(home)

    if getattr(args, "language", None):
        provider_setup.configure_language(home, args.language)
        cfg = load_config(home)
        if not args.json:
            lang_label = messages.text("spanish" if args.language == "es" else "english", cfg)
            print(messages.text("cli_setup_saved_lang", cfg, lang=lang_label))

    if getattr(args, "add_local", None):
        prov = provider_setup.select_local(home, args.add_local)
        cfg = load_config(home)
        if not args.json:
            print(messages.text("cli_setup_saved_local", cfg, provider=prov, model=args.add_local))

    data = provider_setup.inspect(store, cfg)
    if args.json:
        payload = {
            "language": messages.language(cfg),
            **data,
            "next_step": next_step_message(data, cfg),
        }
        print(json.dumps(payload, indent=2, ensure_ascii=False))
        return 0

    print(render_setup(data, cfg))

    interactive = (
        not args.check
        and not args.non_interactive
        and not args.language
        and not args.add_local
        and sys.stdin.isatty()
    )
    if interactive:
        print()
        cfg, data, changed = _interactive_steps(home, store, cfg, data)
        if changed:
            print()
            print(render_setup(data, cfg))
    return 0


def register(subparsers, labels: dict[str, str] | None = None) -> None:
    if labels is None:
        labels = messages.catalog(messages.installation_language())
    p = subparsers.add_parser("setup", help=labels["cli_help_setup"])
    p.add_argument("--check", action="store_true", help=labels["cli_help_setup_check"])
    p.add_argument("--json", action="store_true", help=labels["cli_help_setup_json"])
    p.add_argument("--language", dest="language", choices=["en", "es"], help=labels["cli_help_setup_lang"])
    p.add_argument("--idioma", dest="language", choices=["en", "es"], help=argparse.SUPPRESS)
    p.add_argument("--add-local", dest="add_local", metavar="MODEL", help=labels["cli_help_setup_add_local"])
    p.add_argument("--non-interactive", action="store_true", help=labels["cli_help_setup_non_interactive"])
    p.set_defaults(fn=cmd_setup)
