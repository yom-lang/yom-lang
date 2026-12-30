import contextlib
import io
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import package_files as pkg
import yompm as pm

EXAMPLE = Path(__file__).resolve().parent / "example/library"
ID = "github.com/team/math@v1.0.0"
COMMIT = "a" * 40
WINDOWS = os.name == "nt"
SUFFIX = ".lib" if WINDOWS else ".a"
REPORT = "native-static-libs: " + ("m.lib" if WINDOWS else "-lm")
ROOT = Path("vendor/arithmetic")
ENTRY = "src/library.yom"


def snapshot():
    return {str(p): (os.readlink(p) if p.is_symlink() else p.read_bytes() if p.is_file() else None)
            for p in Path(".").rglob("*")}


class Lab(unittest.TestCase):
    def setUp(self):
        self.enterContext(contextlib.chdir(self.enterContext(tempfile.TemporaryDirectory())))
        self.enterContext(patch("subprocess.Popen", side_effect=AssertionError("subprocess")))
        self.enterContext(patch("os.system", side_effect=AssertionError("shell")))
        self.enterContext(patch("socket.create_connection", side_effect=AssertionError("network")))
        self.files = {path: (EXAMPLE / path).read_bytes() for path in ("yom.toml", ENTRY)}
        self.calls = []
        self.depth = 0

    def fetch(self, domain, path, limit):
        self.calls.append((domain, path))
        if domain == "api.github.com":
            if self.depth:
                self.depth -= 1
                return pkg.encode({"object": {"type": "tag", "sha": "b" * 40}})
            return pkg.encode({"object": {"type": "commit", "sha": COMMIT}})
        self.assertEqual(domain, "raw.githubusercontent.com")
        self.assertIn("/" + COMMIT + "/", path)
        return self.files[path.split("/" + COMMIT + "/")[1]]

    def cli(self, *args, error=None, calls=0):
        before = snapshot()
        self.calls.clear()
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            status = pm.main(args, self.fetch)
        self.assertEqual(status, int(error is not None), output.getvalue())
        self.assertEqual(len(self.calls), calls, self.calls)
        if error:
            self.assertIn(error, output.getvalue())
            self.assertEqual(snapshot(), before)
        return output.getvalue()

    def test_exact_tag_offline_and_restore(self):
        self.assertIn('arithmetic = { path = "vendor/arithmetic" }',
                      self.cli("add", ID, calls=3))
        self.assertEqual(self.calls[0], ("api.github.com", "/repos/team/math/git/ref/tags/v1.0.0"))
        lock = pm.LOCK.read_bytes()
        self.assertEqual(pkg.decode(lock)["packages"]["arithmetic"]["files"],
                         {p: pkg.digest(b) for p, b in self.files.items()})
        before = snapshot()
        self.cli("verify")
        self.cli("restore")
        self.assertEqual(snapshot(), before)
        ROOT.rename("saved")
        self.depth = 5  # a new lookup of the tag would fail
        self.cli("restore", calls=2)
        self.assertEqual(self.depth, 5)
        self.assertEqual(pm.LOCK.read_bytes(), lock)
        ROOT.rename("saved2")
        self.files[ENTRY] += b"\n"
        self.cli("restore", error="lock mismatch", calls=2)

    def test_determinism_and_depth(self):
        self.depth = 5
        self.cli("add", ID, error="too many", calls=5)
        self.depth = 4
        self.cli("add", ID, calls=7)
        lock = pm.LOCK.read_bytes()
        Path("vendor").rename("first")
        pm.LOCK.unlink()
        self.cli("add", ID, calls=3)
        self.assertEqual(lock, pm.LOCK.read_bytes())

    def test_https(self):
        with patch("yompm.HTTPSConnection") as conn:
            response = conn.return_value.getresponse.return_value
            response.status = 302
            with self.assertRaisesRegex(ValueError, "HTTP 302"):
                pm.https("api.github.com", "/test", 2)
            conn.assert_called_once_with("api.github.com", timeout=10)
            response.status = 200
            response.read.return_value = b"abc"
            with self.assertRaisesRegex(ValueError, "too large"):
                pm.https("api.github.com", "/test", 2)
            response.read.assert_called_once_with(3)
            response.read.side_effect = TimeoutError()
            with self.assertRaises(TimeoutError):
                pm.https("api.github.com", "/test", 2)
            self.assertEqual(conn.return_value.close.call_count, 3)

    def test_invalid_ids(self):
        for bad in ["math.git", "math:22", "math?x", "math/other", "..", "Math", "%6dath"]:
            self.cli("add", ID.replace("math", bad), error="expected github")
        self.cli("add", ID.replace("1.0", "01.0"), error="expected github")

    def test_manifest(self):
        original = self.files["yom.toml"]
        self.cli("add", ID.replace("1.0", "2.0"), error="version", calls=2)
        self.files["yom.toml"] += b"\n[dependencies]\n"
        self.cli("add", ID, error="manifest", calls=2)
        for bad in ["C:/a.yom", "//host/a.yom", "a\\\\b.yom", "A.yom", "con.yom", "../a.yom"]:
            self.files["yom.toml"] = original.replace(ENTRY.encode(), bad.encode())
            self.cli("add", ID, error="path", calls=2)

    def test_existing_and_conflicts(self):
        ROOT.mkdir(parents=True)
        self.cli("add", ID, error="destination exists", calls=3)
        ROOT.rmdir()
        self.cli("add", ID, calls=3)
        self.cli("add", ID, error="already locked")
        self.cli("add", ID.replace("team", "other"), error="name conflict", calls=3)
        (ROOT / "extra").touch()
        self.cli("verify", error="unexpected files")
        (ROOT / "extra").unlink()
        (ROOT / ENTRY).write_bytes(b"changed")
        self.cli("restore", error="lock mismatch")
        pm.LOCK.write_bytes(pm.LOCK.read_bytes().replace(pkg.digest(self.files[ENTRY]).encode(), b"x"))
        self.cli("restore", error="locked hashes")
        pm.LOCK.write_text("{}")
        self.cli("add", ID, error="lock")

    def test_links_and_rollback(self):
        Path("other").mkdir()
        if WINDOWS:
            import _winapi
            _winapi.CreateJunction(str(Path("other").absolute()), str(pm.VENDOR.absolute()))
            try:
                self.cli("add", ID, error="file type")
            finally:
                pm.VENDOR.rmdir()
        else:
            pm.VENDOR.symlink_to("other")
            self.cli("add", ID, error="file type")
            pm.VENDOR.unlink()
        with patch.object(Path, "replace", side_effect=OSError("failed lock")):
            self.cli("add", ID, calls=3, error="failed lock")
        if WINDOWS:
            return
        self.cli("add", ID, calls=3)
        (ROOT / ENTRY).unlink()
        (ROOT / ENTRY).symlink_to(Path("other").absolute())
        self.cli("verify", error="file type")

    def test_invalid_locked_path_before_restore(self):
        self.cli("add", ID, calls=3)
        ROOT.rename("saved")
        pm.LOCK.write_bytes(pm.LOCK.read_bytes().replace(ENTRY.encode(), b"../other.yom"))
        self.cli("restore", error="path")

    def test_multi_package_restore(self):
        self.cli("add", ID, calls=3)
        source = self.files
        self.native("zipped")
        self.cli("add", ID.replace("team", "other"), calls=4)
        self.cli("verify")
        pm.VENDOR.rename("backup")
        native = self.files
        self.files = {**source, **native}
        get = self.fetch
        def route(domain, path, limit):
            self.files = native if path.startswith("/other/") else source
            return get(domain, path, limit)
        self.fetch = route
        native["lib/zipped" + SUFFIX] = b"changed"
        self.cli("restore", error="digest", calls=5)
        native["lib/zipped" + SUFFIX] = b"fixture"
        self.cli("restore", calls=5)
        self.cli("verify")

    def test_pack(self):
        self.assertEqual(pkg.library_names("native-static-libs: a.lib b.lib a.lib", pkg.WINDOWS),
                         ["a", "b"])
        library = "input" + SUFFIX
        Path(library).write_bytes(b"fixture")
        args = ["pack", "math", "1.0.0", "count", "yom_math_v1_count", library, "note", "out"]
        for bad in ["m.lib /foo", "../x.lib", "bad/path.lib", ""] if WINDOWS else [
                "-lm -Wl,foo", "-lm ../x.a", "-lbad/path", ""]:
            Path("note").write_text("native-static-libs: " + bad)
            self.cli(*args, error="native-static" if not bad else "unsupported")
        Path("note").write_text("note: " + REPORT + (" c.lib m.lib" if WINDOWS else " -lc -lm"))
        self.cli(*args)
        self.cli(*args, error="destination exists")
        obj = pkg.decode(Path("out/native.json").read_bytes())
        self.assertEqual(obj["system_libraries"], ["m", "c"])
        self.assertEqual(obj["artifact"]["sha256"], pkg.digest(b"fixture"))

    def native(self, name):
        self.files = pkg.assemble(name, "1.0.0", "count", "yom_shared_v1_count",
                                  b"fixture", REPORT)

    def test_native_symbols(self):
        self.native("first")
        self.depth = 4
        self.cli("add", ID, calls=8)
        self.cli("verify")
        self.native("second")
        self.cli("add", ID.replace("team", "other"), error="first and second", calls=4)

    def test_native_metadata(self):
        self.native("first")
        raw = self.files["native.json"]
        other = pkg.LINUX if WINDOWS else pkg.WINDOWS
        for key, value in [("schema", True), ("abi_major", 2), ("target", other),
                           ("system_libraries", ["-lm"])]:
            self.files["native.json"] = pkg.encode({**pkg.decode(raw), key: value})
            self.cli("add", ID, calls=3, error=key)
        self.files["native.json"] = raw.replace(pkg.PROFILE.encode(), b"other")
        self.cli("add", ID, calls=3, error="profile")
        self.files["native.json"] = b'{"schema":1,' + raw[1:]
        self.cli("add", ID, calls=3, error="duplicate")
        self.files["native.json"] = raw
        self.files["lib/first" + SUFFIX] = b"changed"
        self.cli("add", ID, calls=4, error="digest")


if __name__ == "__main__":
    unittest.main()
