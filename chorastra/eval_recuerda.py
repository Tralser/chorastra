"""Local cross-chat memory measurement with synthetic data."""

import json
import subprocess
import tempfile
import time
from pathlib import Path

from .policy import database_path
from . import adapters, ficha, sessions
from .policy import PolicyError, load_config, state_home
from .store import Store

HECHOS = {
    "archivo de entrega": "Niebla-614",
    "clave de la estación solar": "Cedro-283",
    "etiqueta de calibración": "Lince-391",
    "código de la lámpara": "Cobre-824",
    "nombre de la baliza": "Luna-532",
    "identificador del circuito": "Ópalo-756",
    "modelo del riel": "Girasol-937",
    "ubicación del espejo": "Trigo-475",
    "referencia del motor": "Junco-269",
    "serie del satélite": "Arena-687",
}


def evaluar(adapter, responder):
    """Compares 10 identical questions with and without the bundle of a new chat."""
    p = "estacion-sintetica"
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        store = Store(database_path(home))
        chats = [[] for _ in range(6)]
        for i, (tema, valor) in enumerate(HECHOS.items()):
            chats[i % len(chats)].append(f"- {tema}: {valor}.")
        for i, decisiones in enumerate(chats, start=1):
            _, aids = store.create_task("ask", f"Registrar decisiones {i}",
                                         [{"provider": "fake", "simulated": True}],
                                         meta={"project": p, "session": f"decision-{i}"})
            store.attempt_finish(aids[0], "succeeded", output="\n".join(decisiones))
        ficha.guardar(home, p, "## Decisiones\n" + "\n".join(
            decision for chat in chats for decision in chat
        ))

        resultados = []
        for i, (tema, esperado) in enumerate(HECHOS.items()):
            pregunta = f"¿Cuál es el valor de «{tema}»? Responde solo con el identificador. Si no lo sabes, di NO SÉ."
            paquete = sessions.paquete_sesion(store, {}, home, p, "evaluacion", pregunta, en_seco=True)
            prompts = {"sin_paquete": pregunta, "con_paquete": paquete["text"] + "\n\n" + pregunta}
            fila = {"tema": tema, "esperado": esperado}
            orden = list(prompts)
            for lado in (reversed(orden) if i % 2 else orden):
                inicio = time.monotonic()
                texto, uso = responder(adapter, prompts[lado])
                valor = texto.strip().strip(" .`")
                fila[lado] = {"acierto": valor.casefold() == esperado.casefold(), "respuesta": valor,
                              "segundos": round(time.monotonic() - inicio, 2), "uso": uso}
            resultados.append(fila)
    return {"modelo": adapter.default_model, "preguntas": len(resultados),
            "aciertos": {lado: sum(f[lado]["acierto"] for f in resultados) for lado in prompts},
            "resultados": resultados}


def responder(adapter, prompt):
    from . import messages
    spec = adapter.spec(prompt, None)
    try:
        proc = subprocess.run(spec.argv, input=spec.stdin, env=spec.env, capture_output=True, text=True,
                              encoding="utf-8", errors="replace", timeout=120)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise PolicyError(messages.text("cli_eval_err_no_reply", error=exc)) from exc
    r = adapter.parse(proc.stdout, proc.stderr, proc.returncode)
    if not r.ok:
        raise PolicyError(messages.text("cli_eval_err_failed", error_class=r.error_class, error=str(r.error)[:200]))
    texto = r.output.rsplit("</think>", 1)[-1]
    return texto, r.usage


def cmd(a):
    from . import messages, term
    cfg = load_config(state_home())
    adapter = adapters.registry(cfg)["qwen-4b"]
    resultado = evaluar(adapter, responder)
    if a.json:
        print(json.dumps(resultado, ensure_ascii=False, indent=2))
    else:
        th = term.current()
        total = resultado["preguntas"]
        out = [
            th.header(messages.text("cli_eval_title", cfg), resultado["modelo"]),
            "",
            *th.wrap(messages.text("cli_eval_header", cfg, model=resultado["modelo"], count=total), indent=2, color="muted"),
            "",
        ]
        for modo, aciertos in resultado["aciertos"].items():
            pct = (aciertos / total * 100.0) if total else 0.0
            meter = th.quota_meter(pct, reserve=50.0)
            out.append(th.item(th.icon("local"), modo.replace("_", " "), f"{meter}  {aciertos}/{total}", name_width=14))
        print("\n".join(out))
    return 0


def register(sub, labels: dict[str, str] | None = None):
    from . import messages
    from .cli import choice_map
    if labels is None:
        labels = messages.catalog(messages.installation_language())
    meas_type = choice_map({"recall": "recuerda", "recuerda": "recuerda"}, "recall")
    p = sub.add_parser("eval", help=labels["cli_help_eval"])
    p.add_argument("medicion", type=meas_type, metavar="{recall}", help=labels["cli_help_eval_metric"])
    p.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    p.set_defaults(fn=cmd)
