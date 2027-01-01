//! Direct function headers projected independently of HIR and MIR.

use std::collections::HashMap;

use yom_resolve::SymbolId;
use yom_types::{Type, TypeInfo};

use super::{MirFunction, MirModule, ParamMode, Verifier};

/// A checked declaration or concrete specialization in one symbol space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureRow {
    symbol: SymbolId,
    params: Vec<(Type, ParamMode)>,
    result: Type,
    invalid: bool,
}

impl SignatureRow {
    /// Project ordinary declarations first, then concrete targets in demand order.
    pub fn from_checked(info: &TypeInfo) -> Vec<Self> {
        let mut rows = Vec::new();
        for (symbol, function) in info.function_signatures() {
            let mut row = Self {
                symbol: *symbol,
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

/// Trusted signatures in first insertion order, after relocation.
#[derive(Clone, Debug, Default)]
pub struct SignatureFacts {
    rows: Vec<SignatureRow>,
    pub(super) invalid: bool,
}

impl SignatureFacts {
    /// Coalesce exact repeats without allowing later rows to repair conflicts.
    pub fn from_rows(rows: impl IntoIterator<Item = SignatureRow>) -> Self {
        let mut facts = Self::default();
        let mut indices = HashMap::<SymbolId, usize>::new();
        for row in rows {
            facts.invalid |= row.invalid;
            if let Some(&index) = indices.get(&row.symbol) {
                facts.invalid |= facts.rows[index] != row;
            } else {
                indices.insert(row.symbol, facts.rows.len());
                facts.rows.push(row);
            }
        }
        facts
    }

    pub(super) fn verify(&self, module: &MirModule, verifier: &mut Verifier) {
        if self.rows.is_empty() {
            return;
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
