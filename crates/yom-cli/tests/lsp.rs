//! Exercise the actual editor transport without creating a source file.

use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

fn session(messages: Vec<Value>) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_yom"))
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        for mut message in messages {
            message["jsonrpc"] = json!("2.0");
            let body = message.to_string();
            write!(input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(output.status.success());
    let mut stream = std::str::from_utf8(&output.stdout).unwrap();
    let mut replies = Vec::new();
    while !stream.is_empty() {
        let (header, body) = stream.split_once("\r\n\r\n").unwrap();
        let size = header
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse()
            .unwrap();
        let (message, rest) = body.split_at(size);
        replies.push(serde_json::from_str(message).unwrap());
        stream = rest;
    }
    replies
}

#[test]
fn starter_queries_follow_unsaved_utf16_revisions() {
    let uri = "file:///C:/Demo%20Project/src/main.yom";
    let text = include_str!("../templates/new/src/main.yom")
        .replace("\r\n", "\n")
        .replace('\n', "\r\n")
        .replace("Hello", "😀");
    let prefix = text.split_once("add(2").unwrap().0;
    let column = prefix.rsplit('\n').next().unwrap().encode_utf16().count();
    let query = |id: i32, method: &str, character: usize| {
        json!({"id":id,"method":format!("textDocument/{method}"),"params":{
            "textDocument":{"uri":uri},"position":{"line":6,"character":character}}})
    };
    let change = |version: i32, source: &str| {
        json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":version},
            "contentChanges":[{"text":source}]}})
    };
    let replies = session(vec![
        json!({"id":0,"method":"initialize","params":{}}),
        json!({"method":"initialized","params":{}}),
        json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":1,"text":text,"languageId":"yom"}}}),
        query(1, "hover", column + 1),
        query(2, "definition", column + 1),
        change(2, &format!("{prefix}ad")),
        query(3, "completion", column + 2),
        change(3, &format!("{prefix}add(2, ")),
        change(2, "@"),
        query(4, "signatureHelp", column + 7),
        query(5, "formatting", 0),
        change(4, &text.replacen("2, 3", "2,3", 1)),
        query(6, "formatting", 0),
        json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":uri}}}),
        query(7, "hover", column),
        json!({"id":8,"method":"shutdown"}),
        json!({"method":"exit"}),
    ]);
    let result = |id: i32| &replies.iter().find(|r| r["id"] == id).unwrap()["result"];
    assert!(
        result(1)["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("add")
    );
    assert_eq!(result(2)["range"]["start"], json!({"line":2,"character":3}));
    assert!(
        result(3)
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "add")
    );
    assert_eq!(result(4)["activeParameter"], 1);
    assert_eq!(result(5), &json!([]));
    assert_eq!(result(6)[0]["newText"], text);
    assert!(
        replies
            .iter()
            .any(|r| r["id"] == 7 && r["error"].is_object())
    );
    let diagnostics: Vec<_> = replies
        .iter()
        .filter(|r| r["method"] == "textDocument/publishDiagnostics")
        .map(|r| (&r["params"]["version"], &r["params"]["diagnostics"]))
        .collect();
    assert_eq!(diagnostics.len(), 5);
    for ((version, items), (expected, clean)) in
        diagnostics
            .iter()
            .zip([(1, true), (2, false), (3, false), (4, true), (4, true)])
    {
        assert_eq!(**version, expected);
        assert_eq!(items.as_array().unwrap().is_empty(), clean);
    }
}
