#!/usr/bin/env python3
"""Nexus benchmark harness.

Measures the numbers the project is judged on:

* **TTFT** — wall time from request to the first streamed token.
* **Decode throughput** — tokens/second after the first token.
* **Memory** — resident set size of the engine process, if it can be read.
* **Crash recovery** — kill the engine mid-stream, measure how long the
  supervisor takes to make it ready again, and confirm the next request succeeds.

Everything is measured against a *running* Nexus (`nexus serve`). The harness never
invents a number: if the engine is absent it exits with a clear error, and
`--assert-tok-s` fails loudly rather than passing silently.

Usage
-----
    # the headline acceptance check: gpt-oss-20b on T0 at 64K must exceed 3 tok/s
    python bench/bench.py --tier T0 --model gpt-oss-20b --ctx 65536 \
        --assert-tok-s 3.0 --report bench/results/t0.json

    # 120B with SSD streaming on T2
    python bench/bench.py --tier T2 --model gpt-oss-120b --ctx 65536 \
        --assert-tok-s 1.0 --report bench/results/t2-120b.json

    # crash-recovery measurement (kills the engine on purpose)
    python bench/bench.py --tier T0 --model gpt-oss-20b --recovery

    # harness self-test, no model required (used by CI)
    python bench/bench.py --self-test

Requires Python 3.9+. Standard library only; `psutil` is used for memory when it
happens to be installed.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import statistics
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from dataclasses import asdict, dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any, Dict, List, Optional

DEFAULT_BASE = "http://127.0.0.1:11435"

# A prompt long enough to exercise prefill but short enough to run in seconds. The
# real context-length behaviour is set by --ctx on the engine, not by this prompt.
DEFAULT_PROMPT = (
    "You are a precise assistant. Answer in one short paragraph.\n\n"
    "Explain why pinning whole MoE expert layers in VRAM is more predictable for "
    "long agent sessions than an LRU expert cache."
)


# ---------------------------------------------------------------------------
# HTTP helpers
# ---------------------------------------------------------------------------


def http_json(
    base: str,
    path: str,
    payload: Optional[Dict[str, Any]] = None,
    timeout: float = 30.0,
    headers: Optional[Dict[str, str]] = None,
) -> Dict[str, Any]:
    url = f"{base}{path}"
    body = None
    hdrs = {"Accept": "application/json"}
    if headers:
        hdrs.update(headers)
    if payload is not None:
        body = json.dumps(payload).encode()
        hdrs["Content-Type"] = "application/json"

    api_key = os.environ.get("NEXUS_API_KEY")
    if api_key:
        hdrs["Authorization"] = f"Bearer {api_key}"

    req = urllib.request.Request(url, data=body, headers=hdrs, method="POST" if body else "GET")
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        raw = resp.read().decode("utf-8", "replace")
    return json.loads(raw) if raw else {}


@dataclass
class RunResult:
    ttft_ms: float
    decode_tok_s: float
    tokens: int
    total_s: float
    restart_header: bool = False
    text_chars: int = 0


def stream_once(
    base: str,
    model: str,
    prompt: str,
    session: str,
    max_tokens: int = 256,
    timeout: float = 600.0,
    extra_headers: Optional[Dict[str, str]] = None,
) -> RunResult:
    """One streamed completion, timed. Tokens are counted as SSE deltas, which is
    what llama.cpp emits (one per sampled token)."""
    payload = {
        "model": model,
        "stream": True,
        "max_tokens": max_tokens,
        "temperature": 0.7,
        "messages": [{"role": "user", "content": prompt}],
    }
    hdrs = {
        "Content-Type": "application/json",
        "Accept": "text/event-stream",
        "X-Nexus-Session": session,
    }
    if extra_headers:
        hdrs.update(extra_headers)
    api_key = os.environ.get("NEXUS_API_KEY")
    if api_key:
        hdrs["Authorization"] = f"Bearer {api_key}"

    req = urllib.request.Request(
        f"{base}/v1/chat/completions",
        data=json.dumps(payload).encode(),
        headers=hdrs,
        method="POST",
    )

    started = time.perf_counter()
    first_token_at: Optional[float] = None
    tokens = 0
    chars = 0
    restart = False

    with urllib.request.urlopen(req, timeout=timeout) as resp:
        restart = resp.headers.get("x-nexus-restart") == "true"
        for raw in resp:
            line = raw.decode("utf-8", "replace").strip()
            if not line.startswith("data:"):
                continue
            data = line[5:].strip()
            if not data or data == "[DONE]":
                continue
            try:
                frame = json.loads(data)
            except json.JSONDecodeError:
                continue
            delta = (frame.get("choices") or [{}])[0].get("delta") or {}
            text = delta.get("content")
            if isinstance(text, str) and text:
                if first_token_at is None:
                    first_token_at = time.perf_counter()
                tokens += 1
                chars += len(text)

    ended = time.perf_counter()
    if first_token_at is None or tokens == 0:
        raise RuntimeError("engine streamed no tokens — is a model loaded?")

    # Decode rate excludes prefill: that is what "tok/s at 64K context" means.
    decode_s = max(ended - first_token_at, 1e-6)
    return RunResult(
        ttft_ms=(first_token_at - started) * 1000.0,
        decode_tok_s=tokens / decode_s,
        tokens=tokens,
        total_s=ended - started,
        restart_header=restart,
        text_chars=chars,
    )


# ---------------------------------------------------------------------------
# Engine introspection
# ---------------------------------------------------------------------------


def engine_status(base: str) -> Dict[str, Any]:
    """The `engine` block of `/v1/engine`.

    A 502 while the engine is restarting is not an error here: it is the state we
    are trying to observe.
    """
    try:
        return http_json(base, "/v1/engine", timeout=10).get("engine", {})
    except (urllib.error.URLError, OSError, ValueError):
        return {}


def wait_down(base: str, generation_before: int, timeout_s: float = 30.0) -> float:
    """Wait until the engine that was just killed is really gone.

    Without this, `wait_ready` answers instantly: for a few hundred milliseconds
    after `taskkill` the supervisor still reports the old engine as ready, so the
    measurement reports a ~0 s restart and then trips over the 502 that follows.
    """
    started = time.perf_counter()
    while time.perf_counter() - started < timeout_s:
        status = engine_status(base)
        if not status:
            return time.perf_counter() - started
        if status.get("state") != "ready":
            return time.perf_counter() - started
        if status.get("generation", 0) > generation_before:
            return time.perf_counter() - started
        time.sleep(0.05)
    raise TimeoutError("engine never went down after the kill")


def wait_ready(base: str, timeout_s: float) -> float:
    """Block until the engine reports ready. Returns seconds waited."""
    started = time.perf_counter()
    while time.perf_counter() - started < timeout_s:
        try:
            status = engine_status(base)
        except (urllib.error.URLError, OSError):
            status = {}
        if status.get("state") == "ready":
            return time.perf_counter() - started
        time.sleep(0.25)
    raise TimeoutError(f"engine did not become ready within {timeout_s:.0f}s")


def resident_mb(pid: Optional[int]) -> Optional[float]:
    """RSS of the engine process. Best effort: None when it cannot be read."""
    if not pid:
        return None
    try:
        import psutil  # type: ignore

        return psutil.Process(pid).memory_info().rss / (1024 * 1024)
    except Exception:
        pass
    proc_status = f"/proc/{pid}/status"
    if os.path.exists(proc_status):
        try:
            with open(proc_status, "r", encoding="utf-8") as fh:
                for line in fh:
                    if line.startswith("VmRSS:"):
                        return int(line.split()[1]) / 1024.0
        except OSError:
            return None
    return None


def kill_pid(pid: int) -> None:
    if os.name == "nt":
        subprocess.run(
            ["taskkill", "/PID", str(pid), "/F"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
    else:
        os.kill(pid, 9)


# ---------------------------------------------------------------------------
# Recovery test
# ---------------------------------------------------------------------------


def measure_recovery(base: str, model: str, session: str) -> Dict[str, Any]:
    """Kill the engine mid-stream, then time the supervisor's recovery.

    A "recovered" result means: the engine came back, and the very next request
    succeeded without any manual intervention.
    """
    status = engine_status(base)
    pid = status.get("pid")
    if not pid:
        raise RuntimeError("engine has no pid (not running?) — cannot test recovery")
    generation_before = status.get("generation", 0)

    killed_at = time.perf_counter()
    kill_pid(int(pid))

    # Measure kill → gone → relaunched → healthy, so the number is the recovery the
    # user experiences, not the time until some stale status line changes.
    down_s = wait_down(base, generation_before)
    ready_after = wait_ready(base, timeout_s=120.0)
    total_s = time.perf_counter() - killed_at
    generation_after = engine_status(base).get("generation", 0)

    # The agent session must survive: the same X-Nexus-Session id is replayed.
    follow_up = stream_once(
        base,
        model,
        "Reply with the single word: recovered",
        session,
        max_tokens=16,
    )

    return {
        "restart_seconds": round(total_s, 2),
        "down_seconds": round(down_s, 2),
        "generation_before": generation_before,
        "generation_after": generation_after,
        "generation_bumped": generation_after > generation_before,
        "follow_up_ok": follow_up.tokens > 0,
        "follow_up_tok_s": round(follow_up.decode_tok_s, 2),
        "total_seconds": round(time.perf_counter() - killed_at, 2),
    }


# ---------------------------------------------------------------------------
# Self-test: proves the harness measures what it claims, with no model
# ---------------------------------------------------------------------------


class _SseHandler(BaseHTTPRequestHandler):
    tokens = 40
    delay = 0.02

    def do_POST(self) -> None:  # noqa: N802 (BaseHTTPRequestHandler API)
        tokens = int(self.headers.get("x-test-tokens", str(self.tokens)))
        delay = float(self.headers.get("x-test-delay", str(self.delay)))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        for i in range(tokens):
            frame = {"choices": [{"delta": {"content": f"t{i} "}, "index": 0}]}
            self.wfile.write(f"data: {json.dumps(frame)}\n\n".encode())
            self.wfile.flush()
            time.sleep(delay)
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()
        self.close_connection = True

    def log_message(self, *_args: Any) -> None:
        pass


def self_test() -> int:
    tokens, delay = 40, 0.02
    server = ThreadingHTTPServer(("127.0.0.1", 0), _SseHandler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        result = stream_once(
            f"http://127.0.0.1:{port}",
            "self-test",
            "hello",
            "self-test",
            max_tokens=tokens,
            extra_headers={"x-test-tokens": str(tokens), "x-test-delay": str(delay)},
        )
    finally:
        server.shutdown()

    expected = 1.0 / delay
    print(f"self-test: {result.tokens} tokens, TTFT {result.ttft_ms:.1f} ms, "
          f"{result.decode_tok_s:.1f} tok/s (expected ~{expected:.0f})")

    problems = []
    if result.tokens != tokens:
        problems.append(f"counted {result.tokens} tokens, expected {tokens}")
    # Allow a wider range on slow CI runners: 0.4x-2.5x of expected.
    if not (0.4 * expected <= result.decode_tok_s <= 2.5 * expected):
        problems.append(
            f"decode rate {result.decode_tok_s:.1f} tok/s is not within 40%-250% of {expected:.0f}"
        )
    if result.ttft_ms < delay * 1000 * 0.3:
        problems.append(f"TTFT {result.ttft_ms:.1f} ms is implausibly low")

    for p in problems:
        print(f"FAIL: {p}", file=sys.stderr)
    if problems:
        return 1
    print("self-test: PASS - timing pipeline is consistent")
    return 0


# ---------------------------------------------------------------------------
# Report
# ---------------------------------------------------------------------------


@dataclass
class Report:
    tier: str
    model: str
    ctx: Optional[int]
    base_url: str
    started_at: str
    host: Dict[str, Any] = field(default_factory=dict)
    engine: Dict[str, Any] = field(default_factory=dict)
    runs: List[Dict[str, Any]] = field(default_factory=list)
    summary: Dict[str, Any] = field(default_factory=dict)
    memory: Optional[Dict[str, Any]] = None
    recovery: Optional[Dict[str, Any]] = None
    assert_tok_s: Optional[float] = None
    passed: Optional[bool] = None


def summarize(runs: List[RunResult]) -> Dict[str, Any]:
    if not runs:
        return {}
    return {
        "ttft_ms_median": round(statistics.median(r.ttft_ms for r in runs), 1),
        "ttft_ms_min": round(min(r.ttft_ms for r in runs), 1),
        "decode_tok_s_median": round(statistics.median(r.decode_tok_s for r in runs), 2),
        "decode_tok_s_min": round(min(r.decode_tok_s for r in runs), 2),
        "decode_tok_s_max": round(max(r.decode_tok_s for r in runs), 2),
        "tokens_per_run": runs[0].tokens,
        "runs": len(runs),
    }


def _utf8_console() -> None:
    """Windows consoles default to cp1252; the report should never die on a dash."""
    for stream in (sys.stdout, sys.stderr):
        reconfigure = getattr(stream, "reconfigure", None)
        if reconfigure is not None:
            try:
                reconfigure(encoding="utf-8", errors="replace")
            except (ValueError, OSError):
                pass


def main(argv: Optional[List[str]] = None) -> int:
    _utf8_console()
    parser = argparse.ArgumentParser(description="Nexus benchmark harness")
    parser.add_argument("--base-url", default=os.environ.get("NEXUS_BASE_URL", DEFAULT_BASE))
    parser.add_argument("--tier", default="unknown", help="label recorded in the report (T0..T3)")
    parser.add_argument("--model", default="gpt-oss-20b")
    parser.add_argument("--ctx", type=int, default=None, help="context to load the engine with")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--max-tokens", type=int, default=256)
    parser.add_argument("--warmup", type=int, default=1, help="unmeasured warm-up requests")
    parser.add_argument("--prompt", default=DEFAULT_PROMPT)
    parser.add_argument("--load", action="store_true", help="load the model through the API first")
    parser.add_argument("--load-timeout", type=float, default=600.0)
    parser.add_argument("--recovery", action="store_true", help="kill the engine and time recovery")
    parser.add_argument("--assert-tok-s", type=float, default=None)
    parser.add_argument("--report", default=None, help="write a JSON report here")
    parser.add_argument("--self-test", action="store_true", help="verify the harness, no model needed")
    args = parser.parse_args(argv)

    if args.self_test:
        return self_test()

    try:
        http_json(args.base_url, "/health", timeout=5)
    except (urllib.error.URLError, OSError) as exc:
        print(
            f"ERROR: no Nexus backend at {args.base_url} ({exc}).\n"
            "       Start it with `nexus serve` and load a model first.",
            file=sys.stderr,
        )
        return 2

    report = Report(
        tier=args.tier,
        model=args.model,
        ctx=args.ctx,
        base_url=args.base_url,
        started_at=time.strftime("%Y-%m-%dT%H:%M:%S"),
        host={
            "platform": platform.platform(),
            "machine": platform.machine(),
            "python": platform.python_version(),
            "cpu_count": os.cpu_count(),
        },
    )

    try:
        if args.load:
            body: Dict[str, Any] = {"model_id": args.model}
            if args.ctx:
                body["ctx"] = args.ctx
            http_json(args.base_url, "/v1/engine/load", body, timeout=60)
            waited = wait_ready(args.base_url, args.load_timeout)
            print(f"engine ready after {waited:.1f}s")
        elif engine_status(args.base_url).get("state") != "ready":
            print("WARNING: engine is not ready; measurements may fail", file=sys.stderr)

        report.engine = {
            k: v
            for k, v in engine_status(args.base_url).items()
            if k in {"state", "model_id", "quant", "ctx", "kv", "pid", "generation", "restarts"}
        }
        print(f"engine: {report.engine}")

        session = f"bench-{int(time.time())}"
        for i in range(args.warmup):
            print(f"warm-up {i + 1}/{args.warmup}…")
            stream_once(args.base_url, args.model, args.prompt, session, args.max_tokens)

        runs: List[RunResult] = []
        for i in range(args.runs):
            result = stream_once(args.base_url, args.model, args.prompt, session, args.max_tokens)
            runs.append(result)
            print(
                f"run {i + 1}/{args.runs}: TTFT {result.ttft_ms:7.1f} ms | "
                f"{result.decode_tok_s:6.2f} tok/s | {result.tokens} tokens"
            )
            time.sleep(0.5)

        report.runs = [asdict(r) for r in runs]
        report.summary = summarize(runs)

        pid = report.engine.get("pid")
        rss = resident_mb(pid)
        if rss is not None:
            report.memory = {"engine_rss_mb": round(rss, 1), "pid": pid}
            print(f"engine RSS: {rss:.0f} MB")

        if args.recovery:
            print("recovery: killing the engine mid-session…")
            report.recovery = measure_recovery(args.base_url, args.model, session)
            print(
                f"recovery: ready in {report.recovery['restart_seconds']}s, "
                f"generation {report.recovery['generation_before']} -> "
                f"{report.recovery['generation_after']}, "
                f"follow-up ok={report.recovery['follow_up_ok']}"
            )

        if args.assert_tok_s is not None:
            report.assert_tok_s = args.assert_tok_s
            measured = report.summary["decode_tok_s_median"]
            ok = measured >= args.assert_tok_s
            report.passed = ok
            verdict = "PASS" if ok else "FAIL"
            print(
                f"\n{verdict}: {measured:.2f} tok/s (median) vs floor "
                f"{args.assert_tok_s:.2f} tok/s"
            )
        else:
            print(f"\nmedian: {report.summary.get('decode_tok_s_median')} tok/s, "
                  f"TTFT {report.summary.get('ttft_ms_median')} ms")

        if args.report:
            os.makedirs(os.path.dirname(os.path.abspath(args.report)), exist_ok=True)
            with open(args.report, "w", encoding="utf-8") as fh:
                json.dump(asdict(report), fh, indent=2)
            print(f"report written to {args.report}")

    except Exception as exc:  # noqa: BLE001 — a benchmark that crashes should say why
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2

    return 0 if report.passed is not False else 1


if __name__ == "__main__":
    sys.exit(main())
