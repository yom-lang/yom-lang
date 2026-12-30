use crate::{META, Result};
use serde::Deserialize;
use std::time::Duration;

pub type Fetch<'a> = dyn FnMut(&str, usize) -> Result<Vec<u8>> + 'a;

pub fn fetch(url: &str, limit: usize) -> Result<Vec<u8>> {
    let config = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(10)))
        .build();
    let mut response = ureq::Agent::new_with_config(config)
        .get(url)
        .header("User-Agent", "yom-gh3")
        .call()?;
    if response.status() != 200 {
        return Err(format!("GitHub HTTP {}", response.status()).into());
    }
    Ok(response
        .body_mut()
        .with_config()
        .limit(limit as u64)
        .read_to_vec()?)
}

fn alnum(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}
pub fn hex(value: &str, n: usize) -> bool {
    value.len() == n
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub fn source(id: &str) -> Result<(&str, &str)> {
    let bad = "expected github.com/owner/repo@vX.Y.Z";
    let (repo, version) = id
        .strip_prefix("github.com/")
        .and_then(|v| v.split_once("@v"))
        .ok_or(bad)?;
    let (owner, name) = repo.split_once('/').ok_or(bad)?;
    if !owner
        .split('-')
        .all(|s| !s.is_empty() && s.bytes().all(alnum))
        || !name.bytes().next().is_some_and(alnum)
        || !name.bytes().all(|b| alnum(b) || matches!(b, b'-' | b'_'))
        || version.split('.').count() != 3
        || !version.split('.').all(|s| {
            !s.is_empty()
                && (s == "0" || !s.starts_with('0'))
                && s.bytes().all(|b| b.is_ascii_digit())
        })
    {
        return Err(bad.into());
    }
    Ok((repo, version))
}

#[derive(Deserialize)]
struct Reference {
    object: Object,
}
#[derive(Deserialize)]
struct Object {
    sha: String,
    r#type: String,
}

pub fn resolve(repo: &str, version: &str, get: &mut Fetch) -> Result<String> {
    let mut endpoint = format!("ref/tags/v{version}");
    for _ in 0..5 {
        let data = get(
            &format!("https://api.github.com/repos/{repo}/git/{endpoint}"),
            META,
        )?;
        if data.len() > META {
            return Err("oversized tag metadata".into());
        }
        let Reference { object } = serde_json::from_slice(&data)?;
        if !hex(&object.sha, 40) {
            return Err("invalid GitHub SHA".into());
        }
        match object.r#type.as_str() {
            "commit" => return Ok(object.sha),
            "tag" => endpoint = format!("tags/{}", object.sha),
            _ => return Err("expected tag or commit".into()),
        }
    }
    Err("too many annotated tags".into())
}
