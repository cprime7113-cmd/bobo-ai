//! Host-authored static fixtures, same API on R8 and on the candidate.
use gume_inspecao::parse::{Parsers,hash};
fn rules(path:&str, source:&str) -> Vec<&'static str> {
    let mut parser=Parsers::default();
    let entry=parser.parse(path, source, hash(source.as_bytes())).unwrap();
    assert!(!entry.incomplete);
    entry.flags.into_iter().map(|f|f.rule).collect()
}
#[test]
fn python_unrelated_error_prefix_is_not_missing_implementation() {
    assert!(!rules("service.py","def pay():\n    raise NotImplementedErrorBudget('daily')\n").contains(&"implementacao_pendente"));
}
#[test]
fn javascript_explanatory_error_is_not_a_todo() {
    let src="function openAccount() { throw new Error('Not implemented by the selected external provider'); }";
    assert!(!rules("catalog.js",src).contains(&"implementacao_pendente"));
}
#[test]
fn python_docstring_plus_pass_is_empty() {
    assert!(rules("calc.py","def add(a,b):\n    \"\"\"Sum two numbers.\"\"\"\n    pass\n").contains(&"corpo_vazio_revisar"));
}
#[test]
fn executable_rust_python_and_javascript_stubs_are_hints() {
    assert!(rules("x.rs","fn sum() -> i32 { todo!() }").contains(&"macro_pendente"));
    assert!(rules("x.py","def total():\n    raise NotImplementedError('total')\n").contains(&"implementacao_pendente"));
    assert!(rules("x.js","function total() { throw new Error('Not implemented'); }").contains(&"implementacao_pendente"));
}
#[test]
fn docs_and_feature_strings_are_not_executable_stubs() {
    for (path,source) in [
      ("docs.rs","/// The old function used todo!()\nfn text()-> &'static str { \"todo!()\" }"),
      ("calc.py","def describe():\n    \"\"\"TODO describes a migration.\"\"\"\n    return 'NotImplementedError'\n"),
      ("cart.js","function tag(){ return 'TODO'; }"),
    ] {
        assert!(rules(path,source).is_empty(),"{path}");
    }
}
