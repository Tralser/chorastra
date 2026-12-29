from __future__ import annotations

from pathlib import Path

from . import messages
from .policy import PolicyError, is_link, is_protected

# Extra input per call, measured with the same minimal query with and without the tool. None = unmeasured:
# Claude is not measured from a Claude session (the self-call guard prevents it) and MCP depends on the server.
COSTO_FIJO: dict[str, dict[str, int | None]] = {
    "claude": {"web": None, "mcp": None},
    "codex": {"web": 1348},        # measured: 8,563 -> 9,911 input tokens (n=1)
}

_PROVEEDORES_CON_HERRAMIENTAS = frozenset(COSTO_FIJO)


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
        if is_link(cur):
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
