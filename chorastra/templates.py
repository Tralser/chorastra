"""Manage project-local prompt templates and expand their named fields."""
from __future__ import annotations

import re
import sys

from . import messages
from .sessions import NAME_RE
from .policy import PolicyError

MAX_NAME = 80
MAX_BODY = 20_000
MAX_PROMPT = 80_000
FIELD = re.compile(r"\{\{[ \t]*([A-Za-z_][A-Za-z0-9_]{0,63})[ \t]*\}\}")


def _project(project, cfg):
    if not isinstance(project, str) or not NAME_RE.fullmatch(project):
        raise PolicyError(messages.text("template_invalid_project", cfg))
    return project


def _name(name, cfg):
    if (not isinstance(name, str) or not 1 <= len(name.strip()) <= MAX_NAME
            or not name.isprintable()):
        raise PolicyError(messages.text("template_invalid_name", cfg, limit=MAX_NAME))
    return name.strip()


def _entry(name, body, cfg):
    name = _name(name, cfg)
    if not isinstance(body, str) or not body.strip() or len(body) > MAX_BODY or "\x00" in body:
        raise PolicyError(messages.text("template_invalid_body", cfg, limit=MAX_BODY))
    return {"name": name, "body": body}


def fields(body):
    return list(dict.fromkeys(FIELD.findall(body)))


def list_templates(store, project, cfg=None):
    return store.query(
        "SELECT name, body FROM project_templates WHERE project = ? ORDER BY name_key",
        (_project(project, cfg),),
    )


def save(store, project, name, body, *, original=None, cfg=None):
    project = _project(project, cfg)
    entry = _entry(name, body, cfg)
    name = entry["name"]
    key = name.casefold()
    old_key = _name(original, cfg).casefold() if original is not None else None
    with store.tx() as conn:
        prior = conn.execute(
            "SELECT name FROM project_templates WHERE project = ? AND name_key = ?", (project, key)
        ).fetchone()
        if prior and key != old_key:
            raise PolicyError(messages.text("template_duplicate", cfg, name=prior["name"]))
        if old_key is None:
            conn.execute("INSERT INTO project_templates VALUES (?, ?, ?, ?)", (project, key, name, body))
        else:
            result = conn.execute(
                "UPDATE project_templates SET name_key = ?, name = ?, body = ? WHERE project = ? AND name_key = ?",
                (key, name, body, project, old_key),
            )
            if not result.rowcount:
                raise PolicyError(messages.text("template_not_found", cfg, name=original))
    return entry


def remove(store, project, name, cfg=None):
    project, name = _project(project, cfg), _name(name, cfg)
    with store.tx() as conn:
        result = conn.execute("DELETE FROM project_templates WHERE project = ? AND name_key = ?",
                              (project, name.casefold()))
        if not result.rowcount:
            raise PolicyError(messages.text("template_not_found", cfg, name=name))


def expand(store, project, name, values, cfg=None):
    project, name = _project(project, cfg), _name(name, cfg)
    rows = store.query("SELECT body FROM project_templates WHERE project = ? AND name_key = ?",
                       (project, name.casefold()))
    if not rows:
        raise PolicyError(messages.text("template_not_found", cfg, name=name))
    body = rows[0]["body"]
    required = fields(body)
    if not isinstance(values, dict) or any(not isinstance(value, str) for value in values.values()):
        raise PolicyError(messages.text("template_invalid_fields", cfg))
    unknown = values.keys() - set(required)
    if unknown:
        raise PolicyError(messages.text("template_unknown_fields", cfg, fields=", ".join(sorted(unknown))))
    missing = [field for field in required if not values.get(field, "").strip()]
    if missing:
        raise PolicyError(messages.text("template_missing_fields", cfg, fields=", ".join(missing)))
    size = len(body)
    for match in FIELD.finditer(body):
        size += len(values[match[1]]) - len(match[0])
    if size > MAX_PROMPT or any("\x00" in value for value in values.values()):
        raise PolicyError(messages.text("template_invalid_prompt", cfg, limit=MAX_PROMPT))
    return FIELD.sub(lambda match: values[match[1]], body)


def validate_import(entries, cfg):
    if not isinstance(entries, list) or any(not isinstance(item, dict) for item in entries):
        raise PolicyError(messages.text("template_invalid_bundle", cfg))
    return [_entry(item.get("name"), item.get("body"), cfg) for item in entries]


def import_entries(store, project, entries):
    with store.tx() as conn:
        results = conn.executemany(
            "INSERT INTO project_templates VALUES (?, ?, ?, ?) ON CONFLICT(project, name_key) DO NOTHING",
            ((project, item["name"].casefold(), item["name"], item["body"]) for item in entries),
        )
        return results.rowcount


def cli_values(args, cfg):
    values = {}
    for argument in args or ():
        name, sep, value = argument.partition("=")
        if not sep or name in values:
            raise PolicyError(messages.text("template_invalid_fields", cfg))
        values[name] = value
    return values


def cmd_template(args):
    from . import term
    from .cli_common import ctx

    _, store, cfg = ctx()
    th = term.current()
    if args.template_action == "list":
        entries = list_templates(store, args.project, cfg)
        count_key = "cli_template_count_one" if len(entries) == 1 else "cli_template_count_other"
        badge = f"{args.project} {th.sym('dot')} {messages.text(count_key, cfg, count=len(entries))}"
        out = [th.header(messages.text("cli_template_title", cfg), badge), ""]
        if not entries:
            out.append(th.item(th.icon("off"), messages.text("template_empty", cfg), name_width=1, name_color="muted"))
        for entry in entries:
            names = fields(entry["body"])
            suffix = f"  ({', '.join(names)})" if names else ""
            line = f"  {th.icon('local')} {th.style(entry['name'], 'cyan')}{th.style(suffix, 'muted')}"
            out.append(th.truncate(line))
        print("\n".join(out))
    elif args.template_action == "add":
        body = sys.stdin.read() if args.body == "-" else args.body
        entry = save(store, args.project, args.name, body, cfg=cfg)
        print("\n".join([
            th.header(messages.text("cli_template_title", cfg), args.project),
            "",
            *th.summary_lines(messages.text("template_saved", cfg, name=entry["name"]), color="cyan"),
        ]))
    else:
        remove(store, args.project, args.name, cfg)
        print("\n".join([
            th.header(messages.text("cli_template_title", cfg), args.project),
            "",
            *th.summary_lines(messages.text("template_removed", cfg, name=args.name), color="cyan"),
        ]))
