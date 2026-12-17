"""Enrutado determinista y explicado. Cero llamadas a modelos: solo reglas, cuota observada y cuenta.

Cuentas: no hay sistema de usuarios ni credenciales. El usuario declara una etiqueta por proveedor
(`synodia account set agy mia`). En Antigravity, la huella es la fecha de renovación de la cuota semanal que
publica `agy usage` (propia de cada cuenta, no secreta). Si cambia antes de cumplirse, se asume un posible
cambio de cuenta y se bloquea el envío hasta que el usuario confirme. Codex no expone un mecanismo oficial
equivalente sin leer credenciales: su cuenta queda como la declare el usuario.
"""
from __future__ import annotations

import re
import json
import subprocess
import time
import urllib.request
from datetime import datetime

from .policy import PolicyError, admit, in_auto

AGY_LINE = re.compile(r"^(.+?)\t(.+?)\t(\d+)%(?:\t(\S+))?$")
RESERVE_MAX_AGE_S = 7 * 86400
CLAUDE_AUTO_MAX_AGE_S = 15 * 60


def parse_agy_usage(text: str) -> list[dict]:
    rows = []
    for line in text.splitlines():
        m = AGY_LINE.match(line.strip())
        if m:
            rows.append({"family": m.group(1), "window": m.group(2), "remaining": float(m.group(3)),
                         "resets": m.group(4), "raw": line.strip()})
    return rows


def _ts(iso):
    try:
        return datetime.fromisoformat(iso.replace("Z", "+00:00")).timestamp()
    except (AttributeError, ValueError):
        return None


def agy_fingerprint(rows: list[dict]) -> str | None:
    weekly = sorted(f"{r['family']}={r['resets']}" for r in rows if "Weekly" in r["window"] and r["resets"])
    return "|".join(weekly) or None


def _families(fp: str | None) -> dict:
    return dict(x.split("=", 1) for x in (fp or "").split("|") if "=" in x)


def is_renewal(old_fp: str | None, new_fp: str, now: float) -> bool:
    """Renovación natural: mismas familias y toda familia cuya fecha cambió ya había vencido.
    Las familias renuevan en fechas distintas (REV-03 #8): se compara familia por familia."""
    old, new = _families(old_fp), _families(new_fp)
    if set(old) != set(new):
        return False
    changed = [f for f in new if new[f] != old[f]]
    return all((_ts(old[f]) or float("inf")) <= now for f in changed)


def observe_agy(store, rows: list[dict], now: float | None = None) -> dict:
    """Registra cuota y evalúa la huella de cuenta. Devuelve el estado de cuenta vigente."""
    now = now or time.time()
    for r in rows:
        store.observe_quota("agy", "available" if r["remaining"] > 0 else "limited", "agy usage",
                            window=f"{r['family']} / {r['window']}", unit="%", remaining=r["remaining"],
                            resets_at=r["resets"], raw=r["raw"])
    fp = agy_fingerprint(rows)
    cur = store.account("agy")
    if fp is None:
        return cur or {}
    if cur is None:
        store.record_account("agy", None, fp, False, "primera observación: falta declarar la cuenta")
    elif not cur["fingerprint"]:     # cuenta declarada sin huella todavía: se asocia sin perder la etiqueta
        store.record_account("agy", cur["label"], fp, cur["confirmed"], "huella asociada a la cuenta declarada")
    elif cur["fingerprint"] != fp:
        if is_renewal(cur["fingerprint"], fp, now):
            store.record_account("agy", cur["label"], fp, cur["confirmed"], "ventana semanal renovada")
        else:
            store.record_account("agy", None, fp, False,
                                 "la renovación semanal cambió antes de cumplirse: posible cambio de cuenta")
    return store.account("agy")


class ObservationError(RuntimeError):
    pass


def refresh_agy(store) -> dict:
    r = subprocess.run(["agy", "usage"], capture_output=True, text=True, encoding="utf-8", errors="replace",
                       timeout=60, stdin=subprocess.DEVNULL)
    rows = parse_agy_usage(r.stdout)
    if r.returncode != 0 or not rows:     # REV-03 #4: una observación fallida no puede pasar por válida
        raise ObservationError(f"agy usage rc={r.returncode}, {len(rows)} filas: {(r.stderr or r.stdout)[-200:]}")
    return observe_agy(store, rows)


CODEX_WINDOWS = {300: "Five Hour Limit Remaining", 10080: "Weekly Limit Remaining"}
CODEX_SOURCE = "codex app-server account/rateLimits/read"


def codex_windows(resp: dict) -> list[dict]:
    """D22: respuesta de account/rateLimits/read → ventanas con % restante. Solo lectura; sin tokens."""
    import datetime as dt
    snaps = resp.get("rateLimitsByLimitId") or {"codex": resp.get("rateLimits") or {}}
    out = []
    for lid, snap in snaps.items():
        if not isinstance(snap, dict):
            continue
        prefix = "Codex" if lid == "codex" else f"Codex {snap.get('limitName') or lid}"
        for slot in ("primary", "secondary"):
            w = snap.get(slot)
            if not isinstance(w, dict) or not isinstance(w.get("usedPercent"), (int, float)):
                continue
            mins = w.get("windowDurationMins")
            reset = w.get("resetsAt")
            out.append({"window": f"{prefix} / {CODEX_WINDOWS.get(mins, f'{mins} min')}",
                        "remaining": max(0.0, 100.0 - w["usedPercent"]),
                        "resets_at": dt.datetime.fromtimestamp(reset, dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
                        if isinstance(reset, (int, float)) else None})
    return out


def read_codex_limits(timeout_s: float = 30) -> dict:
    """Habla con `codex app-server` por stdio: initialize + account/rateLimits/read y cierra. Nunca llama a
    métodos que consumen (p. ej. rateLimitResetCredit/consume): la lista de métodos es fija."""
    import threading
    from .adapters import native_exe, clean_env
    proc = subprocess.Popen([native_exe("codex"), "app-server"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, text=True, encoding="utf-8", errors="replace", env=clean_env(),
                            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    timer = threading.Timer(timeout_s, proc.kill); timer.start()
    try:
        def send(msg):
            proc.stdin.write(json.dumps(msg) + "\n"); proc.stdin.flush()
        send({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "synodia", "version": "1"}}})
        sent = False
        for line in proc.stdout:
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            if msg.get("id") == 1 and not sent:
                if "error" in msg:
                    raise ObservationError(f"codex app-server initialize: {msg['error']}")
                send({"method": "initialized"})
                send({"id": 2, "method": "account/rateLimits/read"})
                sent = True
            elif msg.get("id") == 2:
                if "error" in msg:
                    raise ObservationError(f"codex rateLimits/read: {str(msg['error'])[:300]}")
                return msg.get("result") or {}
        raise ObservationError("codex app-server terminó sin responder (¿sesión iniciada en Codex?)")
    finally:
        timer.cancel()
        try:
            proc.stdin.close()
        except OSError:
            pass
        proc.kill(); proc.wait(timeout=10)


def refresh_codex(store) -> list[dict]:
    rows = codex_windows(read_codex_limits())
    if not rows:
        raise ObservationError("codex no informó ventanas de uso")
    for r in rows:
        store.observe_quota("codex", "available" if r["remaining"] > 0 else "limited", CODEX_SOURCE,
                            window=r["window"], unit="%", remaining=r["remaining"], resets_at=r["resets_at"])
    return rows


def account_guard(store, adapter):
    acc = store.account(getattr(adapter, "account_key", adapter.name))
    if acc and not acc["confirmed"]:
        raise PolicyError(f"Cuenta de {adapter.name} sin confirmar ({acc['source']}). Comprueba con qué cuenta "
                          f"está abierto el cliente y declárala: synodia account set {adapter.name} <etiqueta>.")


def drop_superseded(rows: list[dict], provider: str) -> list[dict]:
    """Conserva la lectura más reciente de cada ventana sin mezclar bolsas o familias."""
    latest = {}
    for row in rows:
        label = (row["window"] or "").strip().casefold()
        prefix, _, window = label.rpartition(" / ")
        prefix, window = prefix.strip(), window.strip()
        if prefix == provider.casefold():
            prefix = ""
        window = {"semanal": "weekly limit remaining",
                  "5 horas": "five hour limit remaining"}.get(window, window)
        key = prefix, window
        previous = latest.get(key)
        if previous is None or (row["observed_at"], row["id"]) > (previous["observed_at"], previous["id"]):
            latest[key] = row

    # Un dato manual genérico del plan queda obsoleto al llegar una lectura oficial.
    official = max(((r["observed_at"], r["id"]) for r in rows
                    if "manual" not in (r["source"] or "").casefold()), default=None)
    return [r for key, r in latest.items()
            if not (key in {("", ""), ("", "cuota del plan (dato del usuario)")}
                    and "manual" in (r["source"] or "").casefold()
                    and official and (r["observed_at"], r["id"]) < official)]


def quota_windows(store, provider, family, now):
    """Últimos porcentajes vigentes desde el cambio de cuenta, compartidos por reserva y presentación."""
    acc = store.account(provider)
    since = acc["observed_at"] if acc else 0
    rows = store.query(
        "SELECT id, window, remaining, resets_at, observed_at, source FROM ("
        "SELECT *, row_number() OVER (PARTITION BY window ORDER BY observed_at DESC, id DESC) AS rank "
        "FROM quota_obs WHERE provider=? AND remaining IS NOT NULL AND observed_at>=?"
        ") WHERE rank=1 ORDER BY window", (provider, since - 1))
    if family:
        rows = [r for r in rows if (r["window"] or "").startswith(family)]
    for row in drop_superseded(rows, provider):
        reset = _ts(row["resets_at"]) if row["resets_at"] else None
        if now - row["observed_at"] <= RESERVE_MAX_AGE_S and (reset is None or reset >= now):
            yield row


def claude_quota_needs_confirmation(store, now=None):
    """Una lectura antigua sigue visible, pero no basta para elegir Claude en Auto."""
    now = time.time() if now is None else now
    rows = list(quota_windows(store, "claude", None, now))
    return not rows or any(now - row["observed_at"] > CLAUDE_AUTO_MAX_AGE_S for row in rows)


def reserve_state(store, cfg, provider, now=None):
    """(mínimo restante observado vigente, ventana) o (None, None) si no hay observación vigente.
    provider: nombre o adaptador. D20: en agy cuenta solo la familia de cuota del modelo (Gemini o Claude/GPT)."""
    now = now or time.time()
    family = None
    if not isinstance(provider, str):
        family, provider = getattr(provider, "family", None), getattr(provider, "account_key", provider.name)
    elif provider in ("agy", "agy-claude"):
        from .adapters import registry
        x = registry()[provider]; family, provider = x.family, x.account_key
    best = (None, None)
    for q in quota_windows(store, provider, family, now):
        if best[0] is None or q["remaining"] < best[0]:
            best = (q["remaining"], q["window"])
    return best


def local_up(adapter) -> bool:
    url = getattr(adapter, "url", "")
    if not url:
        return False
    base = url.split("/api/")[0].split("/v1/")[0]
    probe = base + ("/api/tags" if adapter.style == "ollama" else "/v1/models")
    try:
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(probe, timeout=1.5) as r:
            return r.status == 200
    except OSError:
        return False


def route(store, cfg, registry: dict, data: str, n: int = 1, prefer: str = "auto",
          kind: str = "ask", images: int = 0) -> tuple[list, list[str]]:
    """Elige n proveedores y explica cada exclusión y el orden. prefer: auto | local | commercial.
    D18: dentro de cada grupo ordena por calidad medida en este modo (veredictos) y luego por rapidez; excluye
    un proveedor con calidad baja demostrada (≥5 veredictos, <50%). Sin datos, todo vale 0,5 y decide lo demás."""
    from .quality import stats, low_quality
    from .consumo import route_cost
    from .localserve import configured_launcher
    launchable = set()
    q = stats(store, kind)
    def qtxt(name):
        s = q.get(name)
        return f"{s['aceptadas']}/{s['juzgadas']} aceptadas en {kind}, {s['seg_mediana']} s" if s else "sin veredictos"
    reasons, ok = [], []
    reserve = cfg.get("quota_reserve_pct", 5)
    for name, ad in registry.items():
        if not ad.available():
            reasons.append(f"{name}: cliente no instalado")
            continue
        try:
            admit(cfg, ad, data, images)     # con imágenes, quien no tiene visión queda fuera con motivo
        except PolicyError as e:
            reasons.append(f"{name}: {e}")
            continue
        if not in_auto(cfg, name):
            reasons.append(f"{name}: fuera del modo auto (D27); elígelo con -p {name}")
            continue
        if low_quality(q.get(name)):
            reasons.append(f"{name}: calidad baja medida ({qtxt(name)}); elígelo con -p {name} si lo quieres")
            continue
        score = -(q[name]["puntaje"]) if name in q else -0.5
        speed = (q.get(name) or {}).get("seg_mediana") or 1e6
        if ad.commercial:
            if cfg.get("auto_commercial") is not True:
                reasons.append(f"{name}: comercial y config.auto_commercial no es true (elígelo con -p {name})")
                continue
            acc = store.account(ad.account_key)
            if acc and not acc["confirmed"]:
                reasons.append(f"{name}: cuenta sin confirmar")
                continue
            rem, win = reserve_state(store, cfg, ad)
            if rem is not None and rem <= reserve:
                reasons.append(f"{name}: en reserva ({rem:g}% en {win})")
                continue
            if name == "claude" and claude_quota_needs_confirmation(store):
                reasons.append(f"{name}: cuota por confirmar (elígelo con -p {name})")
                continue
            cost, cost_txt = route_cost(store, name)    # D25: a igual calidad, el de menor coste fijo
            ok.append((0 if prefer != "local" else 2, score, (cost, -(rem if rem is not None else -1)), name, ad,
                       (f"{name}: cuota observada {rem:g}%" if rem is not None else f"{name}: cuota desconocida")
                       + f"; {cost_txt}; {qtxt(name)}"))
        else:
            if getattr(ad, "cloud_free", False):
                from .cli import wait_free_limit
                try:
                    wait_free_limit(store, ad)
                except PolicyError as e:
                    reasons.append(f"{name}: {e}")
                    continue
                ok.append((1 if prefer != "local" else 0, score, speed, name, ad,
                           f"{name}: nube gratuita (solo datos públicos/sintéticos); {qtxt(name)}"))
                continue
            launcher = configured_launcher(cfg, name)
            if launcher:
                launchable.add(name)
            if not local_up(ad):
                if not launcher or not launcher[0].is_file():
                    reasons.append(f"{name}: servidor local apagado")
                    continue
                speed += 35          # Strata bajo demanda: ~30–40 s de arranque
            ok.append((1 if prefer != "local" else 0, score, speed, name, ad,
                       f"{name}: local, sin coste de cuota; {qtxt(name)}"))
    if prefer == "commercial":
        ok = [x for x in ok if x[4].commercial]
    ok.sort(key=lambda x: (x[0], x[1], x[2], x[3]))
    chosen, strata = [], False
    for x in ok:                          # Strata sirve un perfil por vez
        if len(chosen) == n:
            break
        if x[3] in launchable:
            if strata:
                continue
            strata = True
        chosen.append(x)
    reasons += [f"elegido {x[5]}" for x in chosen] + [f"disponible no elegido: {x[3]}" for x in ok if x not in chosen]
    if not chosen:
        raise PolicyError("Ningún proveedor admisible: " + "; ".join(reasons))
    return [x[4] for x in chosen], reasons
