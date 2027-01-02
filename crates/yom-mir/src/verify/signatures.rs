//! Direct function headers projected independently of HIR and MIR.

use std::collections::HashMap;

use yom_resolve::SymbolId;
use yom_types::{Type, TypeInfo};

use super::{MirFunction, MirModule, ParamMode, Verifier};

/// A checked declaration or concrete specialization in one symbol space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureRow {
    symbol: SymbolId,
    application: Option<(SymbolId, Vec<Type>)>,
    params: Vec<(Type, ParamMode)>,
    result: Type,
    invalid: bool,
}

impl SignatureRow {
    /// Project ordinary declarations first, then concrete targets in demand order.
    pub fn from_checked(info: &TypeInfo) -> Vec<Self> {
        let mut rows = Vec::new();
        for (symbol, function) in info
            .function_signatures()
            .iter()
            .chain(info.method_signatures())
        {
            let mut row = Self {
                symbol: *symbol,
                application: None,
                params: function
                    .params
                    .iter()
                    .copied()
                    .zip(function.param_modes.iter().copied())
                    .collect(),
                result: function.return_type,
                invalid: function.params.len() != function.param_modes.len(),
            };
            row.check_types();
            rows.push(row);
        }
        for instance in info.generic_instances() {
            // The checker already includes the receiver in the ordered formals.
            let mut row = Self {
                symbol: instance.target,
                application: Some((instance.template, instance.arguments.clone())),
                params: instance
                    .params
                    .iter()
                    .map(|p| (instance.resolve(p.slot).unwrap_or(Type::Error), p.mode))
                    .collect(),
                result: instance.resolve(instance.result).unwrap_or(Type::Error),
                invalid: false,
            };
            row.check_types();
            rows.push(row);
        }
        rows
    }

    fn check_types(&mut self) {
        self.invalid |= self.result.is_error() || self.params.iter().any(|(ty, _)| ty.is_error());
    }

    /// Relocate the target and each signature slot into the merged graph.
    pub fn remap(&mut self, map: &dyn Fn(SymbolId) -> SymbolId, remap_type: &dyn Fn(&mut Type)) {
        self.symbol = map(self.symbol);
        if let Some((template, arguments)) = &mut self.application {
            *template = map(*template);
            for ty in arguments {
                remap_type(ty);
            }
        }
        for (ty, _) in &mut self.params {
            remap_type(ty);
        }
        remap_type(&mut self.result);
        self.check_types();
    }

    fn matches(&self, function: &MirFunction) -> bool {
        if self.result != function.return_type || self.params.len() != function.params.len() {
            return false;
        }
        for (expected, id) in self.params.iter().zip(&function.params) {
            let Some(local) = function.locals.get(id.index()) else {
                return false;
            };
            if !local.is_param || (local.ty, local.param_mode) != *expected {
                return false;
            }
        }
        true
    }
}

type ForeignSite = (usize, usize, crate::OperationId, crate::LocalId);

/// Trusted signatures in first insertion order, after relocation.
#[derive(Clone, Debug, Default)]
pub struct SignatureFacts {
    rows: Vec<SignatureRow>,
    locals: HashMap<SymbolId, Vec<(crate::LocalId, Type)>>,
    tests: Vec<Vec<(crate::LocalId, Type)>>,
    foreign_sites: Vec<Vec<ForeignSite>>,
    pub(super) releases: Vec<Vec<(usize, usize, crate::LocalId)>>,
    foreign_blocks: Vec<Option<Vec<crate::BasicBlock>>>,
    operations: Option<super::ForeignGrants>,
    bound: bool,
    pub(super) invalid: bool,
}

impl SignatureFacts {
    /// Coalesce exact repeats without allowing later rows to repair conflicts.
    pub fn from_rows(rows: impl IntoIterator<Item = SignatureRow>) -> Self {
        let mut facts = Self::default();
        let mut indices = HashMap::<SymbolId, usize>::new();
        let mut instances = HashMap::new();
        for row in rows {
            facts.invalid |= row.invalid;
            if let Some(&index) = indices.get(&row.symbol) {
                facts.invalid |= facts.rows[index] != row;
            } else {
                if let Some(key) = &row.application {
                    facts.invalid |= instances.insert(key.clone(), row.symbol).is_some();
                }
                indices.insert(row.symbol, facts.rows.len());
                facts.rows.push(row);
            }
        }
        facts
    }

    /// Record the independently prepared operations before MIR lowering.
    pub fn bind_operations(&mut self, grants: super::ForeignGrants) {
        self.invalid |= self.operations.replace(grants).is_some();
    }

    pub(crate) fn bind_foreign_sites(
        &mut self,
        sites: Vec<ForeignSite>,
        releases: Vec<(usize, usize, crate::LocalId)>,
        blocks: &[crate::BasicBlock],
    ) {
        self.releases.push(releases);
        self.foreign_blocks
            .push((!sites.is_empty()).then(|| blocks.to_vec()));
        self.foreign_sites.push(sites);
    }

    pub(crate) fn bind_locals(
        &mut self,
        owner: Option<SymbolId>,
        bindings: Vec<(crate::LocalId, Type)>,
    ) {
        self.bound = true;
        if let Some(symbol) = owner {
            self.invalid |= self.locals.insert(symbol, bindings).is_some();
        } else {
            self.tests.push(bindings);
        }
    }

    pub(super) fn verify(&self, module: &MirModule, verifier: &mut Verifier) {
        if let Some(expected) = &self.operations {
            let actual = &verifier.foreign_grants;
            if expected.invalid
                || expected.frames != actual.frames
                || expected.trees != actual.trees
                || expected.target != actual.target
                || expected.symbols != actual.symbols
                || expected.signatures != actual.signatures
            {
                verifier.error_spanless("foreign operation plan substitution");
            }
        }
        if (!self.bound || self.operations.is_none()) && !verifier.foreign_grants.frames.is_empty()
        {
            verifier.error_spanless("missing foreign operation cleanup bindings");
        }
        if self.rows.is_empty() && !self.bound {
            return;
        }
        if self.bound {
            // Compare every site, including unreachable blocks. Two granted
            // operations with equal signatures are still distinct effects.
            let bodies = module
                .functions
                .iter()
                .chain(module.tests.iter().map(|t| &t.function));
            if self.foreign_sites.len() != module.functions.len() + module.tests.len() {
                verifier.error_spanless("foreign operation binding count mismatch");
            }
            for (body_index, (function, sites)) in bodies.zip(&self.foreign_sites).enumerate() {
                // A cleanup gap must never be redirected by a candidate CFG,
                // guard or ownership mutation. Compare against frozen lowering
                // output only for bodies containing frame operations.
                if sites
                    .iter()
                    .any(|site| verifier.foreign_grants.frames.contains_key(&site.2))
                    && self.foreign_blocks[body_index].as_deref() != Some(&function.blocks[..])
                {
                    verifier.error(function.span, "foreign scratch lifetime mismatch");
                }
                let mut expected = sites.iter();
                for (block, body) in function.blocks.iter().enumerate() {
                    for (index, instruction) in body.instructions.iter().enumerate() {
                        if let crate::InstructionKind::Call {
                            target: crate::CallTarget::Foreign(id),
                            dest,
                            ..
                        } = &instruction.kind
                        {
                            let site = expected.next();
                            if !site.is_some_and(|&(b, i, op, slot)| {
                                (b, i, op, Some(slot)) == (block, index, *id, *dest)
                            }) {
                                verifier
                                    .error(instruction.span, "foreign operation binding mismatch");
                            }
                        }
                    }
                }
                if expected.next().is_some() {
                    verifier.error(function.span, "missing foreign operation");
                }
            }
            let matches = |function: &MirFunction, bindings: &[(crate::LocalId, Type)]| {
                bindings.iter().all(|(id, ty)| {
                    function
                        .locals
                        .get(id.index())
                        .is_some_and(|local| !local.is_param && local.ty == *ty)
                })
            };
            if self.locals.len() != module.functions.len()
                || self.tests.len() != module.tests.len()
                || module.functions.iter().any(|f| {
                    !f.symbol
                        .and_then(|id| self.locals.get(&id))
                        .is_some_and(|rows| matches(f, rows))
                })
                || module
                    .tests
                    .iter()
                    .zip(&self.tests)
                    .any(|(t, rows)| !matches(&t.function, rows))
            {
                verifier.error_spanless("declared local identity mismatch");
            }
        }
        // Structural lookup can hide duplicates. None records multiple raw
        // definitions permanently, even if their headers are identical.
        let mut definitions = HashMap::new();
        for function in &module.functions {
            if let Some(symbol) = function.symbol {
                definitions
                    .entry(symbol)
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some(function));
            }
        }
        for row in &self.rows {
            if !matches!(definitions.get(&row.symbol), Some(Some(f)) if row.matches(f)) {
                verifier.error_spanless(format!(
                    "function signature mismatch for symbol {}",
                    row.symbol
                ));
            }
        }
    }
}
