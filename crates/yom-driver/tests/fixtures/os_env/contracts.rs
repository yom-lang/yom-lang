pub fn exclusions(prefix: &str, mut reject: impl FnMut(&str, &str)) {
    for call in [
        "args()",
        "empty_args()",
        "count(items)",
        "at(items, 0)",
        "append(mut items, move text)",
    ] {
        let expr = format!("{prefix}{call}");
        for (predicate, code) in [
            (format!("requires {expr}"), "E2013"),
            (format!("ensures {expr}"), "E2013"),
            (format!("ensures old({expr})"), "E2019"),
        ] {
            reject(
                &format!(
                    "fn f(mut items: Arguments, take text: string):\n    {predicate}\n    print(1)\n"
                ),
                code,
            );
        }
        let invariant = expr
            .replace("items", "self.items")
            .replace("text", "self.text");
        reject(
            &format!(
                "resource Batch:\n    items: Arguments\n    text: string\n    invariant {invariant}\n\n    fn close(mut self):\n        print(1)\n"
            ),
            "E2020",
        );
    }
}
