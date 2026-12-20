"""Simulated provider (tests only). Behaviors: ok | fail | ratelimit | refusal | slow | slow-ok | stream | orphan | nest | plan | nest-plan."""
import json
import subprocess
import sys
import time


def main(behavior):
    prompt = sys.stdin.read()
    if behavior == "fail":
        print("error interno simulado", file=sys.stderr)
        return 1
    if behavior == "ratelimit":
        print("HTTP 429: usage limit reached (simulado)", file=sys.stderr)
        return 1
    if behavior == "refusal":
        print("Request refused due to usage policy violation (simulated)", file=sys.stderr)
        return 1
    if behavior == "slow":
        time.sleep(60)
    if behavior == "orphan":   # leaves a grandchild with inherited pipes and exits: taskkill /T can no longer reach it
        g = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"],
                             stdin=subprocess.DEVNULL, stdout=sys.stdout, stderr=sys.stderr,
                             creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        open("nieto.pid", "w").write(str(g.pid))
        return 0
    if behavior == "nest":     # an "agent" that tries to launch chorastra from inside its own attempt
        r = subprocess.run([sys.executable, "-B", "-m", "chorastra", "ask", "hola", "-p", "fake"], capture_output=True,
                           text=True, encoding="utf-8", errors="replace", stdin=subprocess.DEVNULL)
        print(json.dumps({"output": f"rc={r.returncode} {r.stderr.strip()[:300]}", "id": "fake-native",
                          "usage": {"input_total": 0, "output": 0, "coverage": "simulated"}}))
        return 0
    if behavior == "nest-orphan":   # clears CHORASTRA_* and launches chorastra behind an intermediate parent that exits immediately
        import os
        env = {k: v for k, v in os.environ.items() if k not in ("CHORASTRA_DEPTH", "CHORASTRA_TASK", "CHORASTRA_ATTEMPT")}
        launcher = ("import subprocess, sys; subprocess.Popen([sys.executable, '-B', '-m', 'chorastra', 'ask', 'hola', "
                    "'-p', 'fake'], stdout=open('salida.txt', 'w'), stderr=subprocess.STDOUT, "
                    "stdin=subprocess.DEVNULL, creationflags=0x8)")          # DETACHED_PROCESS; the parent exits immediately
        subprocess.run([sys.executable, "-c", launcher], env=env, stdin=subprocess.DEVNULL)
        out = ""
        for _ in range(100):
            time.sleep(0.2)
            try:
                out = open("salida.txt", encoding="utf-8", errors="replace").read()
            except OSError:
                continue
            if "rechazado" in out or "==" in out:
                break
        print(json.dumps({"output": out.strip()[:300], "id": "fake-native",
                          "usage": {"input_total": 0, "output": 0, "coverage": "simulated"}}))
        return 0
    if behavior == "plan":     # an orchestrator that returns a plan in the requested format
        print(json.dumps({"output": "Plan:\n- PASO 1 | fake | escribe la prueba\n**PASO 2 | codex | revisa**\n"
                                    "RIESGOS: ninguno", "id": "fake-native",
                          "usage": {"input_total": len(prompt), "output": 9, "coverage": "simulated"}}))
        return 0
    if behavior == "nest-plan":   # an orchestrator that tries to launch chorastra to plan on its own
        r = subprocess.run([sys.executable, "-B", "-m", "chorastra", "plan", "hola", "--cadena", "fake"],
                           capture_output=True, text=True, encoding="utf-8", errors="replace", stdin=subprocess.DEVNULL)
        print(json.dumps({"output": f"rc={r.returncode} {r.stderr.strip()[:300]}", "id": "fake-native",
                          "usage": {"input_total": 0, "output": 0, "coverage": "simulated"}}))
        return 0
    if behavior == "stream":   # one delta per line, like streaming httpcall, followed by the final result
        for w in ("Hola", " desde", " el", " stream"):
            print(json.dumps({"delta": w}), flush=True)
            time.sleep(0.4)
        print(json.dumps({"output": "Hola desde el stream", "id": "fake-native",
                          "usage": {"input_total": len(prompt), "output": 4, "coverage": "simulated"}}))
        return 0
    if behavior == "slow-ok":
        time.sleep(1.5)
    print(json.dumps({"output": f"eco:{prompt[:40]}", "id": "fake-native",
                      "usage": {"input_total": len(prompt), "output": 3, "coverage": "simulated"}}))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
