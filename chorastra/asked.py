"""Find a question the user already asked, so its answer can be read again instead of paid again. Zero tokens, no models."""
from __future__ import annotations

import math
import re
from difflib import get_close_matches

from .memory import fold, terms

MIN_WORDS, MIN_SCORE, LOOK_BACK = 3, 0.72, 4000
_NUMBER = re.compile(r"\d+")
_NOT = re.compile(r"\b(?:no|not|never|without|sin|nunca|tampoco|\w+n't)\b")


def _exact(text: str) -> tuple:
    """What makes two similar questions different: their numbers, and a "not"."""
    return set(_NUMBER.findall(text)), bool(_NOT.search(fold(text)))


def _words(text: str) -> set[str]:
    """Meaning-bearing words; a plural counts as its singular."""
    return {w[:-1] if len(w) > 4 and w.endswith("s") and not w.endswith("ss") else w for w in terms(text)}


def _shared(want: set[str], words: set[str]) -> set[str]:
    """Words both questions have, a misspelled one included. Empty when one word took the place of another: "rye bread" is
    not "sourdough bread", however alike the rest is."""
    common, extra, missing = want & words, want - words, words - want
    if extra and missing:
        spelled = {w: get_close_matches(w, missing, 1, 0.8) for w in extra if len(w) > 4}
        if len(spelled) < len(extra) or not all(spelled.values()):
            return set()
        common |= {found[0] for found in spelled.values()}
    return common


def similar(store, text: str, project: str | None = None, limit: int = 2) -> list[dict]:
    """Earlier questions that say nearly the same, with their answer. A different number or name is another question,
    so the rarest words weigh the most and the numbers have to match."""
    want = _words(text) if isinstance(text, str) and len(text) <= 4000 else set()
    if len(want) < MIN_WORDS or re.search(r"(?:^|\s)@\w", text):      # a mention brings content that changes
        return []
    exact = _exact(text)
    rows = store.query(
        "SELECT t.id task, t.objective, t.created_at, json_extract(t.meta,'$.project') project, json_extract(t.meta,'$.session') session "
        "FROM tasks t LEFT JOIN session_meta m ON m.project=json_extract(t.meta,'$.project') AND m.session=json_extract(t.meta,'$.session') "
        "WHERE t.kind IN ('ask','council') AND t.status IN ('completed','partial') AND json_extract(t.meta,'$.session') IS NOT NULL "
        "AND coalesce(json_extract(t.meta,'$.verdict'),'')<>'rechazada' AND coalesce(json_extract(t.meta,'$.automatic_audit'),0)=0 "
        "AND m.estado IS NULL ORDER BY t.created_at DESC LIMIT ?", (LOOK_BACK,))
    seen, known = [], {}
    for row in rows:
        words = _words(row["objective"])
        seen.append((row, words))
        for w in words:
            known[w] = known.get(w, 0) + 1
    weigh = lambda words: sum(math.log(1 + (len(seen) + 1) / (1 + known.get(w, 0))) for w in words)
    total, hits = weigh(want), []
    for row, words in seen:
        common = _shared(want, words)
        if len(common) < MIN_WORDS or _exact(row["objective"]) != exact:
            continue
        score = 2 * weigh(common) / (total + weigh(words))
        if score >= MIN_SCORE:
            hits.append((score + (0.05 if row["project"] == project else 0), row))
    out, questions = [], set()
    for score, row in sorted(hits, key=lambda h: (-round(h[0], 2), -h[1]["created_at"])):
        question = " ".join(fold(row["objective"]).split())
        answers = store.query("SELECT provider FROM attempts WHERE task_id=? AND status='succeeded' AND superseded_by IS NULL "
                              "AND trim(coalesce(output,''))<>'' ORDER BY ended_at", (row["task"],))
        if not answers or question in questions:
            continue
        questions.add(question)
        out.append({"task": row["task"], "project": row["project"], "session": row["session"], "question": row["objective"][:300],
                    "providers": [a["provider"] for a in answers], "at": row["created_at"]})
        if len(out) == limit:
            break
    return out
