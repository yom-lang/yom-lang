//! Per-module nominal graph facts for MIR verification (F03-05A).
//!
//! The verifier computes these facts once, privately, after both symbol
//! tables are populated and before metadata validation; there is no global
//! cache and public inputs, outputs and diagnostics are unchanged. Graph
//! keys are sparse `(kind, SymbolId)` pairs mapped to dense indices, never
//! raw symbol indices, so a malformed huge symbol cannot force a huge
//! allocation, and a struct and an enum sharing one symbol index stay
//! distinct nodes. Duplicate symbols resolve to the first metadata row,
//! exactly like the verifier's symbol tables; the duplicate diagnostics
//! and raw-row validation elsewhere are unaffected. Stored `copyable`
//! bits are never consulted.
//!
//! Copyability is the least fixed point of the AND equations over field
//! and payload types (cyclic dependencies stay false). Resource and
//! `Child` containment are reverse reachability from hooked structs and
//! `Child` leaves over field, payload and collection-argument edges, so
//! cycles (including collection-only argument cycles) still propagate.
//! By-value cycle diagnostics use only the original field/payload edges,
//! never collection arguments, and are produced by an explicit-stack DFS
//! that preserves the previous recursive traversal order exactly.

use std::collections::{HashMap, VecDeque};

use yom_resolve::SymbolId;
use yom_types::{ArrayElement, Primitive, Type};

use super::Verifier;
use crate::ir::{MirEnum, MirStruct};

/// Whether a nominal graph node is a struct or an enum declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum NominalKind {
    Struct,
    Enum,
}

/// Sparse graph key: a declaration kind plus its symbol. The pair is the
/// key so a struct and an enum at the same symbol index never collide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct NominalKey {
    kind: NominalKind,
    symbol: SymbolId,
}

/// Ownership facts for every nominal declaration in one module, indexed
/// by dense node number (see the module documentation for how the dense
/// numbering is assigned and why raw symbol indices are never used).
#[derive(Clone, Debug, Default)]
pub(super) struct NominalFacts {
    index: HashMap<NominalKey, usize>,
    names: Vec<String>,
    kinds: Vec<NominalKind>,
    copyable: Vec<bool>,
    contains_resource: Vec<bool>,
    contains_child: Vec<bool>,
    /// By-value field/payload edges to known nominal targets, in
    /// declaration occurrence order per node. Collection arguments are
    /// deliberately absent: they are not by-value containment.
    by_value_edges: Vec<Vec<usize>>,
}

/// Whether an edge is an original by-value field/payload edge or a
/// reachability-only collection-argument edge.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LinkMode {
    ByValue,
    ReachOnly,
}

/// Mutable scratch state for one pass over the declarations while the
/// graph is being built. Bundling the columns keeps the per-field scan
/// in one place.
struct GraphBuilder<'a> {
    index: &'a HashMap<NominalKey, usize>,
    by_value_edges: &'a mut Vec<Vec<usize>>,
    copy_reverse: &'a mut Vec<Vec<usize>>,
    copy_remaining: &'a mut Vec<usize>,
    copy_poison: &'a mut Vec<bool>,
    reach_reverse: &'a mut Vec<Vec<usize>>,
    contains_child: &'a mut Vec<bool>,
}

impl GraphBuilder<'_> {
    fn link(&mut self, node: usize, key: NominalKey, mode: LinkMode) {
        match self.index.get(&key) {
            Some(&target) => {
                self.reach_reverse[target].push(node);
                if mode == LinkMode::ByValue {
                    self.by_value_edges[node].push(target);
                    self.copy_remaining[node] += 1;
                    self.copy_reverse[target].push(node);
                }
            }
            None => {
                // An unknown by-value target is never Copy (the unknown
                // symbol itself is rejected by metadata validation);
                // an unknown collection argument reaches nothing.
                if mode == LinkMode::ByValue {
                    self.copy_poison[node] = true;
                }
            }
        }
    }

    fn poison_primitive(&mut self, node: usize, primitive: Primitive) {
        if matches!(
            primitive,
            Primitive::String | Primitive::Buffer | Primitive::Void
        ) {
            self.copy_poison[node] = true;
        }
    }

    /// Records one field/payload type: by-value and reachability edges
    /// to its nominal targets, plus copied-ability poison and direct
    /// `Child` containment for leaf types.
    fn by_value_type(&mut self, node: usize, ty: Type) {
        match ty {
            Type::Primitive(primitive) => self.poison_primitive(node, primitive),
            Type::Arguments | Type::ProcessOutput | Type::JsonValue | Type::Error => {
                self.copy_poison[node] = true;
            }
            Type::Child => {
                self.copy_poison[node] = true;
                self.contains_child[node] = true;
            }
            Type::Struct(symbol) => self.link(
                node,
                NominalKey {
                    kind: NominalKind::Struct,
                    symbol,
                },
                LinkMode::ByValue,
            ),
            Type::Enum(symbol) => self.link(
                node,
                NominalKey {
                    kind: NominalKind::Enum,
                    symbol,
                },
                LinkMode::ByValue,
            ),
            Type::Array { element, .. } => match element {
                ArrayElement::Primitive(primitive) => self.poison_primitive(node, primitive),
                ArrayElement::Struct(symbol) => self.link(
                    node,
                    NominalKey {
                        kind: NominalKind::Struct,
                        symbol,
                    },
                    LinkMode::ByValue,
                ),
            },
        }
    }

    /// Records one collection-argument type for resource/`Child`
    /// reachability only. Arguments are included exactly as written,
    /// whatever their arity or validity; metadata validation judges
    /// them separately.
    fn reach_type(&mut self, node: usize, ty: Type) {
        match ty {
            Type::Child => self.contains_child[node] = true,
            Type::Struct(symbol) => self.link(
                node,
                NominalKey {
                    kind: NominalKind::Struct,
                    symbol,
                },
                LinkMode::ReachOnly,
            ),
            Type::Enum(symbol) => self.link(
                node,
                NominalKey {
                    kind: NominalKind::Enum,
                    symbol,
                },
                LinkMode::ReachOnly,
            ),
            Type::Array {
                element: ArrayElement::Struct(symbol),
                ..
            } => self.link(
                node,
                NominalKey {
                    kind: NominalKind::Struct,
                    symbol,
                },
                LinkMode::ReachOnly,
            ),
            _ => {}
        }
    }
}

/// Reverse-propagates `flags` from their seed nodes to every node that
/// can reach a seed along the recorded edges (the graph is stored as
/// reverse edges from target to parent). Cycles terminate because a
/// node is marked before it is pushed.
fn propagate_reachability(flags: &mut [bool], reverse: &[Vec<usize>]) {
    let mut stack: Vec<usize> = Vec::new();
    for (node, flag) in flags.iter().enumerate() {
        if *flag {
            stack.push(node);
        }
    }
    while let Some(node) = stack.pop() {
        for &parent in &reverse[node] {
            if !flags[parent] {
                flags[parent] = true;
                stack.push(parent);
            }
        }
    }
}

impl NominalFacts {
    /// Builds the facts for one module from its struct and enum rows.
    /// The first row for a symbol wins, matching the verifier's symbol
    /// tables; dense indices follow first-appearance order (structs in
    /// declaration order, then enums).
    pub(super) fn compute(structures: &[MirStruct], enumerations: &[MirEnum]) -> Self {
        let mut facts = Self::default();
        let mut struct_by_node: Vec<Option<&MirStruct>> = Vec::new();
        let mut enum_by_node: Vec<Option<&MirEnum>> = Vec::new();
        for structure in structures {
            let key = NominalKey {
                kind: NominalKind::Struct,
                symbol: structure.symbol,
            };
            if !facts.index.contains_key(&key) {
                facts.index.insert(key, facts.names.len());
                facts.names.push(structure.name.clone());
                facts.kinds.push(NominalKind::Struct);
                struct_by_node.push(Some(structure));
                enum_by_node.push(None);
            }
        }
        for enumeration in enumerations {
            let key = NominalKey {
                kind: NominalKind::Enum,
                symbol: enumeration.symbol,
            };
            if !facts.index.contains_key(&key) {
                facts.index.insert(key, facts.names.len());
                facts.names.push(enumeration.name.clone());
                facts.kinds.push(NominalKind::Enum);
                struct_by_node.push(None);
                enum_by_node.push(Some(enumeration));
            }
        }
        let node_count = facts.names.len();
        let mut copy_poison = vec![false; node_count];
        let mut copy_remaining = vec![0usize; node_count];
        let mut copy_reverse: Vec<Vec<usize>> = vec![Vec::new(); node_count];
        let mut by_value_edges: Vec<Vec<usize>> = vec![Vec::new(); node_count];
        let mut reach_reverse: Vec<Vec<usize>> = vec![Vec::new(); node_count];
        let mut contains_resource = vec![false; node_count];
        let mut contains_child = vec![false; node_count];
        {
            let mut builder = GraphBuilder {
                index: &facts.index,
                by_value_edges: &mut by_value_edges,
                copy_reverse: &mut copy_reverse,
                copy_remaining: &mut copy_remaining,
                copy_poison: &mut copy_poison,
                reach_reverse: &mut reach_reverse,
                contains_child: &mut contains_child,
            };
            for node in 0..node_count {
                match facts.kinds[node] {
                    NominalKind::Struct => {
                        let structure =
                            struct_by_node[node].expect("struct node has a struct row");
                        if structure.destruction_hook.is_some() {
                            contains_resource[node] = true;
                            builder.copy_poison[node] = true;
                        }
                        if structure.collection.is_some() {
                            // A collection handle type is itself never
                            // Copy, whatever its arguments are.
                            builder.copy_poison[node] = true;
                        }
                        for field in &structure.fields {
                            builder.by_value_type(node, field.ty);
                        }
                        if let Some(collection) = &structure.collection {
                            for argument in &collection.arguments {
                                builder.reach_type(node, *argument);
                            }
                        }
                    }
                    NominalKind::Enum => {
                        let enumeration =
                            enum_by_node[node].expect("enum node has an enum row");
                        for variant in &enumeration.variants {
                            for field in &variant.payload {
                                builder.by_value_type(node, field.ty);
                            }
                        }
                    }
                }
            }
        }
        // Least fixed point for Copy: a node becomes Copy once every
        // nominal dependency is Copy, unless a leaf, unknown target,
        // destruction hook or collection metadata poisons it. Nodes on
        // (or downstream of) a cycle never reach zero remaining
        // dependencies, so they stay non-Copy without any optimistic
        // assumption, in O(nodes + edges).
        let mut copyable = vec![false; node_count];
        let mut pending: VecDeque<usize> = VecDeque::new();
        for node in 0..node_count {
            if !copy_poison[node] && copy_remaining[node] == 0 {
                copyable[node] = true;
                pending.push_back(node);
            }
        }
        while let Some(node) = pending.pop_front() {
            for &parent in &copy_reverse[node] {
                if copyable[parent] || copy_poison[parent] {
                    continue;
                }
                copy_remaining[parent] = copy_remaining[parent].saturating_sub(1);
                if copy_remaining[parent] == 0 {
                    copyable[parent] = true;
                    pending.push_back(parent);
                }
            }
        }
        propagate_reachability(&mut contains_resource, &reach_reverse);
        propagate_reachability(&mut contains_child, &reach_reverse);
        facts.copyable = copyable;
        facts.contains_resource = contains_resource;
        facts.contains_child = contains_child;
        facts.by_value_edges = by_value_edges;
        facts
    }

    fn node_index(&self, kind: NominalKind, symbol: SymbolId) -> Option<usize> {
        self.index.get(&NominalKey { kind, symbol }).copied()
    }

    fn node_copyable(&self, kind: NominalKind, symbol: SymbolId) -> bool {
        self.node_index(kind, symbol)
            .is_some_and(|node| self.copyable[node])
    }

    /// Recomputed copyability of one type. Scalars are Copy; heap
    /// handles, the sealed owners, `Error` and unknown nominal types
    /// are not; struct/enum/array types follow their node's fact.
    fn mir_copyable(&self, ty: Type) -> bool {
        match ty {
            Type::Primitive(Primitive::String | Primitive::Buffer | Primitive::Void)
            | Type::Arguments
            | Type::ProcessOutput
            | Type::Child
            | Type::JsonValue
            | Type::Error => false,
            Type::Primitive(_) => true,
            Type::Struct(symbol) => self.node_copyable(NominalKind::Struct, symbol),
            Type::Enum(symbol) => self.node_copyable(NominalKind::Enum, symbol),
            Type::Array { element, .. } => match element {
                ArrayElement::Primitive(primitive) => !matches!(
                    primitive,
                    Primitive::String | Primitive::Buffer | Primitive::Void
                ),
                ArrayElement::Struct(symbol) => self.node_copyable(NominalKind::Struct, symbol),
            },
        }
    }

    fn node_contains(&self, flags: &[bool], kind: NominalKind, symbol: SymbolId) -> bool {
        self.node_index(kind, symbol)
            .is_some_and(|node| flags[node])
    }

    /// Whether the type stores a resource anywhere inside it,
    /// including through collection arguments, cycle-safely.
    fn type_contains_resource(&self, ty: Type) -> bool {
        match ty {
            Type::Struct(symbol) => {
                self.node_contains(&self.contains_resource, NominalKind::Struct, symbol)
            }
            Type::Enum(symbol) => {
                self.node_contains(&self.contains_resource, NominalKind::Enum, symbol)
            }
            Type::Array {
                element: ArrayElement::Struct(symbol),
                ..
            } => self.node_contains(&self.contains_resource, NominalKind::Struct, symbol),
            _ => false,
        }
    }

    /// Whether the type is or stores the sealed `Child` owner anywhere
    /// inside it, including through collection arguments, cycle-safely.
    fn type_contains_child(&self, ty: Type) -> bool {
        match ty {
            Type::Child => true,
            Type::Struct(symbol) => {
                self.node_contains(&self.contains_child, NominalKind::Struct, symbol)
            }
            Type::Enum(symbol) => {
                self.node_contains(&self.contains_child, NominalKind::Enum, symbol)
            }
            Type::Array {
                element: ArrayElement::Struct(symbol),
                ..
            } => self.node_contains(&self.contains_child, NominalKind::Struct, symbol),
            _ => false,
        }
    }

    /// Back-edge diagnostics for recursive by-value cycles, in exactly
    /// the order the previous recursive DFS produced them: struct
    /// roots in declaration order, then enum roots, edges in
    /// field/payload order, unknown targets skipped, and collection
    /// arguments never followed. The explicit stack mirrors the
    /// recursion frame for frame, so a chain of any depth is handled
    /// without growing the call stack.
    fn cycle_diagnostics(
        &self,
        structures: &[MirStruct],
        enumerations: &[MirEnum],
    ) -> Vec<String> {
        let mut states = vec![0u8; self.names.len()];
        let mut errors = Vec::new();
        let roots = structures
            .iter()
            .filter_map(|structure| self.node_index(NominalKind::Struct, structure.symbol))
            .chain(
                enumerations
                    .iter()
                    .filter_map(|enumeration| {
                        self.node_index(NominalKind::Enum, enumeration.symbol)
                    }),
            );
        for root in roots {
            if states[root] != 0 {
                continue;
            }
            states[root] = 1;
            let mut stack: Vec<(usize, usize)> = vec![(root, 0)];
            while !stack.is_empty() {
                let (node, edge_index) = *stack.last().expect("non-empty DFS stack");
                if edge_index < self.by_value_edges[node].len() {
                    let target = self.by_value_edges[node][edge_index];
                    stack.last_mut().expect("non-empty DFS stack").1 += 1;
                    match states[target] {
                        1 => {
                            let (kind, noun) = match self.kinds[node] {
                                NominalKind::Struct => ("struct", "field"),
                                NominalKind::Enum => ("enum", "payload"),
                            };
                            errors.push(format!(
                                "{kind} `{}` has a recursive by-value {noun} cycle involving `{}`",
                                self.names[node], self.names[target]
                            ));
                        }
                        0 => {
                            states[target] = 1;
                            stack.push((target, 0));
                        }
                        _ => {}
                    }
                } else {
                    states[node] = 2;
                    stack.pop();
                }
            }
        }
        errors
    }
}

impl Verifier {
    /// Recomputed copyability for verifier metadata checks (ADR-021:
    /// computed from declaration kind and nested fields/payloads,
    /// never trusting the stored bits): scalars are Copy, heap handles
    /// are not (including the sealed `Arguments`/`ProcessOutput`
    /// owners of ADR-029, the sealed `JsonValue` owner of ADR-030 and
    /// the sealed `Child` owner of ADR-031, so aggregates containing
    /// them are never Copy), a resource struct or a collection type
    /// is never Copy, and other nominal types are Copy exactly when
    /// every nested field/payload type is. Cycles and unknown symbols
    /// read as non-Copy here (the cycle and unknown-type checks reject
    /// those modules separately).
    pub(super) fn mir_copyable(&self, ty: Type) -> bool {
        self.nominal.mir_copyable(ty)
    }

    /// Returns whether `ty` stores a resource anywhere inside it
    /// (directly, as an array element, or through struct fields, enum
    /// payloads or collection arguments), cycle-safe. Nested resource
    /// storage is invalid MIR (ADR-021): descriptor cleanup cannot
    /// invoke nested hooks.
    pub(super) fn type_contains_resource(&self, ty: Type) -> bool {
        self.nominal.type_contains_resource(ty)
    }

    /// Returns whether `ty` is the sealed `Child` owner (ADR-031) or
    /// stores one anywhere inside it (directly, as an array element,
    /// or through struct fields, enum payloads or collection
    /// arguments), cycle-safe. A `Child` is movable but never
    /// cloneable or copyable — including inside aggregates such as a
    /// struct field, an `Option[Child]` payload or the
    /// `Result[Child, ProcessError]` success payload — so forged
    /// `Clone`/`Copy`/`clone(...)` instructions naming any
    /// Child-containing destination type are rejected whatever the
    /// stored copyable bits claim.
    pub(super) fn type_contains_child(&self, ty: Type) -> bool {
        self.nominal.type_contains_child(ty)
    }

    /// Rejects recursive by-value cycles across structs and enums
    /// (including self-recursion and cross-kind cycles) with the
    /// established per-kind messages, in the established order.
    pub(super) fn validate_nominal_cycles(
        &mut self,
        structures: &[MirStruct],
        enumerations: &[MirEnum],
    ) {
        for error in self.nominal.cycle_diagnostics(structures, enumerations) {
            self.error_spanless(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{MirEnumField, MirField, MirVariant};
    use yom_types::{CollectionInfo, CollectionKind, Layout};

    fn sym(index: usize) -> SymbolId {
        SymbolId::from_index(index)
    }

    // The stored `copyable` bit is deliberately false on every row:
    // the graph must recompute facts and never trust it.
    fn nominal_struct(
        symbol: usize,
        name: &str,
        fields: Vec<(&str, Type)>,
        hook: bool,
        collection: Option<CollectionInfo>,
    ) -> MirStruct {
        MirStruct {
            symbol: sym(symbol),
            name: name.to_owned(),
            fields: fields
                .into_iter()
                .map(|(field_name, ty)| MirField {
                    name: field_name.to_owned(),
                    ty,
                    offset: 0,
                })
                .collect(),
            destruction_hook: if hook { Some(sym(900)) } else { None },
            copyable: false,
            collection,
            layout: Layout { size: 8, align: 8 },
        }
    }

    fn nominal_enum(symbol: usize, name: &str, variants: Vec<Vec<Type>>) -> MirEnum {
        MirEnum {
            symbol: sym(symbol),
            name: name.to_owned(),
            variants: variants
                .into_iter()
                .enumerate()
                .map(|(index, payload)| MirVariant {
                    name: format!("V{index}"),
                    discriminant: index as u32,
                    payload: payload
                        .into_iter()
                        .map(|ty| MirEnumField { ty, offset: 8 })
                        .collect(),
                })
                .collect(),
            copyable: false,
            payload_offset: 8,
            layout: Layout { size: 16, align: 8 },
        }
    }

    fn list_of(arguments: Vec<Type>) -> Option<CollectionInfo> {
        Some(CollectionInfo {
            kind: CollectionKind::List,
            arguments,
        })
    }

    fn array_of_struct(symbol: usize) -> Type {
        Type::Array {
            element: ArrayElement::Struct(sym(symbol)),
            length: 2,
        }
    }

    #[test]
    fn nominal_graph_reachability() {
        // Collection-argument cycle A -> B -> A. B also reaches the
        // hooked struct through a (publicly malformed) collection
        // field and `Child` through a (publicly malformed, because of
        // its arity) collection argument; the graph includes both,
        // exactly as the previous recursive queries included malformed
        // collection shapes. The enum at A's symbol must not be
        // confused with struct A, and the duplicate row for the
        // disconnected struct must lose to the first entry.
        let a = nominal_struct(
            101,
            "A",
            Vec::new(),
            false,
            list_of(vec![Type::Struct(sym(202))]),
        );
        let b = nominal_struct(
            202,
            "B",
            vec![("hooked", Type::Struct(sym(303)))],
            false,
            list_of(vec![Type::Struct(sym(101)), Type::Child]),
        );
        let hooked = nominal_struct(303, "Hooked", Vec::new(), true, None);
        let disconnected = nominal_struct(
            404,
            "Disconnected",
            vec![("value", Type::int())],
            false,
            None,
        );
        let duplicate = nominal_struct(
            404,
            "DisconnectedDuplicate",
            vec![("bad", Type::Struct(sym(303)))],
            false,
            None,
        );
        let enumerations = vec![nominal_enum(
            101,
            "EnumAtA",
            vec![vec![Type::Struct(sym(404))]],
        )];
        let declarations: Vec<Vec<MirStruct>> = vec![
            vec![
                a.clone(),
                b.clone(),
                hooked.clone(),
                disconnected.clone(),
                duplicate.clone(),
            ],
            vec![
                disconnected.clone(),
                hooked.clone(),
                b.clone(),
                a.clone(),
                duplicate,
            ],
        ];
        for structures in &declarations {
            let facts = NominalFacts::compute(structures, &enumerations);
            assert!(facts.type_contains_resource(Type::Struct(sym(101))));
            assert!(facts.type_contains_resource(Type::Struct(sym(202))));
            assert!(facts.type_contains_child(Type::Struct(sym(101))));
            assert!(facts.type_contains_child(Type::Struct(sym(202))));
            assert!(facts.type_contains_resource(Type::Struct(sym(303))));
            assert!(!facts.type_contains_child(Type::Struct(sym(303))));
            assert!(!facts.mir_copyable(Type::Struct(sym(303))));
            assert!(!facts.type_contains_resource(Type::Struct(sym(404))));
            assert!(!facts.type_contains_child(Type::Struct(sym(404))));
            assert!(facts.mir_copyable(Type::Struct(sym(404))));
            // Same symbol, different kind: the enum payload reaches
            // only the disconnected struct.
            assert!(!facts.type_contains_resource(Type::Enum(sym(101))));
            assert!(!facts.type_contains_child(Type::Enum(sym(101))));
            assert!(facts.mir_copyable(Type::Enum(sym(101))));
            assert!(!facts.mir_copyable(Type::Struct(sym(101))));
            // Unknown symbols (struct, enum and array element alike)
            // are non-Copy and contain nothing.
            assert!(!facts.type_contains_resource(Type::Enum(sym(303))));
            assert!(!facts.mir_copyable(Type::Struct(sym(777))));
            assert!(!facts.type_contains_resource(Type::Struct(sym(777))));
            assert!(!facts.type_contains_child(Type::Struct(sym(777))));
            // Array elements project to their nominal facts.
            assert!(facts.type_contains_resource(array_of_struct(303)));
            assert!(facts.type_contains_child(array_of_struct(101)));
            assert!(facts.mir_copyable(array_of_struct(404)));
            assert!(!facts.mir_copyable(Type::Array {
                element: ArrayElement::Primitive(Primitive::String),
                length: 1,
            }));
            // The collection-only cycle is not a by-value cycle.
            assert!(facts.cycle_diagnostics(structures, &enumerations).is_empty());
        }
    }

    #[test]
    fn nominal_graph_independent_cycles() {
        // Two independent struct cycles plus an enum self-cycle. The
        // diagnostics must arrive in root declaration order (structs
        // first, then enums), each naming the deepest node on the DFS
        // stack: exactly the order the recursive verifier produced.
        // A's unknown field is skipped silently, as before.
        let structures = vec![
            nominal_struct(
                0,
                "A",
                vec![
                    ("unknown", Type::Struct(sym(999))),
                    ("b", Type::Struct(sym(1))),
                ],
                false,
                None,
            ),
            nominal_struct(
                1,
                "B",
                vec![("a", Type::Struct(sym(0)))],
                false,
                None,
            ),
            nominal_struct(
                2,
                "C",
                vec![("d", Type::Struct(sym(3)))],
                false,
                None,
            ),
            nominal_struct(
                3,
                "D",
                vec![("c", Type::Struct(sym(2)))],
                false,
                None,
            ),
        ];
        let enumerations = vec![nominal_enum(
            7,
            "E",
            vec![vec![Type::Enum(sym(7))]],
        )];
        let facts = NominalFacts::compute(&structures, &enumerations);
        let errors = facts.cycle_diagnostics(&structures, &enumerations);
        let messages: Vec<&str> = errors.iter().map(String::as_str).collect();
        assert_eq!(
            messages,
            vec![
                "struct `B` has a recursive by-value field cycle involving `A`",
                "struct `D` has a recursive by-value field cycle involving `C`",
                "enum `E` has a recursive by-value payload cycle involving `E`",
            ]
        );
        // Cyclic dependencies are never Copy in the least fixed point.
        assert!(!facts.mir_copyable(Type::Struct(sym(0))));
        assert!(!facts.mir_copyable(Type::Struct(sym(2))));
        assert!(!facts.mir_copyable(Type::Enum(sym(7))));
    }
}
