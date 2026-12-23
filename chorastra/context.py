"""Deterministic context selection: Git + ripgrep + ast. Zero inference.

Returns `path:start-end` ranges (accepted by `build_context`) sorted by relevance and the explicit list
of what was omitted due to budget: never truncated silently, and the original remains accessible by reference.
"""
from __future__ import annotations

import ast
import json
import subprocess
from dataclasses import dataclass, field
from pathlib import Path

from . import messages
from .adapters import git_exe
from .policy import MAX_FILE_BYTES, is_protected

WINDOW = 8          # context lines around a match outside Python
HEADER_COST = 60    # approximate header characters per block in build_context


@dataclass
class Span:
    path: str
    start: int
    end: int
    label: str
    terms: set = field(default_factory=set)
    hits: int = 0

    @property
    def spec(self):
        return f"{self.path}:{self.start}-{self.end}"


def tracked_files(repo: Path) -> set[str]:
    r = subprocess.run([git_exe(), "-C", str(repo), "ls-files", "-z"], capture_output=True)
    if r.returncode:
        raise RuntimeError(messages.text("err_not_git", path=repo))
    return {p for p in r.stdout.decode("utf-8").split("\0") if p}


def _git_grep(repo: Path, extra: list[str], term: str) -> subprocess.CompletedProcess:
    cmd = [git_exe(), "-c", "core.quotepath=false", "grep", *extra, "--", term]
    r = subprocess.run(cmd, cwd=repo, capture_output=True, stdin=subprocess.DEVNULL,
                       text=True, encoding="utf-8", errors="replace", timeout=60)
    if r.returncode == 128:
        cmd = [git_exe(), "-c", "core.quotepath=false", "grep", "--no-index", *extra, "--", term, "."]
        r = subprocess.run(cmd, cwd=repo, capture_output=True, stdin=subprocess.DEVNULL,
                           text=True, encoding="utf-8", errors="replace", timeout=60)
    return r


def grep(repo: Path, term: str) -> list[tuple[str, int]]:
    # Explicit path and closed stdin: without a path, rg would read stdin when not in a terminal.
    try:
        r = subprocess.run(["rg", "--json", "-i", "-F", "--", term, "."], cwd=repo, capture_output=True,
                           stdin=subprocess.DEVNULL, text=True, encoding="utf-8", errors="replace", timeout=60)
    except FileNotFoundError:
        r = _git_grep(repo, ["-n", "-i", "-F", "-I", "-z"], term)
        hits = []
        for line in r.stdout.splitlines():
            parts = line.split("\0", 2)
            if len(parts) >= 2 and parts[1].isdigit():
                rel = parts[0].replace("\\", "/")
                hits.append((rel[2:] if rel.startswith("./") else rel, int(parts[1])))
        return hits
    hits = []
    for line in r.stdout.splitlines():
        ev = json.loads(line)
        if ev.get("type") == "match":
            d = ev["data"]
            rel = d["path"]["text"].replace("\\", "/")
            hits.append((rel[2:] if rel.startswith("./") else rel, d["line_number"]))
    return hits


def python_symbols(source: str) -> list[tuple[int, int, str]]:
    """Ranges of functions, methods, and classes (innermost first when searching)."""
    out = []
    for node in ast.walk(ast.parse(source)):
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            start = min([d.lineno for d in node.decorator_list] + [node.lineno])
            out.append((start, node.end_lineno, node.name))
    return sorted(out, key=lambda s: s[1] - s[0])


def select(repo: Path, terms: list[str], budget: int) -> dict:
    repo = repo.resolve()
    tracked = tracked_files(repo)
    spans: dict[tuple, Span] = {}
    lines_of: dict[str, list[str]] = {}
    for term in terms:
        for rel, ln in grep(repo, term):
            full = repo / rel
            if rel not in tracked or is_protected(full):
                continue
            cur = repo
            is_link = False
            for part in Path(rel).parts:
                cur = cur / part
                if cur.is_symlink():
                    is_link = True
                    break
            if is_link or not full.resolve().is_relative_to(repo) or is_protected(full.resolve()):
                continue
            if full.stat().st_size > MAX_FILE_BYTES:
                continue
            if rel not in lines_of:
                try:
                    lines_of[rel] = full.read_text(encoding="utf-8").splitlines()
                except UnicodeDecodeError:
                    continue
            src_lines = lines_of[rel]
            rng = None
            if rel.endswith(".py"):
                try:
                    for a, b, name in python_symbols("\n".join(src_lines)):
                        if a <= ln <= b:
                            rng = (a, b, name)
                            break
                except SyntaxError:
                    pass
            if rng is None:
                rng = (max(1, ln - WINDOW), min(len(src_lines), ln + WINDOW), f"lines near {ln}")
            key = (rel, rng[0], rng[1])
            sp = spans.setdefault(key, Span(rel, rng[0], rng[1], rng[2]))
            sp.terms.add(term)
            sp.hits += 1
    merged = _merge_windows(sorted(spans.values(), key=lambda s: (s.path, s.start)))
    # Code first: a complete symbol is more useful and verifiable than a text window with more terms.
    ranked = sorted(merged, key=lambda s: (s.label.startswith("lines"), is_test(s.path), s.label not in s.terms, -len(s.terms), -s.hits,
                                           s.end - s.start))
    chosen, omitted, used = [], [], 0
    for s in ranked:
        cost = sum(len(x) + 1 for x in lines_of[s.path][s.start - 1:s.end]) + HEADER_COST
        if used + cost <= budget:
            chosen.append(s)
            used += cost
        else:
            omitted.append(s)
    return {"repo": str(repo), "terms": terms, "chars": used, "budget": budget,
            "chosen": [_desc(s) for s in sorted(chosen, key=lambda s: (s.path, s.start))],
            "omitted": [_desc(s) for s in omitted]}


def is_test(path: str) -> bool:
    parts = path.split("/")
    return "tests" in parts[:-1] or parts[-1].startswith("test_")


def _merge_windows(spans: list[Span]) -> list[Span]:
    """Merges overlapping text windows in the same file; Python symbols are not merged."""
    out: list[Span] = []
    for s in spans:
        prev = out[-1] if out else None
        if (prev and prev.path == s.path and s.start <= prev.end + 1
                and prev.label.startswith("lines") and s.label.startswith("lines")):
            prev.end = max(prev.end, s.end)
            prev.terms |= s.terms
            prev.hits += s.hits
        elif prev and prev.path == s.path and prev.start <= s.start and s.end <= prev.end:
            prev.terms |= s.terms        # contained within an already chosen range
            prev.hits += s.hits
        else:
            out.append(s)
    return out


def _desc(s: Span) -> dict:
    return {"spec": s.spec, "label": s.label, "terms": sorted(s.terms), "hits": s.hits}


# --- Terms derived from the question (without inference) -------------------------------------------------
import re  # noqa: E402
from collections import Counter  # noqa: E402

QUOTED = re.compile(r"""[`'"‘’“”«]([^`'"‘’“”«»\n]{2,60})[`'"‘’“”»]""")
CODEISH = re.compile(r"\b(?:[A-Za-z_][\w]*_[\w]*|[a-z]+[A-Z]\w*|[A-Z][a-z]+[A-Z]\w*|[\w-]+\.(?:py|md|json|js|ts|toml|ya?ml))\b")
WORD = re.compile(r"[A-Za-zÁÉÍÓÚÜÑáéíóúüñ_][\wÁÉÍÓÚÜÑáéíóúüñ]{4,}")
STOP = set("""este esta estos estas ese esos aquel cual cuales cuando donde como sobre entre desde hasta hacia
porque aunque tambien también todos todas cada otro otra otros otras mismo misma puede pueden debe deben tiene
tienen hace hacen sería seria dónde cómo cuál qué quién repositorio archivo archivos línea líneas cita citar
máximo mínimo palabras exacta exacto condición estado final toma termina tarea intento intentos responde
explica describe muestra about which where there their these those would should could please answer explain
using with from that this what when have does into""".split())


def file_hits(repo: Path, term: str) -> int:
    try:
        r = subprocess.run(["rg", "-l", "-i", "-F", "--", term, "."], cwd=repo, capture_output=True,
                           stdin=subprocess.DEVNULL, text=True, encoding="utf-8", errors="replace", timeout=60)
    except FileNotFoundError:
        r = _git_grep(repo, ["-l", "-i", "-F", "-I"], term)
    return len([x for x in r.stdout.splitlines() if x.strip()])


def derive_terms(question: str, repo: Path, max_terms: int = 6) -> list[str]:
    """Strong terms (quoted or code-like) ordered by rarity in the repo; if missing, long non-stop
    words. Those that do not appear are discarded. Deterministic: same repo + question = same terms."""
    strong, seen = [], set()
    for m in QUOTED.findall(question) + CODEISH.findall(question):
        t = m.strip()
        if t.lower() not in seen and t.lower() not in STOP:
            seen.add(t.lower()); strong.append(t)
    weak = []
    if len(strong) < 2:
        for w in WORD.findall(question):
            if w.lower() not in seen and w.lower() not in STOP:
                seen.add(w.lower()); weak.append(w)
    scored = []
    for rank, t in enumerate(strong + weak):
        n = file_hits(repo, t)
        if n:
            scored.append((t in weak, n, rank, t))   # strong first; then rarest; then order of appearance
    return [t for *_, t in sorted(scored)[:max_terms]]


# Spanish questions without identifiers: match the question against real repo symbols.
# Deterministic (no models): minimal es->en glossary against name parts (snake_case/camelCase) and
# question roots against the first line of the docstring.
GLOSARIO = {
    "cuota": "quota reserve", "reserva": "reserve", "cuenta": "account fingerprint", "intento": "attempt",
    "tarea": "task", "relev": "reassign handoff", "memori": "memory brief note", "nota": "note",
    "contex": "context select", "mapa": "map structure", "provee": "provider adapter registry",
    "consult": "ask", "pregun": "ask", "consil": "council compare", "compar": "compare", "sinte": "synthesize",
    "critic": "critique", "cancel": "cancel kill", "reconc": "reconcile", "deleg": "delegate",
    "prueba": "test tests", "inform": "report", "report": "report", "veredi": "verdict", "salud": "health check",
    "anida": "nesting nest", "autoll": "self call", "gasto": "spend", "presup": "budget spend", "rafaga": "burst",
    "entorn": "env", "huella": "fingerprint", "renova": "renewal", "uso": "usage", "token": "usage",
    "interf": "ui serve", "servid": "serve", "levant": "ensure up serve", "arranc": "ensure up start",
    "limite": "limit", "esfuer": "effort", "reanud": "resume", "contin": "continue resume", "proces": "process job",
    "matar": "kill", "guarda": "store", "persis": "store", "evento": "event", "enruta": "route", "ruta": "route",
    "gratis": "free", "gratui": "free", "propue": "proposal proposals", "acepta": "accept", "parse": "parse",
    "analiz": "parse", "salida": "output parse", "error": "error failure", "fallo": "failure classify",
}


def _fold(s: str) -> str:
    import unicodedata
    return "".join(c for c in unicodedata.normalize("NFD", s.lower()) if unicodedata.category(c) != "Mn")


def _parts(name: str) -> set[str]:
    return {p.lower() for p in re.findall(r"[A-Z]?[a-z]+|[A-Z]+(?![a-z])|\d+", name) if len(p) > 1}


def symbol_index(repo: Path) -> list[tuple[str, str, set[str], set[str]]]:
    """(file, name, name parts, docstring roots) of each tracked function/class."""
    out = []
    for rel in sorted(tracked_files(repo)):
        if not rel.endswith(".py") or is_test(rel):
            continue
        try:
            tree = ast.parse((repo / rel).read_text(encoding="utf-8"))
        except (SyntaxError, UnicodeDecodeError, OSError):
            continue
        for n in ast.walk(tree):
            if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)) and not n.name.startswith("__"):
                doc = (ast.get_docstring(n) or "").split("\n")[0]
                roots = {w[:5] for w in re.findall(r"[a-z]{4,}", _fold(doc)) if w not in STOP}
                out.append((rel, n.name, _parts(n.name), roots))
    return out


GENERIC_DEFS = 3   # a name defined 3 or more times (register, parse, main) does not win by root
ROOT_NAMES = 3     # a root matching 3 or more names ("agentes" -> *Agent*) does not distinguish: scores 0


def symbol_terms(question: str, repo: Path, max_terms: int = 5) -> list[tuple[str, int]]:
    """Symbols named by the question, by score: 2 for each part of the name that the question names (in
    English via glossary or by 5-letter Spanish root: "audita" -> `auditoria`) and 1 per docstring root.
    Each named concept puts its best symbol first, so one with many names (`*_argv`) does not
    crowd out another (`auditoria`)."""
    words = [w for w in re.findall(r"[a-z]{3,}", _fold(question)) if w not in STOP]
    english, roots = set(), {w[:5] for w in words if len(w) >= 4}
    for w in words:
        english.add(w)
        for key, tr in GLOSARIO.items():
            if w.startswith(key):
                english.update(tr.split())
    index = symbol_index(repo)
    defs = Counter(name for _, name, _, _ in index)
    by_root = {}
    for _, name, parts, _ in index:
        if defs[name] < GENERIC_DEFS:
            for p in parts:
                if len(p) >= 5 and _fold(p)[:5] in roots:
                    by_root.setdefault(_fold(p)[:5], set()).add(name)
    rare = {r for r, names in by_root.items() if len(names) < ROOT_NAMES}
    best: dict[str, tuple[int, frozenset]] = {}
    for rel, name, parts, doc_roots in sorted(index):
        named = {p for p in parts if p in english}
        if defs[name] < GENERIC_DEFS:
            named |= {p for p in parts if len(p) >= 5 and _fold(p)[:5] in rare}
        s = 2 * len(named) + len(roots & doc_roots)
        if s >= 2 and s > best.get(name, (0,))[0]:
            best[name] = (s, frozenset(_fold(p)[:5] for p in named))
    ranked = sorted(best, key=lambda n: (-best[n][0], n))
    picked, covered = [], set()
    for name in ranked:                       # 1st pass: best symbol (>=3) for each named concept
        s, concepts = best[name]
        if len(picked) < max_terms and s >= 3 and concepts - covered:
            picked.append(name); covered |= concepts
    for name in ranked:                       # 2nd: fill remaining slots by score
        if len(picked) >= max_terms:
            break
        if name not in picked:
            picked.append(name)
    return [(n, best[n][0]) for n in ranked if n in picked]


def pick_symbols(hits: list[tuple[str, int]]) -> list[str]:
    """Accepts symbols if the best one is clear: score >=3, or 2 without a tie (a single strong candidate)."""
    if not hits:
        return []
    top = hits[0][1]
    if top >= 3 or (top == 2 and sum(1 for _, sc in hits if sc == 2) == 1):
        return [n for n, sc in hits if sc >= 2]
    return []
