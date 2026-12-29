//! Synchronous language service. Only explicit local client grants enable project reads.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use yom_diagnostics::Severity;
use yom_driver::{editor, formatter};

fn frame(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid LSP frame");
    let mut header = input.by_ref().take(8192);
    let mut size = None;
    let mut line = String::new();
    loop {
        line.clear();
        if header.read_line(&mut line)? == 0 {
            return if header.limit() > 0 && size.is_none() {
                Ok(None)
            } else {
                Err(invalid())
            };
        }
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').ok_or_else(invalid)?;
        if name.eq_ignore_ascii_case("content-length") {
            if size.is_some() {
                return Err(invalid());
            }
            size = value.trim().parse::<usize>().ok();
            if !matches!(size, Some(1..=16_777_216)) {
                return Err(invalid());
            }
        }
    }
    let mut body = vec![0; size.ok_or_else(invalid)?];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

fn send(out: &mut impl Write, message: Value) -> io::Result<()> {
    let body = message.to_string();
    write!(out, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    out.flush()
}

fn offset(text: &str, position: &Value) -> Option<usize> {
    let line = usize::try_from(position["line"].as_u64()?).ok()?;
    let mut units = position["character"].as_u64()?;
    let range = editor::line_ranges(text).nth(line)?;
    let start = range.start;
    let content = &text[range];
    for (byte, c) in content.char_indices() {
        if units == 0 {
            return Some(start + byte);
        }
        units = units.checked_sub(c.len_utf16() as u64)?;
    }
    (units == 0).then_some(start + content.len())
}

fn position(text: &str, byte: usize) -> Value {
    let (line, character) = editor::utf16_position(text, byte);
    json!({"line": line, "character": character})
}

fn range(text: &str, start: usize, end: usize) -> Value {
    json!({"start": position(text, start), "end": position(text, end)})
}

struct Document {
    version: i64,
    text: String,
}

fn local_path(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    if !raw.starts_with('/') || raw.contains(['?', '#', '\\']) {
        return None;
    }
    let mut bytes = raw.bytes();
    let mut decoded = Vec::new();
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let hi = char::from(bytes.next()?).to_digit(16)?;
            let lo = char::from(bytes.next()?).to_digit(16)?;
            (hi * 16 + lo) as u8
        } else {
            byte
        };
        if matches!(byte, 0 | b'\\') {
            return None;
        }
        decoded.push(byte);
    }
    let path = std::str::from_utf8(&decoded).ok()?;
    if path.starts_with("//") || path.split('/').any(|part| matches!(part, "." | "..")) {
        return None;
    }
    #[cfg(windows)]
    let path = {
        let drive = path.strip_prefix('/')?;
        if !drive.as_bytes().first()?.is_ascii_alphabetic()
            || !drive.get(1..)?.starts_with(":/")
            || drive.get(2..)?.contains(':')
        {
            return None;
        }
        drive.replace('/', "\\")
    };
    Some(PathBuf::from(path))
}

fn file_uri(path: &Path) -> Option<String> {
    use std::fmt::Write as _;
    let text = path.to_str()?;
    #[cfg(windows)]
    let text = &format!(
        "/{}",
        text.strip_prefix(r"\\?\")
            .unwrap_or(text)
            .replace('\\', "/")
    );
    let mut uri = String::from("file://");
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
            uri.push(char::from(b));
        } else {
            write!(uri, "%{b:02X}").ok()?;
        }
    }
    local_path(&uri).map(|_| uri)
}

fn diagnostics(text: &str, project: Option<editor::WorkspaceAnalysis>) -> Vec<Value> {
    let (diagnostics, related) = match project {
        Some(p) => (p.analysis.diagnostics, p.related),
        None => (editor::diagnostics(text), Vec::new()),
    };
    let mut items: Vec<_> = diagnostics
        .into_iter()
        .map(|d| {
            let (start, end) = d.span.map_or((0, 0), |s| (s.start(), s.end()));
            let severity = match d.severity {
                Severity::Error => 1,
                Severity::Warning => 2,
                Severity::Note => 3,
            };
            let mut message = d.message;
            for note in d.related {
                message.push('\n');
                message.push_str(&note.message);
            }
            json!({"range": range(text, start, end), "severity": severity,
                   "source": "yom", "code": d.code.as_str(), "message": message})
        })
        .collect();
    for (index, path, source, span, message) in related {
        if let (Some(item), Some(uri)) = (items.get_mut(index), file_uri(&path)) {
            let location = json!({"uri":uri,"range":range(&source,span.start,span.end)});
            let note = json!({"location":location,"message":message});
            if item["relatedInformation"].is_null() {
                item["relatedInformation"] = json!([]);
            }
            if let Some(notes) = item["relatedInformation"].as_array_mut() {
                notes.push(note);
            }
        }
    }
    items
}

#[derive(Default)]
struct Server {
    roots: Vec<PathBuf>,
    documents: HashMap<String, Document>,
    initialized: bool,
    shutdown: bool,
}

impl Server {
    fn project(&self, uri: &str, cursor: usize) -> Option<editor::WorkspaceAnalysis> {
        if self.roots.is_empty() {
            return None;
        }
        let mut documents = Vec::new();
        let mut target = None;
        for (key, doc) in &self.documents {
            if let Some(path) = local_path(key) {
                if key == uri {
                    target = Some(documents.len());
                }
                documents.push((path, doc.text.clone(), doc.version));
            }
        }
        editor::analyze_workspace(&self.roots, &documents, target?, cursor)
    }

    fn update(&mut self, method: &str, params: &Value) -> Option<Vec<Value>> {
        let publish = |uri: &str, version: i64, items: Vec<Value>| {
            let mut data = json!({"uri":uri,"version":version,"diagnostics":items});
            if let Some(generation) = params["yomGeneration"].as_u64() {
                data["yomGeneration"] = json!(generation);
            }
            json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":data})
        };
        let mut updates = Vec::new();
        let doc = &params["textDocument"];
        let uri = if method == "workspace/didChangeWatchedFiles" {
            params["changes"].as_array()?;
            None
        } else {
            Some(doc["uri"].as_str()?)
        };
        if let Some(uri) = uri {
            if method == "textDocument/didClose" {
                updates.push(publish(
                    uri,
                    self.documents.remove(uri)?.version,
                    Vec::new(),
                ));
            } else {
                let version = doc["version"].as_i64()?;
                let text = match method {
                    "textDocument/didOpen" if !self.documents.contains_key(uri) => {
                        doc["text"].as_str()?
                    }
                    "textDocument/didChange" if version > self.documents.get(uri)?.version => {
                        let change = params["contentChanges"].as_array()?.last()?;
                        if change.get("range").is_some() {
                            return None;
                        }
                        change["text"].as_str()?
                    }
                    _ => return None,
                };
                self.documents.insert(
                    uri.to_owned(),
                    Document {
                        version,
                        text: text.to_owned(),
                    },
                );
            }
        }
        // Inputs are immutable until all publications for this revision are ready.
        for (key, document) in &self.documents {
            if !self.roots.is_empty() || Some(key.as_str()) == uri {
                let items = diagnostics(&document.text, self.project(key, 0));
                updates.push(publish(key, document.version, items));
            }
        }
        Some(updates)
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, (i32, &'static str)> {
        let invalid = (-32602, "invalid parameters");
        if self.shutdown {
            return Err((-32600, "server shut down"));
        }
        if method == "initialize" && !self.initialized {
            self.roots = params["initializationOptions"]["yom"]["trustedRoots"]
                .as_array()
                .and_then(|roots| roots.iter().map(|v| local_path(v.as_str()?)).collect())
                .unwrap_or_default();
            self.initialized = true;
            return Ok(json!({"capabilities":{
                "positionEncoding":"utf-16","textDocumentSync":{"openClose":true,"change":1},
                "completionProvider":{"triggerCharacters":["."]},"hoverProvider":true,
                "definitionProvider":true,"documentFormattingProvider":true,
                "signatureHelpProvider":{"triggerCharacters":["(",","]}
            }}));
        }
        if !self.initialized {
            return Err((-32002, "server not initialized"));
        }
        match method {
            "shutdown" => {
                self.shutdown = true;
                return Ok(Value::Null);
            }
            "textDocument/formatting"
            | "textDocument/completion"
            | "textDocument/hover"
            | "textDocument/definition"
            | "textDocument/signatureHelp" => {}
            _ => return Err((-32601, "method not found")),
        }
        let uri = params["textDocument"]["uri"].as_str().ok_or(invalid)?;
        let text = &self.documents.get(uri).ok_or(invalid)?.text;
        if method == "textDocument/formatting" {
            return Ok(match formatter::format_source(text) {
                Ok(new) if new != *text => {
                    json!([{"range":range(text,0,text.len()),"newText":new}])
                }
                _ => json!([]),
            });
        }
        let cursor = offset(text, &params["position"]).ok_or(invalid)?;
        let facts = match self.project(uri, cursor) {
            Some(project) if method == "textDocument/definition" => {
                return Ok(project
                    .definition
                    .and_then(|(path, source, span)| {
                        let uri = file_uri(&path)?;
                        Some(json!({"uri":uri,"range":range(&source,span.start,span.end)}))
                    })
                    .unwrap_or_default());
            }
            Some(project) => project.analysis,
            None => editor::analyze(text, cursor),
        };
        let result = match method {
            "textDocument/completion" => Some(Value::Array(facts.completions.into_iter()
                .map(|label| json!({"label":label})).collect())),
            "textDocument/hover" => facts.hover.map(|value| json!({"contents":{"kind":"plaintext","value":value}})),
            "textDocument/definition" => facts.definition.map(|span| json!({"uri":uri,"range":range(text,span.start,span.end)})),
            _ => facts.signature.map(|s| {
                let parameters: Vec<_> = s.parameters.into_iter().map(|label| json!({"label":label})).collect();
                json!({"signatures":[{"label":s.label,"parameters":parameters}],"activeSignature":0,"activeParameter":s.active})
            }),
        };
        Ok(result.unwrap_or_default())
    }
}

pub(super) fn serve(mut input: impl BufRead, mut output: impl Write) -> io::Result<bool> {
    let mut server = Server::default();
    while let Some(bytes) = frame(&mut input)? {
        let Ok(message) = serde_json::from_slice::<Value>(&bytes) else {
            send(
                &mut output,
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"parse error"}}),
            )?;
            continue;
        };
        let method = message["method"].as_str().unwrap_or_default();
        let params = &message["params"];
        if let Some(id) = message.get("id") {
            let reply = match server.request(method, params) {
                Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
                Err((code, message)) => {
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
                }
            };
            send(&mut output, reply)?;
        } else if method == "exit" {
            return Ok(server.shutdown);
        } else if server.initialized
            && !server.shutdown
            && let Some(update) = server.update(method, params)
        {
            for message in update {
                send(&mut output, message)?;
            }
        }
    }
    Ok(server.shutdown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_grants_are_explicit_local_and_all_or_nothing() {
        for uri in [
            "file://host/share",
            "file:////server/share",
            "file:///%2fserver/share",
            "file:///%5c%5cserver/share",
            "file:///C:/%2e%2e/outside",
            "file:///C:/bad%00name",
            "file:///C:/bad%ff",
            "file:///C:/bad%f",
            "https://host/",
        ] {
            assert_eq!(local_path(uri), None, "{uri}");
        }
        let root = std::env::temp_dir().join("雪 😀#%");
        let uri = file_uri(&root).unwrap();
        assert_eq!(local_path(&uri).unwrap(), root);
        let mut server = Server::default();
        server
            .request(
                "initialize",
                &json!({
                    "rootUri":uri,
                    "initializationOptions":{"yom":{"trustedRoots":[uri,"file://host/share"]}}
                }),
            )
            .unwrap();
        assert!(server.roots.is_empty());
    }

    #[test]
    fn editor_exporter_overlay_changes_importer_without_changing_its_version() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples/restock");
        let main = file_uri(&root.join("main.yom")).unwrap();
        let stock = file_uri(&root.join("stock/lib.yom")).unwrap();
        let mut server = Server::default();
        server
            .request(
                "initialize",
                &json!({"initializationOptions":{"yom":{
                    "trustedRoots":[file_uri(&root).unwrap()]
                }}}),
            )
            .unwrap();
        let text = "import stock\r\nfn main():\r\n    print(stock.needed(2, 1))\r\n";
        let open = |uri: &str, source: &str, generation: usize| {
            json!({
                "textDocument":{"uri":uri,"text":source,"version":1},"yomGeneration":generation
            })
        };
        let updates = server
            .update("textDocument/didOpen", &open(&main, text, 1))
            .unwrap();
        assert_eq!(
            updates[0]["params"]["diagnostics"],
            json!([]),
            "{updates:?}"
        );
        let overlay = "# 😀\r\n\r\npub fn needed(target: string) -> int:\r\n    return 0\r\n";
        let updates = server
            .update("textDocument/didOpen", &open(&stock, overlay, 2))
            .unwrap();
        let importer = |updates: Vec<Value>| {
            updates
                .into_iter()
                .find(|v| v["params"]["uri"] == main)
                .unwrap()["params"]
                .clone()
        };
        let changed = importer(updates);
        assert_eq!(changed["version"], 1);
        assert_eq!(changed["yomGeneration"], 2);
        assert!(!changed["diagnostics"].as_array().unwrap().is_empty());
        let mut project = server.project(&main, 0).unwrap();
        let source = "# 😀\r\n😀target";
        let start = source.find("target").unwrap();
        project.related = vec![(
            0,
            root.join("stock/lib.yom"),
            source.to_owned(),
            start..source.len(),
            "parameter declared here".to_owned(),
        )];
        let items = diagnostics(text, Some(project));
        let note = &items[0]["relatedInformation"][0];
        assert_eq!(note["message"], "parameter declared here");
        assert_ne!(note["message"], items[0]["message"]);
        assert_eq!(
            note["location"]["range"]["start"],
            json!({"line":1,"character":2})
        );
        let query = json!({"textDocument":{"uri":main},"position":{"line":2,"character":17}});
        let definition = server.request("textDocument/definition", &query).unwrap();
        assert_eq!(
            local_path(definition["uri"].as_str().unwrap())
                .unwrap()
                .canonicalize()
                .unwrap(),
            root.join("stock/lib.yom").canonicalize().unwrap()
        );
        assert_eq!(
            definition["range"]["start"],
            json!({"line":2,"character":7})
        );
        let close = json!({"textDocument":{"uri":stock},"yomGeneration":3});
        let restored = importer(server.update("textDocument/didClose", &close).unwrap());
        assert_eq!(restored["diagnostics"], json!([]));
        assert_eq!(restored["yomGeneration"], 3);
    }

    #[test]
    fn bare_cr_and_consecutive_terminators() {
        let text = "a\rb\r\r\nx";
        for (byte, line) in [(2, 1), (4, 2), (6, 3)] {
            let at = json!({"line":line,"character":0});
            assert_eq!(position(text, byte), at);
            assert_eq!(offset(text, &at), Some(byte));
        }
        assert_eq!(position(text, 5), position(text, 4));
    }

    #[test]
    fn utf16_columns_do_not_split_surrogates_or_crlf() {
        let text = "a\r\n😀z\r\n";
        let at = |character: usize| offset(text, &json!({"line":1,"character":character}));
        assert_eq!(at(1), None);
        assert_eq!(at(2), Some(7));
        assert_eq!(at(4), None);
        assert_eq!(position(text, 7), json!({"line":1,"character":2}));
        assert_eq!(position(text, 9), json!({"line":1,"character":3}));
        assert_eq!(position(text, 10), json!({"line":2,"character":0}));
    }

    #[test]
    fn malformed_lengths_fail_before_dispatch() {
        for mut input in [
            b"Content-Length: 4\r\n\r\n{}".as_slice(),
            b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            b"Content-Length: 16777217\r\n\r\n",
            b"Content-Type: application/json\r\n\r\n{}",
        ] {
            assert!(frame(&mut input).is_err());
        }
    }
}
