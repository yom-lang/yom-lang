use super::{Command::*, Result, github, packages::manage, target};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path};
const ID: &str = "github.com/team/one@v1.0.0";
const SECOND: &str = "github.com/team/two@v1.0.0";
const PIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const APP: &str = "schema_version = 1\n[package]\nname = \"app\"\nversion = \"1.0.0\"\nentry = \"main.yom\"\n[dependencies]\nlocal = { path = \"../local\" } # keep";
fn app() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("yom.toml"), APP).unwrap();
    dir
}
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}
fn offline(url: &str, _: usize) -> Result<Vec<u8>> {
    panic!("unexpected network: {url}")
}
fn reference() -> Vec<u8> {
    json!({"object":{"type":"commit","sha":PIN}})
        .to_string()
        .into_bytes()
}
fn source(url: &str, _: usize) -> Result<Vec<u8>> {
    if url.starts_with("https://api.github.com/") {
        return Ok(reference());
    }
    assert!(url.contains(PIN));
    if url.ends_with("yom.toml") {
        return Ok(include_bytes!("../../example/library/yom.toml").to_vec());
    }
    assert!(url.ends_with("src/library.yom"));
    Ok(include_bytes!("../../example/library/src/library.yom").to_vec())
}

#[test]
fn grammar_and_request_limits() {
    for bad in [
        "Team/a", "a--b/a", "a/b.git", "a/%2f", "a/a?x", "a/../b", "a:80/b",
    ] {
        assert!(github::source(&format!("github.com/{bad}@v1.0.0")).is_err())
    }
    assert!(github::source("github.com/a/b@v01.1.1").is_err());
    let mut calls = 0;
    assert!(
        github::resolve("a/b", "1.0.0", &mut |_, _| {
            calls += 1;
            Ok(json!({"object":{"type":"tag","sha":PIN}})
                .to_string()
                .into_bytes())
        })
        .is_err()
    );
    assert_eq!(calls, 5);
    let dir = app();
    for entry in [
        "src/con.yom",
        "src//lib.yom",
        "../lib.yom",
        "lib.YOM",
        "./lib.yom",
    ] {
        assert!(
            manage(
                dir.path(),
                Add(ID),
                |url, n| {
                    assert!(!url.ends_with(".yom"));
                    Ok(String::from_utf8(source(url, n)?)?
                        .replace("src/library.yom", entry)
                        .into_bytes())
                },
                replace
            )
            .is_err()
        );
    }
    assert!(
        manage(
            dir.path(),
            Add(ID),
            |url, n| {
                if url.ends_with(".yom") {
                    Ok(vec![b'x'; n + 1])
                } else {
                    source(url, n)
                }
            },
            replace
        )
        .is_err()
    );
    assert!(!dir.path().join("vendor").exists())
}

#[test]
fn pinned_restore_and_offline_integrity() -> Result<()> {
    let dir = app();
    let root = dir.path();
    manage(root, Add(ID), source, replace)?;
    let text = fs::read_to_string(root.join("yom.toml"))?;
    assert!(text.starts_with(APP));
    let lock = fs::read(root.join("yom.lock"))?;
    manage(root, Restore, offline, replace)?;
    assert!(manage(root, Add(ID), offline, replace).is_err());
    assert!(manage(root, Add(SECOND), source, replace).is_err());
    fs::remove_dir_all(root.join("vendor"))?;
    manage(
        root,
        Restore,
        |url, n| {
            assert!(url.starts_with(&format!(
                "https://raw.githubusercontent.com/team/one/{PIN}/"
            )));
            source(url, n)
        },
        replace,
    )?;
    assert_eq!(fs::read(root.join("yom.lock"))?, lock);
    fs::write(root.join("yom.lock"), [lock.clone(), vec![b' ']].concat())?;
    assert!(manage(root, Add(SECOND), offline, replace).is_err());
    fs::write(root.join("yom.lock"), lock)?;
    fs::write(root.join("yom.toml"), text.replace("vendor/", "other/"))?;
    assert!(manage(root, Verify, offline, replace).is_err());
    fs::write(root.join("yom.toml"), text)?;
    fs::write(root.join("vendor/arithmetic/src/library.yom"), b"modified")?;
    assert!(manage(root, Restore, offline, replace).is_err());
    Ok(())
}

#[test]
fn failed_manifest_swap_rolls_back() -> Result<()> {
    let dir = app();
    let root = dir.path();
    let fail = |_: &Path, _: &Path| Err(io::Error::other("injected"));
    assert_eq!(
        manage(root, Add(ID), source, fail).unwrap_err().to_string(),
        "injected"
    );
    assert!(!root.join("vendor").exists() && !root.join("yom.lock").exists());
    assert_eq!(fs::read_to_string(root.join("yom.toml"))?, APP);
    manage(root, Add(ID), source, replace)?;
    let before = fs::read(root.join("yom.lock"))?;
    assert_eq!(
        manage(
            root,
            Add(SECOND),
            |url, n| {
                Ok(String::from_utf8(source(url, n)?)?
                    .replace("arithmetic", "second")
                    .into_bytes())
            },
            fail
        )
        .unwrap_err()
        .to_string(),
        "injected"
    );
    assert_eq!(fs::read(root.join("yom.lock"))?, before);
    manage(root, Verify, offline, replace)?;
    Ok(())
}

#[test]
fn prebuilt_rejections() -> Result<()> {
    let dir = app();
    let root = dir.path();
    let path = if cfg!(windows) {
        "lib/count.lib"
    } else {
        "lib/count.a"
    };
    for mode in ["target", "tamper", "same", "valid", "other"] {
        let name = if mode == "other" { "other" } else { "count" };
        let mut fetched = false;
        let result = manage(
            root,
            Add(if mode == "other" { SECOND } else { ID }),
            |url, _| {
                if url.starts_with("https://api.") {
                    return Ok(reference());
                }
                if url.ends_with("yom.toml") {
                    return Ok(format!("schema_version = 1\n[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n[native]\ndescriptor = \"native.json\"\n").into_bytes());
                }
                if url.ends_with("native.json") {
                    let export =
                        json!({"profile":"borrowed_bytes_to_int_v1","symbol":"yom_count_v1_count"});
                    let mut desc = json!({"schema":1,"abi_major":1,"package":name,
                    "target":if mode=="target"{"wrong"}else{target::DEFAULT_TARGET.triple()},
                    "artifact":{"path":path,"sha256":format!("{:x}",Sha256::digest(b"fixture"))},
                    "exports":{"count":export}});
                    if mode == "same" {
                        desc["exports"]["alias"] = export;
                    }
                    return Ok(serde_json::to_vec(&desc)?);
                }
                assert!(url.ends_with(path));
                fetched = true;
                Ok(if mode == "tamper" {
                    b"bad".to_vec()
                } else {
                    b"fixture".to_vec()
                })
            },
            replace,
        );
        assert_eq!(fetched, mode != "target");
        if mode == "valid" {
            result?;
        } else {
            let reason = match mode {
                "target" => "target",
                "tamper" => "sha256",
                _ => "duplicate symbol",
            };
            let error = result.unwrap_err().to_string();
            assert!(error.contains(reason), "{error}");
            assert!(!root.join("vendor").join(name).exists())
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires CI maintainer output"]
fn install_prepared() -> Result<()> {
    let base = std::path::PathBuf::from(std::env::var_os("GH3_FIXTURE").unwrap());
    for app in ["first", "second"] {
        let root = base.join(app);
        let mut fetch = |url: &str, _: usize| {
            if url.starts_with("https://api.") {
                return Ok(reference());
            }
            let prefix = format!("https://raw.githubusercontent.com/team/one/{PIN}/");
            Ok(fs::read(
                base.join("packed").join(url.strip_prefix(&prefix).unwrap()),
            )?)
        };
        manage(&root, Add(ID), &mut fetch, replace)?;
        fs::remove_dir_all(root.join("vendor"))?;
        manage(&root, Restore, &mut fetch, replace)?;
        manage(&root, Verify, offline, replace)?;
    }
    Ok(())
}
