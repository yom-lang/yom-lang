"""Explicit preparation, then offline consumption with no provider source tree."""

import ctypes
import errno
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
SDK = HERE.parents[2] / "sdk/yni"
WIN = os.name == "nt"
EXE = ".exe" if WIN else ""
TARGET = "x86_64-pc-windows-msvc" if WIN else "x86_64-unknown-linux-gnu"
TOOLS = ("cargo", "rustc", "rustup", "python", "python3", "py", "make", "cmake",
         "ninja", "build", "build-script-build", "prepare", "generate", "yni")


def prepare_archive(root, language, name, description, providers):
    package = root / name
    package.mkdir()
    archive = package / (name + (".lib" if WIN else ".a"))
    with TemporaryDirectory() as temp:
        work = Path(temp) / "generated"
        subprocess.run([sys.executable, "-B", SDK / "generate.py", description,
                        work], check=True)
        for suffix in ("h", "c", "rs"):
            shutil.copy(providers / f"provider.{suffix}", work)

        def run(*cmd):
            subprocess.run(cmd, cwd=work, check=True)

        if language == "rust":
            rust = ["rustc", "--edition=2021", "-C", "panic=abort", "-D", "warnings"]
            run(*rust, f"--crate-name={name}", "--crate-type=staticlib", "adapter.rs",
                "-o", archive)
        elif WIN:
            run("cl", "/nologo", "/std:c11", "/WX", "/MD", "/c", "adapter.c", "provider.c")
            run("lib", "/nologo", f"/OUT:{archive}", "adapter.obj", "provider.obj")
        else:
            run("cc", "-std=c11", "-Werror", "-c", "adapter.c", "provider.c")
            run("ar", "rcs", archive, "adapter.o", "provider.o")
        fragment = json.loads((work / "exports.json").read_bytes())

    libs = ["synchronization", "ws2_32", "ntdll", "userenv"] if WIN and language == "rust" else []
    descriptor = dict(fragment, target=TARGET, system_libraries=libs, artifact={
        "path": archive.name, "sha256": hashlib.sha256(archive.read_bytes()).hexdigest()})
    (package / "native.json").write_text(json.dumps(descriptor))
    (package / "yom.toml").write_text(f'''schema_version = 1
[package]
name = "{name}"
version = "0.1.0"
[native]
descriptor = "native.json"
''')
    return archive


def prepare(root, language):
    prepare_archive(root, language, "picture", HERE / "scalar.json", SDK / "fixtures/v4/scalar")
    app = root / "app"
    app.mkdir()
    shutil.copy(HERE / "consumer.yom", app / "main.yom")
    (app / "yom.toml").write_text('''schema_version = 1
[package]
name = "consumer"
version = "0.1.0"
entry = "main.yom"
[dependencies]
picture = { path = "../picture" }
''')


def recorders(tools):
    tools.mkdir()
    with TemporaryDirectory() as temp:
        src = Path(temp) / "record.c"
        src.write_text(r'''
#include <stdio.h>
#include <stdlib.h>
int main(void) {
    FILE *f = fopen(getenv("INVOCATIONS"), "a");
    if (!f) return 98;
    fputs("invoked\n", f);
    fclose(f);
    return 97;
}
''')
        binary = Path(temp) / ("record" + EXE)
        cmd = (["cl", "/nologo", "/D_CRT_SECURE_NO_WARNINGS", src, f"/Fe:{binary}"]
               if WIN else ["cc", src, "-o", binary])
        subprocess.run(cmd, cwd=temp, check=True)
        for name in TOOLS:
            shutil.copy(binary, tools / (name + EXE))


def deny_linux_network():
    # This qualification process and its descendants only. No host configuration.
    lib = ctypes.CDLL("libseccomp.so.2")
    lib.seccomp_init.restype = ctypes.c_void_p
    ctx = ctypes.c_void_p(lib.seccomp_init(0x7fff0000))  # SCMP_ACT_ALLOW
    if not ctx:
        raise RuntimeError("seccomp initialization failed")
    try:
        for name in (b"socket", b"connect", b"io_uring_setup"):
            nr = lib.seccomp_syscall_resolve_name(name)
            if nr < 0 or lib.seccomp_rule_add(ctx, 0x50000 | errno.EPERM, nr, 0):
                raise RuntimeError(f"cannot deny {name!r}")
        if lib.seccomp_load(ctx):
            raise RuntimeError("cannot load network isolation")
    finally:
        lib.seccomp_release(ctx)


def consume(base, expected=b"1\n0\n3\n", tests=None, controls=()):
    if not WIN:
        deny_linux_network()
    # TEST-NET-1; a timeout or missing route is not evidence of policy denial.
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
            probe.settimeout(3)
            probe.connect(("192.0.2.1", 9))
    except PermissionError as error:
        if error.errno not in (errno.EPERM, errno.EACCES) and getattr(error, "winerror", 0) != 10013:
            raise
    else:
        raise RuntimeError("network negative control failed")

    tools = base / "tools"
    log = base / "invocations"
    os.environ.update(PATH=str(tools) + os.pathsep + os.environ["PATH"],
                      INVOCATIONS=str(log), TMP=str(base), TEMP=str(base), TMPDIR=str(base),
                      CARGO=str(tools / ("cargo" + EXE)), RUSTC=str(tools / ("rustc" + EXE)))
    app = base / "consumer/app"
    for tool in TOOLS:
        # Windows CreateProcess searches the parent executable's directory
        # before PATH. Launch from cmd (not python.exe's own directory) so
        # the python control exercises the same PATH as the isolated CLI.
        cmd = [os.environ["COMSPEC"], "/d", "/c", tool] if WIN else [tool]
        if subprocess.run(cmd, cwd=app).returncode != 97 or log.read_text() != "invoked\n":
            raise RuntimeError(f"recorder control failed: {tool}")
        log.unlink()
    cli = base / ("yom" + EXE)
    binary = base / ("demo" + EXE)
    for cmd in ([cli, "check", "main.yom"], [cli, "test", "main.yom"],
                [cli, "build", "main.yom", "-o", binary], [cli, "run", "main.yom"], [binary]):
        output = subprocess.run(cmd, cwd=app, check=True, stdout=subprocess.PIPE).stdout
        if cmd[0] == binary or cmd[1] == "run":
            if output.replace(b"\r\n", b"\n") != expected:
                raise RuntimeError(f"unexpected {cmd} output: {output!r}")
        elif cmd[1] == "test" and tests is not None:
            summary = f"test result: ok. {tests} passed; 0 failed".encode()
            if summary not in output.splitlines():
                raise RuntimeError(f"missing tests: {output!r}")
        if log.exists():
            raise RuntimeError(f"prohibited tool invoked by {cmd}")

    for directory, valid in controls:
        result = subprocess.run([cli, "run", "main.yom"], cwd=base / directory, capture_output=True)
        if (result.returncode != (0 if valid else 1) or log.exists() or
                (not valid and b"invariant failed" not in result.stderr)):
            raise RuntimeError(f"unexpected invariant control {directory}: {result}")


def windows_consume(base):
    # Disposable GitHub-hosted VM only. A per-user rule covers even randomly
    # named test binaries and linker descendants, without blocking the runner.
    if (os.environ.get("GITHUB_ACTIONS") != "true" or
            os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted"):
        raise RuntimeError("Windows isolation requires a disposable hosted runner")
    shutil.copy(__file__, base / "worker.py")
    # Start-Process under a different user may reconstruct PATH. Copy only
    # developer-shell lookup paths, never the runner's credentials or full env.
    paths = {k: os.environ[k] for k in ("PATH", "LIB", "LIBPATH", "INCLUDE") if k in os.environ}
    (base / "msvc.json").write_text(json.dumps(paths), encoding="ascii")
    policy = r'''
$ErrorActionPreference = 'Stop'
Import-Module Microsoft.PowerShell.Security, Microsoft.PowerShell.LocalAccounts, NetSecurity
$id = 'yni' + [guid]::NewGuid().ToString('N').Substring(0,12)
$password = ConvertTo-SecureString ([guid]::NewGuid().ToString('N') + 'Z!9') -AsPlainText -Force
$user = New-LocalUser -Name $id -Password $password
try {
    Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $user
    $sid = $user.SID.Value
    $rule = New-NetFirewallRule -Name $id -DisplayName $id -Profile Any -Direction Outbound `
        -Action Block -LocalUser "D:(A;;CC;;;$sid)"
    try {
        icacls . /grant "*${sid}:(OI)(CI)M" /T | Out-Null
        if ($LASTEXITCODE) { throw 'consumer permissions failed' }
        $cred = [pscredential]::new("$env:COMPUTERNAME\$id", $password)
        $p = Start-Process -Credential $cred -FilePath $env:F08_PYTHON `
            -ArgumentList '-B worker.py --consume' -WorkingDirectory $PWD.Path `
            -RedirectStandardOutput out.log -RedirectStandardError err.log -PassThru -Wait
        Get-Content out.log,err.log
        if ($p.ExitCode -ne 0) { throw "isolated worker failed: $($p.ExitCode)" }
    } finally { Remove-NetFirewallRule -Name $id }
} finally { Remove-LocalUser -Name $id }
'''
    # The enclosing workflow uses pwsh 7. Windows PowerShell 5 must discover
    # its own built-in modules, not attempt to load the PowerShell 7 binaries.
    env = dict(os.environ, F08_PYTHON=sys.executable)
    env.pop("PSMODULEPATH", None)
    subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", policy],
                   cwd=base, env=env, check=True)


def main():
    if sys.argv[1:] == ["--consume"]:
        if WIN:
            os.environ.update(json.loads(Path("msvc.json").read_bytes()))
        plan = Path("consumption.json")
        options = json.loads(plan.read_bytes()) if plan.exists() else {}
        if "expected" in options:
            options["expected"] = options["expected"].encode()
        consume(Path.cwd(), **options)
        return
    cli = Path(sys.argv[1]).resolve(strict=True)
    for language in ("c", "rust"):
        with TemporaryDirectory() as temp:
            base = Path(temp).resolve()
            root = base / "consumer"
            root.mkdir()
            prepare(root, language)
            recorders(base / "tools")
            shutil.copy(cli, base / ("yom" + EXE))
            if WIN:
                windows_consume(base)
            else:
                subprocess.run([sys.executable, "-B", HERE / "consumer.py", "--consume"],
                               cwd=base, check=True)
            print(f"{language}: offline archive-only consumption passed", flush=True)


if __name__ == "__main__":
    main()
