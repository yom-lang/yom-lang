# Grammar

## Core EBNF (foundation subset)
```ebnf
module = { import | function | test } EOF ;
import = "import" path NEWLINE ;
path = IDENT { "." IDENT } ;
function = [ "pub" ] "fn" IDENT "(" [ params ] ")" [ "->" type ] ":" block ;
params = param { "," param } ;
param = IDENT ":" type ;
type = IDENT ;
test = "test" STRING ":" block ;
block = NEWLINE INDENT statement { statement } DEDENT ;
statement = binding NEWLINE | assignment NEWLINE | expr NEWLINE
          | "return" [ expr ] NEWLINE | "assert" expr NEWLINE
          | "if" expr ":" block [ "else" ":" block ]
          | "while" expr ":" block | ("break" | "continue") NEWLINE ;
binding = ("let" | "var") IDENT [ ":" type ] "=" expr ;
assignment = IDENT ("=" | "+=" | "-=") expr ;
expr = PrattExpression ;
```
Pratt precedence low to high: or; and; equality; comparison; addition/subtraction; multiplication/division/remainder; prefix not/minus; postfix call/member/index. Binary operators left associative; chained comparisons rejected initially. Assignment is a statement, not expression. Lexer emits INDENT/DEDENT using stack, ignores blank/comment-only lines, emits pending DEDENT at EOF. Strings support escaped quote, backslash, newline and tab; invalid escapes rejected. Later grammar extensions require positive and negative parser fixtures before adoption. Extended syntax in other specifications is normative intent but not yet a complete formal grammar.

P1 extension: function body begins with zero or more `requires expr NEWLINE` clauses followed by zero or more `ensures expr NEWLINE` clauses, then ordinary statements. Reserve requires, ensures, invariant and old; result is contextual. Later invariant and old grammar follows CONTRACTS.md and phase review.

Formal P1 function-body extension (clauses are valid only in this prefix; `if`/`while`/`test` blocks are unchanged):
```ebnf
function = [ "pub" ] "fn" IDENT "(" [ params ] ")" [ "->" type ] ":" function_body ;
function_body = NEWLINE INDENT
                [ requires { requires } ]
                [ ensures { ensures } ]
                { statement }
                DEDENT ;
requires = "requires" expr NEWLINE ;
ensures = "ensures" expr NEWLINE ;
```
The prefix must be contiguous and requires must precede ensures; misplaced or out-of-order clauses are rejected with `E1106`. `invariant` and `old` are reserved keywords rejected in Phase 1 with `E1107`; `result` is not a keyword and is a read-only contextual pseudo-binding only in `ensures` of non-void functions (`E2014` outside that scope). Contract expressions are pure per the Phase 1 whitelist (`CONTRACTS.md`); calls are rejected with `E2013`, non-bool clauses with `E2012`. A `function_body` indented block must contain at least one clause or statement; a `void` body may consist only of clauses and ends with an implicit void return (see `CONTRACTS.md`). `block` for `if`/`while`/`test` is unchanged and accepts no clauses.
