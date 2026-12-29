#!/usr/bin/env python3
"""Persistent SQLite inventory worker for examples/sqlite_inventory.

Protocol (one request per line on stdin, one reply per line on stdout;
a short note on stderr precedes every reply):

    TOTAL    -> TOTAL <units> <items>
    LOW <n>  -> LOW <n> <name>=<qty>,...   ("-" when nothing is low)
    VALUE    -> VALUE <quantity*price_cents total>

On stdin EOF the worker notes "stdin closed" and replies "BYE <count>".
Only the Python standard library is used. The database is opened
read-only and must contain

    items(name TEXT, quantity INTEGER, price_cents INTEGER)
"""

import sqlite3
import sys
from pathlib import Path


def note(text):
    sys.stderr.buffer.write((text + "\n").encode("utf-8"))
    sys.stderr.buffer.flush()


def answer(text):
    sys.stdout.buffer.write((text + "\n").encode("utf-8"))
    sys.stdout.buffer.flush()


def handle(conn, line):
    parts = line.split()
    command = parts[0]
    if command == "TOTAL":
        units, items = conn.execute(
            "SELECT COALESCE(SUM(quantity), 0), COUNT(*) FROM items"
        ).fetchone()
        note("total query ok")
        return f"TOTAL {units} {items}"
    if command == "LOW":
        threshold = int(parts[1])
        if threshold < 0:
            raise ValueError("negative threshold")
        rows = conn.execute(
            "SELECT name, quantity FROM items WHERE quantity < ? "
            "ORDER BY quantity ASC, name ASC",
            (threshold,),
        ).fetchall()
        detail = ",".join(f"{name.replace(chr(10), ' ').replace(chr(13), ' ')}={quantity}"
                          for name, quantity in rows)
        note("low query ok")
        return f"LOW {threshold} {detail if detail else '-'}"
    if command == "VALUE":
        (cents,) = conn.execute(
            "SELECT COALESCE(SUM(quantity * price_cents), 0) FROM items"
        ).fetchone()
        note("value query ok")
        return f"VALUE {cents}"
    note("unknown request")
    return "ERROR unknown request"


def main(argv):
    if len(argv) != 2:
        note("usage: worker.py DATABASE")
        return 2
    database = Path(argv[1])
    if not database.is_file():
        note("cannot open database")
        return 2
    try:
        conn = sqlite3.connect(f"{database.resolve().as_uri()}?mode=ro", uri=True)
    except sqlite3.Error:
        note("cannot open database")
        return 2
    requests = 0
    try:
        for raw in sys.stdin:
            line = raw.strip()
            if not line:
                continue
            try:
                reply = handle(conn, line)
            except (IndexError, ValueError, sqlite3.Error):
                note("query failed")
                reply = "ERROR query failed"
            answer(reply)
            requests += 1
    finally:
        conn.close()
    note("stdin closed")
    answer(f"BYE {requests}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
