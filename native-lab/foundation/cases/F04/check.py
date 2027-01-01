"""Independent F04-02A executable integer range and boundary oracle.

Reference only: this is not a production conversion implementation and
adopts no width policy. Expected outcomes come from decimal interval
comparisons alone; a separate signed/width bit-length rule cross-checks
representability. All correctness checks are explicit, so behavior is
preserved under python -O.
"""
import copy
import json
import platform
import sys

# Section 5 order from conversions.md: sources outer, destinations inner,
# values ascending within each ordered pair.
TYPES = ("i8", "i16", "i32", "i64", "int", "u8", "u16", "u32", "u64", "usize")
PAIRS = tuple((src, dst) for src in TYPES for dst in TYPES)

# Explicit independent decimal interval table transcribed from section 2.3.
DECIMAL_RANGES_TEXT = {
    "i8": ("-128", "127"),
    "i16": ("-32768", "32767"),
    "i32": ("-2147483648", "2147483647"),
    "i64": ("-9223372036854775808", "9223372036854775807"),
    "int": ("-9223372036854775808", "9223372036854775807"),
    "u8": ("0", "255"),
    "u16": ("0", "65535"),
    "u32": ("0", "4294967295"),
    "u64": ("0", "18446744073709551615"),
    "usize": ("0", "18446744073709551615"),
}
RANGES = {name: (int(lo_text), int(hi_text))
          for name, (lo_text, hi_text) in DECIMAL_RANGES_TEXT.items()}

# Separate signed/width table for the independent cross-check only:
# type -> (signed, width). int is signed 64; usize is unsigned 64 on the
# proposed described targets.
TYPE_INFO = {
    "i8": (True, 8),
    "i16": (True, 16),
    "i32": (True, 32),
    "i64": (True, 64),
    "int": (True, 64),
    "u8": (False, 8),
    "u16": (False, 16),
    "u32": (False, 32),
    "u64": (False, 64),
    "usize": (False, 64),
}

EXPECTED_TOTAL_PAIRS = 41
EXPECTED_CHECKED_PAIRS = 59

# Explicit named anchors, kept apart from the generated expected table.
NAMED_INT_TO_U8 = (
    {"id": "int:u8:-1", "outcome": "Err", "result": "OutOfRange"},
    {"id": "int:u8:255", "outcome": "Ok", "result": "255"},
    {"id": "int:u8:256", "outcome": "Err", "result": "OutOfRange"},
)
BYTE_EXAMPLE_VALUES = (0, 1, 127, 128, 255)
BYTE_EXAMPLE_HEX = "00017f80ff"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def canonical(value):
    text = json.dumps(value, sort_keys=True, ensure_ascii=False,
                      separators=(",", ":"), allow_nan=False)
    return (text + "\n").encode("utf-8")


def pair_id(src, dst):
    return src + ":" + dst


def case_id(src, dst, value_text):
    return src + ":" + dst + ":" + value_text


def width_bounds(signed, width):
    if signed:
        limit = 2 ** (width - 1)
        return (-limit, limit - 1)
    return (0, 2 ** width - 1)


def representable_by_width(value, signed, width):
    # Magnitude bit-length rule, independent of the decimal table:
    # unsigned needs bit_length(value) <= width (and a non-negative sign);
    # signed positive needs bit_length(value) <= width - 1, and signed
    # negative needs bit_length(-value - 1) <= width - 1, which admits the
    # signed minimum and rejects one below it.
    if signed:
        if value >= 0:
            return value.bit_length() <= width - 1
        return (-value - 1).bit_length() <= width - 1
    return value >= 0 and value.bit_length() <= width


def decimal_total(src, dst):
    slo, shi = RANGES[src]
    dlo, dhi = RANGES[dst]
    return dlo <= slo and shi <= dhi


def width_total(src, dst):
    slo, shi = width_bounds(*TYPE_INFO[src])
    dlo, dhi = width_bounds(*TYPE_INFO[dst])
    return dlo <= slo and shi <= dhi


def expected_outcome(dst, value):
    # Decimal arbitrary-precision comparisons alone supply the expected
    # outcome: the unchanged mathematical value, or OutOfRange.
    dlo, dhi = RANGES[dst]
    if dlo <= value <= dhi:
        return {"outcome": "Ok", "result": str(value)}
    return {"outcome": "Err", "result": "OutOfRange"}


def width_outcome(dst, value):
    # Independent cross-check outcome from signed/width bit lengths only.
    signed, width = TYPE_INFO[dst]
    if representable_by_width(value, signed, width):
        return {"outcome": "Ok", "result": str(value)}
    return {"outcome": "Err", "result": "OutOfRange"}


def fixture_values(src, dst):
    if src == "u8":
        return list(range(0, 256))
    slo, shi = RANGES[src]
    dlo, dhi = RANGES[dst]
    values = {slo, shi}
    for candidate in (-1, 0, 1):
        if slo <= candidate <= shi:
            values.add(candidate)
    for endpoint in (dlo, dhi):
        for offset in (-1, 0, 1):
            candidate = endpoint + offset
            if slo <= candidate <= shi:
                values.add(candidate)
    return sorted(values)


def build_inputs():
    inputs = []
    for src, dst in PAIRS:
        for value in fixture_values(src, dst):
            inputs.append({"src": src, "dst": dst, "value": str(value)})
    return inputs


def build_expected(inputs):
    classification = {}
    for src, dst in PAIRS:
        if decimal_total(src, dst):
            classification[pair_id(src, dst)] = "total"
        else:
            classification[pair_id(src, dst)] = "checked"
    expected = {}
    for record in inputs:
        src = record["src"]
        dst = record["dst"]
        cid = case_id(src, dst, record["value"])
        expected[cid] = expected_outcome(dst, int(record["value"]))
    return expected, classification


def verify(inputs, expected, classification):
    require(type(inputs) is list, "inputs must be a list")
    require(type(expected) is dict, "expected must be an object")
    require(type(classification) is dict, "classification must be an object")
    require(len(TYPES) == 10 and len(set(TYPES)) == 10, "type inventory")

    # The signed/width table must reproduce the decimal table exactly.
    for name in TYPES:
        require(width_bounds(*TYPE_INFO[name]) == RANGES[name],
                name + ": width bounds disagree with decimal range")

    # Parse inputs, reject duplicate case IDs, keep section 5 order.
    parsed = []
    seen = set()
    for record in inputs:
        require(type(record) is dict and set(record) == {"src", "dst", "value"},
                "input row keys")
        src = record["src"]
        dst = record["dst"]
        value_text = record["value"]
        require(type(src) is str and src in TYPE_INFO, "input source type")
        require(type(dst) is str and dst in TYPE_INFO, "input destination type")
        require(type(value_text) is str, "input value must be a decimal string")
        value = int(value_text)
        require(str(value) == value_text,
                case_id(src, dst, value_text) + ": noncanonical decimal value")
        cid = case_id(src, dst, value_text)
        require(cid not in seen, "duplicate case: " + cid)
        seen.add(cid)
        parsed.append((src, dst, value, cid))

    # Exact pair inventory: all 100 ordered pairs, identity included.
    present_pairs = {(src, dst) for src, dst, _value, _cid in parsed}
    missing_pairs = [pair_id(src, dst) for src, dst in PAIRS
                     if (src, dst) not in present_pairs]
    require(not missing_pairs, "missing pair: " + ", ".join(missing_pairs))
    require(len(PAIRS) == 100, "pair inventory size")

    # Exact case inventory against the separate expected table.
    input_ids = [cid for _src, _dst, _value, cid in parsed]
    missing = sorted(set(expected) - set(input_ids))
    extra = sorted(set(input_ids) - set(expected))
    require(not missing and not extra,
            "case inventory mismatch; missing=" + repr(missing)
            + "; extra=" + repr(extra))
    canonical_ids = [case_id(src, dst, str(value))
                     for src, dst in PAIRS
                     for value in fixture_values(src, dst)]
    if input_ids != canonical_ids:
        for index, cid in enumerate(input_ids):
            if index >= len(canonical_ids) or canonical_ids[index] != cid:
                raise ValueError("case order mismatch at " + cid)
        raise ValueError("case order mismatch")

    # Exact classification inventory: 41 total, 59 checked (partial).
    expected_pair_ids = {pair_id(src, dst) for src, dst in PAIRS}
    class_missing = sorted(expected_pair_ids - set(classification))
    class_extra = sorted(set(classification) - expected_pair_ids)
    require(not class_missing and not class_extra,
            "classification inventory mismatch; missing="
            + repr(class_missing) + "; extra=" + repr(class_extra))
    total_count = 0
    checked_count = 0
    for src, dst in PAIRS:
        pid = pair_id(src, dst)
        supplied = classification[pid]
        require(supplied in ("total", "checked"),
                pid + ": unknown classification " + repr(supplied))
        computed_total = decimal_total(src, dst)
        require(width_total(src, dst) == computed_total,
                pid + ": width classification disagrees with decimal")
        computed = "total" if computed_total else "checked"
        require(supplied == computed,
                "flipped classification: " + pid + ": expected " + computed
                + " got " + supplied)
        if computed_total:
            total_count += 1
        else:
            checked_count += 1
    require(total_count == EXPECTED_TOTAL_PAIRS
            and checked_count == EXPECTED_CHECKED_PAIRS,
            "classification count mismatch: total=" + str(total_count)
            + " checked=" + str(checked_count))

    # Per-case checks: source membership (both rules), expected record
    # validity by decimal comparison alone, then the width cross-check.
    rows = []
    case_counts = {}
    for src, dst, value, cid in parsed:
        slo, shi = RANGES[src]
        require(slo <= value <= shi,
                cid + ": value outside source range " + src)
        require(representable_by_width(value, *TYPE_INFO[src]),
                cid + ": width source check disagrees for " + src)
        record = expected[cid]
        require(type(record) is dict and set(record) == {"outcome", "result"},
                cid + ": expected row keys")
        outcome = record["outcome"]
        result = record["result"]
        require(type(outcome) is str and type(result) is str,
                cid + ": expected outcome and result must be strings")
        dlo, dhi = RANGES[dst]
        in_destination = dlo <= value <= dhi
        if outcome == "Ok":
            require(result == str(value),
                    cid + ": wrapped result " + result
                    + " for value " + str(value))
            require(in_destination,
                    cid + ": Ok result outside destination range " + dst)
        elif outcome == "Err":
            require(result == "OutOfRange",
                    cid + ": Err result must be OutOfRange")
            require(not in_destination,
                    cid + ": Err result inside destination range " + dst)
        else:
            raise ValueError(cid + ": unknown outcome " + repr(outcome))
        observed = width_outcome(dst, value)
        require(observed == record,
                cid + ": expected " + repr(record)
                + " observed " + repr(observed))
        pid = pair_id(src, dst)
        case_counts[pid] = case_counts.get(pid, 0) + 1
        rows.append({
            "classification": classification[pid],
            "id": cid,
            "outcome": outcome,
            "result": result,
            "status": "ok",
        })

    # Named anchors: int to u8 boundaries -1, 255, 256.
    for named in NAMED_INT_TO_U8:
        require(expected.get(named["id"]) == {"outcome": named["outcome"],
                                              "result": named["result"]},
                named["id"] + ": named expected outcome mismatch")

    # Byte example: only the five u8-to-int values 0, 1, 127, 128, 255,
    # whose two-digit lowercase hex forms spell 00017f80ff.
    for value in BYTE_EXAMPLE_VALUES:
        require(0 <= value <= 255, "byte example value outside u8 range")
        cid = case_id("u8", "int", str(value))
        require(expected.get(cid) == {"outcome": "Ok", "result": str(value)},
                cid + ": byte example expected outcome mismatch")
    hex_text = "".join(format(value, "02x") for value in BYTE_EXAMPLE_VALUES)
    require(hex_text == BYTE_EXAMPLE_HEX,
            "byte example: hex mismatch " + hex_text)

    pair_rows = []
    for src, dst in PAIRS:
        pid = pair_id(src, dst)
        pair_rows.append({
            "case_count": case_counts.get(pid, 0),
            "classification": classification[pid],
            "dst": dst,
            "src": src,
        })
    return rows, pair_rows, {
        "cases": len(rows),
        "checked_pairs": checked_count,
        "pairs": len(PAIRS),
        "total_pairs": total_count,
    }


def expect_rejected(name, action, needles):
    try:
        action()
    except (KeyError, TypeError, ValueError) as error:
        message = str(error)
        require(all(needle in message for needle in needles),
                "mutation control " + name + ": unexpected error " + message)
        return {"id": name, "status": "rejected"}
    raise ValueError("mutation control " + name + ": not rejected")


def mutation_controls(inputs, expected, classification):
    controls = []

    def missing_case():
        mutated = copy.deepcopy(inputs)
        mutated = [record for record in mutated
                   if case_id(record["src"], record["dst"], record["value"])
                   != "int:u8:255"]
        verify(mutated, expected, classification)
    controls.append(expect_rejected(
        "missing-case", missing_case, ("missing", "int:u8:255")))

    def missing_pair():
        mutated = copy.deepcopy(inputs)
        mutated = [record for record in mutated
                   if not (record["src"] == "int" and record["dst"] == "u8")]
        verify(mutated, expected, classification)
    controls.append(expect_rejected(
        "missing-pair", missing_pair, ("missing pair", "int:u8")))

    def duplicate_case():
        mutated = copy.deepcopy(inputs)
        mutated.append({"src": "int", "dst": "u8", "value": "255"})
        verify(mutated, expected, classification)
    controls.append(expect_rejected(
        "duplicate-case", duplicate_case, ("duplicate", "int:u8:255")))

    def extra_case():
        mutated = copy.deepcopy(inputs)
        mutated.append({"src": "int", "dst": "u8", "value": "257"})
        verify(mutated, expected, classification)
    controls.append(expect_rejected(
        "extra-case", extra_case, ("extra", "int:u8:257")))

    def flipped_classification():
        mutated = copy.deepcopy(classification)
        mutated["int:i64"] = "checked"
        verify(inputs, expected, mutated)
    controls.append(expect_rejected(
        "flipped-classification", flipped_classification,
        ("classification", "int:i64")))

    def wrapped():
        mutated = copy.deepcopy(expected)
        mutated["int:u8:256"] = {"outcome": "Ok", "result": "0"}
        verify(inputs, mutated, classification)
    controls.append(expect_rejected(
        "wrapped-256-to-0", wrapped, ("int:u8:256", "wrapped")))
    return controls


def build_report(rows, pair_rows, counts, controls):
    return {
        "version": 1,
        "corpus": "F04-02A",
        "host": {
            "byteorder": sys.byteorder,
            "machine": platform.machine(),
            "platform": sys.platform,
            "python": platform.python_version(),
        },
        "applicability": {
            "compiler_diagnostics": "not applicable: executable reference only",
            "production_semantics": "not applicable: no adopted conversion semantics",
            "runtime_guarantees": "not applicable: no Yom runtime exercised",
        },
        "counts": counts,
        "pairs": pair_rows,
        "cases": rows,
        "mutation_controls": controls,
    }


def main():
    if len(sys.argv) != 1:
        raise ValueError("no command-line arguments accepted")
    inputs = build_inputs()
    expected, classification = build_expected(inputs)
    rows, pair_rows, counts = verify(inputs, expected, classification)
    controls = mutation_controls(inputs, expected, classification)
    sys.stdout.buffer.write(canonical(build_report(rows, pair_rows, counts, controls)))


if __name__ == "__main__":
    try:
        main()
    except (KeyError, TypeError, ValueError) as error:
        sys.exit(str(error))
