"""Hand-authored F09-02A logical vectors.

Inputs and expected traces are transcribed from outcome-schema.md
sections 1-3 as separate literals.  Status, tag, presence and bound
values are abstract tokens or the exact case inputs from that schema:
no numeric wire mapping, layout, width or bit pattern is assigned.
The float 1.5 is a logical f64 slot value, not a bit layout, and the
domain code 987 is a case input preserved verbatim.

Test-only fixture capacities (F09-02A trace controls) are declared in
BOUNDS.  They probe the logical bounds only; they are not default
budgets.  ``_bounded`` and ``_optional`` below merely pack the slot
values written at each call site; every expected trace is a literal
list written out in full.
"""

# Test-only capacities per bounded field.  Absent fields acquire no
# owner; a present empty text/buffer (length 0) does acquire one.
BOUNDS = {
    "pixels": 8,
    "label": 2,
    "first": 1,
    "second": 1,
    "maybe": 3,
    "body": 0,
    "detail": 0,
    "a": 1,
    "b": 1,
    "c": 1,
}


def _bounded(length, byte_hex):
    return {"length": length, "bytes": byte_hex}


def _optional(presence, length, byte_hex):
    return {"presence": presence, "length": length, "bytes": byte_hex}


CASES = [
    # --- 09a: RGBA image and Measurement repeat ---------------------
    {
        "id": "09a-pass",
        "input": {
            "record": "image",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "slots": {
                "width": 2,
                "height": 1,
                "pixels": _bounded(8, "ff0000ff00ff00ff"),
            },
        },
        "expected": {
            "outcome": "Success",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R4:length:pixels=8",
                "acquire:A1:pixels=ff0000ff00ff00ff",
                "check:W:rgba-count=pass",
                "publish:Success{width:2,height:1,pixels:A1}",
                "drop:S0",
                "release:A1",
                "live:0",
            ],
        },
    },
    {
        "id": "09a-width3",
        "input": {
            "record": "image",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "slots": {
                "width": 3,
                "height": 1,
                "pixels": _bounded(8, "ff0000ff00ff00ff"),
            },
        },
        "expected": {
            "outcome": "WrapperRejected(RGBACountMismatch)",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R4:length:pixels=8",
                "acquire:A1:pixels=ff0000ff00ff00ff",
                "check:W:rgba-count=reject",
                "drop:A1",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09a-measurement",
        "input": {
            "record": "measurement",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "slots": {
                "valid": True,
                "value": 1.5,
                "label": _bounded(2, "6f6b"),
            },
        },
        "expected": {
            "outcome": "Success",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R4:length:label=2",
                "read:R5:discriminant:valid=true",
                "read:R6:bytes:label=6f6b",
                "acquire:A1:label=6f6b",
                "publish:Success{valid:true,value:1.5,label:A1}",
                "drop:S0",
                "release:A1",
                "live:0",
            ],
        },
    },
    # --- 09b: optional text, poison, protocol rejects ---------------
    # Canonical base: flag=true, first=1/"41", second=1/"42",
    # maybe=Present length 1/"43".  Each variant mutates only the
    # named slot; in the absent variant maybe length/bytes are Poison.
    {
        "id": "09b-absent",
        "input": {
            "record": "probe",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "slots": {
                "flag": True,
                "first": _bounded(1, "41"),
                "second": _bounded(1, "42"),
                "maybe": _optional("Absent", "Poison", "Poison"),
            },
        },
        "expected": {
            "outcome": "Success",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R3:presence:maybe=Absent",
                "read:R4:length:first=1",
                "read:R4:length:second=1",
                "read:R5:discriminant:flag=true",
                "read:R6:bytes:first=41",
                "read:R6:bytes:second=42",
                "acquire:A1:first=41",
                "acquire:A2:second=42",
                "publish:Success{flag:true,first:A1,second:A2,maybe:Absent}",
                "drop:S0",
                "release:A2",
                "release:A1",
                "live:0",
            ],
        },
    },
    {
        "id": "09b-empty",
        "input": {
            "record": "probe",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "slots": {
                "flag": True,
                "first": _bounded(1, "41"),
                "second": _bounded(1, "42"),
                "maybe": _optional("Present", 0, ""),
            },
        },
        "expected": {
            "outcome": "Success",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R3:presence:maybe=Present",
                "read:R4:length:first=1",
                "read:R4:length:second=1",
                "read:R4:length:maybe=0",
                "read:R5:discriminant:flag=true",
                "read:R6:bytes:first=41",
                "read:R6:bytes:second=42",
                "read:R6:bytes:maybe=",
                "acquire:A1:first=41",
                "acquire:A2:second=42",
                "acquire:A3:maybe=",
                "publish:Success{flag:true,first:A1,second:A2,maybe:Present(A3)}",
                "drop:S0",
                "release:A3",
                "release:A2",
                "release:A1",
                "live:0",
            ],
        },
    },
    {
        "id": "09b-nul",
        "input": {
            "record": "probe",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "slots": {
                "flag": True,
                "first": _bounded(1, "41"),
                "second": _bounded(1, "42"),
                "maybe": _optional("Present", 3, "610062"),
            },
        },
        "expected": {
            "outcome": "Success",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R3:presence:maybe=Present",
                "read:R4:length:first=1",
                "read:R4:length:second=1",
                "read:R4:length:maybe=3",
                "read:R5:discriminant:flag=true",
                "read:R6:bytes:first=41",
                "read:R6:bytes:second=42",
                "read:R6:bytes:maybe=610062",
                "acquire:A1:first=41",
                "acquire:A2:second=42",
                "acquire:A3:maybe=610062",
                "publish:Success{flag:true,first:A1,second:A2,maybe:Present(A3)}",
                "drop:S0",
                "release:A3",
                "release:A2",
                "release:A1",
                "live:0",
            ],
        },
    },
    {
        "id": "09b-invalid-second",
        "input": {
            "record": "probe",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "slots": {
                "flag": True,
                "first": _bounded(1, "41"),
                "second": _bounded(1, "ff"),
                "maybe": _optional("Present", 1, "43"),
            },
        },
        "expected": {
            "outcome": "ProtocolFailure(InvalidEncoding(second))",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R3:presence:maybe=Present",
                "read:R4:length:first=1",
                "read:R4:length:second=1",
                "read:R4:length:maybe=1",
                "read:R5:discriminant:flag=true",
                "read:R6:bytes:first=41",
                "read:R6:bytes:second=ff",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09b-unset-length",
        "input": {
            "record": "probe",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "slots": {
                "flag": True,
                "first": _bounded("Unset", "41"),
                "second": _bounded(1, "42"),
                "maybe": _optional("Present", 1, "43"),
            },
        },
        "expected": {
            "outcome": "ProtocolFailure(UnsetLength(first))",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R3:presence:maybe=Present",
                "read:R4:length:first=Unset",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09b-over-capacity",
        "input": {
            "record": "probe",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "slots": {
                "flag": True,
                "first": _bounded(1, "41"),
                # Bound(second) is 1 in this fixture, so 2 is over.
                "second": _bounded(2, "42"),
                "maybe": _optional("Present", 1, "43"),
            },
        },
        "expected": {
            "outcome": "ProtocolFailure(LengthOverBound(second))",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R3:presence:maybe=Present",
                "read:R4:length:first=1",
                "read:R4:length:second=2",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09b-missing-tag",
        "input": {
            "record": "probe",
            "status": "PermitsTagRead",
            "tag": "Unset",
            "slots": {
                "flag": True,
                "first": _bounded(1, "41"),
                "second": _bounded(1, "42"),
                "maybe": _optional("Present", 1, "43"),
            },
        },
        "expected": {
            "outcome": "ProtocolFailure(MissingTag)",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=Unset",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09b-unknown-tag",
        "input": {
            "record": "probe",
            "status": "PermitsTagRead",
            "tag": "OtherTag",
            "slots": {
                "flag": True,
                "first": _bounded(1, "41"),
                "second": _bounded(1, "42"),
                "maybe": _optional("Present", 1, "43"),
            },
        },
        "expected": {
            "outcome": "ProtocolFailure(UnknownTag)",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=OtherTag",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09b-invalid-bool",
        "input": {
            "record": "probe",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "slots": {
                "flag": "invalid",
                "first": _bounded(1, "41"),
                "second": _bounded(1, "42"),
                "maybe": _optional("Present", 1, "43"),
            },
        },
        "expected": {
            "outcome": "ProtocolFailure(InvalidDiscriminant(flag))",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R3:presence:maybe=Present",
                "read:R4:length:first=1",
                "read:R4:length:second=1",
                "read:R4:length:maybe=1",
                "read:R5:discriminant:flag=invalid",
                "drop:S0",
                "live:0",
            ],
        },
    },
    # --- 09c: HTTP status, domain codes, transport, rollback -------
    {
        "id": "09c-404",
        "input": {
            "record": "response",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "slots": {
                "http_status": 404,
                "body": _bounded(0, ""),
            },
        },
        "expected": {
            "outcome": "Success",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R4:length:body=0",
                "acquire:A1:body=",
                "publish:Success{http_status:404,body:A1}",
                "drop:S0",
                "release:A1",
                "live:0",
            ],
        },
    },
    {
        "id": "09c-timeout",
        "input": {
            "record": "response",
            "status": "PermitsTagRead",
            "tag": "DomainTag",
            "domain_code": "TimeoutCode",
            "detail": _optional("Absent", "Poison", "Poison"),
            "slots": {
                "http_status": "Poison",
                "body": _bounded("Poison", "Poison"),
            },
        },
        "expected": {
            "outcome": "DomainError(TimeoutCode,Absent)",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=DomainTag",
                "read:R3:domain_code=TimeoutCode",
                "read:R3:presence:detail=Absent",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09c-unknown-987",
        "input": {
            "record": "response",
            "status": "PermitsTagRead",
            "tag": "DomainTag",
            "domain_code": 987,
            "detail": _optional("Absent", "Poison", "Poison"),
            "slots": {
                "http_status": "Poison",
                "body": _bounded("Poison", "Poison"),
            },
        },
        "expected": {
            "outcome": "Unknown(987)",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=DomainTag",
                "read:R3:domain_code=987",
                "read:R3:presence:detail=Absent",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09c-transport",
        "input": {
            "record": "response",
            "status": "RecognizedNonzeroTransport",
            "tag": "Poison",
            "domain_code": "Poison",
            "detail": _optional("Poison", "Poison", "Poison"),
            "slots": {
                "http_status": "Poison",
                "body": _bounded("Poison", "Poison"),
            },
        },
        "expected": {
            "outcome": "TransportFailure",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=RecognizedNonzeroTransport",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09c-unknown-status",
        "input": {
            "record": "response",
            "status": "UnknownStatus",
            "tag": "Poison",
            "domain_code": "Poison",
            "detail": _optional("Poison", "Poison", "Poison"),
            "slots": {
                "http_status": "Poison",
                "body": _bounded("Poison", "Poison"),
            },
        },
        "expected": {
            "outcome": "ProtocolFailure(UnknownStatus)",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=UnknownStatus",
                "drop:S0",
                "live:0",
            ],
        },
    },
    # Rollback probe: a:text/1/"61", b:buffer/1/"62", c:text/1/"63".
    # All R1-R7 checks pass; the injection is a recoverable conversion
    # rejection at the named point and no slot is read after it.
    {
        "id": "09c-rollback-after-s0",
        "input": {
            "record": "rollback",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "inject_after": "S0",
            "slots": {
                "a": _bounded(1, "61"),
                "b": _bounded(1, "62"),
                "c": _bounded(1, "63"),
            },
        },
        "expected": {
            "outcome": "RecoverableConversionRejected(after=S0)",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R4:length:a=1",
                "read:R4:length:b=1",
                "read:R4:length:c=1",
                "read:R6:bytes:a=61",
                "read:R6:bytes:c=63",
                "reject:C:after=S0",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09c-rollback-after-a1",
        "input": {
            "record": "rollback",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "inject_after": "A1",
            "slots": {
                "a": _bounded(1, "61"),
                "b": _bounded(1, "62"),
                "c": _bounded(1, "63"),
            },
        },
        "expected": {
            "outcome": "RecoverableConversionRejected(after=A1)",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R4:length:a=1",
                "read:R4:length:b=1",
                "read:R4:length:c=1",
                "read:R6:bytes:a=61",
                "read:R6:bytes:c=63",
                "acquire:A1:a=61",
                "reject:C:after=A1",
                "drop:A1",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09c-rollback-after-a2",
        "input": {
            "record": "rollback",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "inject_after": "A2",
            "slots": {
                "a": _bounded(1, "61"),
                "b": _bounded(1, "62"),
                "c": _bounded(1, "63"),
            },
        },
        "expected": {
            "outcome": "RecoverableConversionRejected(after=A2)",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R4:length:a=1",
                "read:R4:length:b=1",
                "read:R4:length:c=1",
                "read:R6:bytes:a=61",
                "read:R6:bytes:c=63",
                "acquire:A1:a=61",
                "acquire:A2:b=62",
                "reject:C:after=A2",
                "drop:A2",
                "drop:A1",
                "drop:S0",
                "live:0",
            ],
        },
    },
    {
        "id": "09c-rollback-after-a3",
        "input": {
            "record": "rollback",
            "status": "PermitsTagRead",
            "tag": "SuccessTag",
            "inject_after": "A3",
            "slots": {
                "a": _bounded(1, "61"),
                "b": _bounded(1, "62"),
                "c": _bounded(1, "63"),
            },
        },
        "expected": {
            "outcome": "RecoverableConversionRejected(after=A3)",
            "trace": [
                "acquire:S0",
                "call:1",
                "read:R1:status=PermitsTagRead",
                "read:R2:tag=SuccessTag",
                "read:R4:length:a=1",
                "read:R4:length:b=1",
                "read:R4:length:c=1",
                "read:R6:bytes:a=61",
                "read:R6:bytes:c=63",
                "acquire:A1:a=61",
                "acquire:A2:b=62",
                "acquire:A3:c=63",
                "reject:C:after=A3",
                "drop:A3",
                "drop:A2",
                "drop:A1",
                "drop:S0",
                "live:0",
            ],
        },
    },
]
