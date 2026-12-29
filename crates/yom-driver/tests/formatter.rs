//! DX.08 formatter fixtures: spacing normalization with trivia
//! (comments, blank lines, CRLF/LF, literals, contracts, blocks)
//! preserved, idempotence, and refusal of invalid source.

use yom_driver::formatter::format_source;

fn format(text: &str) -> String {
    format_source(text).expect("valid source formats")
}

fn assert_fixed_point(text: &str) {
    assert_eq!(
        format_source(text).expect("formatted source reformats"),
        text
    );
}

#[test]
fn formats_the_starter_call_spacing() {
    let input = concat!(
        "fn add(a:int,b:int)->int:\n",
        "    return a+b\n",
        "\n",
        "fn main():\n",
        "    print(add(2,3))\n",
    );
    let expected = concat!(
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "\n",
        "fn main():\n",
        "    print(add(2, 3))\n",
    );
    assert_eq!(format(input), expected);
    assert_fixed_point(expected);
}

#[test]
fn already_formatted_starter_is_byte_identical() {
    // The `yom new` starter template shape (crates/yom-cli/templates).
    let starter = concat!(
        "# Starter Yom project created by `yom new`.\n",
        "\n",
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "\n",
        "fn main():\n",
        "    print(\"Hello from Yom! \" + to_string(add(2, 3)))\n",
        "\n",
        "test \"addition\":\n",
        "    assert add(2, 3) == 5\n",
    );
    assert_fixed_point(starter);
}

#[test]
fn formats_contracts_operators_and_assignment() {
    let input = concat!(
        "fn withdraw(balance:int,amount:int)->int:\n",
        "    requires amount>0\n",
        "    requires amount<=balance\n",
        "    ensures result==balance-amount\n",
        "    var remaining=balance-amount\n",
        "    remaining-=1\n",
        "    remaining+=2\n",
        "    return remaining\n",
    );
    let expected = concat!(
        "fn withdraw(balance: int, amount: int) -> int:\n",
        "    requires amount > 0\n",
        "    requires amount <= balance\n",
        "    ensures result == balance - amount\n",
        "    var remaining = balance - amount\n",
        "    remaining -= 1\n",
        "    remaining += 2\n",
        "    return remaining\n",
    );
    assert_eq!(format(input), expected);
    assert_fixed_point(expected);
}

#[test]
fn preserves_comments_blank_lines_and_trailing_comments() {
    let input = concat!(
        "# top comment\n",
        "\n",
        "\n",
        "fn main(): # trailing comment\n",
        "    # inner comment\n",
        "    print( 1 )   # after code\n",
        "\n",
        "    print(2)\n",
    );
    let expected = concat!(
        "# top comment\n",
        "\n",
        "\n",
        "fn main(): # trailing comment\n",
        "    # inner comment\n",
        "    print(1) # after code\n",
        "\n",
        "    print(2)\n",
    );
    assert_eq!(format(input), expected);
    assert_fixed_point(expected);
}

#[test]
fn preserves_crlf_line_endings() {
    let input = concat!(
        "fn add(a:int,b:int)->int:\r\n",
        "    return a+b\r\n",
        "\r\n",
        "fn main():\r\n",
        "    print(add(2,3))\r\n",
    );
    let expected = concat!(
        "fn add(a: int, b: int) -> int:\r\n",
        "    return a + b\r\n",
        "\r\n",
        "fn main():\r\n",
        "    print(add(2, 3))\r\n",
    );
    let formatted = format(input);
    assert_eq!(formatted, expected);
    assert_fixed_point(expected);
    // No bare LF was introduced.
    assert!(
        !formatted.replace("\r\n", "").contains('\n'),
        "{formatted:?}"
    );
}

#[test]
fn preserves_literals_exactly() {
    let input = concat!(
        "fn main():\n",
        "    let a=007\n",
        "    let b=1.50\n",
        "    let c=2.0\n",
        "    let s=\"a\\tb # not a comment, still a string\"\n",
        "    print(s)\n",
    );
    let expected = concat!(
        "fn main():\n",
        "    let a = 007\n",
        "    let b = 1.50\n",
        "    let c = 2.0\n",
        "    let s = \"a\\tb # not a comment, still a string\"\n",
        "    print(s)\n",
    );
    assert_eq!(format(input), expected);
    assert_fixed_point(expected);
}

#[test]
fn formats_struct_literals_indexing_and_unary_signs() {
    let input = concat!(
        "struct Point:\n",
        "    x:int\n",
        "    y:int=2\n",
        "    fn sum(self)->int:\n",
        "        return self.x+self.y\n",
        "\n",
        "fn main():\n",
        "    var p=Point{x:3,y:4}\n",
        "    let values=[1,2]\n",
        "    print(p.sum())\n",
        "    print(values[0])\n",
        "    let n=-1\n",
        "    print(n)\n",
    );
    let expected = concat!(
        "struct Point:\n",
        "    x: int\n",
        "    y: int = 2\n",
        "    fn sum(self) -> int:\n",
        "        return self.x + self.y\n",
        "\n",
        "fn main():\n",
        "    var p = Point { x: 3, y: 4 }\n",
        "    let values = [1, 2]\n",
        "    print(p.sum())\n",
        "    print(values[0])\n",
        "    let n = -1\n",
        "    print(n)\n",
    );
    assert_eq!(format(input), expected);
    assert_fixed_point(expected);
}

#[test]
fn formats_match_result_spelling_and_propagation() {
    let input = concat!(
        "fn quantity(n:int)->Result[int,int]:\n",
        "    if n<0:\n",
        "        return Result.Err(0-n)\n",
        "    return Result.Ok(n)\n",
        "\n",
        "fn show(value:Result[int,int])->int:\n",
        "    match value:\n",
        "        case Result.Ok(n):\n",
        "            return n\n",
        "        case Result.Err(n):\n",
        "            return n\n",
        "\n",
        "fn main():\n",
        "    let q=quantity(1)?\n",
        "    print(q)\n",
    );
    let expected = concat!(
        "fn quantity(n: int) -> Result[int, int]:\n",
        "    if n < 0:\n",
        "        return Result.Err(0 - n)\n",
        "    return Result.Ok(n)\n",
        "\n",
        "fn show(value: Result[int, int]) -> int:\n",
        "    match value:\n",
        "        case Result.Ok(n):\n",
        "            return n\n",
        "        case Result.Err(n):\n",
        "            return n\n",
        "\n",
        "fn main():\n",
        "    let q = quantity(1)?\n",
        "    print(q)\n",
    );
    assert_eq!(format(input), expected);
    assert_fixed_point(expected);
}

#[test]
fn preserves_multiline_delimiter_continuation() {
    // Spacing inside delimiters may span lines; the formatter neither
    // joins nor splits physical lines.
    let input = "fn main():\n    print(add(2,\n        3))\n";
    assert_eq!(format(input), input);
}

#[test]
fn adds_a_missing_final_newline_after_a_trailing_comment() {
    let input = "fn main():\n    print(1) # done";
    let expected = "fn main():\n    print(1) # done\n";
    assert_eq!(format(input), expected);
    assert_fixed_point(expected);
}

#[test]
fn empty_and_comment_only_inputs() {
    assert_eq!(format(""), "");
    assert_eq!(format("\n\n"), "");
    assert_eq!(format("# hi"), "# hi\n");
    assert_eq!(format("# hi\n"), "# hi\n");
}

#[test]
fn invalid_character_is_refused() {
    let error = format_source("fn main():\n    print(1) @\n").expect_err("invalid source refuses");
    assert!(error.contains("E1001"), "{error}");
}

#[test]
fn parse_error_is_refused() {
    let error = format_source("fn main(:\n    print(1)\n").expect_err("invalid source refuses");
    assert!(error.contains("error[E"), "{error}");
}

#[test]
fn tab_indentation_is_refused() {
    let error = format_source("fn main():\n\tprint(1)\n").expect_err("tab source refuses");
    assert!(error.contains("E1002"), "{error}");
}

#[test]
fn syntactically_valid_undefined_name_still_formats() {
    // Formatting is syntax-only; resolution errors belong to `yom check`.
    let input = "fn main():\n    print(missing+1)\n";
    let expected = "fn main():\n    print(missing + 1)\n";
    assert_eq!(format(input), expected);
}
