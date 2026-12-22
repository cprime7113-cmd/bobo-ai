use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use tree_sitter::{Node, Parser};

pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
#[derive(Clone, Serialize)]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    pub line: usize,
    pub end: usize,
    pub test: bool,
    #[serde(skip)]
    pub digest: String,
    #[serde(skip)]
    pub body: Option<String>,
}
#[derive(Clone, Serialize, PartialEq, Eq)]
pub struct Finding {
    pub line: usize,
    pub rule: &'static str,
}
#[derive(Clone, Default)]
pub struct Entry {
    pub hash: String,
    pub symbols: Vec<Symbol>,
    pub imports: BTreeSet<String>,
    pub ids: BTreeSet<String>,
    pub test_refs: std::collections::BTreeMap<String, usize>,
    test_end: usize,
    pub flags: Vec<Finding>,
    pub incomplete: bool,
}
#[derive(Default)]
pub struct Parsers(HashMap<&'static str, Parser>);
pub fn language(path: &str) -> Option<&'static str> {
    Some(match path.rsplit_once('.')?.1 {
        "rs" => "rust",
        "py" => "python",
        "js" | "jsx" | "mjs" | "cjs" => "js",
        "ts" | "mts" | "cts" => "ts",
        "tsx" => "tsx",
        _ => return None,
    })
}
fn text<'a>(n: Node, s: &'a str) -> &'a str {
    &s[n.byte_range()]
}
fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 120
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}
fn import(e: &mut Entry, n: Node, s: &str, lang: &str) {
    let content = text(n, s);
    let mut add = |name: &str| {
        let name = name.trim().trim_matches(['\'', '"']);
        if !name.is_empty()
            && name.len() <= 256
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || "_./:-".contains(c))
        {
            e.imports.insert(name.into());
        }
    };
    match n.kind() {
        "import_statement" | "export_statement" if lang != "python" => {
            if let Some(v) = n.child_by_field_name("source") {
                add(text(v, s));
            }
        }
        "import_from_statement" => {
            if let Some(v) = n.child_by_field_name("module_name") {
                add(text(v, s));
            }
        }
        "import_statement" => {
            for name in content.trim_start_matches("import").split(',') {
                if let Some(v) = name.split_whitespace().next() {
                    add(v)
                }
            }
        }
        "macro_invocation" if content.starts_with("include!") => {
            if let Some(value) = content
                .split_once('(')
                .and_then(|(_, v)| v.strip_suffix(')'))
            {
                add(value)
            }
        }
        "mod_item" if n.child_by_field_name("body").is_none() => {
            let mut attr = n.prev_named_sibling();
            while let Some(a) = attr.filter(|v| v.kind() == "attribute_item") {
                if let Some(value) = text(a, s)
                    .strip_prefix("#[path")
                    .and_then(|x| x.trim_start().strip_prefix('='))
                    .and_then(|x| x.strip_suffix(']'))
                {
                    add(value);
                    return;
                }
                attr = a.prev_named_sibling();
            }
            if let Some(v) = n.child_by_field_name("name") {
                add(text(v, s));
            }
        }
        "use_declaration" | "scoped_identifier" | "scoped_type_identifier" => {
            if let Some(v) = n
                .child_by_field_name("path")
                .or_else(|| n.child_by_field_name("argument"))
            {
                add(text(v, s)
                    .split(['{', ' ', '*'])
                    .next()
                    .unwrap_or("")
                    .trim_end_matches(':'))
            }
        }
        "call_expression" if lang != "rust" && content.starts_with("require(") => {
            if let Some(v) = n
                .child_by_field_name("arguments")
                .and_then(|x| x.named_child(0))
                .filter(|x| x.kind() == "string")
            {
                add(text(v, s))
            }
        }
        _ => (),
    }
}
fn rust_test(n: Node, s: &str) -> bool {
    let mut v = n.prev_named_sibling();
    while let Some(attr) = v.filter(|a| a.kind() == "attribute_item") {
        let t = text(attr, s);
        if t == "#[test]" || t.ends_with("::test]") {
            return true;
        }
        v = attr.prev_named_sibling();
    }
    false
}
fn inspect(e: &mut Entry, n: Node, s: &str, lang: &str, path_test: bool) {
    let k = n.kind();
    let line = n.start_position().row + 1;
    let flag = |e: &mut Entry, rule| e.flags.push(Finding { line, rule });
    if matches!(
        k,
        "identifier" | "type_identifier" | "field_identifier" | "property_identifier"
    ) && id(text(n, s))
    {
        e.ids.insert(text(n, s).to_owned());
        if n.end_byte() <= e.test_end {
            e.test_refs.entry(text(n, s).to_owned()).or_insert(line);
        }
    }
    import(e, n, s, lang);
    if k == "macro_invocation"
        && n.child_by_field_name("macro").is_some_and(|m| {
            matches!(
                text(m, s).rsplit("::").next(),
                Some("todo" | "unimplemented")
            )
        })
    {
        flag(e, "macro_pendente")
    }
    // Match the syntax node for the exact exception/constructor. Text prefixes
    // classify unrelated classes/messages (or comments) as missing implementation.
    if k == "raise_statement" && n.named_child(0).is_some_and(|expr| {
        let target = if expr.kind() == "call" { expr.child_by_field_name("function") } else { Some(expr) };
        target.is_some_and(|v| v.kind() == "identifier" && text(v, s) == "NotImplementedError")
    }) {
        flag(e, "implementacao_pendente")
    }
    if k == "throw_statement" && n.named_child(0).is_some_and(|expr| {
        expr.kind() == "new_expression"
            && expr.child_by_field_name("constructor").is_some_and(|v| v.kind() == "identifier" && text(v, s) == "Error")
            && expr.child_by_field_name("arguments").and_then(|args| args.named_child(0))
                .filter(|arg| arg.kind() == "string")
                .is_some_and(|arg| matches!(text(arg, s), "\"Not implemented\"" | "'Not implemented'" | "\"Not implemented yet\"" | "'Not implemented yet'"))
    }) {
        flag(e, "implementacao_pendente")
    }
    if k == "attribute_item" && (text(n, s) == "#[ignore]" || text(n, s).starts_with("#[ignore ="))
    {
        flag(e, "teste_ignorado_revisar");
    }
    if matches!(k, "except_clause" | "catch_clause") {
        let mut cursor = n.walk();
        if let Some(body) = n
            .named_children(&mut cursor)
            .find(|v| matches!(v.kind(), "block" | "statement_block"))
        {
            let mut parts = body.walk();
            if body
                .named_children(&mut parts)
                .all(|v| v.kind().contains("comment") || text(v, s) == "pass")
            {
                flag(e, "excecao_sem_tratamento_revisar");
            }
        }
    }
    let function = matches!(
        k,
        "function_item"
            | "function_definition"
            | "function_declaration"
            | "method_definition"
            | "generator_function_declaration"
            | "arrow_function"
            | "function_expression"
    );
    if !function
        && !matches!(
            k,
            "struct_item"
                | "trait_item"
                | "enum_item"
                | "class_definition"
                | "class_declaration"
                | "interface_declaration"
                | "type_alias_declaration"
                | "type_item"
        )
    {
        return;
    }
    if lang == "python" && k == "function_definition"
        && n.parent().filter(|v| v.kind() == "decorated_definition").is_some_and(|v| {
            let mut cursor = v.walk();
            v.named_children(&mut cursor).any(|d| d.kind() == "decorator"
                && matches!(text(d, s).trim(), "@abstractmethod" | "@abc.abstractmethod"))
        })
    {
        flag(e, "contrato_abstrato_revisar");
    }
    let test_attr = rust_test(n, s);
    let mut test = path_test || test_attr;
    if function
        && (test
            || n.child_by_field_name("name")
                .is_some_and(|v| text(v, s).starts_with("test_"))
            || (matches!(lang, "js" | "ts" | "tsx")
                && n.parent()
                    .and_then(|p| p.parent())
                    .and_then(|p| p.child_by_field_name("function"))
                    .is_some_and(|v| matches!(text(v, s), "it" | "test"))))
    {
        test = true;
        e.test_end = e.test_end.max(n.end_byte());
    }
    let Some(name) = n.child_by_field_name("name").or_else(|| {
        n.parent()
            .filter(|p| p.kind() == "variable_declarator")?
            .child_by_field_name("name")
    }) else {
        return;
    };
    let name = text(name, s);
    if !id(name) {
        return;
    }
    let mut fingerprint = None;
    if function && let Some(body) = n.child_by_field_name("body") {
        let mut c = body.walk();
        let parts: Vec<_> = body
            .named_children(&mut c)
            .filter(|x| !x.kind().contains("comment"))
            .collect();
        // A Python docstring at the start is metadata, not an implementation.
        let effective = if lang == "python" && parts.first().is_some_and(|v| {
            v.kind() == "expression_statement" && v.named_child_count() == 1
                && v.named_child(0).is_some_and(|n| n.kind() == "string"
                    && !text(n, s).trim_start_matches(['r','R','u','U']).starts_with(['b','B','f','F']))
        }) { &parts[1..] } else { &parts[..] };
        if matches!(body.kind(), "block" | "statement_block")
            && effective.iter().all(|v| matches!(text(*v, s), "pass" | "..." | ";"))
        {
            flag(e, "corpo_vazio_revisar")
        }
        if body.end_position().row >= body.start_position().row + 80 {
            flag(e, "funcao_longa_revisar")
        }
        let raw = text(body, s);
        if raw.len() >= 100 && parts.len() >= 3 {
            fingerprint = Some(hash(raw.as_bytes()))
        }
    }

    e.symbols.push(Symbol {
        name: name.into(),
        kind: k.into(),
        line,
        end: n.end_position().row + 1,
        test,
        digest: hash(text(n, s).as_bytes()),
        body: fingerprint,
    });
}
impl Parsers {
    pub fn parse(&mut self, path: &str, s: &str, digest: String) -> Option<Entry> {
        let lang = language(path)?;
        let parser = self.0.entry(lang).or_insert_with(|| {
            let mut p = Parser::new();
            let grammar = match lang {
                "rust" => tree_sitter_rust::LANGUAGE,
                "python" => tree_sitter_python::LANGUAGE,
                "js" => tree_sitter_javascript::LANGUAGE,
                "ts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
                _ => tree_sitter_typescript::LANGUAGE_TSX,
            };
            p.set_language(&grammar.into())
                .expect("gramatica incompativel");
            p
        });
        let t = parser.parse(s, None)?;
        let mut e = Entry {
            hash: digest,
            incomplete: t.root_node().has_error(),
            ..Entry::default()
        };
        let path_test = path.split('/').any(|v| {
            matches!(v, "tests" | "test" | "__tests__")
                || v.contains(".test.")
                || v.contains(".spec.")
                || v.ends_with("_test.py")
        });
        let mut c = t.walk();
        loop {
            let n = c.node();
            if n.is_named() {
                inspect(&mut e, n, s, lang, path_test)
            }
            if c.goto_first_child() {
                continue;
            }
            while !c.goto_next_sibling() {
                if !c.goto_parent() {
                    return Some(e);
                }
            }
        }
    }
}
