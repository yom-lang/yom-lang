"""Independent F06 (06a-06c) reference corpus checker.

Reference vectors only: this is not a Yom API, runtime or F01 runner input.
All correctness checks are explicit so behavior is preserved under python -O.
"""
import copy
import json
from pathlib import Path
import platform
import re
import struct
import sys
import tempfile

WIDTHS = (16, 32, 64)
ENDIANS = ("le", "be")
BYTEORDER = {"le": "little", "be": "big"}
STRUCT_PREFIX = {"le": "<", "be": ">"}
HEX = re.compile(r"[0-9a-f]*")
INT_MAX = 9223372036854775807


def require(condition, message):
    if not condition:
        raise ValueError(message)


def canonical(value):
    text = json.dumps(value, sort_keys=True, ensure_ascii=False,
                      separators=(",", ":"), allow_nan=False)
    return (text + "\n").encode("utf-8")


def reject_float(text):
    raise ValueError(f"float not allowed: {text}")


def reject_constant(text):
    raise ValueError(f"nonfinite number not allowed: {text}")


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate key: {key}")
        result[key] = value
    return result


def parse_doc(raw, label):
    require(type(raw) is bytes, f"{label}: raw bytes expected")
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise ValueError(f"{label}: invalid UTF-8") from exc
    try:
        doc = json.loads(text, object_pairs_hook=unique,
                         parse_float=reject_float,
                         parse_constant=reject_constant)
    except ValueError as exc:
        raise ValueError(f"{label}: {exc}") from exc
    require(raw == canonical(doc), f"{label}: noncanonical JSON")
    return doc


def load_doc(path):
    return parse_doc(path.read_bytes(), path.name)


def add_case(meta, cid, info):
    require(cid not in meta, f"internal duplicate case ID: {cid}")
    meta[cid] = info


def build_meta():
    meta = {}
    for op in ("read", "write"):
        for width in WIDTHS:
            for endian in ENDIANS:
                for tag, kind in (("smin", "signed-min"),
                                  ("umax", "unsigned-max")):
                    cid = f"06a-{op}-{width}-{endian}-{tag}"
                    add_case(meta, cid, {
                        "family": "06a", "part": "valid", "op": op,
                        "width": width, "endian": endian,
                        "kind": kind, "tag": tag,
                    })
    for endian in ENDIANS:
        cid = f"06a-read-32-{endian}-78563412"
        add_case(meta, cid, {
            "family": "06a", "part": "sample", "op": "read",
            "width": 32, "endian": endian, "kind": "fixed",
            "tag": "78563412",
        })
    for op in ("read", "write"):
        for width in WIDTHS:
            for endian in ENDIANS:
                for label in ("neg1", "2", "widthp1", "intmax"):
                    cid = f"06a-{op}-{width}-{endian}-bounds-{label}"
                    add_case(meta, cid, {
                        "family": "06a", "part": "bounds", "op": op,
                        "width": width, "endian": endian,
                        "kind": "bounds", "label": label,
                    })
    for cid, data_hex in (
        ("06b-file-empty", ""),
        ("06b-file-00ff80", "00ff80"),
        ("06b-file-ascending", bytes(range(256)).hex()),
    ):
        add_case(meta, cid, {
            "family": "06b", "op": "file-roundtrip", "bytes": data_hex,
        })
    for cid, data_hex in (
        ("06c-limit-empty", ""),
        ("06c-limit-exact", "00ff80"),
        ("06c-limit-exceeded", "00ff8001"),
    ):
        add_case(meta, cid, {
            "family": "06c", "op": "read-with-limit", "limit": 3,
            "bytes": data_hex,
        })
    return meta


META = build_meta()
IDS = tuple(sorted(META))
require(len(IDS) == 80, "internal inventory size mismatch")


def require_hex(value, cid, field):
    require(type(value) is str, f"{cid}: {field} is not a string")
    require(len(value) % 2 == 0 and HEX.fullmatch(value) is not None,
            f"{cid}: {field} is not lowercase even-length hex")


def require_int(value, expected, cid, field):
    require(type(value) is int and value == expected,
            f"{cid}: {field} must be {expected}")


def validate_input_case(cid, info, spec):
    require(type(spec) is dict, f"{cid}: input row must be an object")
    family = info["family"]
    if family == "06a":
        op = info["op"]
        keys = {"bytes", "endian", "kind", "offset", "op", "width"}
        if op == "write":
            keys.add("value")
        require(set(spec) == keys, f"{cid}: input keys")
        require(spec["op"] == op, f"{cid}: op")
        require_int(spec["width"], info["width"], cid, "width")
        require(type(spec["endian"]) is str and spec["endian"] == info["endian"],
                f"{cid}: endian")
        require_hex(spec["bytes"], cid, "bytes")
        width_bytes = info["width"] // 8
        if info["part"] == "valid":
            require(spec["kind"] == info["kind"], f"{cid}: kind")
            require_int(spec["offset"], 1, cid, "offset")
            signed = info["tag"] == "smin"
            if signed:
                value = -(1 << (info["width"] - 1))
            else:
                value = (1 << info["width"]) - 1
            if op == "read":
                encoded = value.to_bytes(width_bytes, BYTEORDER[info["endian"]],
                                         signed=signed).hex()
                require(spec["bytes"] == "aa" + encoded, f"{cid}: read bytes")
            else:
                require_int(spec["value"], value, cid, "value")
                require(spec["bytes"] == "aa" * (width_bytes + 1),
                        f"{cid}: write destination")
        elif info["part"] == "sample":
            require(spec["kind"] == "fixed", f"{cid}: kind")
            require_int(spec["offset"], 0, cid, "offset")
            require(spec["bytes"] == "78563412", f"{cid}: sample bytes")
        else:
            require(spec["kind"] == "bounds", f"{cid}: kind")
            offsets = {
                "neg1": -1,
                "2": 2,
                "widthp1": width_bytes + 1,
                "intmax": INT_MAX,
            }
            require_int(spec["offset"], offsets[info["label"]], cid, "offset")
            require(spec["bytes"] == "aa" * (width_bytes + 1),
                    f"{cid}: input bytes")
            if op == "write":
                require_int(spec["value"], 0, cid, "value")
        return
    if family == "06b":
        require(set(spec) == {"bytes", "op"}, f"{cid}: input keys")
        require(spec["op"] == info["op"], f"{cid}: op")
        require_hex(spec["bytes"], cid, "bytes")
        require(spec["bytes"] == info["bytes"], f"{cid}: bytes")
        return
    if family == "06c":
        require(set(spec) == {"bytes", "limit", "op"}, f"{cid}: input keys")
        require(spec["op"] == info["op"], f"{cid}: op")
        require_hex(spec["bytes"], cid, "bytes")
        require(spec["bytes"] == info["bytes"], f"{cid}: bytes")
        require_int(spec["limit"], info["limit"], cid, "limit")
        return
    raise ValueError(f"{cid}: unknown family")


def within_bounds(length, offset, width_bytes):
    if not (0 <= offset <= length):
        return False
    return width_bytes <= length - offset


def format_code(width, signed):
    return {
        (16, True): "h", (16, False): "H",
        (32, True): "i", (32, False): "I",
        (64, True): "q", (64, False): "Q",
    }[(width, signed)]


def write_exact(path, data, chunk=5):
    with open(path, "wb") as handle:
        remaining = memoryview(data)
        while remaining:
            limit = min(chunk, len(remaining))
            written = handle.write(remaining[:limit])
            require(type(written) is int and 0 < written <= limit,
                    "file write made no progress")
            remaining = remaining[written:]


def read_chunks(path, chunk=7):
    result = bytearray()
    with open(path, "rb") as handle:
        while True:
            piece = handle.read(chunk)
            if piece == b"":
                break
            require(isinstance(piece, bytes), "file read returned non-bytes")
            result.extend(piece)
    return bytes(result)


def observe_file_roundtrip(cid, data):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "roundtrip.bin"
        write_exact(path, data)
        require(path.stat().st_size == len(data), f"{cid}: on-disk size")
        require(path.read_bytes() == data, f"{cid}: on-disk bytes")
        observed = read_chunks(path)
    return {"bytes": observed.hex(), "length": len(observed), "status": "ok"}


def observe_limit(cid, data, limit):
    require(type(limit) is int and limit >= 0, f"{cid}: negative limit")
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "limited.bin"
        write_exact(path, data)
        require(path.read_bytes() == data, f"{cid}: on-disk bytes")
        with open(path, "rb") as handle:
            pieces = []
            remaining = limit
            while remaining > 0:
                piece = handle.read(min(remaining, 3))
                if piece == b"":
                    break
                require(isinstance(piece, bytes),
                        f"{cid}: file read returned non-bytes")
                pieces.append(piece)
                remaining -= len(piece)
            if remaining == 0:
                extra = handle.read(1)
                require(isinstance(extra, bytes),
                        f"{cid}: extra read returned non-bytes")
                if extra:
                    return {"bytes": "", "status": "limit"}
            return {"bytes": b"".join(pieces).hex(), "status": "ok"}


def observe(cid, info, spec):
    family = info["family"]
    if family == "06a":
        width_bytes = info["width"] // 8
        data = bytes.fromhex(spec["bytes"])
        offset = spec["offset"]
        if not within_bounds(len(data), offset, width_bytes):
            if info["op"] == "write":
                return {"bytes": data.hex(), "status": "bounds"}
            return {"status": "bounds"}
        signed = info["kind"] == "signed-min"
        prefix = STRUCT_PREFIX[info["endian"]]
        code = format_code(info["width"], signed)
        if info["op"] == "read":
            value = struct.unpack(prefix + code,
                                  data[offset:offset + width_bytes])[0]
            return {"status": "ok", "value": value}
        dest = bytearray(data)
        packed = struct.pack(prefix + code, spec["value"])
        dest[offset:offset + width_bytes] = packed
        return {"bytes": dest.hex(), "status": "ok"}
    if family == "06b":
        return observe_file_roundtrip(cid, bytes.fromhex(spec["bytes"]))
    if family == "06c":
        return observe_limit(cid, bytes.fromhex(spec["bytes"]), spec["limit"])
    raise ValueError(f"{cid}: unknown family")


def validate_envelope(doc, label):
    require(type(doc) is dict and set(doc) == {"version", "cases"},
            f"{label}: top-level keys")
    require(type(doc["version"]) is int and doc["version"] == 1,
            f"{label}: wrong version")
    require(type(doc["cases"]) is dict, f"{label}: cases must be object")
    cases = doc["cases"]
    missing = sorted(set(IDS) - set(cases))
    extra = sorted(set(cases) - set(IDS))
    if missing or extra:
        raise ValueError(
            f"{label}: inventory mismatch; missing={missing}; extra={extra}")
    return cases


def verify(inputs_doc, expected_doc):
    input_cases = validate_envelope(inputs_doc, "inputs")
    expected_cases = validate_envelope(expected_doc, "expected")
    rows = []
    for cid in IDS:
        info = META[cid]
        spec = input_cases[cid]
        validate_input_case(cid, info, spec)
        observed = observe(cid, info, spec)
        expected = expected_cases[cid]
        require(type(expected) is dict, f"{cid}: expected row must be an object")
        expected_text = canonical(expected).decode("utf-8").rstrip("\n")
        observed_text = canonical(observed).decode("utf-8").rstrip("\n")
        require(expected_text == observed_text,
                f"{cid}: expected {expected_text} observed {observed_text}")
        rows.append({"id": cid, "status": "ok"})
    return rows


def expect_rejected(name, action, needles):
    try:
        action()
    except (OSError, KeyError, TypeError, ValueError) as error:
        message = str(error)
        require(all(needle in message for needle in needles),
                f"mutation control {name}: unexpected error {message}")
        return {"id": name, "status": "rejected"}
    raise ValueError(f"mutation control {name}: not rejected")


def mutation_controls(inputs_doc, expected_doc):
    controls = []

    def duplicate_key():
        parse_doc(b'{"cases":{},"cases":{},"version":1}\n',
                  "self-test duplicate")
    controls.append(expect_rejected(
        "duplicate-key", duplicate_key, ("duplicate",)))

    def missing_case():
        mutated = copy.deepcopy(expected_doc)
        del mutated["cases"]["06a-read-16-le-smin"]
        verify(inputs_doc, mutated)
    controls.append(expect_rejected(
        "missing-case", missing_case,
        ("missing", "06a-read-16-le-smin")))

    def wrong_endian_answer():
        cid = "06a-read-32-le-78563412"
        mutated = copy.deepcopy(expected_doc)
        row = mutated["cases"][cid]
        require(type(row) is dict, "internal self-test expected row")
        row["value"] = 2018915346
        verify(inputs_doc, mutated)
    controls.append(expect_rejected(
        "wrong-endian-answer", wrong_endian_answer,
        ("06a-read-32-le-78563412", "observed")))

    def wrong_version():
        mutated = copy.deepcopy(inputs_doc)
        mutated["version"] = 2
        verify(mutated, expected_doc)
    controls.append(expect_rejected(
        "wrong-version", wrong_version, ("version",)))
    return controls


def build_report(rows, controls):
    return {
        "version": 1,
        "corpus": "F06-01",
        "host": {
            "byteorder": sys.byteorder,
            "machine": platform.machine(),
            "platform": sys.platform,
            "python": platform.python_version(),
        },
        "applicability": {
            "allocation_counters": "not applicable: reference oracle",
            "compiler_diagnostics": "not applicable: independent vectors only",
            "injected_io": "not applicable: real temporary binary files only",
            "runtime_guarantees": "not applicable: no Yom runtime or public API",
        },
        "cases": rows,
        "mutation_controls": controls,
    }


def main():
    if len(sys.argv) != 1:
        raise ValueError("no command-line arguments accepted")
    folder = Path(__file__).resolve().parent
    inputs_doc = load_doc(folder / "inputs.json")
    expected_doc = load_doc(folder / "expected.json")
    rows = verify(inputs_doc, expected_doc)
    controls = mutation_controls(inputs_doc, expected_doc)
    sys.stdout.buffer.write(canonical(build_report(rows, controls)))


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, TypeError, ValueError) as error:
        sys.exit(str(error))
