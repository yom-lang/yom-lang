//! P4.01: declaration parameters are distinct from type applications.

mod common;

use common::{parse_ok, parse_source};
use yom_source::{SourceId, SourceSpan};

#[test]
fn preserves_parameter_order_spans_and_body_syntax() {
    let source = concat!(
        "pub struct Pair[A, B]:\n    left: A\n    right: B\n",
        "enum Choice[T]:\n    Some(T)\n    Empty\n",
        "fn identity[T](x: T) -> T:\n    return x\n",
        "fn main():\n    print(1)\n",
    );
    let module = parse_ok(source);
    let pair = &module.structs[0];
    assert!(pair.is_pub);
    assert_eq!(pair.type_params.len(), 2);
    assert_eq!(pair.type_params[0].name, "A");
    assert_eq!(pair.type_params[1].name, "B");
    let b = source.find('B').unwrap();
    assert_eq!(
        pair.type_params[1].span,
        SourceSpan::from_bounds(SourceId::from_index(0), b, b + 1).unwrap()
    );
    assert_eq!(module.enums[0].type_params[0].name, "T");
    assert_eq!(module.functions[0].type_params[0].name, "T");
    let result = module.functions[0].return_type.as_ref().unwrap();
    assert_eq!(result.name.name, "T");
    assert!(module.functions[1].type_params.is_empty());
}

#[test]
fn malformed_lists_preserve_the_next_declaration() {
    for list in ["[]", "[T,]", "[,T]", "[T,,U]", "[T"] {
        let source = format!("fn bad{list}():\n    print(1)\nfn good():\n    print(2)\n");
        let (_, parsed) = parse_source(&source);
        assert_eq!(parsed.diagnostics[0].code.as_str(), "E1101", "{list}");
        assert_eq!(parsed.module.functions[1].name.name, "good", "{list}");
        for header in [
            format!("struct Box{list}:\n    value: int"),
            format!("enum Choice{list}:\n    Empty"),
        ] {
            let source = format!("{header}\nfn good():\n    print(2)\n");
            let (_, parsed) = parse_source(&source);
            assert_eq!(parsed.diagnostics[0].code.as_str(), "E1101", "{header}");
            assert_eq!(parsed.module.functions[0].name.name, "good", "{header}");
        }
    }
}
