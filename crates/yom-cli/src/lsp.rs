//! Single-file language service. Only the transport knows about UTF-16.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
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

fn diagnostics(text: &str) -> Vec<Value> {
    editor::diagnostics(text)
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
        .collect()
}

#[derive(Default)]
struct Server {
    documents: HashMap<String, Document>,
    initialized: bool,
    shutdown: bool,
}

impl Server {
    fn update(&mut self, method: &str, params: &Value) -> Option<Value> {
        let doc = &params["textDocument"];
        let uri = doc["uri"].as_str()?;
        let (version, items) = if method == "textDocument/didClose" {
            (self.documents.remove(uri)?.version, Vec::new())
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
            (version, diagnostics(text))
        };
        Some(
            json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics",
            "params":{"uri":uri,"version":version,"diagnostics":items}}),
        )
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, (i32, &'static str)> {
        let invalid = (-32602, "invalid parameters");
        if self.shutdown {
            return Err((-32600, "server shut down"));
        }
        if method == "initialize" && !self.initialized {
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
        let facts = editor::analyze(text, cursor);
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
            send(&mut output, update)?;
        }
    }
    Ok(server.shutdown)
}

#[cfg(test)]
mod tests {
    use super::*;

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
