# Ir

HIR stores typed expressions, resolved SymbolId, ownership category, source span. MIR functions contain typed locals, basic blocks, explicit terminators Goto/Branch/Return/Trap and calls with success/error edges. Instructions Const, Copy, Move, Borrow, BorrowMut, EndBorrow, Alloc, Load, Store, Retain, Release, Drop, WeakUpgrade, BoundsCheck. Drop flags track initialization; verifier checks CFG targets, operand types, dominance of initialization, no live invalid borrows, balanced ownership on normal exits. SSA lowering may follow ownership elaboration; Cranelift IR is backend only. Versioned JSON dump for debugging, not stable external ABI. Interpreter executes MIR with checked simulated heap and tracks live allocations. Optimization passes require differential tests.

Contract checks use explicit branches, failure terminators and return-check paths; old captures are ordinary initialized locals.
