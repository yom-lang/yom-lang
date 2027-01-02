//! Normalize only after the package-wide schema and budget checks succeed.
use serde_json::Value;
use std::collections::BTreeMap;
use yom_types::Primitive;

#[derive(Default)]
pub(super) struct Records {
    indices: BTreeMap<String, usize>,
    ordered: Vec<(String, String)>,
}

impl Records {
    pub(super) fn append_to(self, source: &mut String) {
        for (_, declaration) in self.ordered {
            source.push_str(&declaration);
        }
    }
}

#[derive(Debug)]
pub(crate) enum Output {
    Leaf(Primitive, u32),
    Optional(Box<Self>),
    Record(usize, Vec<(String, Self)>),
}

impl Output {
    pub(super) fn new(value: &Value, records: &mut Records) -> Self {
        if let Some(name) = value.as_str().or_else(|| value["slice"].as_str()) {
            return Self::Leaf(
                Primitive::from_name(name).unwrap(),
                value["capacity"].as_u64().unwrap_or_default() as u32,
            );
        }
        if let Some(inner) = value.get("optional") {
            return Self::Optional(Box::new(Self::new(inner, records)));
        }
        let name = value["record"].as_str().unwrap();
        let index = *records.indices.entry(name.into()).or_insert_with(|| {
            records.ordered.push((name.into(), String::new()));
            records.ordered.len() - 1
        });
        let mut fields = Vec::new();
        let mut declaration = format!("pub struct {name}:\n");
        for field in value["fields"].as_array().unwrap() {
            let key = field["name"].as_str().unwrap();
            let child = Self::new(&field["type"], records);
            declaration.push_str(&format!(
                "    {key}: {}\n",
                child.spelling(&records.ordered)
            ));
            fields.push((key.to_owned(), child));
        }
        records.ordered[index].1 = declaration;
        // NativeFailure is struct 0; the preceding enum takes G1 ordinal 0.
        Self::Record(index + 1, fields)
    }

    fn spelling(&self, records: &[(String, String)]) -> String {
        match self {
            Self::Leaf(p, _) => p.name().into(),
            Self::Optional(inner) => format!("Option[{}]", inner.spelling(records)),
            Self::Record(index, _) => records[index - 1].0.clone(),
        }
    }
}
