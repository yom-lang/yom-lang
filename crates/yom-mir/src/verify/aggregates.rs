//! Logical declaration identity, independent of physical layout and Copy checks.

use std::collections::HashMap;

use yom_resolve::SymbolId;
use yom_types::{Type, TypeInfo};

use super::Verifier;
use crate::{MirEnum, MirModule, MirStruct};

/// One trusted declaration in a single checker graph. Names are metadata,
/// never keys. Relocate before combining rows from different graphs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AggregateRow {
    origin: Origin,
    definition: Option<(usize, usize)>,
    application: Option<(SymbolId, Vec<Type>)>,
    hook: Option<SymbolId>,
    symbol: SymbolId,
    // Synthesized Result display names are not declaration identities.
    name: Option<String>,
    members: Members,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    MissingDefinition,
    Declaration,
    Result(Type, Type),
    ConversionError(yom_types::CompilerNominal),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Members {
    Struct(Vec<(String, Type)>),
    Enum(Vec<Variant>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Variant {
    name: String,
    discriminant: u32,
    payload: Vec<Type>,
}

impl AggregateRow {
    /// Project ordinary structs then ordinary enums, in checked order.
    pub fn from_checked(info: &TypeInfo) -> Vec<Self> {
        let structs = info.declared_structs().map(|s| Self {
            origin: Origin::Declaration,
            definition: None,
            application: None,
            hook: None,
            symbol: s.symbol,
            name: Some(s.name.clone()),
            members: Members::Struct(s.fields.iter().map(|f| (f.name.clone(), f.ty)).collect()),
        });
        let enums = info.declared_enums().map(|e| Self {
            origin: Origin::Declaration,
            definition: None,
            application: None,
            hook: None,
            symbol: e.symbol,
            name: Some(e.name.clone()),
            members: Members::Enum(
                e.variants
                    .iter()
                    .map(|v| Variant {
                        name: v.name.clone(),
                        discriminant: v.discriminant,
                        payload: v.payload.iter().map(|f| f.ty).collect(),
                    })
                    .collect(),
            ),
        });
        structs.chain(enums).collect()
    }

    /// Full source projection. Edges reference interned nodes; traversing the
    /// expanded type tree would duplicate shared subgraphs and lose phantoms.
    pub fn from_source(info: &TypeInfo, origins: &HashMap<SymbolId, (usize, usize)>) -> Vec<Self> {
        let structs = info
            .structs()
            .iter()
            .filter(|s| s.collection.is_none())
            .map(|s| Self {
                origin: source_origin(info, origins, s.symbol, s.template),
                definition: origins.get(&s.template.unwrap_or(s.symbol)).copied(),
                application: info.application(s.symbol).cloned(),
                hook: s.close_symbol,
                symbol: s.symbol,
                name: Some(s.name.clone()),
                members: Members::Struct(s.fields.iter().map(|f| (f.name.clone(), f.ty)).collect()),
            });
        let enums = info
            .declared_enums()
            .chain(info.enums().iter().filter(|e| e.template.is_some()))
            .map(|e| Self {
                origin: source_origin(info, origins, e.symbol, e.template),
                definition: origins.get(&e.template.unwrap_or(e.symbol)).copied(),
                application: info.application(e.symbol).cloned(),
                hook: None,
                symbol: e.symbol,
                name: Some(if e.template.is_some() {
                    format!("user.{}", e.name)
                } else {
                    e.name.clone()
                }),
                members: Members::Enum(
                    e.variants
                        .iter()
                        .map(|v| Variant {
                            name: v.name.clone(),
                            discriminant: v.discriminant,
                            payload: v.payload.iter().map(|f| f.ty).collect(),
                        })
                        .collect(),
                ),
            });
        structs.chain(enums).collect()
    }

    /// Bind the logical Result shell directly from checker provenance, not
    /// from lowered variants or their physical representation.
    pub fn from_results(info: &TypeInfo) -> Vec<Self> {
        info.result_bindings()
            .map(|(symbol, ok, err)| Self {
                origin: Origin::Result(ok, err),
                definition: None,
                application: None,
                hook: None,
                symbol,
                name: None,
                members: Members::Enum(vec![
                    Variant {
                        name: "Ok".into(),
                        discriminant: 0,
                        payload: if ok.is_void() { vec![] } else { vec![ok] },
                    },
                    Variant {
                        name: "Err".into(),
                        discriminant: 1,
                        payload: vec![err],
                    },
                ]),
            })
            .collect()
    }

    /// Bind only compiler-provided error identities, never a user lookalike.
    pub fn from_conversions(info: &TypeInfo) -> Vec<Self> {
        use yom_types::{CanonicalType, CompilerNominal};
        info.enums()
            .iter()
            .filter_map(|e| {
                let CanonicalType::Nominal(kind) = info.canonical_type_of(Type::Enum(e.symbol))?
                else {
                    return None;
                };
                if kind == CompilerNominal::InputError {
                    return None;
                }
                let variants = kind
                    .variants()
                    .iter()
                    .enumerate()
                    .map(|(index, name)| Variant {
                        name: (*name).into(),
                        discriminant: index as u32,
                        payload: vec![],
                    })
                    .collect();
                Some(Self {
                    symbol: e.symbol,
                    origin: Origin::ConversionError(kind),
                    definition: None,
                    application: None,
                    hook: None,
                    name: Some(kind.name().into()),
                    members: Members::Enum(variants),
                })
            })
            .collect()
    }

    /// Apply the driver's declaration map and its corresponding type remapper
    /// once per field, including references to types outside this projection.
    pub fn remap(&mut self, map: &dyn Fn(SymbolId) -> SymbolId, remap_type: &dyn Fn(&mut Type)) {
        self.symbol = map(self.symbol);
        self.hook = self.hook.map(map);
        if let Some((template, arguments)) = &mut self.application {
            *template = map(*template);
            for ty in arguments {
                remap_type(ty);
            }
        }
        if let Origin::Result(ok, err) = &mut self.origin {
            remap_type(ok);
            remap_type(err);
        }
        match &mut self.members {
            Members::Struct(fields) => {
                for (_, ty) in fields {
                    remap_type(ty);
                }
            }
            Members::Enum(variants) => {
                for variant in variants {
                    for ty in &mut variant.payload {
                        remap_type(ty);
                    }
                }
            }
        }
    }

    fn matches(&self, actual: &Declaration<'_>) -> bool {
        match (&self.members, actual) {
            (Members::Struct(fields), Declaration::Struct(s)) => {
                self.name.as_ref() == Some(&s.name)
                    && s.collection.is_none()
                    && s.destruction_hook == self.hook
                    && fields
                        .iter()
                        .map(|(name, ty)| (name, *ty))
                        .eq(s.fields.iter().map(|f| (&f.name, f.ty)))
            }
            (Members::Enum(variants), Declaration::Enum(e)) => {
                (!matches!(self.origin, Origin::ConversionError(_))
                    || (e.layout.size == 4 && e.layout.align == 4))
                    && self.name.as_ref().is_none_or(|name| name == &e.name)
                    && variants.len() == e.variants.len()
                    && variants.iter().zip(&e.variants).all(|(expected, v)| {
                        expected.name == v.name
                            && expected.discriminant == v.discriminant
                            && expected
                                .payload
                                .iter()
                                .copied()
                                .eq(v.payload.iter().map(|f| f.ty))
                    })
            }
            _ => false,
        }
    }
}

fn source_origin(
    info: &TypeInfo,
    origins: &HashMap<SymbolId, (usize, usize)>,
    symbol: SymbolId,
    template: Option<SymbolId>,
) -> Origin {
    if origins.contains_key(&template.unwrap_or(symbol))
        && info.application(symbol).map(|key| key.0) == template
    {
        Origin::Declaration
    } else {
        Origin::MissingDefinition
    }
}

enum Declaration<'a> {
    Struct(&'a MirStruct),
    Enum(&'a MirEnum),
    Duplicate,
}

/// Independent checker declarations in first insertion order.
#[derive(Clone, Debug, Default)]
pub struct AggregateFacts {
    pub(super) conversion_errors: HashMap<yom_types::CompilerNominal, SymbolId>,
    pub(super) results: HashMap<(Type, Type), SymbolId>,
    rows: Vec<AggregateRow>,
    pub(super) invalid: bool,
}

impl AggregateFacts {
    /// Standalone checker graph, without relocation.
    pub fn from_checked(info: &TypeInfo) -> Self {
        Self::from_rows(AggregateRow::from_checked(info))
    }

    /// Combine trusted rows in one symbol space. Exact repeats coalesce;
    /// any disagreement permanently invalidates the context.
    pub fn from_rows(rows: impl IntoIterator<Item = AggregateRow>) -> Self {
        let mut facts = Self::default();
        let mut indices = HashMap::<SymbolId, usize>::new();
        let mut definitions = HashMap::new();
        let mut instances = HashMap::new();
        for row in rows {
            if let Some(&index) = indices.get(&row.symbol) {
                facts.invalid |= facts.rows[index] != row;
            } else {
                indices.insert(row.symbol, facts.rows.len());
                match row.origin {
                    Origin::MissingDefinition => facts.invalid = true,
                    Origin::Declaration => {
                        if let Some(key) = row.definition {
                            let template = row.application.as_ref().map_or(row.symbol, |a| a.0);
                            facts.invalid |= definitions
                                .insert(key, template)
                                .is_some_and(|id| id != template);
                            let args = row.application.as_ref().map(|a| a.1.clone());
                            facts.invalid |= instances.insert((key, args), row.symbol).is_some();
                        }
                    }
                    Origin::ConversionError(kind) => {
                        facts.invalid |= facts.conversion_errors.insert(kind, row.symbol).is_some();
                    }
                    Origin::Result(ok, err) => {
                        facts.invalid |= facts.results.insert((ok, err), row.symbol).is_some();
                    }
                }
                facts.rows.push(row);
            }
        }
        facts
    }

    pub(super) fn verify(&self, module: &MirModule, verifier: &mut Verifier) {
        if self.rows.is_empty() {
            return;
        }
        // Structural lookup tables can hide repeated declarations. Count
        // occurrences across both raw lists, including identical duplicates.
        let structs = module
            .structs
            .iter()
            .map(|s| (s.symbol, Declaration::Struct(s)));
        let enums = module
            .enums
            .iter()
            .map(|e| (e.symbol, Declaration::Enum(e)));
        let mut declarations = HashMap::new();
        for (symbol, declaration) in structs.chain(enums) {
            declarations
                .entry(symbol)
                .and_modify(|entry| *entry = Declaration::Duplicate)
                .or_insert(declaration);
        }
        for row in &self.rows {
            if declarations
                .get(&row.symbol)
                .is_some_and(|d| row.matches(d))
            {
                continue;
            }
            let kind = match row.members {
                Members::Struct(_) => "struct",
                Members::Enum(_) => "enum",
            };
            verifier.error_spanless(format!(
                "aggregate identity mismatch for {kind} symbol {} (`{}`)",
                row.symbol,
                row.name.as_deref().unwrap_or("Result")
            ));
        }
    }
}
