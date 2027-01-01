use std::io::Read;
use std::time::Duration;
use ureq::http::Uri;

const INVALID_URL: i32 = 1;
const TOO_LARGE: i32 = 2;
const FAILED: i32 = 3;

fn parse_url(url: &str) -> Result<Uri, i32> {
    if url
        .chars()
        .any(|c| c == '#' || c.is_control() || c.is_whitespace())
    {
        return Err(INVALID_URL);
    }
    let uri = url.parse::<Uri>().map_err(|_| INVALID_URL)?;
    let authority = uri.authority().ok_or(INVALID_URL)?;
    if uri.scheme_str() != Some("http")
        || authority.host().is_empty()
        || authority.as_str().contains('@')
        || (authority.as_str().contains(':')
            && !authority.as_str().ends_with(']')
            && authority.port_u16().is_none())
    {
        return Err(INVALID_URL);
    }
    Ok(uri)
}

pub fn get(url: &str, dst: &mut [u8]) -> Result<usize, i32> {
    // The generated text adapter validates the exact prefix as UTF-8.
    get_bytes(url, dst)
}

pub fn get_bytes(url: &str, dst: &mut [u8]) -> Result<usize, i32> {
    let uri = parse_url(url)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let mut response = agent.get(uri).call().map_err(|_| FAILED)?;
    if !response.status().is_success() {
        return Err(FAILED);
    }
    let mut reader = response.body_mut().as_reader();
    let mut used = 0;
    while used < dst.len() {
        let n = reader.read(&mut dst[used..]).map_err(|_| FAILED)?;
        if n == 0 {
            return Ok(used);
        }
        used += n;
    }
    // Exact fit and overflow differ by one read, never a second request.
    match reader.read(&mut [0]) {
        Ok(0) => Ok(used),
        Ok(_) => Err(TOO_LARGE),
        Err(_) => Err(FAILED),
    }
}
