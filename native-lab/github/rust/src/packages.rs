use crate::{
    Command, META, Result,
    github::{self, Fetch, hex, source},
    native, project, target,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

const MANIFEST: &str = "yom.toml";
const DESCRIPTOR: &str = "native.json";
const LOCK: &str = "yom.lock";
const ARCHIVE: usize = 64 << 20;
const SOURCE: usize = 4 << 20;
type Files = BTreeMap<String, String>;
type Names = BTreeSet<String>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    format: String,
    packages: BTreeMap<String, Record>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    commit: String,
    files: Files,
    source: String,
}

fn stem(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !matches!(s, "con" | "prn" | "aux" | "nul")
        && !matches!(
            s.as_bytes(),
            [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
        )
}

fn payload(path: &str, binary: bool) -> Result<()> {
    let name = if binary {
        path.strip_prefix("lib/")
            .and_then(|p| p.strip_suffix(if cfg!(windows) { ".lib" } else { ".a" }))
    } else {
        path.strip_prefix("src/")
            .unwrap_or(path)
            .strip_suffix(".yom")
    };
    if !name.is_some_and(stem) {
        return Err(format!("invalid payload path: {path}").into());
    }
    Ok(())
}

impl Lock {
    fn encode(&self) -> Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec(self)?;
        bytes.push(b'\n');
        if bytes.len() > META {
            return Err("lock too large".into());
        }
        Ok(bytes)
    }
    fn parse(bytes: &[u8]) -> Result<Self> {
        let lock: Self = serde_json::from_slice(bytes)?;
        if lock.format != "gh1" || lock.packages.is_empty() || lock.encode()? != bytes {
            return Err("invalid or noncanonical lock".into());
        }
        let mut repos = BTreeSet::new();
        for (name, r) in &lock.packages {
            let binary = r.files.contains_key(DESCRIPTOR);
            if !stem(name)
                || name == "std"
                || !repos.insert(source(&r.source)?.0)
                || !hex(&r.commit, 40)
                || !r.files.contains_key(MANIFEST)
                || r.files.len() != 2 + usize::from(binary)
                || !r.files.values().all(|s| hex(s, 64))
            {
                return Err("invalid lock record".into());
            }
            for path in r
                .files
                .keys()
                .filter(|p| !matches!(p.as_str(), MANIFEST | DESCRIPTOR))
            {
                payload(path, binary)?;
            }
        }
        Ok(lock)
    }
}

fn regular(path: &Path, dir: bool) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err("unexpected reparse point".into());
        }
    }
    if !(if dir { m.is_dir() } else { m.is_file() }) {
        return Err(format!("unexpected file type: {}", path.display()).into());
    }
    Ok(m)
}
fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let n = regular(path, false)?.len();
    if n == 0 || n > limit as u64 {
        return Err(format!("invalid file size: {}", path.display()).into());
    }
    Ok(fs::read(path)?)
}
fn children(root: &Path) -> Result<Names> {
    regular(root, true)?;
    fs::read_dir(root)?
        .map(|e| {
            Ok(e?
                .file_name()
                .into_string()
                .map_err(|_| "invalid filename")?)
        })
        .collect()
}
fn present(root: &Path, name: &str) -> Result<bool> {
    let mut found = false;
    for entry in fs::read_dir(root)? {
        let file = entry?.file_name();
        if file.to_string_lossy().eq_ignore_ascii_case(name) {
            if file != name {
                return Err(format!("ambiguous case: {name}").into());
            }
            found = true;
        }
    }
    Ok(found)
}

fn sections(text: &str) -> Result<Names> {
    let mut seen = Names::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap().trim();
        if let Some(header) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
            && (seen.contains("dependencies") || !seen.insert(header.trim().to_owned()))
        {
            return Err("duplicate section or non-final dependencies".into());
        }
    }
    Ok(seen)
}

#[derive(Deserialize)]
struct Header {
    target: String,
    artifact: Artifact,
}
#[derive(Deserialize)]
struct Artifact {
    path: String,
}

// Only committed paths from this function can be requested from GitHub.
// Installed packages take the same validation path without a transport.
struct Package<'a, 'b> {
    root: &'a Path,
    remote: Option<(String, &'a mut Fetch<'b>)>,
    files: Files,
}
impl Package<'_, '_> {
    fn take(&mut self, path: &str, limit: usize) -> Result<Vec<u8>> {
        let file = self.root.join(path);
        let bytes = if let Some((base, get)) = &mut self.remote {
            let data = get(&format!("{base}/{path}"), limit)?;
            if data.is_empty() || data.len() > limit {
                return Err("invalid response size".into());
            }
            fs::create_dir_all(file.parent().unwrap())?;
            fs::write(&file, &data)?;
            data
        } else {
            regular(file.parent().unwrap(), true)?;
            read(&file, limit)?
        };
        self.files
            .insert(path.to_owned(), format!("{:x}", Sha256::digest(&bytes)));
        Ok(bytes)
    }
    fn validate(mut self, version: &str, symbols: &mut Names) -> Result<(String, Files)> {
        regular(self.root, true)?;
        let data = self.take(MANIFEST, META)?;
        let text = std::str::from_utf8(&data)?;
        let manifest = project::load_manifest(&self.root.join(MANIFEST))?;
        let name = manifest.package_name;
        if !stem(&name) || manifest.version != version || sections(text)?.contains("dependencies") {
            return Err("invalid package name, version or dependencies".into());
        }
        let path = if manifest.native_descriptor.is_some() {
            if field(text, "descriptor")? != DESCRIPTOR {
                return Err("expected native.json".into());
            }
            let header: Header = serde_json::from_slice(&self.take(DESCRIPTOR, META)?)?;
            if header.target != target::DEFAULT_TARGET.triple() {
                return Err("incompatible archive target".into());
            }
            let path = header.artifact.path;
            payload(&path, true)?;
            self.take(&path, ARCHIVE)?;
            let mut sources = yom_source::SourceMap::new();
            let checked = native::validate_native_package(
                self.root,
                &self.root.join(DESCRIPTOR),
                &name,
                &mut sources,
            )?;
            for export in checked.exports {
                let symbol = sources
                    .file(export.symbol_span.file())
                    .ok_or("missing native symbol")?
                    .text();
                if !symbols.insert(symbol.to_owned()) {
                    return Err(format!("duplicate symbol: {symbol}").into());
                }
            }
            path
        } else {
            let path = field(text, "entry")?;
            payload(path, false)?;
            std::str::from_utf8(&self.take(path, SOURCE)?)?;
            path.to_owned()
        };
        let mut expected: Names = self
            .files
            .keys()
            .map(|s| s.split('/').next().unwrap().to_owned())
            .collect();
        if let Some((dir, file)) = path.split_once('/') {
            expected.insert(dir.into());
            if children(&self.root.join(dir))? != Names::from([file.into()]) {
                return Err("unexpected payload files".into());
            }
        }
        if children(self.root)? != expected {
            return Err("unexpected package files".into());
        }
        Ok((name, self.files))
    }
}
// Check the original spelling, before OS path normalization.
fn field<'a>(text: &'a str, key: &str) -> Result<&'a str> {
    text.lines()
        .filter_map(|line| line.split('#').next()?.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .and_then(|(_, v)| v.trim().strip_prefix('"')?.strip_suffix('"'))
        .ok_or_else(|| format!("invalid {key}").into())
}

fn download(
    root: &Path,
    id: &str,
    commit: &str,
    get: &mut Fetch,
    symbols: &mut Names,
) -> Result<(String, Files)> {
    let (repo, version) = source(id)?;
    fs::create_dir(root)?;
    let base = format!("https://raw.githubusercontent.com/{repo}/{commit}");
    Package {
        root,
        remote: Some((base, get)),
        files: Files::new(),
    }
    .validate(version, symbols)
}

fn bindings(app: &project::Manifest, lock: &Lock) -> Result<Names> {
    if app.entry.is_none() {
        return Err("expected source application".into());
    }
    let mut names = Names::from([app.package_name.to_ascii_lowercase()]);
    for dep in &app.dependencies {
        if !names.insert(dep.name.to_ascii_lowercase()) {
            return Err("dependency name collision".into());
        }
        if !lock.packages.contains_key(&dep.name) && dep.path.starts_with(app.root.join("vendor")) {
            return Err("unlocked vendor dependency".into());
        }
    }
    for name in lock.packages.keys() {
        let dep = app.dependency(name).ok_or("missing locked binding")?;
        if dep.path != app.root.join("vendor").join(name) {
            return Err("redirected locked binding".into());
        }
    }
    Ok(names)
}

pub fn manage(
    root: &Path,
    cmd: Command,
    get: impl FnMut(&str, usize) -> Result<Vec<u8>>,
    replace: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<usize> {
    let mut get = get;
    let manifest = root.join(MANIFEST);
    let lock_path = root.join(LOCK);
    let vendor = root.join("vendor");
    if !present(root, MANIFEST)? {
        return Err("missing yom.toml".into());
    }
    let mut text = String::from_utf8(read(&manifest, META)?)?;
    let headers = sections(&text)?;
    let app = project::load_manifest(&manifest)?;
    let previous = present(root, LOCK)?;
    let mut lock = if previous {
        Lock::parse(&read(&lock_path, META)?)?
    } else if matches!(cmd, Command::Add(_)) {
        Lock {
            format: "gh1".into(),
            packages: BTreeMap::new(),
        }
    } else {
        return Err("missing yom.lock".into());
    };
    let names = bindings(&app, &lock)?;
    let had_vendor = present(root, "vendor")?;
    let installed = if had_vendor {
        children(&vendor)?
    } else {
        Names::new()
    };
    if installed
        .iter()
        .any(|name| !lock.packages.contains_key(name))
    {
        return Err("unexpected vendor entry".into());
    }
    let mut symbols = Names::new();
    let mut pending = Vec::new();
    for (name, r) in &lock.packages {
        if !installed.contains(name) {
            if cmd != Command::Restore {
                return Err(format!("missing package: {name}").into());
            }
            pending.push(name.clone());
            continue;
        }
        let pkg = Package {
            root: &vendor.join(name),
            remote: None,
            files: Files::new(),
        };
        let (actual, files) = pkg.validate(source(&r.source)?.1, &mut symbols)?;
        if actual != *name || files != r.files {
            return Err(format!("lock mismatch: {name}").into());
        }
    }
    if pending.is_empty() && !matches!(cmd, Command::Add(_)) {
        return Ok(lock.packages.len());
    }
    let tmp = tempfile::tempdir_in(root)?;
    let stage = tmp.path();
    let packages = stage.join("packages");
    fs::create_dir(&packages)?;
    for name in &pending {
        let r = &lock.packages[name];
        let (actual, files) = download(
            &packages.join(name),
            &r.source,
            &r.commit,
            &mut get,
            &mut symbols,
        )?;
        if actual != *name || files != r.files {
            return Err(format!("lock mismatch: {name}").into());
        }
    }
    if let Command::Add(id) = cmd {
        let (repo, version) = source(id)?;
        for r in lock.packages.values() {
            if source(&r.source)?.0 == repo {
                return Err("repository already locked".into());
            }
        }
        let commit = github::resolve(repo, version, &mut get)?;
        let incoming = stage.join("incoming");
        let (name, files) = download(&incoming, id, &commit, &mut get, &mut symbols)?;
        if names.contains(&name) {
            return Err(format!("name collision: {name}").into());
        }
        fs::rename(incoming, packages.join(&name))?;
        if !text.ends_with('\n') {
            text.push('\n')
        }
        if !headers.contains("dependencies") {
            text.push_str("\n[dependencies]\n")
        }
        text.push_str(&format!("{name} = {{ path = \"vendor/{name}\" }}\n"));
        if text.len() > META {
            return Err("manifest too large".into());
        }
        lock.packages.insert(
            name.clone(),
            Record {
                commit,
                files,
                source: id.into(),
            },
        );
        pending.push(name);
        fs::write(stage.join(MANIFEST), text)?;
        bindings(&project::load_manifest(&stage.join(MANIFEST))?, &lock)?;
        fs::write(stage.join(LOCK), lock.encode()?)?;
        if previous {
            fs::copy(&lock_path, stage.join("previous"))?;
        }
    }
    if !had_vendor {
        fs::create_dir(&vendor)?
    }
    let mut moved: Vec<PathBuf> = vec![];
    let publish = (|| -> io::Result<()> {
        for name in pending {
            let dest = vendor.join(&name);
            fs::rename(packages.join(name), &dest)?;
            moved.push(dest);
        }
        if matches!(cmd, Command::Add(_)) {
            fs::rename(stage.join(LOCK), &lock_path)?;
            if let Err(e) = replace(&stage.join(MANIFEST), &manifest) {
                if previous {
                    fs::rename(stage.join("previous"), &lock_path)?
                } else {
                    fs::remove_file(&lock_path)?
                }
                return Err(e);
            }
        }
        Ok(())
    })();
    if let Err(e) = publish {
        for path in moved {
            fs::remove_dir_all(path)?
        }
        if !had_vendor {
            fs::remove_dir(vendor)?
        }
        return Err(e.into());
    }
    Ok(lock.packages.len())
}
