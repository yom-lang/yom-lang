"""Registry-free package preparation lab. Run in the application directory."""

import argparse
from http.client import HTTPSConnection, HTTPException
import os
from pathlib import Path
import re
import shutil
import stat
import sys
import tempfile

from package_files import (ARCHIVE, META, VERSION, WINDOWS, assemble, check_path, decode, digest,
                           encode, host, keys, load, matches, package_name, require)

LOCK = Path("yom.lock")
VENDOR = Path("vendor")


def source_id(source):
    pattern = (r"github\.com/([a-z0-9]+(?:-[a-z0-9]+)*/[a-z0-9][a-z0-9_-]*)"
               rf"@v({VERSION})")
    require(matches(pattern, source), "expected github.com/owner/repo@vX.Y.Z")
    return re.fullmatch(pattern, source).groups()


def https(domain, path, limit):
    connection = HTTPSConnection(domain, timeout=10)
    try:
        connection.request("GET", path, headers={"User-Agent": "yom-gh1"})
        response = connection.getresponse()
        require(response.status == 200, f"GitHub HTTP {response.status}: {path}")
        data = response.read(limit + 1)
        require(len(data) <= limit, f"response too large: {path}")
        require(response.length in (None, 0), f"incomplete response: {path}")
        return data
    finally:
        connection.close()


def resolve(repo, version, fetch):
    base = f"/repos/{repo}/git/"
    endpoint = f"ref/tags/v{version}"
    for _ in range(5):
        result = decode(fetch("api.github.com", base + endpoint, META))
        obj = result.get("object") if isinstance(result, dict) else None
        require(isinstance(obj, dict) and matches("[0-9a-f]{40}", obj.get("sha")),
                "invalid GitHub object")
        if obj.get("type") == "commit":
            return obj["sha"]
        require(obj.get("type") == "tag", "tag does not point to a commit")
        endpoint = "tags/" + obj["sha"]
    raise ValueError("too many annotated tags")


def download(repo, version, commit, fetch):
    def read(path, limit):
        return fetch("raw.githubusercontent.com", f"/{repo}/{commit}/{path}", limit)
    return load(read, version)


def exists(path):
    return os.path.lexists(path)


def regular(path, directory=False):
    info = path.lstat()
    expected = stat.S_ISDIR if directory else stat.S_ISREG
    require(expected(info.st_mode) and not getattr(info, "st_file_attributes", 0)
            & stat.FILE_ATTRIBUTE_REPARSE_POINT, f"unexpected file type: {path}")


def read_file(path, limit):
    regular(path)
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    require(len(data) <= limit, f"file too large: {path}")
    return data


def exact(path):
    if exists(path.parent):
        for item in path.parent.iterdir():
            if item.name.casefold() == path.name.casefold():
                require(item.name == path.name, f"ambiguous case: {path}")
    return exists(path)


def installed(root, version):
    regular(root, True)

    def read(path, limit):
        file = root / path
        if file.parent != root:
            regular(file.parent, True)
        return read_file(file, limit)

    name, files, symbols = load(read, version)
    allowed = {root / path for path in files}
    parents = {path.parent for path in allowed}
    for parent in parents:
        expected = {p.name for p in allowed | parents if p.parent == parent}
        require({p.name for p in parent.iterdir()} == expected, f"unexpected files in {parent}")
    return name, files, symbols


def locked(adding):
    if not exact(LOCK):
        require(adding, "missing yom.lock")
        return {}
    data = read_file(LOCK, META)
    obj = decode(data)
    keys(obj, {"format", "packages"}, "lock")
    entries = obj["packages"]
    require(obj["format"] == "gh1" and isinstance(entries, dict) and entries
            and encode(obj) == data, "invalid or noncanonical lock")
    repos = set()
    for name, entry in entries.items():
        package_name(name)
        keys(entry, {"source", "commit", "files"}, "lock record")
        repo, _ = source_id(entry["source"])
        require(repo not in repos, f"duplicate repository: {repo}")
        repos.add(repo)
        require(matches("[0-9a-f]{40}", entry["commit"]), "invalid commit")
        files = entry["files"]
        require(isinstance(files, dict) and "yom.toml" in files and len(files) in (2, 3)
                and all(matches("[0-9a-f]{64}", value) for value in files.values()),
                "invalid locked hashes")
        payload = set(files) - {"yom.toml", "native.json"}
        require(len(payload) == 1, "invalid locked file set")
        check_path(payload.pop(), "native.json" in files)
    return entries


def hashes(files):
    return {path: digest(data) for path, data in files.items()}


def publish(destinations, lock=None):
    """Trusted single writer; stage on the destination filesystem."""
    created = []
    made_vendor = False
    try:
        if destinations and not exists(VENDOR) and all(p.parent == VENDOR for p in destinations):
            VENDOR.mkdir()
            made_vendor = True
        for dest, files in destinations.items():
            require(not exact(dest), f"destination exists: {dest}")
            with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
                stage = Path(tmp) / "package"
                for path, data in files.items():
                    file = stage / path
                    file.parent.mkdir(parents=True, exist_ok=True)
                    file.write_bytes(data)
                stage.rename(dest)
                created.append(dest)
        if lock is not None:
            data = encode({"format": "gh1", "packages": lock})
            require(len(data) <= META, "lock too large")
            with tempfile.TemporaryDirectory(dir=".") as tmp:
                file = Path(tmp) / "lock"
                file.write_bytes(data)
                file.replace(LOCK)
    except Exception:
        for path in reversed(created):
            shutil.rmtree(path)
        if made_vendor:
            VENDOR.rmdir()
        raise


def manage(command, source, fetch):
    adding = command == "add"
    if adding:
        repo, version = source_id(source)
    entries = locked(adding)
    if exact(VENDOR):
        regular(VENDOR, True)
    pending = {}
    owners = {}

    def claim(name, symbols):
        for symbol in sorted(symbols):
            if symbol in owners:
                raise ValueError(f"symbol {symbol} claimed by {owners[symbol]} and {name}")
            owners[symbol] = name

    missing = []
    for name, record in entries.items():
        old_repo, old_version = source_id(record["source"])
        require(not adding or old_repo != repo, f"repository already locked: {old_repo}")
        root = VENDOR / name
        if not exact(root):
            require(command == "restore", f"missing {root}; run restore")
            missing.append((name, old_repo, old_version, record))
            continue
        actual, files, symbols = installed(root, old_version)
        require(actual == name and hashes(files) == record["files"], f"lock mismatch: {name}")
        claim(name, symbols)

    for name, old_repo, old_version, record in missing:
        actual, files, symbols = download(old_repo, old_version, record["commit"], fetch)
        require(actual == name and hashes(files) == record["files"], f"lock mismatch: {name}")
        claim(name, symbols)
        pending[VENDOR / name] = files

    if adding:
        commit = resolve(repo, version, fetch)
        name, files, symbols = download(repo, version, commit, fetch)
        require(name not in entries, f"package name conflict: {name}")
        claim(name, symbols)
        entries[name] = {"source": source, "commit": commit, "files": hashes(files)}
        pending[VENDOR / name] = files
    if pending:
        publish(pending, entries if adding else None)
    if adding:
        print(f'{name} = {{ path = "vendor/{name}" }}')
    else:
        print(f"verified {len(entries)} package(s)")


def main(argv=None, fetch=https):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("add").add_argument("source")
    commands.add_parser("verify")
    commands.add_parser("restore")
    pack = commands.add_parser("pack")
    for arg in ("name", "version", "export", "symbol"):
        pack.add_argument(arg)
    for arg in ("lib", "report", "out"):
        pack.add_argument(arg, type=Path)
    args = parser.parse_args(argv)
    try:
        if args.command == "pack":
            require(args.lib.suffix == (".lib" if host() == WINDOWS else ".a"),
                    "expected host static library")
            regular(args.out.parent, True)
            files = assemble(args.name, args.version, args.export, args.symbol,
                             read_file(args.lib, ARCHIVE), read_file(args.report, META).decode())
            publish({args.out: files})
        else:
            manage(args.command, getattr(args, "source", None), fetch)
    except (ValueError, OSError, HTTPException, RecursionError) as error:
        print(f"yompm: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
