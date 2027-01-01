"""F06-02A executable reference: overlapping copy, modeled growth,
fake binary IO.

Reference vectors only: this is not a Yom API, runtime, ABI or public
semantics, and it selects no production limit or error mapping. All gates
are explicit checks, so behavior is preserved under ``python3 -O``.

Rules modeled here (parent F06 steps 2/3, fixture portion only):

- Copy within one buffer has memmove semantics: the source slice is
  snapshotted before any destination byte is written, so overlapping
  copies do not corrupt bytes the source still needs. All three
  arguments are validated before mutation, in subtraction form
  (``count > length - src``), never by a wrappable end sum.
- Append/reserve use checked growth against the signed 64-bit maximum
  length. Overflow is rejected before any modeled allocation or
  mutation. ``modeled_capacity`` is the requested minimum in this
  model only; no growth factor or exact production capacity is claimed.
  The modeled-maximum buffer is never materialized: its contents are
  the unchanged tag ``modeled-max`` and reserve only assigns the
  modeled capacity integer, so no huge allocation occurs.
- Binary reads/writes go through scripted fake handles only. Short
  reads/writes loop, EOF is distinct from read error, and zero write
  progress is distinct from write error. A failed read publishes no
  partial bytes and an over-limit read publishes none either. A failed
  write reports failure (never success); bytes already written stay in
  the fake sink, because no rollback of a written prefix is promised.
  Exactly one close event is recorded per acquired handle and none
  when opening fails or a negative limit is rejected before opening.
"""
import copy
import json
import platform
import sys

INT_MAX = 9223372036854775807


def require(condition, message):
    if not condition:
        raise ValueError(message)


def canonical(value):
    text = json.dumps(value, sort_keys=True, ensure_ascii=False,
                      separators=(",", ":"), allow_nan=False)
    return (text + "\n").encode("utf-8")


# ---------------------------------------------------------------------------
# Overlapping copy within one buffer
# ---------------------------------------------------------------------------

def copy_within(data, src, dst, count):
    """Copy ``count`` bytes from ``src`` to ``dst`` in ``data`` (memmove)."""
    require(type(src) is int and type(dst) is int and type(count) is int,
            "copy arguments must be ints")
    length = len(data)
    if src < 0 or dst < 0 or count < 0:
        return {"bytes": data.hex(), "status": "bounds"}
    if src > length or dst > length:
        return {"bytes": data.hex(), "status": "bounds"}
    # Subtraction form: neither side can overflow the modeled maximum.
    if count > length - src or count > length - dst:
        return {"bytes": data.hex(), "status": "bounds"}
    piece = bytes(data[src:src + count])
    data[dst:dst + count] = piece
    return {"bytes": data.hex(), "status": "ok"}


# ---------------------------------------------------------------------------
# Modeled append / reserve with checked growth
# ---------------------------------------------------------------------------

class ModeledBuffer:
    """Small materialized buffer, or the unmaterialized modeled maximum."""

    def __init__(self, storage, length, capacity, tag=None):
        self.storage = storage
        self.length = length
        self.capacity = capacity
        self.tag = tag
        self.modeled_allocation_attempts = 0


def modeled_max_buffer():
    return ModeledBuffer(None, INT_MAX, INT_MAX, tag="modeled-max")


def buffer_snapshot(buf, status):
    if buf.storage is None:
        contents = buf.tag
    else:
        require(buf.length == len(buf.storage),
                "materialized buffer length/storage mismatch")
        contents = buf.storage.hex()
    return {
        "contents": contents,
        "length": buf.length,
        "modeled_allocation_attempts": buf.modeled_allocation_attempts,
        "modeled_capacity": buf.capacity,
        "status": status,
    }


def append_bytes(buf, extra):
    require(type(extra) is bytes, "append data must be bytes")
    if len(extra) > INT_MAX - buf.length:
        return buffer_snapshot(buf, "overflow")
    if not extra:
        return buffer_snapshot(buf, "ok")
    require(buf.storage is not None,
            "modeled maximum buffer cannot materialize an append")
    needed = buf.length + len(extra)
    if needed > buf.capacity:
        buf.modeled_allocation_attempts += 1
        buf.capacity = needed
    buf.storage.extend(extra)
    buf.length = len(buf.storage)
    return buffer_snapshot(buf, "ok")


def reserve_bytes(buf, additional):
    require(type(additional) is int, "reserve amount must be an int")
    if additional < 0:
        return buffer_snapshot(buf, "invalid")
    if additional > INT_MAX - buf.length:
        return buffer_snapshot(buf, "overflow")
    needed = buf.length + additional
    if needed > buf.capacity:
        # Modeled capacity only: assigning this integer performs no
        # allocation of that size, even when needed is INT_MAX.
        buf.modeled_allocation_attempts += 1
        buf.capacity = needed
    return buffer_snapshot(buf, "ok")


# ---------------------------------------------------------------------------
# Scripted fake binary handles
# ---------------------------------------------------------------------------

class FakeIOError(Exception):
    pass


class FakeHandle:
    def __init__(self, factory, mode):
        self.factory = factory
        self.mode = mode
        self.read_position = 0
        self.read_attempts = 0
        self.write_attempts = 0
        self.sink = bytearray()

    def read(self, request):
        require(type(request) is int and request > 0,
                "read request must be a positive int")
        self.read_attempts += 1
        script = self.factory
        if script.read_error_on_attempt == self.read_attempts:
            script.trace.append({
                "op": "read", "request": request, "result": "",
                "status": "error",
            })
            raise FakeIOError("scripted read failure")
        data = script.read_data
        if self.read_position >= len(data):
            script.trace.append({
                "op": "read", "request": request, "result": "",
                "status": "eof",
            })
            return b""
        index = self.read_attempts - 1
        if index < len(script.read_chunk_caps):
            cap = script.read_chunk_caps[index]
        else:
            cap = request
        amount = min(request, cap, len(data) - self.read_position)
        piece = data[self.read_position:self.read_position + amount]
        self.read_position += amount
        script.trace.append({
            "op": "read", "request": request, "result": piece.hex(),
            "status": "ok",
        })
        return piece

    def write(self, data):
        self.write_attempts += 1
        script = self.factory
        index = self.write_attempts - 1
        if index < len(script.write_progress):
            progress = script.write_progress[index]
        else:
            progress = len(data)
        if progress == "error":
            script.trace.append({
                "attempt": data.hex(), "op": "write", "status": "error",
                "written": "",
            })
            raise FakeIOError("scripted write failure")
        amount = min(progress, len(data))
        written = bytes(data[:amount])
        self.sink.extend(written)
        status = "zero-progress" if amount == 0 else "ok"
        script.trace.append({
            "attempt": data.hex(), "op": "write", "status": status,
            "written": written.hex(),
        })
        return amount

    def close(self):
        self.factory.trace.append({"op": "close", "status": "ok"})


class FakeScript:
    """One scripted fake file per case; records the exact event trace."""

    def __init__(self, read_data=b"", read_chunk_caps=(),
                 read_error_on_attempt=None, write_progress=(),
                 open_fails=False):
        for cap in read_chunk_caps:
            require(type(cap) is int and cap > 0,
                    "read chunk caps must be positive ints")
        for progress in write_progress:
            require(progress == "error"
                    or (type(progress) is int and progress >= 0),
                    "write progress must be a count or 'error'")
        self.read_data = read_data
        self.read_chunk_caps = tuple(read_chunk_caps)
        self.read_error_on_attempt = read_error_on_attempt
        self.write_progress = tuple(write_progress)
        self.open_fails = open_fails
        self.trace = []
        self.open_attempts = 0
        self.handle = None

    def open_binary(self, mode):
        require(mode in ("read", "write"), "fake open mode")
        self.open_attempts += 1
        if self.open_fails:
            self.trace.append({"op": "open", "status": "error"})
            raise FakeIOError("scripted open failure")
        self.handle = FakeHandle(self, mode)
        self.trace.append({"op": "open", "status": "ok"})
        return self.handle


def read_with_limit(factory, limit):
    if type(limit) is not int or limit < 0:
        # Rejected before opening: no open attempt, no close.
        return {"events": [], "published": "", "status": "invalid-limit"}
    try:
        handle = factory.open_binary("read")
    except FakeIOError:
        return {
            "events": list(factory.trace), "published": "",
            "status": "open-error",
        }
    published = bytearray()
    outcome = "ok"
    try:
        remaining = limit
        while True:
            if remaining == 0:
                # Probe one extra byte: EOF means exact fit, a byte
                # means over limit. Neither publishes partial data.
                piece = handle.read(1)
                if piece:
                    outcome = "limit"
                    published = bytearray()
                break
            piece = handle.read(remaining)
            if not piece:
                break
            require(len(piece) <= remaining,
                    "fake read returned more than requested")
            published.extend(piece)
            remaining -= len(piece)
    except FakeIOError:
        outcome = "read-error"
        published = bytearray()
    finally:
        handle.close()
    return {
        "events": list(factory.trace), "published": published.hex(),
        "status": outcome,
    }


def write_all(factory, data):
    require(type(data) is bytes, "write data must be bytes")
    try:
        handle = factory.open_binary("write")
    except FakeIOError:
        return {
            "events": list(factory.trace), "sink": "",
            "status": "open-error",
        }
    outcome = "ok"
    try:
        offset = 0
        while offset < len(data):
            try:
                written = handle.write(data[offset:])
            except FakeIOError:
                outcome = "write-error"
                break
            if written == 0:
                outcome = "zero-progress"
                break
            require(0 < written <= len(data) - offset,
                    "fake write returned an impossible count")
            offset += written
    finally:
        handle.close()
    return {
        "events": list(factory.trace), "sink": handle.sink.hex(),
        "status": outcome,
    }


# ---------------------------------------------------------------------------
# Independent expected outcomes (hand-written literals, never computed
# by the operations above; inputs are listed separately in run_cases).
# ---------------------------------------------------------------------------

EXPECTED = {
    "copy-backward-overlap": {"bytes": "01020303", "status": "ok"},
    "copy-dst-end-overflow": {"bytes": "00010203", "status": "bounds"},
    "copy-empty-at-end": {"bytes": "00010203", "status": "ok"},
    "copy-forward-overlap": {"bytes": "00000102", "status": "ok"},
    "copy-huge-count": {"bytes": "00010203", "status": "bounds"},
    "copy-negative-count": {"bytes": "00010203", "status": "bounds"},
    "copy-negative-dst": {"bytes": "00010203", "status": "bounds"},
    "copy-negative-src": {"bytes": "00010203", "status": "bounds"},
    "copy-self-full": {"bytes": "00010203", "status": "ok"},
    "copy-src-end-overflow": {"bytes": "00010203", "status": "bounds"},
    "growth-append-at-max-overflow": {
        "contents": "modeled-max",
        "length": 9223372036854775807,
        "modeled_allocation_attempts": 0,
        "modeled_capacity": 9223372036854775807,
        "status": "overflow",
    },
    "growth-append-small": {
        "contents": "010203",
        "length": 3,
        "modeled_allocation_attempts": 1,
        "modeled_capacity": 3,
        "status": "ok",
    },
    "growth-reserve-at-max-overflow": {
        "contents": "modeled-max",
        "length": 9223372036854775807,
        "modeled_allocation_attempts": 0,
        "modeled_capacity": 9223372036854775807,
        "status": "overflow",
    },
    "growth-reserve-exact-max-modeled": {
        "contents": "0102",
        "length": 2,
        "modeled_allocation_attempts": 1,
        "modeled_capacity": 9223372036854775807,
        "status": "ok",
    },
    "growth-reserve-small": {
        "contents": "0102",
        "length": 2,
        "modeled_allocation_attempts": 1,
        "modeled_capacity": 5,
        "status": "ok",
    },
    "io-open-failure-read": {
        "events": [{"op": "open", "status": "error"}],
        "published": "",
        "status": "open-error",
    },
    "io-open-failure-write": {
        "events": [{"op": "open", "status": "error"}],
        "sink": "",
        "status": "open-error",
    },
    "io-read-empty-limit3": {
        "events": [
            {"op": "open", "status": "ok"},
            {"op": "read", "request": 3, "result": "", "status": "eof"},
            {"op": "close", "status": "ok"},
        ],
        "published": "",
        "status": "ok",
    },
    "io-read-error-after-one-byte": {
        "events": [
            {"op": "open", "status": "ok"},
            {"op": "read", "request": 3, "result": "00", "status": "ok"},
            {"op": "read", "request": 2, "result": "", "status": "error"},
            {"op": "close", "status": "ok"},
        ],
        "published": "",
        "status": "read-error",
    },
    "io-read-negative-limit": {
        "events": [],
        "published": "",
        "status": "invalid-limit",
    },
    "io-read-over-limit": {
        "events": [
            {"op": "open", "status": "ok"},
            {"op": "read", "request": 3, "result": "00ff80",
             "status": "ok"},
            {"op": "read", "request": 1, "result": "01", "status": "ok"},
            {"op": "close", "status": "ok"},
        ],
        "published": "",
        "status": "limit",
    },
    "io-read-split-1-2-eof": {
        "events": [
            {"op": "open", "status": "ok"},
            {"op": "read", "request": 3, "result": "00", "status": "ok"},
            {"op": "read", "request": 2, "result": "ff80", "status": "ok"},
            {"op": "read", "request": 1, "result": "", "status": "eof"},
            {"op": "close", "status": "ok"},
        ],
        "published": "00ff80",
        "status": "ok",
    },
    "io-write-error-after-one-byte": {
        "events": [
            {"op": "open", "status": "ok"},
            {"attempt": "00ff80", "op": "write", "status": "ok",
             "written": "00"},
            {"attempt": "ff80", "op": "write", "status": "error",
             "written": ""},
            {"op": "close", "status": "ok"},
        ],
        "sink": "00",
        "status": "write-error",
    },
    "io-write-progress-1-2": {
        "events": [
            {"op": "open", "status": "ok"},
            {"attempt": "00ff80", "op": "write", "status": "ok",
             "written": "00"},
            {"attempt": "ff80", "op": "write", "status": "ok",
             "written": "ff80"},
            {"op": "close", "status": "ok"},
        ],
        "sink": "00ff80",
        "status": "ok",
    },
    "io-write-zero-progress": {
        "events": [
            {"op": "open", "status": "ok"},
            {"attempt": "00ff80", "op": "write",
             "status": "zero-progress", "written": ""},
            {"op": "close", "status": "ok"},
        ],
        "sink": "",
        "status": "zero-progress",
    },
}

EXPECTED_PAIRS = tuple(sorted(EXPECTED.items()))
require(len(EXPECTED_PAIRS) == 25, "internal expected inventory size mismatch")


# ---------------------------------------------------------------------------
# Case runners (separate input constants)
# ---------------------------------------------------------------------------

def run_copy_cases():
    specs = [
        ("copy-forward-overlap", 0, 1, 3),
        ("copy-backward-overlap", 1, 0, 3),
        ("copy-self-full", 0, 0, 4),
        ("copy-empty-at-end", 4, 4, 0),
        ("copy-negative-src", -1, 0, 1),
        ("copy-negative-dst", 0, -1, 1),
        ("copy-negative-count", 0, 0, -1),
        ("copy-src-end-overflow", 2, 0, 3),
        ("copy-dst-end-overflow", 0, 2, 3),
        ("copy-huge-count", 1, 1, INT_MAX),
    ]
    results = []
    for cid, src, dst, count in specs:
        data = bytearray.fromhex("00010203")
        results.append((cid, copy_within(data, src, dst, count)))
    return results


def run_growth_cases():
    results = []

    buf = ModeledBuffer(bytearray.fromhex("0102"), 2, 2)
    results.append(("growth-append-small",
                    append_bytes(buf, bytes.fromhex("03"))))

    buf = ModeledBuffer(bytearray.fromhex("0102"), 2, 2)
    results.append(("growth-reserve-small", reserve_bytes(buf, 3)))

    buf = modeled_max_buffer()
    results.append(("growth-append-at-max-overflow",
                    append_bytes(buf, bytes.fromhex("03"))))

    buf = modeled_max_buffer()
    results.append(("growth-reserve-at-max-overflow",
                    reserve_bytes(buf, 1)))

    buf = ModeledBuffer(bytearray.fromhex("0102"), 2, 2)
    results.append(("growth-reserve-exact-max-modeled",
                    reserve_bytes(buf, INT_MAX - 2)))
    return results


def run_io_cases():
    results = []

    factory = FakeScript(read_data=b"")
    results.append(("io-read-empty-limit3", read_with_limit(factory, 3)))

    factory = FakeScript(read_data=bytes.fromhex("00ff80"),
                         read_chunk_caps=(1, 2))
    results.append(("io-read-split-1-2-eof", read_with_limit(factory, 3)))

    factory = FakeScript(read_data=bytes.fromhex("00ff8001"))
    results.append(("io-read-over-limit", read_with_limit(factory, 3)))

    factory = FakeScript(read_data=bytes.fromhex("00ff80"))
    results.append(("io-read-negative-limit", read_with_limit(factory, -1)))

    factory = FakeScript(read_data=bytes.fromhex("00ff80"), open_fails=True)
    results.append(("io-open-failure-read", read_with_limit(factory, 3)))

    factory = FakeScript(open_fails=True)
    results.append(("io-open-failure-write",
                    write_all(factory, bytes.fromhex("00ff80"))))

    factory = FakeScript(read_data=bytes.fromhex("00ff80"),
                         read_chunk_caps=(1,), read_error_on_attempt=2)
    results.append(("io-read-error-after-one-byte",
                    read_with_limit(factory, 3)))

    factory = FakeScript(write_progress=(1, 2))
    results.append(("io-write-progress-1-2",
                    write_all(factory, bytes.fromhex("00ff80"))))

    factory = FakeScript(write_progress=(1, "error"))
    results.append(("io-write-error-after-one-byte",
                    write_all(factory, bytes.fromhex("00ff80"))))

    factory = FakeScript(write_progress=(0,))
    results.append(("io-write-zero-progress",
                    write_all(factory, bytes.fromhex("00ff80"))))
    return results


def run_cases():
    return run_copy_cases() + run_growth_cases() + run_io_cases()


# ---------------------------------------------------------------------------
# Verification and mutation controls
# ---------------------------------------------------------------------------

def index_pairs(pairs, label):
    index = {}
    for cid, payload in pairs:
        require(type(cid) is str, f"{label}: case ID must be a string")
        require(cid not in index, f"{label}: duplicate case ID {cid}")
        index[cid] = payload
    return index


def verify_pairs(observed_pairs, expected_pairs):
    observed = index_pairs(observed_pairs, "observed")
    expected = index_pairs(expected_pairs, "expected")
    missing = sorted(set(expected) - set(observed))
    extra = sorted(set(observed) - set(expected))
    if missing or extra:
        raise ValueError(
            f"inventory mismatch; missing={missing}; extra={extra}")
    rows = []
    for cid in sorted(expected):
        expected_text = canonical(expected[cid]).decode("utf-8").rstrip("\n")
        observed_text = canonical(observed[cid]).decode("utf-8").rstrip("\n")
        require(expected_text == observed_text,
                f"{cid}: expected {expected_text} observed {observed_text}")
        rows.append({"id": cid, "status": "ok"})
    return rows


def expect_rejected(name, action, needles):
    try:
        action()
    except (KeyError, TypeError, ValueError) as error:
        message = str(error)
        require(all(needle in message for needle in needles),
                f"mutation control {name}: unexpected error {message}")
        return {"id": name, "status": "rejected"}
    raise ValueError(f"mutation control {name}: not rejected")


def mutation_controls(observed_pairs):
    controls = []

    def duplicate_case():
        pairs = list(EXPECTED_PAIRS)
        pairs.append(("copy-forward-overlap",
                      {"bytes": "00010203", "status": "ok"}))
        verify_pairs(observed_pairs, pairs)
    controls.append(expect_rejected(
        "duplicate-case", duplicate_case,
        ("duplicate", "copy-forward-overlap")))

    def missing_case():
        mutated = copy.deepcopy(EXPECTED)
        del mutated["copy-forward-overlap"]
        verify_pairs(observed_pairs, list(mutated.items()))
    controls.append(expect_rejected(
        "missing-case", missing_case,
        ("missing", "copy-forward-overlap")))

    def extra_case():
        mutated = copy.deepcopy(EXPECTED)
        mutated["unexpected-case"] = {"status": "ok"}
        verify_pairs(observed_pairs, list(mutated.items()))
    controls.append(expect_rejected(
        "extra-case", extra_case, ("extra", "unexpected-case")))

    def corrupt_overlap_result():
        mutated = copy.deepcopy(EXPECTED)
        # The result of a naive forward byte-by-byte overlap copy.
        mutated["copy-forward-overlap"]["bytes"] = "00000000"
        verify_pairs(observed_pairs, list(mutated.items()))
    controls.append(expect_rejected(
        "corrupt-overlap-result", corrupt_overlap_result,
        ("copy-forward-overlap", "expected")))

    def false_write_success():
        mutated = copy.deepcopy(EXPECTED)
        mutated["io-write-error-after-one-byte"]["status"] = "ok"
        verify_pairs(observed_pairs, list(mutated.items()))
    controls.append(expect_rejected(
        "false-write-success", false_write_success,
        ("io-write-error-after-one-byte", "expected")))

    def missing_close():
        mutated = copy.deepcopy(EXPECTED)
        events = mutated["io-read-empty-limit3"]["events"]
        mutated["io-read-empty-limit3"]["events"] = events[:-1]
        verify_pairs(observed_pairs, list(mutated.items()))
    controls.append(expect_rejected(
        "missing-close", missing_close,
        ("io-read-empty-limit3", "expected")))

    def double_close():
        mutated = copy.deepcopy(EXPECTED)
        events = mutated["io-read-empty-limit3"]["events"]
        events.append({"op": "close", "status": "ok"})
        verify_pairs(observed_pairs, list(mutated.items()))
    controls.append(expect_rejected(
        "double-close", double_close,
        ("io-read-empty-limit3", "expected")))
    return controls


def build_report(rows, controls):
    return {
        "version": 1,
        "corpus": "F06-02A",
        "host": {
            "byteorder": sys.byteorder,
            "machine": platform.machine(),
            "platform": sys.platform,
            "python": platform.python_version(),
        },
        "applicability": {
            "allocation_counters":
                "not applicable: modeled allocation attempts only, "
                "no production counters",
            "compiler_diagnostics":
                "not applicable: executable reference only",
            "modeled_capacity":
                "requested minimum in this model only; no growth factor "
                "or exact production capacity policy",
            "os_fault_injection":
                "not applicable: scripted fake handles only, "
                "no real OS fault injection",
            "production_limits":
                "not applicable: limit 3 is a fixture parameter, "
                "not a production limit selection",
            "public_error_mapping":
                "not applicable: reference status strings only",
            "runtime_guarantees":
                "not applicable: no Yom runtime, ABI or public API",
            "temporary_files":
                "not applicable: in-memory fake handles only",
        },
        "cases": rows,
        "mutation_controls": controls,
    }


def main():
    if len(sys.argv) != 1:
        raise ValueError("no command-line arguments accepted")
    observed_pairs = run_cases()
    rows = verify_pairs(observed_pairs, EXPECTED_PAIRS)
    controls = mutation_controls(observed_pairs)
    sys.stdout.buffer.write(canonical(build_report(rows, controls)))


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, TypeError, ValueError) as error:
        sys.exit(str(error))
