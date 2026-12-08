#!/usr/bin/env python3
"""Engine-only warm-session benchmark for the pinned local rtex 0.0.9 CLI.

Run from the repository root: python3 fixtures/bench-live.py [--samples 25]
This measures stdin-send to a matching ParagraphUpdate, not GPUI or visible latency.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import plistlib
import selectors
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RTEX = next(
    (
        path
        for path in (
            ROOT / ".lustrine-tools/rtex/bin/rtex",
            ROOT / ".lustrine-tools/realtime-tex/target/release/rtex",
            ROOT / "target/realtime-tex/target/release/rtex",
        )
        if path.is_file()
    ),
    ROOT / ".lustrine-tools/realtime-tex/target/release/rtex",
)
FIXTURE = ROOT / "fixtures/first-typesetting.tex"
MATCH_OLD = "careful"
MATCH_NEW = "precise"
EVENT_TIMEOUT = 90.0
SHUTDOWN_TIMEOUT = 5.0


class Protocol:
    def __init__(self, process: subprocess.Popen[bytes]):
        self.process = process
        self.selector = selectors.DefaultSelector()
        assert process.stdout is not None
        self.stdout = process.stdout
        self.selector.register(self.stdout, selectors.EVENT_READ)
        self.buffer = bytearray()
        self.pending: list[dict] = []

    def send(self, value: dict) -> float:
        assert self.process.stdin is not None
        payload = (json.dumps(value, separators=(",", ":")) + "\n").encode()
        started = time.perf_counter_ns()
        self.process.stdin.write(payload)
        self.process.stdin.flush()
        return started

    def read(self, timeout: float) -> dict:
        deadline = time.monotonic() + timeout
        while True:
            newline = self.buffer.find(b"\n")
            if newline >= 0:
                line = bytes(self.buffer[:newline])
                del self.buffer[: newline + 1]
                try:
                    return json.loads(line)
                except (UnicodeDecodeError, json.JSONDecodeError) as error:
                    raise RuntimeError(
                        f"invalid rtex JSON line: {line[:500]!r}"
                    ) from error
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("timed out waiting for rtex protocol output")
            ready = self.selector.select(min(remaining, 0.25))
            if not ready:
                if self.process.poll() is not None:
                    raise RuntimeError(
                        f"rtex exited with status {self.process.returncode}"
                    )
                continue
            chunk = os.read(self.stdout.fileno(), 65536)
            if not chunk:
                raise RuntimeError(f"rtex closed stdout (status {self.process.poll()})")
            self.buffer.extend(chunk)

    def reply(self, name: str, timeout: float = EVENT_TIMEOUT) -> dict:
        deadline = time.monotonic() + timeout
        while True:
            item = self.read(max(0.001, deadline - time.monotonic()))
            if item.get("reply") == name:
                return item
            if item.get("reply") == "error":
                raise RuntimeError(f"rtex command failed: {item}")
            self.pending.append(item)

    def event(self, predicate, timeout: float = EVENT_TIMEOUT) -> dict:
        for index, item in enumerate(self.pending):
            if predicate(item):
                return self.pending.pop(index)
        deadline = time.monotonic() + timeout
        while True:
            item = self.read(max(0.001, deadline - time.monotonic()))
            if predicate(item):
                return item
            self.pending.append(item)


def require_authoritative_layout(protocol: Protocol, revision: int | None) -> dict:
    def authoritative(item: dict) -> bool:
        if item.get("event") != "LayoutUpdate":
            return False
        versions = item.get("versions", {})
        if revision is not None and versions.get("source_revision") != revision:
            return False
        return (
            item.get("compile", {}).get("state") == "Ok"
            and item.get("convergence", {}).get("state") == "Converged"
            and item.get("pages_total", 0) > 0
            and len(item.get("pages_changed", [])) == item.get("pages_total")
            and all(page.get("exact") is True for page in item.get("pages_changed", []))
        )

    return protocol.event(authoritative)


def percentile95(values: list[float]) -> float:
    ordered = sorted(values)
    return ordered[max(0, (95 * len(ordered) + 99) // 100 - 1)]


def macos_version() -> str:
    try:
        with open("/System/Library/CoreServices/SystemVersion.plist", "rb") as stream:
            return plistlib.load(stream).get("ProductVersion", "unknown")
    except (OSError, plistlib.InvalidFileException):
        return "unknown"


def stop_child(process: subprocess.Popen[bytes]) -> None:
    if process.poll() is not None:
        return
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    try:
        process.wait(timeout=SHUTDOWN_TIMEOUT)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        try:
            process.wait(timeout=SHUTDOWN_TIMEOUT)
        except subprocess.TimeoutExpired as error:
            raise RuntimeError(
                "could not reap rtex process group after SIGKILL"
            ) from error


def run(samples: int) -> int:
    if not RTEX.is_file() or not os.access(RTEX, os.X_OK):
        raise RuntimeError(f"expected executable local rtex 0.0.9 at {RTEX}")
    if not FIXTURE.is_file():
        raise RuntimeError(f"fixture missing: {FIXTURE}")
    if len(MATCH_OLD) != len(MATCH_NEW):
        raise RuntimeError("benchmark replacement words must have equal length")

    source = FIXTURE.read_text(encoding="utf-8")
    if source.count(MATCH_OLD) != 1:
        raise RuntimeError(f"expected exactly one {MATCH_OLD!r} in fixture")

    child = None
    with tempfile.TemporaryDirectory(prefix="lustrine-bench-live-") as temporary:
        private = Path(temporary)
        project = private / "project"
        project.mkdir()
        (project / "main.tex").write_text(source, encoding="utf-8")

        tex_config = private / "texmf-config"
        tex_config.mkdir()
        (tex_config / "texmf.cnf").write_text("shell_escape = f\n", encoding="ascii")
        environment = os.environ.copy()
        environment["TMPDIR"] = str(private)
        environment["TEXMFCNF"] = str(tex_config) + os.pathsep
        environment.pop("RTEX_DEBUG_DIR", None)
        shell_escape = subprocess.run(
            ["kpsewhich", "-var-value=shell_escape"],
            env=environment,
            check=True,
            capture_output=True,
            text=True,
            timeout=10,
        ).stdout.strip()
        if shell_escape != "f":
            raise RuntimeError(
                f"private TeX config did not enforce shell_escape=f (got {shell_escape!r})"
            )
        stderr_path = private / "rtex.stderr"
        with stderr_path.open("wb") as stderr:
            child = subprocess.Popen(
                [str(RTEX), "serve", "--project", str(project), "--main", "main.tex"],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=stderr,
                cwd=private,
                env=environment,
                start_new_session=True,
                bufsize=0,
            )
            protocol = Protocol(child)
            qualifying: list[dict] = []
            missed_routes: list[str] = []
            try:
                initial = require_authoritative_layout(protocol, None)
                initial_revision = initial["versions"]["source_revision"]
                # This fixture is eligible for the fast path only after the actual layout probes it.
                text = source
                old_offset = text.index(MATCH_OLD)
                for index in range(samples):
                    old, new = (
                        (MATCH_OLD, MATCH_NEW)
                        if index % 2 == 0
                        else (MATCH_NEW, MATCH_OLD)
                    )
                    start = old_offset
                    command_started = protocol.send(
                        {
                            "cmd": "edit",
                            "path": "main.tex",
                            "start": start,
                            "end": start + len(old.encode("utf-8")),
                            "text": new,
                        }
                    )
                    reply = protocol.reply("edit")
                    result = reply.get("result", {})
                    edit_id = result.get("edit_id")
                    revision = result.get("source_revision")
                    route = result.get("routed", "unknown")
                    if not isinstance(edit_id, int) or not isinstance(revision, int):
                        raise TypeError(
                            f"edit reply lacks edit_id/source_revision: {reply}"
                        )

                    def matching_update(
                        item: dict,
                        expected_edit_id: int = edit_id,
                        expected_revision: int = revision,
                    ) -> bool:
                        return (
                            item.get("event") == "ParagraphUpdate"
                            and item.get("edit_id") == expected_edit_id
                            and item.get("versions", {}).get("source_revision")
                            == expected_revision
                        )

                    if route == "fast":
                        update = protocol.event(matching_update)
                        received = time.perf_counter_ns()
                        if update.get("status") == "ok":
                            qualifying.append(
                                {
                                    "edit_id": edit_id,
                                    "source_revision": revision,
                                    "host_ms": (received - command_started) / 1_000_000,
                                    "engine_ms": update.get("timing", {}).get(
                                        "total_us", 0
                                    )
                                    / 1000,
                                }
                            )
                        else:
                            missed_routes.append(
                                f"edit_id={edit_id} source_revision={revision} route={route} status={update.get('status')}"
                            )
                    else:
                        missed_routes.append(
                            f"edit_id={edit_id} source_revision={revision} route={route} (not timed)"
                        )

                    text = text[:start] + new + text[start + len(old) :]
                    protocol.send({"cmd": "request_layout"})
                    protocol.reply("request_layout")
                    layout = require_authoritative_layout(protocol, revision)
                    # Confirm the fixture is still one page and exact after each measured edit.
                    if layout.get("pages_total") != initial.get("pages_total"):
                        raise RuntimeError("benchmark edit changed page count")

                wall = [sample["host_ms"] for sample in qualifying]
                engine = [sample["engine_ms"] for sample in qualifying]
                uname = platform.uname()
                cpu_model = subprocess.run(
                    ["sysctl", "-n", "machdep.cpu.brand_string"],
                    check=True,
                    capture_output=True,
                    text=True,
                    timeout=5,
                ).stdout.strip()
                print(
                    f"rtex: {subprocess.run([str(RTEX), '--version'], check=True, capture_output=True, text=True, timeout=5).stdout.strip()}"
                )
                print(
                    f"rtex source: {subprocess.run(['git', '-C', str(ROOT / 'target/realtime-tex'), 'rev-parse', 'HEAD'], check=True, capture_output=True, text=True, timeout=5).stdout.strip()}"
                )
                print(
                    f"platform: {platform.system()} {macos_version()} / {uname.machine}; CPU={cpu_model}; logical_cpu_count={os.cpu_count()}"
                )
                print(
                    f"TeX: {subprocess.run(['lualatex', '--version'], check=True, capture_output=True, text=True, timeout=5).stdout.splitlines()[0]}; shell_escape=f (private TEXMFCNF)"
                )
                print(
                    f"fixture: fixtures/first-typesetting.tex; edit: {MATCH_OLD!r} <-> {MATCH_NEW!r} (equal byte length); warmed persistent serve session"
                )
                print(
                    "measurement: input write/flush to matching ParagraphUpdate receive; separately event timing.total_us; not GPUI/end-to-end"
                )
                print(
                    f"initial layout: source_revision={initial_revision}, pages={initial['pages_total']}, exact/converged=True"
                )
                print(
                    f"requested={samples}; qualifying={len(qualifying)}; missed/non-qualifying routes={len(missed_routes)}"
                )
                if wall:
                    print(
                        f"send-to-ParagraphUpdate: median={statistics.median(wall):.3f} ms p95={percentile95(wall):.3f} ms (n={len(wall)})"
                    )
                    print(
                        f"event timing.total_us: median={statistics.median(engine):.3f} ms p95={percentile95(engine):.3f} ms (same n={len(engine)})"
                    )
                else:
                    print("no qualifying timing samples; median/p95 unavailable")
                for route in missed_routes:
                    print(f"missed: {route}")
                print(
                    f"process cleanup: SIGTERM then SIGKILL after {SHUTDOWN_TIMEOUT:.0f}s; per-event timeout={EVENT_TIMEOUT:.0f}s; private temporary project removed"
                )
                return 0 if len(qualifying) == samples else 2
            finally:
                try:
                    protocol.send({"cmd": "quit"})
                except (BrokenPipeError, OSError):
                    pass
                stop_child(child)
                protocol.selector.close()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--samples",
        type=int,
        default=25,
        help="number of measured alternating edits (default: 25)",
    )
    args = parser.parse_args()
    if not 1 <= args.samples <= 1000:
        parser.error("--samples must be between 1 and 1000")
    try:
        return run(args.samples)
    except (OSError, RuntimeError, TimeoutError, subprocess.SubprocessError) as error:
        print(f"bench-live: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
