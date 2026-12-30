"""Attempt execution: single or parallel and independent, with no coordination calls.

Guarantees: each attempt is persisted before launching and upon finishing; one failure does not affect
the others; cancellation kills the process tree; it never retries or switches providers on its own.
"""
from __future__ import annotations

import ctypes
import json
import os
import subprocess
import sys
import threading
import time
from pathlib import Path

from . import messages
from .adapters import Adapter
from .policy import clock_shift
from .store import Store

POLL_S = 0.4
CREATE_SUSPENDED = 0x00000004


def resume_process(proc) -> bool:
    ntdll = ctypes.WinDLL("ntdll")
    ntdll.NtResumeProcess.argtypes = (ctypes.c_void_p,)
    return ntdll.NtResumeProcess(ctypes.c_void_p(int(proc._handle))) == 0


def pid_alive(pid: int) -> bool:
    if os.name == "nt":
        h = ctypes.windll.kernel32.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
        if not h:
            return False
        code = ctypes.c_ulong()
        ctypes.windll.kernel32.GetExitCodeProcess(h, ctypes.byref(code))
        ctypes.windll.kernel32.CloseHandle(h)
        return code.value == 259  # STILL_ACTIVE
    try:
        os.kill(pid, 0)
        return True
    except OSError:
        return False


def process_started(pid: int) -> float | None:
    """When a process started, or None when the system does not tell. It exposes a PID that another process reuses."""
    if os.name == "nt":
        h = ctypes.windll.kernel32.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
        if not h:
            return None
        times = [ctypes.c_ulonglong() for _ in range(4)]
        ok = ctypes.windll.kernel32.GetProcessTimes(h, *(ctypes.byref(x) for x in times))
        ctypes.windll.kernel32.CloseHandle(h)
        return times[0].value / 1e7 - 11644473600 + clock_shift() if ok else None    # 100 ns units since 1601
    try:
        ticks = int(Path(f"/proc/{pid}/stat").read_text().rpartition(")")[2].split()[19])
        boot = next(int(ln.split()[1]) for ln in Path("/proc/stat").read_text().splitlines() if ln.startswith("btime"))
        return boot + ticks / os.sysconf("SC_CLK_TCK") + clock_shift()
    except (OSError, ValueError, IndexError, StopIteration):
        return None


class Job:
    """Windows Job Object per attempt. On cancel or timeout, TerminateJobObject kills everything
    the attempt launched, even if the parent already exited and its grandchildren were orphaned, without relying on
    PIDs that the OS may have reused. No KILL_ON_JOB_CLOSE: on normal exit nothing the client left running on
    purpose (e.g. a shared service) is killed."""

    def __init__(self, name: str | None = None):
        self.h = None
        if os.name != "nt":
            return
        k = ctypes.WinDLL("kernel32", use_last_error=True)
        k.CreateJobObjectW.restype = ctypes.c_void_p
        k.CreateJobObjectW.argtypes = (ctypes.c_void_p, ctypes.c_wchar_p)
        k.AssignProcessToJobObject.argtypes = (ctypes.c_void_p, ctypes.c_void_p)
        k.TerminateJobObject.argtypes = (ctypes.c_void_p, ctypes.c_uint)
        k.CloseHandle.argtypes = (ctypes.c_void_p,)
        self.k = k
        self.h = k.CreateJobObjectW(None, name)      # named by root PID: guard.attempt_job_root queries it

    def assign(self, proc) -> bool:
        if not self.h:
            return False
        return bool(self.k.AssignProcessToJobObject(self.h, ctypes.c_void_p(int(proc._handle))))

    def kill(self) -> bool:
        return bool(self.h and self.k.TerminateJobObject(self.h, 1))

    def close(self):
        if self.h:
            self.k.CloseHandle(self.h)
            self.h = None


def kill_tree(proc: subprocess.Popen, job: Job | None = None):
    if job is not None and job.kill():
        return
    if proc.poll() is not None:
        return
    if os.name == "nt":
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(proc.pid)], capture_output=True)
    else:
        import signal
        os.killpg(proc.pid, signal.SIGKILL)


def _feed_stdin(proc, data):
    """Writes the prompt in a separate thread: if the process does not read stdin, the supervisor does not block."""
    try:
        if data:
            proc.stdin.write(data)
        proc.stdin.close()
    except (OSError, ValueError):
        pass


def run_attempt(store: Store, task_id: str, attempt_id: str, adapter: Adapter, prompt: str, model: str | None,
                workdir: Path, timeout_s: float, opts: dict | None = None):
    """Never leaves an attempt without a persistent close or a known orphan process."""
    try:
        _run_attempt(store, task_id, attempt_id, adapter, prompt, model, workdir, timeout_s, opts)
    except Exception as e:  # noqa: BLE001 — any unexpected failure is persisted as an attempt failure
        store.attempt_finish(attempt_id, "failed", error_class="internal", error=f"{type(e).__name__}: {e}")


def write_argv(workdir: Path, argv: list[str], prompt: str) -> None:
    """Writes `argv.json` with the client arguments. Prompts (of any length) and sensitive flag values
    (--mcp-config, -i, agy -p) are replaced by their size so only tool/permission flags remain."""
    from .policy import harden_posix
    red: list[str] = []
    prev = ""
    for x in argv:
        inline_flag = next((flag for flag in ("--mcp-config=", "-i=", "-p=") if x.startswith(flag)), None)
        if inline_flag is not None:
            red.append(f"{inline_flag}<{len(x) - len(inline_flag)} caracteres>")
        elif prev in ("--mcp-config", "-i") or (prev == "-p" and not x.startswith("-")):
            red.append(f"<{len(x)} caracteres>")
        elif (prompt and prompt in x) or len(x) > 400:
            red.append(f"<{len(x)} caracteres>")
        else:
            red.append(x)
        prev = x
    out_path = workdir / "argv.json"
    out_path.write_text(json.dumps(red, ensure_ascii=False), encoding="utf-8")
    harden_posix(out_path, 0o600)


def _run_attempt(store, task_id, attempt_id, adapter, prompt, model, workdir, timeout_s, opts=None):
    if not store.claim(attempt_id):
        return  # another executor claimed it, or the task was cancelled before launching
    opts = {k: v for k, v in (opts or {}).items() if k != "images" or v}   # without images, drop the key too
    if opts.get("images") and not adapter.vision:      # second barrier after admit(): never send images blindly
        store.attempt_finish(attempt_id, "failed", error_class="admission",
                             error=messages.text("err_no_vision", name=adapter.name))
        return
    try:
        spec = adapter.spec(prompt, model, **opts)
    except ValueError as e:
        store.attempt_finish(attempt_id, "failed", error_class="admission", error=str(e))
        return
    workdir.mkdir(parents=True, exist_ok=True, mode=0o700)
    from .policy import harden_posix
    harden_posix(workdir, 0o700)
    write_argv(workdir, spec.argv, prompt)              # recorded argv (without the prompt) for tool auditing
    adapter.prepare(workdir)
    # Suspended start: the process enters its Job before running anything.
    flags = (subprocess.CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED) if os.name == "nt" else 0
    from .guard import child_env, job_name
    env = child_env(dict(spec.env), task_id, attempt_id)   # no session env vars; nesting mark
    if spec.argv[:1] == [sys.executable]:                  # only internal modules (httpcall, fake) need this
        env["PYTHONPATH"] = str(Path(__file__).resolve().parent.parent)
    try:
        proc = subprocess.Popen(spec.argv, cwd=spec.cwd or workdir, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace",
                                creationflags=flags, start_new_session=(os.name != "nt"))
    except OSError as e:
        store.attempt_finish(attempt_id, "failed", error_class="unavailable", error=str(e))
        return
    job = Job(job_name(proc.pid))     # the process is still suspended: nothing runs outside the Job
    job.assign(proc)      # if it fails (e.g. environment that does not allow nested jobs), taskkill /T remains
    try:
        store.attempt_running(attempt_id, proc.pid)
        if os.name == "nt" and not resume_process(proc):
            raise OSError(messages.text("err_resume"))
        threading.Thread(target=_feed_stdin, args=(proc, spec.stdin), daemon=True).start()
        deadline = time.time() + timeout_s
        out, err, ended = None, None, None
        # Every attempt dumps stdout line by line to stream.jsonl (live response in the UI).
        out_lines: list[str] = []
        err_parts: list[str] = []
        stream_file = (workdir / "stream.jsonl").open("a", encoding="utf-8")
        harden_posix(workdir / "stream.jsonl", 0o600)

        def _read_stdout():
            try:
                for line in proc.stdout:
                    out_lines.append(line)
                    stream_file.write(line)
                    stream_file.flush()
            except (OSError, ValueError):
                pass

        def _read_stderr():
            try:
                err_parts.append(proc.stderr.read() or "")
            except (OSError, ValueError):
                pass

        t_out = threading.Thread(target=_read_stdout, daemon=True)
        t_err = threading.Thread(target=_read_stderr, daemon=True)
        t_out.start()
        t_err.start()
        try:
            # Like communicate(): wait until the process exits AND its pipes close. A descendant holding them
            # keeps the attempt alive until the deadline, and then the Job kills it.
            while proc.poll() is None or t_out.is_alive() or t_err.is_alive():
                lector = t_out if t_out.is_alive() else t_err if t_err.is_alive() else None
                if lector:
                    lector.join(timeout=POLL_S)
                else:
                    try:
                        proc.wait(timeout=POLL_S)
                    except subprocess.TimeoutExpired:
                        pass
                if proc.poll() is not None and not (t_out.is_alive() or t_err.is_alive()):
                    break
                if store.cancel_requested(task_id):
                    ended = "cancelled"
                elif time.time() > deadline:
                    ended = "timeout"
                if ended:
                    kill_tree(proc, job)
                    try:
                        proc.wait(timeout=10)       # reap the dead process (as communicate() used to do)
                    except subprocess.TimeoutExpired:
                        pass
                    break
            join_deadline = time.time() + 10
            t_out.join(timeout=max(0.0, join_deadline - time.time()))
            t_err.join(timeout=max(0.0, join_deadline - time.time()))
            out, err = "".join(out_lines), "".join(err_parts)      # whatever was read is always preserved
            if t_out.is_alive() or t_err.is_alive():
                err += "\ndrenaje abandonado tras 10 s; posible proceso descendiente vivo"
        finally:
            stream_file.close()
            for pipe in (proc.stdout, proc.stderr):   # communicate() closes them; here, manually
                try:
                    pipe.close()
                except (OSError, ValueError):
                    pass
    except BaseException:
        kill_tree(proc, job)
        raise
    finally:
        job.close()
    (workdir / "stdout.txt").write_text(out or "", encoding="utf-8")
    (workdir / "stderr.txt").write_text(err or "", encoding="utf-8")
    harden_posix(workdir / "stdout.txt", 0o600)
    harden_posix(workdir / "stderr.txt", 0o600)
    if ended:
        store.attempt_finish(attempt_id, ended, error_class=ended, exit_code=proc.returncode,
                             error=messages.text("err_attempt_stopped", reason=ended, pid=proc.pid,
                                                 detail=err or "")[:2000])
        return
    res = adapter.parse(out or "", err or "", proc.returncode)
    if not adapter.simulated:              # quota reported by the client itself in this response
        for q in (res.usage or {}).get("quota_obs") or []:
            store.observe_quota(getattr(adapter, "account_key", adapter.name),
                                "available" if q["remaining"] > 0 else "limited",
                                f"{adapter.name} rate_limit_event", window=q["window"], unit="%",
                                remaining=q["remaining"], resets_at=q["resets_at"])
    if res.ok:
        store.attempt_finish(attempt_id, "succeeded", output=res.output, usage=res.usage,
                             native_id=res.native_id, exit_code=proc.returncode)
    else:
        status = "rate_limited" if res.error_class == "rate_limited" else "failed"
        store.attempt_finish(attempt_id, status, output=res.output or None, usage=res.usage,
                             native_id=res.native_id, error_class=res.error_class, error=res.error,
                             exit_code=proc.returncode)
        if status == "rate_limited" and not adapter.simulated:
            store.observe_quota(adapter.name, "limited", source=f"attempt:{attempt_id}", raw=(res.error or "")[:500])


def run_task(store: Store, task_id: str, plan: list[tuple[str, Adapter, str | None]], prompt: str,
             runs_dir: Path, timeout_s: float = 600, opts: dict | None = None):
    """plan = [(attempt_id, adapter, model)]. Launches all in parallel and waits."""
    threads = []
    for aid, adapter, model in plan:
        t = threading.Thread(target=run_attempt, name=aid, daemon=False,
                             args=(store, task_id, aid, adapter, prompt, model, runs_dir / aid, timeout_s, opts))
        t.start()
        threads.append(t)
    for t in threads:
        t.join()
    return store.task(task_id)
