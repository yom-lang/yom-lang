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
