"""Executable logical structured-result oracle for F09-02A.

This is a test-only reference: no physical ABI, numeric tag/status
mapping, compiler, SDK or production runtime is involved.  It models
outcome-schema.md sections 1-3 exactly once per case: scratch S0 is
acquired before the single simulated call, active slots are read
through accessors in R1-R7 order stopping at the first failure,
Poison slots of inactive branches are never read (the accessor fails
on Poison), private owners A1..An are acquired in Stage C, Stage W
applies only the declared RGBA count rule, and publication happens
only after C and W succeed.  Failure cleanup drops acquired owners in
exact reverse order then S0.  After publication the caller releases
published owners in reverse acquisition order for accounting, ending
with zero logical live owners.

Expected traces live as hand-authored literals in vectors.py and are
never derived by this model.  All gates are explicit ``require``
checks, so behavior is preserved under ``python3 -B -O``.
"""
import copy
import json
import math
import platform
import re
import sys
from pathlib import Path

_here = Path(__file__).resolve().parent
if str(_here) not in sys.path:
    sys.path.insert(0, str(_here))

from vectors import BOUNDS, CASES  # noqa: E402

HEX = re.compile(r"[0-9a-f]*")

# Canonical inventory, in the grouped order of outcome-schema section 3.
EXPECTED_IDS = (
    "09a-pass",
    "09a-width3",
    "09a-measurement",
    "09b-absent",
    "09b-empty",
    "09b-nul",
    "09b-invalid-second",
    "09b-unset-length",
    "09b-over-capacity",
    "09b-missing-tag",
    "09b-unknown-tag",
    "09b-invalid-bool",
    "09c-404",
    "09c-timeout",
    "09c-unknown-987",
    "09c-transport",
    "09c-unknown-status",
    "09c-rollback-after-s0",
    "09c-rollback-after-a1",
    "09c-rollback-after-a2",
    "09c-rollback-after-a3",
)

# Success-branch slot declarations in declaration order, per record.
RECORDS = {
    "image": (("width", "int"), ("height", "int"), ("pixels", "buffer")),
    "measurement": (("valid", "bool"), ("value", "f64"), ("label", "text")),
    "probe": (
        ("flag", "bool"),
        ("first", "text"),
        ("second", "text"),
        ("maybe", "optional-text"),
    ),
    "response": (("http_status", "int"), ("body", "buffer")),
    "rollback": (("a", "text"), ("b", "buffer"), ("c", "text")),
}

BOUNDED_KINDS = ("text", "buffer", "optional-text")
OWNED_KINDS = ("text", "buffer", "optional-text")


class PoisonRead(ValueError):
    """Raised when an accessor is asked to read an inactive Poison slot."""


def require(condition, message):
    if not condition:
        raise ValueError(message)


def canonical(value):
    text = json.dumps(value, sort_keys=True, ensure_ascii=False,
                      separators=(",", ":"), allow_nan=False)
    return (text + "\n").encode("utf-8")


def format_bool(value, cid, field):
    if value is True:
        return "true"
    if value is False:
        return "false"
    require(type(value) is str,
            f"{cid}: {field} discriminant is not a bool token")
    return value


def format_scalar(value, kind, cid, field):
    if kind == "int":
        require(type(value) is int,
                f"{cid}: {field} is not an int slot value")
        return str(value)
    require(kind == "f64", f"{cid}: unsupported scalar kind {kind}")
    require(type(value) is float and math.isfinite(value),
            f"{cid}: {field} is not a finite logical f64 value")
    return repr(value)


def format_code(value, cid):
    if type(value) is int:
        return str(value)
    require(type(value) is str, f"{cid}: domain code is not a token or int")
    return value


def decode_hex(cid, field, byte_hex):
    require(type(byte_hex) is str
            and len(byte_hex) % 2 == 0
            and HEX.fullmatch(byte_hex) is not None,
            f"{cid}: {field} bytes are not lowercase even-length hex")
    return bytes.fromhex(byte_hex)


class SlotAccess:
    """Instrumented slot reads; Poison is never a readable value."""

    def __init__(self, cid, inp):
        self.cid = cid
        self.inp = inp

    def _read(self, label, value):
        if type(value) is str and value == "Poison":
            raise PoisonRead(f"{self.cid}: Poison read at {label}")
        return value

    def _slot(self, field):
        slots = self.inp.get("slots")
        require(type(slots) is dict and field in slots,
                f"{self.cid}: missing input slot {field}")
        return slots[field]

    def status(self):
        require("status" in self.inp, f"{self.cid}: missing status input")
        return self._read("status", self.inp["status"])

    def tag(self):
        require("tag" in self.inp, f"{self.cid}: missing tag input")
        return self._read("tag", self.inp["tag"])

    def domain_code(self):
        require("domain_code" in self.inp,
                f"{self.cid}: missing domain_code input")
        return self._read("domain_code", self.inp["domain_code"])

    def detail_presence(self):
        detail = self.inp.get("detail")
        require(type(detail) is dict and "presence" in detail,
                f"{self.cid}: missing detail presence input")
        return self._read("detail.presence", detail["presence"])

    def presence(self, field):
        slot = self._slot(field)
        require(type(slot) is dict and "presence" in slot,
                f"{self.cid}: {field} has no presence slot")
        return self._read(f"{field}.presence", slot["presence"])

    def length(self, field):
        slot = self._slot(field)
        require(type(slot) is dict and "length" in slot,
                f"{self.cid}: {field} has no length slot")
        return self._read(f"{field}.length", slot["length"])

    def byte_hex(self, field):
        slot = self._slot(field)
        require(type(slot) is dict and "bytes" in slot,
                f"{self.cid}: {field} has no bytes slot")
        return self._read(f"{field}.bytes", slot["bytes"])

    def scalar(self, field):
        return self._read(field, self._slot(field))


def _owner_of(event, prefix):
    # Events look like "acquire:A1", "drop:A1" or "acquire:A1:field=..".
    return event[len(prefix):].split(":", 1)[0]


def validate_trace(cid, trace):
    """Shape rules every observed and hand-authored trace must obey."""
    require(type(trace) is list and len(trace) >= 2
            and all(type(event) is str for event in trace),
            f"{cid}: trace must be a non-empty list of strings")
    for event in trace:
        require("Poison" not in event,
                f"{cid}: Poison read in trace: {event}")
    require(trace[0] == "acquire:S0",
            f"{cid}: trace must start by acquiring S0, got {trace[0]}")
    require(trace[1] == "call:1",
            f"{cid}: trace must call the provider once after S0")
    call_events = [event for event in trace if event.startswith("call:")]
    require(call_events == ["call:1"],
            f"{cid}: expected exactly one call; got {call_events}")
    acquires = [event for event in trace if event.startswith("acquire:A")]
    acquire_owners = [_owner_of(event, "acquire:") for event in acquires]
    require(acquire_owners == [f"A{i + 1}" for i in range(len(acquires))],
            f"{cid}: acquire order must be A1..An; got {acquire_owners}")
    publishes = [index for index, event in enumerate(trace)
                 if event.startswith("publish:")]
    drops = [event for event in trace if event.startswith("drop:")]
    releases = [event for event in trace if event.startswith("release:")]
    require(trace[-1] == "live:0" and trace.count("live:0") == 1,
            f"{cid}: trace must end with exactly one live:0")
    if publishes:
        require(len(publishes) == 1,
                f"{cid}: expected at most one publication")
        at = publishes[0]
        require(all(trace.index(event) < at for event in acquires),
                f"{cid}: premature publication before all acquisitions")
        require("check:W:rgba-count=reject" not in trace
                and not any(event.startswith("reject:")
                            for event in trace),
                f"{cid}: premature publication after a rejection")
        if "check:W:rgba-count=pass" in trace:
            require(trace.index("check:W:rgba-count=pass") < at,
                    f"{cid}: premature publication before wrapper check")
        require(drops == ["drop:S0"],
                f"{cid}: expected only drop:S0 after publication; "
                f"got {drops}")
        require(trace.index("drop:S0") > at,
                f"{cid}: S0 must be dropped after publication")
        release_owners = [_owner_of(event, "release:") for event in releases]
        require(release_owners == list(reversed(acquire_owners)),
                f"{cid}: caller release order must reverse acquisitions; "
                f"got {release_owners}")
        require(not any(event.startswith("drop:A") for event in drops),
                f"{cid}: published owners are released, not dropped")
    else:
        require(not releases,
                f"{cid}: release without publication; got {releases}")
        drop_owners = [_owner_of(event, "drop:") for event in drops]
        require(drop_owners == list(reversed(acquire_owners)) + ["S0"],
                f"{cid}: cleanup drop order must be reverse acquisitions "
                f"then S0; got {drop_owners}")
        first_drop = trace.index(drops[0])
        require(trace[first_drop:-1] == drops,
                f"{cid}: cleanup drops must be the final trace segment")


def run_case(case):
    """Simulate one call for one case and return {outcome, trace}."""
    cid = case["id"]
    inp = case["input"]
    require(type(inp) is dict, f"{cid}: input must be an object")
    record = inp.get("record")
    require(record in RECORDS, f"{cid}: unknown record {record!r}")
    fields = RECORDS[record]
    access = SlotAccess(cid, inp)
    trace = []
    live = []
    acquired = []
    calls = 0

    def drop_owner(name):
        require(name in live, f"{cid}: dropping unowned {name}")
        live.remove(name)
        trace.append(f"drop:{name}")

    def finish_failure(outcome):
        for name in reversed(acquired):
            drop_owner(name)
        drop_owner("S0")
        require(not live, f"{cid}: live owners remain after cleanup: {live}")
        require(calls == 1, f"{cid}: expected exactly one call, got {calls}")
        trace.append("live:0")
        return {"outcome": outcome, "trace": trace}

    live.append("S0")
    trace.append("acquire:S0")
    calls += 1
    trace.append(f"call:{calls}")

    # R1: transport status only.  Non-permitting values read no payload.
    status = access.status()
    trace.append(f"read:R1:status={status}")
    if status == "RecognizedNonzeroTransport":
        return finish_failure("TransportFailure")
    if status == "UnknownStatus":
        return finish_failure("ProtocolFailure(UnknownStatus)")
    require(status == "PermitsTagRead",
            f"{cid}: unsupported status token {status!r}")

    # R2: outcome tag, only when R1 permits reading it.
    tag = access.tag()
    trace.append(f"read:R2:tag={tag}")
    if tag == "Unset":
        return finish_failure("ProtocolFailure(MissingTag)")
    if tag == "OtherTag":
        return finish_failure("ProtocolFailure(UnknownTag)")
    if tag == "DomainTag":
        # The domain code is read immediately after R2, before the
        # detail presence is evaluated; success slots stay unread.
        require(record == "response",
                f"{cid}: domain branch is only modeled for response")
        code = access.domain_code()
        trace.append(f"read:R3:domain_code={format_code(code, cid)}")
        presence = access.detail_presence()
        trace.append(f"read:R3:presence:detail={presence}")
        require(presence == "Absent",
                f"{cid}: present detail is outside the F09-02A fixtures")
        if type(code) is int and code == 987:
            outcome = "Unknown(987)"
        else:
            outcome = f"DomainError({format_code(code, cid)},Absent)"
        return finish_failure(outcome)
    require(tag == "SuccessTag", f"{cid}: unsupported tag token {tag!r}")

    # R3: presence of optional success fields, declaration order.
    # Absent subtrees are skipped entirely by every later phase.
    presence_by_field = {}
    active = []
    for field, kind in fields:
        if kind == "optional-text":
            presence = access.presence(field)
            trace.append(f"read:R3:presence:{field}={presence}")
            require(presence in ("Present", "Absent"),
                    f"{cid}: unsupported presence token {presence!r}")
            presence_by_field[field] = presence
            if presence == "Present":
                active.append((field, kind))
        else:
            active.append((field, kind))

    # R4: lengths of active bounded fields, declaration order.
    lengths = {}
    for field, kind in active:
        if kind not in BOUNDED_KINDS:
            continue
        length = access.length(field)
        if length == "Unset":
            trace.append(f"read:R4:length:{field}=Unset")
            return finish_failure(f"ProtocolFailure(UnsetLength({field}))")
        require(type(length) is int and length >= 0,
                f"{cid}: {field} length is not a non-negative int")
        trace.append(f"read:R4:length:{field}={length}")
        require(field in BOUNDS, f"{cid}: no fixture bound for {field}")
        if length > BOUNDS[field]:
            return finish_failure(
                f"ProtocolFailure(LengthOverBound({field}))")
        lengths[field] = length

    # R5: discriminants of active bool fields, declaration order.
    discriminants = {}
    for field, kind in active:
        if kind != "bool":
            continue
        raw = access.scalar(field)
        trace.append(
            f"read:R5:discriminant:{field}={format_bool(raw, cid, field)}")
        if type(raw) is not bool:
            return finish_failure(
                f"ProtocolFailure(InvalidDiscriminant({field}))")
        discriminants[field] = raw

    # R6: encoding of active text fields.  Buffer bytes are opaque and
    # are copied, unchecked, only at Stage C; no R6 read is modeled.
    text_bytes = {}
    for field, kind in active:
        if kind not in ("text", "optional-text"):
            continue
        byte_hex = access.byte_hex(field)
        data = decode_hex(cid, field, byte_hex)
        require(len(data) == lengths[field],
                f"{cid}: {field} byte count differs from validated length")
        trace.append(f"read:R6:bytes:{field}={byte_hex}")
        try:
            data.decode("utf-8")
        except UnicodeDecodeError:
            return finish_failure(
                f"ProtocolFailure(InvalidEncoding({field}))")
        text_bytes[field] = data

    # R7: no transport cross-field rule is declared for these records.

    # Stage C: copy active owned payloads into fresh private owners.
    inject_after = inp.get("inject_after")
    require(inject_after in (None, "S0", "A1", "A2", "A3"),
            f"{cid}: unsupported injection point {inject_after!r}")
    if inject_after == "S0":
        trace.append("reject:C:after=S0")
        return finish_failure("RecoverableConversionRejected(after=S0)")
    owner_by_field = {}
    for field, kind in active:
        if kind not in OWNED_KINDS:
            continue
        if kind == "buffer":
            byte_hex = access.byte_hex(field)
            data = decode_hex(cid, field, byte_hex)
            require(len(data) == lengths[field],
                    f"{cid}: {field} byte count differs from validated "
                    f"length")
            copied_hex = byte_hex
        else:
            copied_hex = text_bytes[field].hex()
        owner = f"A{len(acquired) + 1}"
        acquired.append(owner)
        owner_by_field[field] = owner
        live.append(owner)
        trace.append(f"acquire:{owner}:{field}={copied_hex}")
        if inject_after == owner:
            trace.append(f"reject:C:after={owner}")
            return finish_failure(
                f"RecoverableConversionRejected(after={owner})")
    require(inject_after is None,
            f"{cid}: injection point {inject_after} was never reached")

    # Stage W: the only declared wrapper rule is the RGBA count,
    # checked division-first before any Image is constructed.
    if record == "image":
        width = access.scalar("width")
        height = access.scalar("height")
        require(type(width) is int and type(height) is int,
                f"{cid}: image dimensions are not int slot values")
        quotient, remainder = divmod(lengths["pixels"], 4)
        passed = remainder == 0 and quotient == width * height
        trace.append(f"check:W:rgba-count={'pass' if passed else 'reject'}")
        if not passed:
            return finish_failure("WrapperRejected(RGBACountMismatch)")

    # Stage P: publish exactly once, after C and W, then drop S0 and
    # let the caller release the published owners.
    parts = []
    for field, kind in fields:
        if kind == "optional-text":
            if presence_by_field[field] == "Absent":
                parts.append(f"{field}:Absent")
            else:
                parts.append(f"{field}:Present({owner_by_field[field]})")
        elif kind in OWNED_KINDS:
            parts.append(f"{field}:{owner_by_field[field]}")
        elif kind == "bool":
            parts.append(
                f"{field}:{format_bool(discriminants[field], cid, field)}")
        else:
            parts.append(
                f"{field}:{format_scalar(access.scalar(field), kind, cid, field)}")
    trace.append("publish:Success{" + ",".join(parts) + "}")
    drop_owner("S0")
    for name in reversed(acquired):
        require(name in live, f"{cid}: releasing unowned {name}")
        live.remove(name)
        trace.append(f"release:{name}")
    require(not live, f"{cid}: live owners remain after release: {live}")
    require(calls == 1, f"{cid}: expected exactly one call, got {calls}")
    trace.append("live:0")
    return {"outcome": "Success", "trace": trace}


def verify(cases):
    require(type(cases) is list, "cases must be a list")
    by_id = {}
    for case in cases:
        require(type(case) is dict and set(case) == {"id", "input", "expected"},
                "case row must have exactly id, input and expected")
        cid = case["id"]
        require(type(cid) is str, "case ID must be a string")
        require(cid not in by_id, f"duplicate case ID: {cid}")
        by_id[cid] = case
    missing = sorted(set(EXPECTED_IDS) - set(by_id))
    extra = sorted(set(by_id) - set(EXPECTED_IDS))
    if missing or extra:
        raise ValueError(
            f"inventory mismatch; missing={missing}; extra={extra}")
    rows = []
    for cid in EXPECTED_IDS:
        case = by_id[cid]
        expected = case["expected"]
        require(type(case["input"]) is dict, f"{cid}: input must be an object")
        require(type(expected) is dict and set(expected) == {"outcome", "trace"},
                f"{cid}: expected must have exactly outcome and trace")
        require(type(expected["outcome"]) is str,
                f"{cid}: expected outcome must be a string")
        validate_trace(cid, expected["trace"])
        observed = run_case(case)
        validate_trace(cid, observed["trace"])
        expected_text = canonical(expected).decode("utf-8").rstrip("\n")
        observed_text = canonical(observed).decode("utf-8").rstrip("\n")
        require(expected_text == observed_text,
                f"{cid}: expected {expected_text} observed {observed_text}")
        rows.append({"id": cid, "outcome": expected["outcome"],
                     "status": "ok"})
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


def _case(cases, cid):
    for case in cases:
        if case["id"] == cid:
            return case
    raise ValueError(f"internal mutation control case missing: {cid}")


def mutation_controls(cases):
    controls = []

    def duplicate_case():
        mutated = copy.deepcopy(cases)
        mutated.append(copy.deepcopy(mutated[0]))
        verify(mutated)
    controls.append(expect_rejected(
        "duplicate-case", duplicate_case, ("duplicate", "09a-pass")))

    def missing_case():
        mutated = [case for case in copy.deepcopy(cases)
                   if case["id"] != "09b-nul"]
        verify(mutated)
    controls.append(expect_rejected(
        "missing-case", missing_case, ("missing", "09b-nul")))

    def extra_case():
        mutated = copy.deepcopy(cases)
        extra = copy.deepcopy(mutated[0])
        extra["id"] = "09z-extra"
        mutated.append(extra)
        verify(mutated)
    controls.append(expect_rejected(
        "extra-case", extra_case, ("extra", "09z-extra")))

    def inactive_read():
        mutated = copy.deepcopy(cases)
        trace = _case(mutated, "09b-absent")["expected"]["trace"]
        at = trace.index("read:R6:bytes:second=42")
        trace.insert(at + 1, "read:R6:bytes:maybe=Poison")
        verify(mutated)
    controls.append(expect_rejected(
        "inactive-read", inactive_read, ("Poison", "maybe")))

    def poison_accessor():
        absent = _case(cases, "09b-absent")
        SlotAccess("09b-absent", absent["input"]).byte_hex("maybe")
    controls.append(expect_rejected(
        "poison-accessor", poison_accessor, ("Poison", "maybe")))

    def extra_call():
        mutated = copy.deepcopy(cases)
        trace = _case(mutated, "09a-pass")["expected"]["trace"]
        trace.insert(2, "call:2")
        verify(mutated)
    controls.append(expect_rejected(
        "extra-call", extra_call, ("call",)))

    def premature_publication():
        mutated = copy.deepcopy(cases)
        trace = _case(mutated, "09a-pass")["expected"]["trace"]
        publish = next(event for event in trace
                       if event.startswith("publish:"))
        trace.remove(publish)
        at = next(index for index, event in enumerate(trace)
                  if event.startswith("acquire:A"))
        trace.insert(at, publish)
        verify(mutated)
    controls.append(expect_rejected(
        "premature-publication", premature_publication,
        ("premature publication",)))

    def reversed_cleanup():
        mutated = copy.deepcopy(cases)
        trace = _case(mutated, "09c-rollback-after-a3")["expected"]["trace"]
        at = trace.index("drop:A3")
        trace[at:at + 3] = ["drop:A1", "drop:A2", "drop:A3"]
        verify(mutated)
    controls.append(expect_rejected(
        "reversed-cleanup", reversed_cleanup, ("cleanup", "drop")))

    def altered_domain_code():
        mutated = copy.deepcopy(cases)
        _case(mutated, "09c-unknown-987")["expected"]["outcome"] = \
            "Unknown(988)"
        verify(mutated)
    controls.append(expect_rejected(
        "altered-domain-code", altered_domain_code,
        ("09c-unknown-987", "observed")))
    return controls


def build_report(rows, controls):
    return {
        "version": 1,
        "corpus": "F09-02A",
        "host": {
            "byteorder": sys.byteorder,
            "machine": platform.machine(),
            "platform": sys.platform,
            "python": platform.python_version(),
        },
        "applicability": {
            "compiler_diagnostics": "not applicable: no compiler or SDK validator",
            "numeric_mapping": "not applicable: logical tokens only, no wire layout",
            "production_adoption": "not applicable: executable reference only",
            "runtime_counters": "not applicable: simulated logical owners only",
        },
        "cases": rows,
        "mutation_controls": controls,
    }


def main():
    if len(sys.argv) != 1:
        raise ValueError("no command-line arguments accepted")
    rows = verify(CASES)
    controls = mutation_controls(CASES)
    sys.stdout.buffer.write(canonical(build_report(rows, controls)))


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, TypeError, ValueError) as error:
        sys.exit(str(error))
