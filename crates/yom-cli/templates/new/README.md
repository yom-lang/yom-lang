# __PROJECT_NAME__

Starter Yom project created by `yom new`. The program lives in
`src/main.yom` and already includes a small passing test.

## Quick start

From this folder, with the installed `yom` executable on `PATH`:

```text
yom check src/main.yom
yom test src/main.yom
yom run src/main.yom
```

`yom run` builds a temporary executable and runs it. To keep the executable:

```text
yom build src/main.yom -o hello
```

(On Windows use `-o hello.exe` when you want to launch it directly.)

Building and running need a host C linker: `cc` on Linux x86-64, or
Visual Studio Build Tools (Desktop development with C++) on Windows. Yom
automatically locates and initializes an installed x64 MSVC toolchain when
`YOM_CC` is unset, so a normal PowerShell or Command Prompt works. The Yom
runtime and bundled standard library are already embedded in the `yom`
executable.

## Documentation

__DOCS_SECTION__

For coding agents, read `AGENTS.md` in this folder first. It summarizes the
ownership, contract, error-handling and standard-library rules and points to
the documentation bundled with your Yom installation.
