#!/usr/bin/env python3
"""Compare the Rust replay with the solver's SciPy reference on real archives."""
import argparse
from bisect import bisect_right
from collections import Counter
from decimal import Decimal, localcontext
import importlib.util
import json
import math
from pathlib import Path
import random
import struct
import subprocess
import sys

import numpy as np


def reference(solver):
    path = solver / "tools/sample_pevt.py"
    spec = importlib.util.spec_from_file_location("sample_pevt", path)
    module = importlib.util.module_from_spec(spec)
    previous = sys.dont_write_bytecode
    sys.dont_write_bytecode = True
    try:
        spec.loader.exec_module(module)
    finally:
        sys.dont_write_bytecode = previous
    return module


def audit_stiff(ref, sections, meta, events, times, rows):
    """Independently check disagreements using 66-digit Taylor and squaring."""
    blocks = ref.read_blocks(*sections[2])
    definitions = json.loads(sections[3][1].tobytes())
    instances = list(struct.iter_unpack("<III", sections[5][1]))
    flows = list(struct.iter_unpack("<IQQIIqQQ", sections[8][1]))
    n = meta["state_dimension"]
    dtype = np.dtype([("id", "<u4"), ("x", "<f8", (n,)), ("values", "<u4")])
    states = np.frombuffer(sections[6][1], dtype=dtype)["x"]
    event_times = [event[0] for event in events]
    maximum = 0.0

    def matrix_product(a, b):
        columns = list(zip(*b))
        return [[sum((x * y for x, y in zip(row, col) if x and y), Decimal(0)) for col in columns] for row in a]

    with localcontext() as context:
        context.prec = 66
        identity = [[Decimal(i == j) for j in range(n)] for i in range(n)]
        for at, row in zip(times, rows):
            event = events[bisect_right(event_times, at) - 1]
            if event[0] == at:
                instance, x = event[2], states[event[1]]
                state = [[Decimal(float(value))] for value in x]
            else:
                _, _, _, seed, instance, *offset = flows[event[3]]
                x = states[seed]
                mode = definitions[instances[instance][1]]
                a = blocks[mode["state_matrix"]]
                dt = math.ldexp(at - event[0] + ref.t128(*offset), -128)
                norm = np.linalg.norm(a, 1) * abs(dt)
                scale = max(0, math.ceil(math.log2(norm * 32))) if norm else 0
                step = Decimal(dt) / Decimal(2) ** scale
                a = [[Decimal(float(value)) * step for value in col] for col in a]
                term = identity
                exp = identity
                for k in range(1, 65):
                    term = [[value / k for value in line] for line in matrix_product(term, a)]
                    exp = [[i + j for i, j in zip(u, v)] for u, v in zip(exp, term)]
                for _ in range(scale):
                    exp = matrix_product(exp, exp)
                state = matrix_product(exp, [[Decimal(float(value))] for value in x])
            mode = definitions[instances[instance][1]]
            observations = {r["signal_id"]: blocks[r["row_block_id"]][:, 0] for r in mode["observation_rows"]}
            c = [[Decimal(float(value)) for value in observations[s["signal_id"]]] for s in meta["signals"]]
            expected = matrix_product(c, state)
            maximum = max(maximum, max(abs(value - float(x[0])) for value, x in zip(row, expected)))
    return maximum


def check(ref, executable, path, audit):
    sections = ref.read_sections(path)
    meta, events = ref.timeline(sections)
    status = json.loads(sections[9][1].tobytes())
    names = [signal["name"] for signal in meta["signals"]]
    end = events[-1][0]
    rng = random.Random(971)
    ticks = {0, end}
    for index in rng.sample(range(1, len(events) - 1), 180):
        at = events[index][0]
        ticks.update((at - 1, at, min(end, at + 1)))
        ticks.add((events[index][0] + events[index + 1][0]) // 2)
    ticks.update(rng.randrange(end) for _ in range(420))
    if loop := status.get("steady_state_loop"):
        start, stop, period, target = (
            ref.t128(*map(int, loop[key]))
            for key in ("loop_start_t128", "loop_end_t128", "period_t128", "target_end_t128")
        )
        ticks.update((start - 1, start, stop - 1, stop, stop + 1, stop + period - 1,
                      stop + period, stop + period + 1, target - 1, target))
        ticks.update(rng.randrange(stop + 1, target) for _ in range(350))
    ticks = sorted(at for at in ticks if at >= 0)
    requests = "".join(json.dumps(list(map(str, ref.t128_words(at)))) + "\n" for at in ticks)
    result = subprocess.run([executable, "sample", path], input=requests, capture_output=True, text=True, check=True)
    catalog, *rows = [json.loads(line) for line in result.stdout.splitlines()]
    assert catalog["channels"] == names
    ref_samples = ref.sample_ticks(path, names, ticks)
    error = np.abs(np.asarray(rows) - ref_samples)
    max_error = float(error.max())

    def encode(record):
        version, at, microstep, name, kind, value = record
        if kind == "TIME":
            value = list(map(str, value))
        return [version, list(map(str, ref.t128_words(at))), microstep, name, kind, value]

    expected = sorted(map(encode, ref.typed_signals(sections, meta, events)), key=lambda r: (r[0], r[2], r[3]))
    actual = sorted(catalog["digital"], key=lambda r: (r[0], r[2], r[3]))
    assert len(expected) == len(actual)
    for want, got in zip(expected, actual):
        assert want[:5] == got[:5], (want, got)
        assert (math.isclose(want[5], got[5], rel_tol=1e-15) if want[4] == "REAL" else want[5] == got[5]), (want, got)
    result = {"samples": len(ticks), "analog_channels": len(names), "max_abs": max_error,
              "per_channel_max_abs": dict(zip(names, map(float, error.max(axis=0)))),
              "folded": bool(status.get("steady_state_loop")), "digital": dict(Counter(r[4] for r in expected))}
    print(path.parent.parent.name, json.dumps(result, ensure_ascii=False), flush=True)
    if max_error >= 1e-10:
        if audit:
            failed = np.flatnonzero((error >= 1e-10).any(axis=1))
            worst = audit_stiff(ref, sections, meta, events, [ticks[i] for i in failed], [rows[i] for i in failed])
            print(json.dumps({"independent_decimal_samples": len(failed), "rust_vs_decimal_max_abs": worst}))
        row, col = np.unravel_index(error.argmax(), error.shape)
        raise AssertionError(f"{path} {names[col]} at {ref.t128_words(ticks[row])}: Rust {rows[row][col]}, reference {ref_samples[row, col]}; max {max_error}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--solver", required=True, type=Path)
    parser.add_argument("--cases", required=True, type=Path)
    parser.add_argument("--replay", type=Path, default=Path("src-tauri/target/release/replay"))
    parser.add_argument("--audit-stiff", action="store_true", help="Independently recompute all disagreeing times")
    args = parser.parse_args()
    ref = reference(args.solver)
    for case in ("rohm-c006-d-buck", "rohm-c019-dot-phase-shift-full-bridge"):
        check(ref, args.replay.resolve(), args.cases / case / "pulse_v2.5/out.pevt", args.audit_stiff)
