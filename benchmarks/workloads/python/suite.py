#!/usr/bin/env python3
"""P3.35 equivalent workloads (Python).

Reads two positive decimal integers on separate lines -- a workload
number (1..8) and N -- then prints one signed decimal answer and LF.
Each line is an optional single leading '+', one or more ASCII digits
with value in 1..2**63-1, and an LF or CRLF terminator; the final line
may instead end at EOF, and no bytes may follow the second line.
Malformed or unsupported input exits nonzero without printing an answer.

Algorithms, inputs and expected-output formulas are fixed by
benchmarks/workloads/README.md; this file follows that contract exactly.
"""

import sys

MAX_I64 = 9223372036854775807


def fail(message: str) -> None:
    sys.stderr.buffer.write((message + "\n").encode("ascii", "replace"))
    sys.stderr.buffer.flush()
    raise SystemExit(1)


def parse_positive_decimal(
    data: bytes, cursor: int, require_lf: bool, what: str
) -> tuple[int, int]:
    """Consume one uniformly formatted line starting at ``cursor``.

    Grammar: an optional single leading '+', one or more ASCII digits
    with value in 1..MAX_I64, then LF or CRLF. EOF terminates only the
    final line (``require_lf`` is False). A CR is valid only
    immediately before the LF of a terminator. Returns the value and
    the cursor just after the terminator (or at EOF).
    """
    if cursor < len(data) and data[cursor] == 0x2B:  # '+'
        cursor += 1
    seen_digit = False
    value = 0
    while cursor < len(data):
        byte = data[cursor]
        if byte == 0x0A:  # LF
            if not seen_digit or value <= 0:
                fail(f"invalid {what}")
            return value, cursor + 1
        if byte == 0x0D:  # CR, only as part of a CRLF terminator
            if not seen_digit or value <= 0:
                fail(f"invalid {what}")
            if cursor + 1 >= len(data) or data[cursor + 1] != 0x0A:
                fail(f"invalid {what}")
            return value, cursor + 2
        if byte < 0x30 or byte > 0x39:  # not an ASCII digit
            fail(f"invalid {what}")
        seen_digit = True
        digit = byte - 0x30
        if value > (MAX_I64 - digit) // 10:
            fail(f"{what} out of range")
        value = value * 10 + digit
        cursor += 1
    if not seen_digit or value <= 0 or require_lf:
        fail(f"invalid {what}")
    return value, cursor


def read_input() -> tuple[int, int]:
    data = sys.stdin.buffer.read()
    workload, cursor = parse_positive_decimal(data, 0, True, "workload number")
    n, cursor = parse_positive_decimal(data, cursor, False, "N")
    if cursor != len(data):
        fail("trailing input after second line")
    if workload < 1 or workload > 8:
        fail("unsupported workload number")
    return workload, n


# 1. Recursive Fibonacci: fib(n) returns n for n < 2, else
#    fib(n - 1) + fib(n - 2). No memoization.
def fib(n: int) -> int:
    if n < 2:
        return n
    return fib(n - 1) + fib(n - 2)


def fibonacci_workload(n: int) -> int:
    return fib(n)


# 2. Prime sieve over a fresh zeroed 64-integer array per iteration.
def sieve_workload(n: int) -> int:
    answer = 0
    for i in range(n):
        marked = [0] * 64
        limit = 48 + i % 16
        p = 2
        while p * p <= limit:
            if marked[p] == 0:
                multiple = p * p
                while multiple <= limit:
                    marked[multiple] = 1
                    multiple += p
            p += 1
        for value in range(2, limit + 1):
            if marked[value] == 0:
                answer += 1
    return answer


# 3. Matrix multiplication of flat 4x4 arrays, row/column/k loops.
def matrix_workload(n: int) -> int:
    answer = 0
    for i in range(n):
        a = [0] * 16
        b = [0] * 16
        c = [0] * 16
        for j in range(16):
            a[j] = (i + j) % 17
            b[j] = (i + 2 * j) % 13
        for row in range(4):
            for col in range(4):
                total = 0
                for k in range(4):
                    total += a[row * 4 + k] * b[k * 4 + col]
                c[row * 4 + col] = total
        answer += c[i % 16]
    return answer


# 4. Bubble sort: 15 full left-to-right adjacent passes over 16 entries.
def sort_workload(n: int) -> int:
    answer = 0
    for i in range(n):
        a = [0] * 16
        for j in range(16):
            a[j] = (i + 17 * j) % 31
        for _ in range(15):
            for j in range(15):
                if a[j] > a[j + 1]:
                    a[j], a[j + 1] = a[j + 1], a[j]
        answer += a[i % 16]
    return answer


# 5. String building: native concatenation, a new logical string each
#    time, no pre-sizing and no builder. The text is ASCII, so the
#    UTF-8 byte length is the final string's length in bytes.
def string_workload(n: int) -> int:
    answer = 0
    for i in range(n):
        s = str(i)
        for _ in range(8):
            s = s + "-yom"
        answer += len(s.encode("utf-8"))
    return answer


# 6. Bank transfers between two accounts starting at 1000 each.
def transfer(sender: int, receiver: int, amount: int) -> tuple[int, int]:
    if amount <= 0:
        fail("transfer amount must be positive")
    if amount > sender:
        fail("transfer amount exceeds sender balance")
    new_sender = sender - amount
    new_receiver = receiver + amount
    if new_sender != sender - amount:
        fail("sender balance delta mismatch")
    if new_receiver != receiver + amount:
        fail("receiver balance delta mismatch")
    return new_sender, new_receiver


def bank_workload(n: int) -> int:
    first = 1000
    second = 1000
    answer = 0
    for i in range(n):
        amount = i % 7 + 1
        if i % 2 == 0:
            first, second = transfer(first, second, amount)
        else:
            second, first = transfer(second, first, amount)
        answer += first
    return answer


# 7. Resource cleanup. The ticket is a mock: it holds no OS resource,
#    and an optimizer may eliminate unobservable cleanup where the
#    language allows it (see benchmarks/workloads/README.md).
class Ticket:
    __slots__ = ("id", "closed")

    def __init__(self, ticket_id: int) -> None:
        if ticket_id <= 0:
            fail("ticket id must be positive")
        self.id = ticket_id
        self.closed = False

    def close(self) -> None:
        if self.closed:
            fail("ticket already closed")
        self.closed = True
        self.id = 0

    def __enter__(self) -> "Ticket":
        return self

    def __exit__(self, exc_type, exc_value, traceback) -> bool:
        self.close()
        return False


def ticket_value(ticket: Ticket) -> int:
    return ticket.id % 97


def resource_workload(n: int) -> int:
    answer = 0
    for i in range(n):
        with Ticket(i + 1) as ticket:
            value = ticket_value(ticket)
            answer += value
    return answer


# 8. Result propagation with explicit tagged outcomes (no exceptions).
Outcome = tuple[bool, int]


def inner(i: int) -> Outcome:
    if i % 5 == 0:
        return False, 0
    return True, i % 101


def wrapper(i: int) -> Outcome:
    ok, value = inner(i)
    if not ok:
        return False, 0
    return True, value + 1


def result_workload(n: int) -> int:
    answer = 0
    for i in range(n):
        ok, value = wrapper(i)
        if ok:
            answer += value
        else:
            answer += 3
    return answer


def main() -> None:
    workload, n = read_input()
    if workload == 1:
        answer = fibonacci_workload(n)
    elif workload == 2:
        answer = sieve_workload(n)
    elif workload == 3:
        answer = matrix_workload(n)
    elif workload == 4:
        answer = sort_workload(n)
    elif workload == 5:
        answer = string_workload(n)
    elif workload == 6:
        answer = bank_workload(n)
    elif workload == 7:
        answer = resource_workload(n)
    elif workload == 8:
        answer = result_workload(n)
    else:
        fail("unsupported workload number")
    # Write bytes so stdout is LF-terminated even on Windows, where
    # text-mode output would translate "\n" to "\r\n".
    sys.stdout.buffer.write(f"{answer}\n".encode("ascii"))
    sys.stdout.buffer.flush()


if __name__ == "__main__":
    main()
