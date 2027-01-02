//! ADR-048 descriptor reader. No source or grant is minted during planning.
use super::{RawDescriptor, is_ascii_identifier, parse_descriptor, sha256_hex};
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use yom_types::Primitive;

struct Node {
    path: String,
    depth: usize,
}

impl<'de> DeserializeSeed<'de> for Node {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Node {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JSON at {}", self.path)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        if self.depth > 32 {
            return Err(A::Error::custom(format!("{}: nesting exceeds 32", self.path)));
        }
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let path = if self.path.is_empty() {
                key.clone()
            } else {
                format!("{}.{key}", self.path)
            };
            if out.contains_key(&key) {
                return Err(A::Error::custom(format!("{path}: duplicate key `{key}`")));
            }
            let value = map.next_value_seed(Node {
                path,
                depth: self.depth + 1,
            })?;
            out.insert(key, value);
        }
        Ok(Value::Object(out))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        if self.depth > 32 {
            return Err(A::Error::custom(format!("{}: nesting exceeds 32", self.path)));
        }
        let mut out = Vec::new();
        while let Some(value) = seq.next_element_seed(Node {
            path: format!("{}[{}]", self.path, out.len()),
            depth: self.depth + 1,
        })? {
            out.push(value);
        }
        Ok(Value::Array(out))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
}

pub(super) fn read(text: &str) -> Result<(RawDescriptor, Value), String> {
    if text.len() > 1_048_576 {
        return Err("native.json exceeds 1 MiB".into());
    }
    let mut stream = serde_json::Deserializer::from_str(text);
    let mut document = Node {
        path: String::new(),
        depth: 1,
    }
    .deserialize(&mut stream)
    .map_err(|e| e.to_string())?;
    stream.end().map_err(|e| e.to_string())?;
    let exports = document
        .get_mut("exports")
        .ok_or("exports: missing object")?;
    let exports = std::mem::replace(exports, serde_json::json!({}));
    if !exports.as_object().is_some_and(|e| (1..=256).contains(&e.len())) {
        return Err("exports: expected 1..256 exports".into());
    }
    // Reuse the legacy envelope reader for artifact and system library policy.
    let raw = parse_descriptor(&document.to_string())?;
    Ok((raw, exports))
}

fn exact(value: &Value, path: &str, keys: &[&str]) -> Result<(), String> {
    let obj = value.as_object().ok_or_else(|| format!("{path}: expected object"))?;
    for key in obj.keys() {
        if !keys.contains(&key.as_str()) {
            return Err(format!("{path}.{key}: unknown field"));
        }
    }
    for key in keys {
        if !obj.contains_key(*key) {
            return Err(format!("{path}.{key}: missing field"));
        }
    }
    Ok(())
}

pub(super) fn identifier(name: &str, path: &str, lower: bool) -> Result<(), String> {
    let mut bytes = name.bytes();
    if !bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || (lower && !is_ascii_identifier(name))
        || yom_lexer::Keyword::lookup(name).is_some()
    {
        return Err(format!("{path}: invalid Yom identifier `{name}`"));
    }
    Ok(())
}

fn bounded(value: &Value, path: &str, limit: u64) -> Result<u64, String> {
    value.as_u64().filter(|n| *n <= limit).ok_or_else(|| {
        format!("{path}: expected integer in 0..{limit}")
    })
}

fn scalar(value: &Value) -> Option<Primitive> {
    Primitive::from_name(value.as_str()?).filter(|p| {
        !matches!(p, Primitive::Int | Primitive::Usize | Primitive::Float | Primitive::Void | Primitive::String | Primitive::Buffer)
    })
}

struct Frame<'a> {
    exports: &'a Value,
    records: &'a mut BTreeMap<String, Value>,
    active: BTreeSet<String>,
    nodes: usize,
    cursor: u64,
}

impl Frame<'_> {
    fn slot(&mut self, size: u64, path: &str) -> Result<(), String> {
        self.nodes += 1;
        if self.nodes > 64 {
            return Err(format!("{path}: more than 64 wire nodes"));
        }
        // Both addends are bounded by 32 MiB before addition.
        self.cursor = (self.cursor + size).next_multiple_of(8);
        if self.cursor > 33_554_432 {
            return Err(format!("{path}: frame exceeds 33554432 bytes"));
        }
        Ok(())
    }

    fn result(&mut self, ty: &Value, path: &str, depth: usize) -> Result<(), String> {
        if depth > 8 {
            return Err(format!("{path}: type depth exceeds 8"));
        }
        if depth == 1 && ty == "void" {
            return Ok(());
        }
        if scalar(ty).is_some() {
            return self.slot(8, path);
        }
        if let Some(slice) = ty.get("slice") {
            exact(ty, path, &["slice", "capacity"])?;
            if slice != "buffer" && slice != "string" {
                return Err(format!("{path}.slice: expected string or buffer"));
            }
            let capacity = bounded(&ty["capacity"], &format!("{path}.capacity"), 16_777_216)?;
            return self.slot(8 + capacity, path);
        }
        if let Some(inner) = ty.get("optional") {
            exact(ty, path, &["optional"])?;
            self.slot(8, path)?;
            return self.result(inner, &format!("{path}.optional"), depth + 1);
        }
        exact(ty, path, &["record", "fields"])?;
        let name = ty["record"].as_str().unwrap_or_default();
        identifier(name, &format!("{path}.record"), false)?;
        if yom_types::is_reserved_type_name(name)
            || matches!(name, "NativeFailure" | "NativeFailureKind" | "Result" | "Option")
            || self.exports.get(name).is_some()
            || !self.active.insert(name.into())
            || self.records.get(name).is_some_and(|previous| previous != ty)
        {
            return Err(format!("{path}.record: reserved, recursive or conflicting `{name}`"));
        }
        let fields = ty["fields"].as_array().filter(|f| !f.is_empty())
            .ok_or_else(|| format!("{path}.fields: expected nonempty array"))?;
        let mut names = BTreeSet::new();
        for (i, field) in fields.iter().enumerate() {
            let p = format!("{path}.fields[{i}]");
            exact(field, &p, &["name", "type"])?;
            let field_name = field["name"].as_str().unwrap_or_default();
            identifier(field_name, &format!("{p}.name"), false)?;
            if !names.insert(field_name) {
                return Err(format!("{p}.name: duplicate field"));
            }
            self.result(&field["type"], &format!("{p}.type"), depth + 1)?;
        }
        self.active.remove(name);
        self.records.insert(name.into(), ty.clone());
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Operation {
    pub name: String,
    pub symbol: String,
    pub inputs: Vec<(String, Primitive)>,
    pub result: Primitive,
    pub detail_capacity: u32,
    pub frame_bytes: u32,
}

pub(super) fn plan(package: &str, exports: &Value) -> Result<(Vec<Operation>, String), String> {
    let mut records = BTreeMap::new();
    let mut unsupported = None;
    let mut plans = Vec::new();
    let entries = exports.as_object().ok_or("exports: expected object")?;
    for (name, export) in entries {
        let path = format!("exports.{name}");
        identifier(name, &path, true)?;
        exact(export, &path, &["symbol", "inputs", "result", "detail_capacity"])?;
        let symbol = format!("yni4_{package}_v1_{name}");
        if export["symbol"].as_str() != Some(&symbol) {
            return Err(format!("{path}.symbol: expected `{symbol}`"));
        }
        let args = export["inputs"].as_array().ok_or_else(|| format!("{path}.inputs: expected array"))?;
        let mut words = 1;
        let mut names = BTreeSet::new();
        let mut inputs = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            let p = format!("{path}.inputs[{i}]");
            exact(arg, &p, &["name", "mode", "type"])?;
            let param = arg["name"].as_str().unwrap_or_default();
            identifier(param, &format!("{p}.name"), false)?;
            if !names.insert(param) {
                return Err(format!("{p}.name: duplicate input"));
            }
            if arg["mode"] != "read" {
                return Err(format!("{p}.mode: expected read"));
            }
            let ty = match arg["type"].as_str() {
                Some("buffer") => Primitive::Buffer,
                Some("string") => Primitive::String,
                _ => scalar(&arg["type"]).ok_or_else(|| format!("{p}.type: invalid input"))?,
            };
            words += if matches!(ty, Primitive::Buffer | Primitive::String) { 2 } else { 1 };
            if words > 32 {
                return Err(format!("{p}.type: exceeds 32 machine arguments including frame"));
            }
            inputs.push((param.to_owned(), ty));
        }
        let capacity = bounded(&export["detail_capacity"], &format!("{path}.detail_capacity"), 65_536)?;
        let mut frame = Frame {
            exports,
            records: &mut records,
            active: BTreeSet::new(),
            nodes: inputs.len(),
            cursor: (16 + capacity).next_multiple_of(8),
        };
        frame.result(&export["result"], &format!("{path}.result"), 1)?;
        if export["result"].is_object() {
            unsupported.get_or_insert_with(|| format!("{path}.result: unsupported structured transport"));
            continue;
        }
        plans.push(Operation {
            name: name.clone(),
            symbol,
            inputs,
            result: scalar(&export["result"]).unwrap_or(Primitive::Void),
            detail_capacity: capacity as u32,
            frame_bytes: frame.cursor as u32,
        });
    }
    if let Some(error) = unsupported {
        return Err(error);
    }
    // All accepted strings are ASCII identifiers or fixed policy literals.
    let sdk = serde_json::json!({
        "abi_major": 1, "exports": exports, "ownership": "read_call_only",
        "package": package, "panic": "abort", "schema": 4,
    });
    Ok((plans, sha256_hex(format!("{sdk}\n").as_bytes())))
}

pub(super) fn marker(bytes: &[u8], digest: &str) -> Result<(), String> {
    const PREFIX: &[u8] = b"YNI4-PLAN:";
    let expected = format!("YNI4-PLAN:{digest}\0");
    let mut found = false;
    for (i, window) in bytes.windows(PREFIX.len()).enumerate() {
        if window == PREFIX {
            if found || !bytes[i..].starts_with(expected.as_bytes()) {
                return Err("artifact.path: malformed or conflicting YNI4-PLAN marker".into());
            }
            found = true;
        }
    }
    if !found {
        return Err("artifact.path: missing YNI4-PLAN marker".into());
    }
    Ok(())
}

pub(super) fn selected(text: &str) -> bool {
    struct Schema;
    impl<'de> Visitor<'de> for Schema {
        type Value = bool;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("native descriptor")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
            let mut selected = false;
            while let Some(key) = map.next_key::<String>()? {
                if key == "schema" {
                    selected |= map.next_value::<Value>()? == 4;
                    continue;
                }
                map.next_value::<serde::de::IgnoredAny>()?;
            }
            Ok(selected)
        }
    }
    let mut stream = serde_json::Deserializer::from_str(text);
    (&mut stream).deserialize_map(Schema).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCALAR: &str = include_str!("../../../../native-lab/foundation/cases/F08/scalar.json");
    const DIGEST: &str = "142a185051f49abf7cb4f1a7c7b6d610e4f7f0ed38a451c64dc7e989104e57ac";

    #[test]
    fn f08_native_plan_scalar_golden() {
        assert!(selected(SCALAR));
        let sdk: Value = serde_json::from_str(SCALAR).unwrap();
        let (ops, digest) = plan("picture", &sdk["exports"]).unwrap();
        assert_eq!(digest, DIGEST);
        assert_eq!(ops.len(), 6);
        assert_eq!(ops[3].name, "limits");
        assert_eq!(ops[3].inputs.len(), 31);
        assert_eq!(ops[3].frame_bytes, 16);
        assert_eq!(ops[5].frame_bytes, 24);
        let valid = format!("YNI4-PLAN:{DIGEST}\0");
        marker(valid.as_bytes(), DIGEST).unwrap();
        for bad in [String::new(), valid.repeat(2), valid.replace('1', "0"), valid.trim_end_matches('\0').into()] {
            assert!(marker(bad.as_bytes(), DIGEST).is_err());
        }
    }

    #[test]
    fn f08_native_plan_input_boundaries() {
        let sdk: Value = serde_json::from_str(SCALAR).unwrap();
        let mut exports = sdk["exports"].clone();
        exports["limits"]["inputs"][30]["type"] = "buffer".into();
        assert!(plan("picture", &exports).unwrap_err().contains("32 machine"));
        for ty in [serde_json::json!({"optional":"bool"}), serde_json::json!({"slice":"buffer","capacity":8}), "void".into(), "int".into(), "float".into()] {
            exports["enabled"]["inputs"][0]["type"] = ty;
            assert!(plan("picture", &exports).unwrap_err().starts_with("exports.enabled.inputs[0].type"));
        }
        let duplicate = SCALAR.replacen("\"mode\":", "\"mode\":\"read\",\"mode\":", 1);
        assert!(read(&duplicate).unwrap_err().contains("exports.enabled.inputs[0].mode"));
    }
}
