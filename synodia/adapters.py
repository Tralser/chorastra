"""Adaptadores directos a los clientes oficiales. Ninguno usa Claw.

Cada adaptador produce un comando (siempre un subproceso, para poder cancelar matando el árbol)
y un parser que normaliza salida, uso e identificador nativo. El prompt viaja por stdin salvo en
Antigravity, cuyo modo print solo acepta texto como argumento.
"""
from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
from dataclasses import dataclass, field

from .images import b64, read_image

# Variables que harían facturar por API en lugar de usar la suscripción autenticada en el cliente.
BLOCKED_ENV = {"CODEX_API_KEY", "CODEX_ACCESS_TOKEN", "OPENAI_API_KEY", "OPENAI_BASE_URL", "OPENAI_API_BASE",
               "OPENAI_ORG_ID", "OPENAI_PROJECT", "AZURE_OPENAI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY",
               "GOOGLE_APPLICATION_CREDENTIALS", "GOOGLE_GENAI_USE_VERTEXAI", "GOOGLE_CLOUD_PROJECT",
               "GOOGLE_CLOUD_LOCATION", "GOOGLE_CLOUD_QUOTA_PROJECT", "GOOGLE_GEMINI_BASE_URL", "VERTEX_API_KEY",
               "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL", "CLAUDE_CODE_OAUTH_TOKEN",
               "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN", "GITHUB_TOKEN", "GH_TOKEN"}

RATE_LIMIT = re.compile(r"\b429\b|rate.?limit|usage.?limit|quota|too many requests|limit (?:reached|exceeded)"
                        r"|resource.?exhausted", re.I)
AGY_ARG_LIMIT = 30000  # límite práctico de la línea de comandos de Windows (32 767)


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
    cwd: str | None = None      # V1: el agente trabaja en su copia, no en la carpeta del intento
    live: bool = True           # V1/V5b: el runner siempre vuelca stdout a stream.jsonl (en vivo)


def clean_env(extra=None):
    env = {k: v for k, v in os.environ.items() if k.upper() not in BLOCKED_ENV}
    env.update({k: v for k, v in (extra or {}).items() if k.upper() not in BLOCKED_ENV})
    return env


# Ubicaciones de instalación oficiales, por si el proceso heredó un PATH antiguo (p. ej. lanzado desde una
# aplicación abierta antes de instalar el cliente). Solo binarios nativos, nunca shims.
KNOWN_EXE = {"claude": [os.path.join(os.path.expanduser("~"), ".local", "bin", "claude.exe")]}


def find_exe(name: str) -> str | None:
    path = shutil.which(name)
    if path:
        return path
    return next((p for p in KNOWN_EXE.get(name, []) if os.path.isfile(p)), None)


def native_exe(name: str) -> str:
    """Resuelve el ejecutable y rechaza shims .cmd/.bat: pasarían el prompt por cmd.exe."""
    path = find_exe(name)
    if not path:
        raise ValueError(f"{name} no está instalado o no está en PATH")
    if path.lower().endswith((".cmd", ".bat")):
        raise ValueError(f"{name} resuelve a un shim {path}; se exige el binario nativo")
    return path


def classify_failure(text: str) -> str:
    return "rate_limited" if RATE_LIMIT.search(text or "") else "provider_error"


def json_lines(stdout: str):
    """Eventos JSON (dict) de una salida JSONL, quizá cortada a media línea (lectura en vivo)."""
    for line in stdout.splitlines():
        try:
            ev = json.loads(line)
        except ValueError:
            continue
        if isinstance(ev, dict):
            yield ev


def delta_text(stdout: str) -> str:
    """V5b: texto acumulado de las líneas {"delta": "…"} (httpcall y fake en streaming)."""
    return "".join(str(ev["delta"]) for ev in json_lines(stdout) if isinstance(ev.get("delta"), str))



def tool_flags(provider, pedidas):
    from .herramientas import flags
    return flags(provider, pedidas)

class Adapter:
    name = "base"
    commercial = False
    simulated = False
    cloud_free = False      # nube gratuita de terceros: solo datos públicos o sintéticos (política dura)
    family = None           # familia de cuota dentro del cliente (agy: Gemini / Claude and GPT)
    vision = False          # acepta imágenes; admit() rechaza o el enrutador excluye a los que no
    herramientas = None     # V7: herramientas pedidas para esta llamada (web, mcp:RUTA); None = todo apagado

    @property
    def account_key(self):  # cuenta y cuota se comparten entre variantes del mismo cliente (agy, agy-claude)
        return self.name

    def resolve_model(self, model, effort):
        """Nombre de modelo que se enviará; None = el que elija el cliente."""
        return model or getattr(self, "default_model", None)

    def prepare(self, workdir) -> None:
        """Archivos que el cliente necesita en su carpeta de trabajo antes de arrancar (p. ej. permisos)."""

    def available(self) -> bool:
        return True

    def spec(self, prompt: str, model: str | None, resume: str | None = None,
             effort: str | None = None) -> Spec:
        raise NotImplementedError

    def parse(self, stdout: str, stderr: str, rc: int) -> Result:
        raise NotImplementedError

    def partial(self, stdout: str) -> str:
        """V5b: texto visible de una salida a medias (stream.jsonl). Sin streaming nativo, cadena vacía."""
        return ""


CODEX_EFFORT = {"none": "minimal", "max": "xhigh"}   # vocabulario común -> el de Codex


class Codex(Adapter):
    """`codex exec --json`: JSONL con thread.started / item.completed / turn.completed(usage)."""
    name, commercial, vision = "codex", True, True
    lean = True

    def available(self):
        return shutil.which("codex") is not None

    def spec(self, prompt, model, resume=None, effort=None, images=None, *, permissions=None):
        imgs = []
        for ref in images or []:     # codex lee el archivo él mismo (-i): se comprueba el hash justo antes
            read_image(ref)
            imgs += ["-i", ref["path"]]
        if resume and imgs:
            raise ValueError("Codex no adjunta imágenes al reanudar un hilo; haz una consulta nueva.")
        if resume:   # el hilo conserva su sandbox original (read-only) y su caché
            return Spec([native_exe("codex"), "exec", "resume", "--json", "--skip-git-repo-check",
                         "--ignore-user-config", *tool_flags("codex", self.herramientas), resume, "-"],
                        prompt, clean_env())
        approval, sandbox = permissions or ([], ["-s", "read-only"])
        argv = [native_exe("codex"), *approval, "exec", "--json", *sandbox, "--skip-git-repo-check",
                "--ignore-user-config", "-c", f"model_reasoning_effort={CODEX_EFFORT.get(effort, effort) or 'low'}",
                # D25: synodia adjunta su contexto; el AGENTS.md del repo (el intento corre dentro) no se carga.
                "-c", "project_doc_max_bytes=0", *tool_flags("codex", self.herramientas)]   # V7: web apagada salvo pedida
        if self.lean:    # D25: fuera lo que synodia no usa (subagentes, plugins, apps, skills del sistema)
            from .consumo import CODEX_LEAN_ARGS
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

    def partial(self, stdout):      # codex exec --json no trae deltas: mensajes completos a medida que llegan
        out = []
        for ev in json_lines(stdout):
            item = ev.get("item") if isinstance(ev.get("item"), dict) else {}
            if ev.get("type") == "item.completed" and item.get("type") == "agent_message":
                out.append(str(item.get("text", "")))
        return "\n\n".join(out)


# D20: agy no informa qué modelo respondió; por eso Synodia siempre lo pide explícito y lo registra.
AGY_LEVELS = ("low", "medium", "high", "xhigh")
AGY_ALIASES = {"opus": "claude-opus-5-5", "sonnet": "claude-sonnet-5-5", "hydrogen": "gemini-4-hydrogen",
               "neon": "gemini-4-neon", "carbon": "gemini-4-carbon"}
AGY_NO_XHIGH = ("claude-", "gemini-4-carbon")


CLAUDE_ALIASES = ("sonnet", "opus", "haiku")     # alias que acepta `claude --model`


def model_options(adapter: "Adapter") -> list[str]:
    """Modelos que la interfaz deja elegir. Vacío: el proveedor ya es un modelo (locales) o elige su cliente (Codex)."""
    if isinstance(adapter, Claude):
        return list(CLAUDE_ALIASES)
    base = getattr(adapter, "model_base", None)
    if base:
        family = base.split("-", 1)[0] + "-"
        return sorted({m for m in AGY_ALIASES.values() if m.startswith(family)})
    return []


def agy_model(base: str, effort: str | None) -> str:
    """Nombre completo del modelo de agy: base + nivel. Si ya trae nivel o es un orquestador, se respeta."""
    base = AGY_ALIASES.get(base, base)
    if base.rsplit("-", 1)[-1] in AGY_LEVELS or base.startswith("gemini-pro-orchestrator"):
        return base
    lvl = {"none": "low", "max": "xhigh"}.get(effort or "low", effort or "low")
    if lvl == "xhigh" and base.startswith(AGY_NO_XHIGH):
        lvl = "high"
    return f"{base}-{lvl}"


# En modo texto agy corre en plan + sandbox, sin permisos. Si el modelo intenta un comando o abrir un archivo,
# agy lo deniega y devuelve una respuesta vacía, pero cobra la llamada entera (11 casos y ~166 K tokens hasta el
# 17-12-2026). Pedirlo de forma explícita lo evitó en todas las auditorías que lo llevaban.
AGY_TEXT_ONLY = ("\n\n[Synodia] Responde solo con texto. No uses herramientas: no ejecutes comandos ni abras "
                 "archivos; lo necesario va en este mensaje. Si falta algo, dilo en tu respuesta.")


class Antigravity(Adapter):
    """`agy -p --output-format json`: un objeto con status, response, conversation_id y usage."""
    name, commercial = "agy", True
    family, model_base = "Gemini Models", "gemini-4-hydrogen"
    account_key = "agy"

    def resolve_model(self, model, effort):
        return agy_model(model or self.model_base, effort)

    def available(self):
        return shutil.which("agy") is not None

    def spec(self, prompt, model, resume=None, effort=None):
        if "\x00" in prompt:
            raise ValueError("El prompt contiene un byte nulo.")
        # Un prompt que empieza por "/" o "-" se tomaría como comando u opción: se antepone un prefijo neutro.
        safe = ("Solicitud:\n" + prompt) if prompt.lstrip()[:1] in ("/", "-") else prompt
        argv = [native_exe("agy"), "-p", safe + AGY_TEXT_ONLY, "--output-format", "json", "--mode", "plan",
                "--sandbox", "--settings", json.dumps({"useG1Credits": False}),
                "--model", self.resolve_model(model, effort)]
        if resume:
            argv += ["--conversation", resume]
        if effort:
            argv += ["--effort", effort]
        if len(subprocess.list2cmdline(argv)) > AGY_ARG_LIMIT:
            raise ValueError("La línea de comandos de agy excedería el límite de Windows; divide la tarea "
                             "o adjunta contexto por referencia.")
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
            return Result(False, stdout[-2000:], {}, None, cls, (stderr or stdout or "salida vacía")[-2000:])
        u = data.get("usage") if isinstance(data.get("usage"), dict) else {}
        # Calibrado con gen_metadata local (15-12-2026): input_tokens excluye la caché; cache_read va aparte.
        # Al reanudar una conversación, `agy -p` informa el acumulado: synodia resta el turno anterior (cli).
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
        # SUCCESS con respuesta vacía no es éxito: suele ser una herramienta denegada en modo no interactivo.
        cls = "denied_tool" if denied else ("empty_output" if rc == 0 and data.get("status") == "SUCCESS"
                                            else classify_failure(err))
        return Result(False, response, usage, data.get("conversation_id"), cls, err)


CLAUDE_WINDOWS = {"five_hour": "Five Hour Limit Remaining", "seven_day": "Weekly Limit Remaining",
                  "seven_day_opus": "Weekly Opus Limit Remaining", "seven_day_sonnet": "Weekly Sonnet Limit Remaining"}


def claude_rate_windows(events: list[dict]) -> list[dict]:
    """D21: cuota de la suscripción desde `rate_limit_event` (stream-json). Solo se registra lo que trae
    utilización; un evento sin porcentaje ('allowed' a secas) no se convierte en dato inventado."""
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
    """Un evento `user` de stream-json con las imágenes en base64 y después el texto (orden recomendado)."""
    blocks = [{"type": "image", "source": {"type": "base64", "media_type": r["mime"], "data": b64(r)}}
              for r in images]
    msg = {"type": "user", "message": {"role": "user", "content": blocks + [{"type": "text", "text": prompt}]}}
    return json.dumps(msg, ensure_ascii=False) + "\n"


class Claude(Adapter):
    """`claude -p --output-format json` (CLI oficial de Claude Code, cuenta de suscripción del usuario).
    Sin herramientas (`--tools ""`) ni servidores MCP: responde con el contexto que adjunta synodia. El prompt va
    por stdin (sin límite de línea de comandos). Las claves de API se filtran del entorno: nunca factura por API."""
    name, commercial, vision = "claude", True, True
    NESTED = ("CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT")
    lean, system_prompt = True, None    # D25: modo liviano por llamada (consumo.claude_lean)

    def available(self):
        return find_exe("claude") is not None

    def spec(self, prompt, model, resume=None, effort=None, images=None):
        # stream-json (+ --verbose, obligatorio) para recibir rate_limit_event con la cuota de la suscripción.
        argv = [native_exe("claude"), "-p", "--output-format", "stream-json", "--verbose", "--permission-mode", "plan",
                *tool_flags("claude", self.herramientas),     # V7: --tools "" y sin MCP, salvo lo pedido
                "--include-partial-messages"]   # V5b: deltas de texto
        if images:   # con imágenes, el mensaje del usuario va por stdin como un evento stream-json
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
            from .consumo import claude_lean
            claude_lean(argv, env, self.system_prompt)
        return Spec(argv, prompt, env)

    def parse(self, stdout, stderr, rc):
        data, rate_events = None, []
        try:                                          # salida json de un solo objeto (formato anterior)
            one = json.loads(stdout.strip())
            data = one if isinstance(one, dict) else None
        except json.JSONDecodeError:
            pass
        if data is None:                              # stream-json: un evento por línea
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
            return Result(False, stdout[-2000:], {}, None, cls, (stderr or stdout or "salida vacía")[-2000:])
        u = data.get("usage") if isinstance(data.get("usage"), dict) else {}
        unc, cr, cc = u.get("input_tokens"), u.get("cache_read_input_tokens"), u.get("cache_creation_input_tokens")
        usage = {"input_total": None if unc is None else unc + (cr or 0) + (cc or 0), "input_cached": cr,
                 "input_uncached": None if unc is None else unc + (cc or 0), "cache_write": cc,
                 "output": u.get("output_tokens"),
                 "reasoning": (u.get("output_tokens_details") or {}).get("thinking_tokens"),
                 "cost_usd_reported": data.get("total_cost_usd"), "coverage": "native",
                 "models_used": sorted((data.get("modelUsage") or {}).keys()),   # el alias pedido puede no aplicarse
                 "quota_obs": claude_rate_windows(rate_events), "rate_events": len(rate_events),
                 "raw": {k: u.get(k) for k in ("input_tokens", "cache_read_input_tokens",
                                               "cache_creation_input_tokens", "output_tokens")}}
        result = str(data.get("result") or "").strip()
        ok = rc == 0 and data.get("is_error") is False and data.get("subtype") == "success" and bool(result)
        if ok:
            return Result(True, result, usage, data.get("session_id"))
        err = json.dumps({k: data.get(k) for k in ("subtype", "is_error", "result", "num_turns")},
                         ensure_ascii=False) + stderr[-800:]
        cls = ("auth" if re.search(r"not logged in|/login|authenticat", result, re.I) else
               "rate_limited" if RATE_LIMIT.search(result + stderr) else
               "empty_output" if not result else "provider_error")
        return Result(False, "", usage, data.get("session_id"), cls, err)

    def partial(self, stdout):
        """Deltas `text_delta` de --include-partial-messages; si no hay, los mensajes `assistant` completos."""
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
    """Modelos locales por HTTP en loopback (Ollama nativo u OpenAI-compatible de Strata)."""
    commercial = False

    def __init__(self, name, url, default_model, style, vision=False):
        self.name, self.url, self.default_model, self.style = name, url, default_model, style
        self.vision = vision     # del modelo por defecto; con -m otro modelo, el servidor decide

    def spec(self, prompt, model, resume=None, effort=None, images=None):
        from .policy import PolicyError, owner_restrictions
        selected = model or self.default_model
        if selected.casefold() in owner_restrictions("excluded_local_models"):
            raise PolicyError("This local model is excluded by the installation policy.")
        payload = {"url": self.url, "style": self.style, "model": selected, "prompt": prompt,
                   "stream": True}       # V5b: deltas {"delta": …} por línea y el resultado al final
        if images:
            payload["images"] = [{"mime": r["mime"], "b64": b64(r)} for r in images]
        return Spec([sys.executable, "-B", "-m", "synodia.httpcall"], json.dumps(payload), clean_env())

    def parse(self, stdout, stderr, rc):
        lines = [x for x in stdout.splitlines() if x.strip()]
        try:
            data = json.loads(lines[-1]) if lines else None      # con streaming, el resultado es la última línea
        except json.JSONDecodeError:
            data = None
        if not isinstance(data, dict):
            return Result(False, "", {}, None, "parse_error", (stderr or stdout or "salida vacía")[-2000:])
        if rc != 0 or "error" in data or "output" not in data:
            return Result(False, "", {}, None, data.get("error_class", "provider_error"), str(data.get("error", stderr)))
        return Result(True, str(data["output"]), data.get("usage") or {}, None)

    def partial(self, stdout):
        return delta_text(stdout)


class Fake(Adapter):
    """Proveedor simulado para pruebas de contrato. Sus intentos quedan marcados simulated=1."""
    simulated = True

    def __init__(self, name="fake", behavior="ok", commercial=False, vision=True):
        self.name, self.behavior, self.commercial, self.vision = name, behavior, commercial, vision

    def spec(self, prompt, model, resume=None, effort=None, images=None):
        if images:   # comprueba los hashes como un adaptador real y lo anota para las pruebas
            prompt = f"[{len(images)} img {sum(len(read_image(r)) for r in images)} B] " + prompt
        return Spec([sys.executable, "-B", "-m", "synodia.fake", self.behavior], prompt, clean_env())

    def parse(self, stdout, stderr, rc):
        if rc != 0:
            return Result(False, "", {}, None, classify_failure(stderr), stderr[-2000:])
        data = json.loads([x for x in stdout.splitlines() if x.strip()][-1])
        return Result(True, data["output"], data["usage"], data.get("id"))

    def partial(self, stdout):
        return delta_text(stdout)


class AntigravityClaude(Antigravity):
    """Claude (Sonnet/Opus) servido por Antigravity: misma cuenta que agy, cuota 'Claude and GPT models'."""
    name = "agy-claude"
    family, model_base = "Claude and GPT models", "claude-sonnet-5-5"

    def resolve_model(self, model, effort):
        m = agy_model(model or self.model_base, effort)
        if not m.startswith("claude-"):
            raise ValueError(f"agy-claude solo usa modelos Claude de Antigravity (pediste {m}); usa -p agy.")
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
    reg["claude"].lean = cfg.get("claude_lean", True) is not False          # D25
    reg["codex"].lean = cfg.get("codex_lean", True) is not False            # D25
    reg["claude"].system_prompt = cfg.get("claude_system_prompt") or None   # opt-in, pendiente de medir
    return reg
