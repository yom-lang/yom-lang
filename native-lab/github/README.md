# GitHub package lab

Standalone Python 3.11+ experiment. See the [schematic and work orders](ROADMAP.md).
The commands below run on a remote qualification host. The repository's
remote-only build and test policy still applies.

## Two public packages to try

The [`arithmetic`](https://github.com/yom-lang/fixture-arithmetic/tree/v1.0.0)
and [`stock`](https://github.com/yom-lang/fixture-stock/tree/v1.0.0) source
fixtures each have a root `yom.toml`. From a fresh application directory,
use the path to this branch's `native-lab/github/yompm.py`:

```powershell
py -3.11 $tool add github.com/yom-lang/fixture-arithmetic@v1.0.0
py -3.11 $tool add github.com/yom-lang/fixture-stock@v1.0.0
py -3.11 $tool verify
```

Copy the two printed bindings into the application's `yom.toml`:

```toml
[dependencies]
arithmetic = { path = "vendor/arithmetic" }
stock = { path = "vendor/stock" }
```

```yom
import arithmetic
import stock

fn main():
    print(arithmetic.add(2, 3))
    print(stock.needed(8, 3))
    print(stock.needed(3, 8))
```

Expected output: `5`, `5`, `0` on separate lines. On a new checkout with
the lock but no vendor directory, use `py -3.11 $tool restore`, then verify.
`qualify.py` exercises this flow on the two GitHub-hosted runners. Its
restore transport permits only the pinned raw files and its verify transport
rejects every request. The compiler receives ordinary local path dependencies;
the runner itself is network-enabled.

## Maintainer

Copy the contents of `example/library/` into the **root** of a public GitHub
repository you control. Include the license and documentation. The package
name `arithmetic` comes from `yom.toml`, not the repository basename. Commit
the files, then create a Git tag `v1.0.0` on that commit. The tag must match
`[package] version = "1.0.0"`. No registry registration or release upload.
Use a new version for changes; never move an existing tag.

## Consumer

From a copy of `example/app/`, with the script path and owner/repo replaced:

```powershell
py -3.11 ../../yompm.py add github.com/team/math@v1.0.0
py -3.11 ../../yompm.py verify
```

On Linux use `python3` instead of `py -3.11`. In your own application, copy
the printed line into `[dependencies]` in `yom.toml` (already done in the
example), then use normal `import arithmetic`. Review and commit `yom.lock`
and the manifest. On a fresh checkout use `restore`, then `verify`. Keep
vendor files byte-identical; avoid checkout line-ending conversion.

```yom
import arithmetic

fn main():
    print(arithmetic.add(2, 3))
```

`add` and `restore` are explicit network operations. `verify` is offline.
The current compiler reads the path dependency, **not** this experimental
lock; run verification separately before compiling. Existing local projects
and their manifests are never upgraded automatically.

## Maintainer: native variant

The lab takes **prebuilt** inputs. For example, for the existing Windows
HTTP fixture, save the maintainer build's native-static-libs note as
`report.txt`, then assemble a new directory:

```powershell
py -3.11 yompm.py pack http_demo 0.1.0 get_status yom_http_status_v1_count http_demo.lib report.txt packaged
```

On Linux use the `.a` archive and Linux report. Review the generated files
and redistribution terms before committing them to a repository root.
Only install native code from maintainers you trust. The first tag lookup
trusts GitHub and the maintainer; subsequent restores pin the commit and
the bytes. The tool cannot prove what an archive implements.

The [lab contract](PM-GH1.md) specifies supported names, sizes and paths.
One dependency-free module per repository, exact release tags only. Native
packages support one host per tag in this experiment. A missing directory
can be restored; inspect changed files yourself rather than expecting
restore to overwrite local work. Do not run concurrent writers.
