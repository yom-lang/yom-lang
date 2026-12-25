//! Lexical scope stack with same-scope duplicate detection and nested
//! shadowing.

use std::collections::HashMap;

use crate::SymbolId;

/// A stack of lexical scopes mapping names to symbols.
#[derive(Clone, Debug, Default)]
pub struct ScopeStack {
    scopes: Vec<HashMap<String, SymbolId>>,
}

impl ScopeStack {
    /// Creates an empty scope stack.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pushes a new empty scope.
    pub fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    /// Pops the innermost scope, returning whether a scope was popped.
    pub fn pop_scope(&mut self) -> bool {
        self.scopes.pop().is_some()
    }

    /// Returns the current number of scopes (zero when empty).
    pub fn depth(&self) -> usize {
        self.scopes.len()
    }

    /// Declares `name` in the innermost scope.
    ///
    /// Returns `Ok(())` on success or `Err(existing)` when the name is already
    /// declared in the same scope. Names in outer scopes may be shadowed.
    pub fn declare(&mut self, name: impl Into<String>, symbol: SymbolId) -> Result<(), SymbolId> {
        let scope = self
            .scopes
            .last_mut()
            .expect("declare requires a pushed scope");
        let name = name.into();
        if let Some(&existing) = scope.get(&name) {
            return Err(existing);
        }
        scope.insert(name, symbol);
        Ok(())
    }

    /// Looks up `name` from innermost to outermost scope.
    pub fn lookup(&self, name: &str) -> Option<SymbolId> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    /// Looks up `name` in the innermost scope only.
    pub fn lookup_current(&self, name: &str) -> Option<SymbolId> {
        self.scopes
            .last()
            .and_then(|scope| scope.get(name).copied())
    }
}

#[cfg(test)]
mod tests {
    use super::ScopeStack;
    use crate::SymbolId;

    #[test]
    fn nested_scopes_resolve_innermost_and_allow_shadowing() {
        let mut scopes = ScopeStack::new();
        scopes.push_scope();
        let outer = SymbolId::from_index(0);
        scopes.declare("x", outer).expect("outer declaration");
        assert_eq!(scopes.lookup("x"), Some(outer));

        scopes.push_scope();
        let inner = SymbolId::from_index(1);
        scopes
            .declare("x", inner)
            .expect("shadowing outer is allowed");
        assert_eq!(scopes.lookup("x"), Some(inner));
        assert_eq!(scopes.depth(), 2);

        assert!(scopes.pop_scope());
        assert_eq!(scopes.lookup("x"), Some(outer));
        assert!(scopes.pop_scope());
        assert_eq!(scopes.lookup("x"), None);
        assert!(!scopes.pop_scope());
    }

    #[test]
    fn same_scope_duplicate_is_rejected() {
        let mut scopes = ScopeStack::new();
        scopes.push_scope();
        let first = SymbolId::from_index(0);
        let second = SymbolId::from_index(1);
        assert_eq!(scopes.declare("x", first), Ok(()));
        assert_eq!(scopes.declare("x", second), Err(first));
        assert_eq!(scopes.lookup_current("x"), Some(first));
    }

    #[test]
    fn sibling_scopes_do_not_see_each_other() {
        let mut scopes = ScopeStack::new();
        scopes.push_scope();
        scopes.push_scope();
        scopes
            .declare("only_left", SymbolId::from_index(0))
            .expect("left declaration");
        scopes.pop_scope();
        scopes.push_scope();
        assert_eq!(scopes.lookup("only_left"), None);
    }
}
