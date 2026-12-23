from __future__ import annotations

import re
from pathlib import Path

from . import messages
from .policy import PolicyError, is_protected

# Extra input per call, measured with the same minimal query with and without the tool. None = unmeasured:
# Claude is not measured from a Claude session (the self-call guard prevents it) and MCP depends on the server.
COSTO_FIJO: dict[str, dict[str, int | None]] = {
    "claude": {"web": None, "mcp": None},
    "codex": {"web": 1348},        # measured: 8,563 -> 9,911 input tokens (n=1)
}

_PROVEEDORES_CON_HERRAMIENTAS = frozenset(COSTO_FIJO)

_GH_LECTURA: frozenset[tuple[str, str]] = frozenset(
    {
        ("pr", "list"),
        ("pr", "view"),
        ("pr", "checks"),
        ("pr", "diff"),
        ("issue", "list"),
        ("issue", "view"),
        ("run", "list"),
        ("run", "view"),
        ("repo", "view"),
    }
)

_GH_IRREVERSIBLE: frozenset[tuple[str, str]] = frozenset(
    {
        ("pr", "create"),
        ("pr", "merge"),
        ("pr", "comment"),
        ("pr", "close"),
        ("pr", "edit"),
        ("issue", "create"),
        ("issue", "comment"),
        ("issue", "close"),
        ("issue", "edit"),
        ("run", "rerun"),
        ("run", "cancel"),
    }
)


def _validar_lista_str(valor: object, nombre: str) -> list[str]:
    if not isinstance(valor, list) or any(not isinstance(item, str) for item in valor):
        raise PolicyError(messages.text("err_tools_text_list", name=nombre))
    return valor


def _parse_pedidas(provider: str, pedidas: list[str] | None) -> tuple[bool, str | None, list[str]]:
    if not isinstance(provider, str) or not provider:
        raise PolicyError(messages.text("err_provider_text"))

    if pedidas is None:
        lista: list[str] = []
    else:
        lista = _validar_lista_str(pedidas, "pedidas")

    if provider not in _PROVEEDORES_CON_HERRAMIENTAS:
        if lista:
            raise PolicyError(messages.text("err_tools_provider", provider=provider))
        return False, None, []

    quiere_web = False
    mcp_ruta: str | None = None
    claves: list[str] = []
    vistas: set[str] = set()

    for item in lista:
        if item == "web":
            if "web" in vistas:
                raise PolicyError(messages.text("err_tool_repeated_web"))
            vistas.add("web")
            quiere_web = True
            claves.append("web")
        elif item.startswith("mcp:"):
            if provider != "claude":
                raise PolicyError(messages.text("err_tool_mcp", provider=provider))
            if "mcp" in vistas:
                raise PolicyError(messages.text("err_tool_repeated_mcp"))
            ruta = item[4:]
            if not ruta or not ruta.endswith(".json"):
                raise PolicyError(messages.text("err_mcp_path", path=ruta))
            vistas.add("mcp")
            mcp_ruta = ruta
            claves.append("mcp")
        else:
            raise PolicyError(messages.text("err_tool_unknown", name=item))

    return quiere_web, mcp_ruta, claves


def _has_symlink_component(path: Path) -> bool:
    cur = Path(path.anchor) if path.is_absolute() else Path()
    parts = path.parts[1:] if path.is_absolute() else path.parts
    for part in parts:
        cur = cur / part
        if cur.is_symlink() or (hasattr(cur, "is_junction") and cur.is_junction()):
            return True
    return False


def flags(provider: str, pedidas: list[str] | None) -> list[str]:
    """Returns the tool flags for the given client, all off by default."""
    quiere_web, mcp_ruta, _ = _parse_pedidas(provider, pedidas)

    if provider not in _PROVEEDORES_CON_HERRAMIENTAS:
        return []

    if provider == "claude":
        if quiere_web:
            argv = [
                "--tools",
                "WebSearch,WebFetch",
                "--allowedTools",
                "WebSearch,WebFetch",
                "--strict-mcp-config",
            ]
        else:
            argv = ["--tools", "", "--strict-mcp-config"]

        if mcp_ruta is not None:
            if "\x00" in mcp_ruta or mcp_ruta.lstrip().startswith("-"):
                raise PolicyError(messages.text("sec_mcp_path_rejected", path=mcp_ruta))
            raw_mcp = Path(mcp_ruta)
            if _has_symlink_component(raw_mcp):
                raise PolicyError(messages.text("sec_mcp_path_rejected", path=mcp_ruta))
            resolved_mcp = raw_mcp.resolve()
            if is_protected(resolved_mcp) or resolved_mcp.suffix.lower() != ".json" or not resolved_mcp.is_file():
                raise PolicyError(messages.text("sec_mcp_path_rejected", path=mcp_ruta))
            argv.extend(["--mcp-config", str(resolved_mcp)])
        return argv

    if quiere_web:
        return ["-c", 'web_search="live"']
    return ["-c", 'web_search="disabled"']


def aviso(provider: str, pedidas: list[str] | None) -> str:
    """Returns the fixed input cost notice per call, or '' if nothing was requested."""
    _, _, claves = _parse_pedidas(provider, pedidas)
    if not claves:
        return ""

    lineas: list[str] = []
    for clave in claves:
        tokens = COSTO_FIJO[provider][clave]
        if tokens is None:
            lineas.append(messages.text("tools_cost_unknown", tool=clave, provider=provider))
        else:
            lineas.append(messages.text("tools_cost", tool=clave, provider=provider, tokens=tokens))
    return "\n".join(lineas)


def auditar(argv: list[str], provider: str, pedidas: list[str] | None) -> list[str]:
    """Checks a built argv against the requested tools and returns any violations."""
    _validar_lista_str(argv, "argv")
    quiere_web, mcp_ruta, _ = _parse_pedidas(provider, pedidas)
    quiere_mcp = mcp_ruta is not None
    infracciones: list[str] = []

    if provider == "claude":
        esperado_tools = "WebSearch,WebFetch" if quiere_web else ""
        tools_vistos = 0
        for idx, arg in enumerate(argv):
            if arg == "--tools":
                tools_vistos += 1
                if idx + 1 >= len(argv):
                    infracciones.append(messages.text("tools_audit_no_value"))
                elif argv[idx + 1] != esperado_tools:
                    infracciones.append(
                        messages.text("tools_audit_value", expected=esperado_tools, found=argv[idx + 1])
                    )
            elif arg.startswith("--tools="):
                tools_vistos += 1
                val = arg.split("=", 1)[1]
                if val != esperado_tools:
                    infracciones.append(messages.text("tools_audit_value", expected=esperado_tools, found=val))

        if tools_vistos == 0:
            infracciones.append(messages.text("tools_audit_missing_tools"))

        tiene_mcp_config = any(
            arg == "--mcp-config" or arg.startswith("--mcp-config=") for arg in argv
        )
        if tiene_mcp_config and not quiere_mcp:
            infracciones.append(messages.text("tools_audit_mcp"))

        if "--strict-mcp-config" not in argv:
            infracciones.append(messages.text("tools_audit_strict"))

        if "--dangerously-skip-permissions" in argv:
            infracciones.append(messages.text("tools_audit_skip"))

    elif provider == "codex":
        tiene_disabled = 'web_search="disabled"' in argv
        tiene_live = 'web_search="live"' in argv

        if tiene_live and not quiere_web:
            infracciones.append(messages.text("tools_audit_live"))

        if quiere_web:
            if not (tiene_disabled or tiene_live):
                infracciones.append(messages.text("tools_audit_web"))
        elif not tiene_disabled:
            infracciones.append(messages.text("tools_audit_web_off"))

        if "--search" in argv:
            infracciones.append(messages.text("tools_audit_search"))

        for idx, arg in enumerate(argv):
            if arg == "-s":
                if idx + 1 >= len(argv) or argv[idx + 1] != "read-only":
                    infracciones.append(messages.text("tools_audit_sandbox"))
            elif arg.startswith("-s="):
                if arg.split("=", 1)[1] != "read-only":
                    infracciones.append(messages.text("tools_audit_sandbox"))

    return infracciones


def es_irreversible(args: list[str]) -> bool:
    """Indicates whether the gh subcommand represented by (args[0], args[1]) is irreversible."""
    if not isinstance(args, list) or len(args) < 2 or any(not isinstance(a, str) for a in args):
        return False
    return (args[0], args[1]) in _GH_IRREVERSIBLE


def _is_gh_web_flag(arg: str) -> bool:
    if arg in ("--web", "-w") or arg.startswith(("--web=", "-w=")):
        return True
    head = arg.split("=", 1)[0]
    return re.fullmatch(r"-[A-Za-z]+", head) is not None and "w" in head[1:]


def gh_argv(args: list[str], si: bool = False) -> list[str]:
    """Builds ['gh', *args] applying the read-only/irreversibility policy."""
    _validar_lista_str(args, "args")
    if not isinstance(si, bool):
        raise PolicyError(messages.text("err_gh_flag"))
    if len(args) < 2:
        raise PolicyError(messages.text("err_gh_args"))
    pre_dd = args[:args.index("--")] if "--" in args else args
    if any(_is_gh_web_flag(arg) for arg in pre_dd):
        raise PolicyError(messages.text("sec_gh_web_forbidden"))

    par = (args[0], args[1])
    if par in _GH_LECTURA:
        return ["gh", *args]
    if par in _GH_IRREVERSIBLE:
        if not si:
            raise PolicyError(messages.text("err_gh_irreversible", group=par[0], command=par[1]))
        return ["gh", *args]

    raise PolicyError(messages.text("err_gh_command", command=' '.join(par)))
