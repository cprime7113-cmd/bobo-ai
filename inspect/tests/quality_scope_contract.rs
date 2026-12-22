use gume_inspecao::{index::Index, parse::{Parsers,hash},
    quality::{Issue as I, Next as N, Scope as S, CorrectionWindow, diagnose, explicit_diagnostics}};
use std::sync::Arc;
fn idx(files:&[(&str,&str)])->Index {
    let mut index=Index::default();
    let mut parser=Parsers::default();
    for &(p,text) in files {
        let entry=parser.parse(p,text,hash(text.as_bytes())).unwrap();
        index.files.insert(p.to_owned(),Arc::new(entry));
    }
    index
}
#[test]
fn required_symbol_alone_gets_the_finding() {
    let b=idx(&[("src/lib.rs","fn f() -> i32 { 2 }\nfn g() -> i32 { 0 }")]);
    let c=idx(&[("src/lib.rs","fn f() -> i32 { todo!() }\nfn g() -> i32 { 1 }")]);
    assert_eq!(diagnose(&c,Some(&b),"src/lib.rs","f"),I::MissingImplementation);
    assert_eq!(diagnose(&c,Some(&b),"src/lib.rs","g"),I::NeedsBehaviorCheck);
    let rows=explicit_diagnostics(&c,Some(&b),&["Implemente `src/lib.rs#f`".into(),"Tudo pronto.".into(),"Teste `g` em `src/lib.rs`".into()],&["src/lib.rs"]);
    assert_eq!(rows[0]["observacao_estatica"],"marcador_de_implementacao");
    assert_eq!(rows[1]["observacao_estatica"],"sem_vinculo");
    assert_eq!(rows[2]["observacao_estatica"],"comportamento_nao_verificado");
    assert!(rows.iter().all(|r|r["prova_de_conclusao"]==false));
}
#[test]
fn read_only_or_unbound_does_not_ask_for_edits() {
    let c=idx(&[("checkout.js","function checkout(){ throw new Error('Not implemented'); }")]);
    let rows=explicit_diagnostics(&c,None,&["Só explique checkout.".into(),"Inspecione `checkout.js#checkout`".into()],&[]);
    assert!(rows.iter().all(|r|r["observacao_estatica"]=="sem_vinculo"));
    let mut w=CorrectionWindow::default();
    for mode in [S::AnalysisOnly,S::WriteNotGranted] {
        assert_eq!(w.advise(1,I::MissingImplementation,mode,false,true),N::ObserveOnly);
    }
}
#[test]
fn budgets_and_distinct_observations_bound_attempts() {
    let mut w=CorrectionWindow::default();
    assert_eq!(w.advise(1,I::EmptyBody,S::AlreadyAuthorizedEdit,true,true),N::Stop);
    assert_eq!(w.advise(1,I::EmptyBody,S::AlreadyAuthorizedEdit,false,false),N::Stop);
    assert_eq!(w.advise(0,I::EmptyBody,S::AlreadyAuthorizedEdit,false,true),N::ObserveOnly);
    assert_eq!(w.advise(1,I::EmptyBody,S::AlreadyAuthorizedEdit,false,true),N::SuggestScopedCorrection);
    assert_eq!(w.advise(1,I::EmptyBody,S::AlreadyAuthorizedEdit,false,true),N::NoNewObservation);
    assert_eq!(w.advise(1,I::MissingImplementation,S::AlreadyAuthorizedEdit,false,true),N::SuggestScopedCorrection);
    assert_eq!(w.advise(1,I::EmptyBody,S::AlreadyAuthorizedEdit,false,true),N::NoNewObservation);
    assert_eq!(w.advise(2,I::EmptyBody,S::AlreadyAuthorizedEdit,false,true),N::Stop);
}
#[test]
fn unchanged_ambiguous_or_nested_symbol_never_inherits_another_stub() {
    let c=idx(&[("tools.py","def group():\n    def child():\n        raise NotImplementedError\n    return child\n")]);
    assert_eq!(diagnose(&c,Some(&c),"tools.py","group"),I::Unchanged);
    assert_eq!(diagnose(&c,Some(&Index::default()),"tools.py","group"),I::PartialIndex);
    assert_eq!(diagnose(&c,Some(&Index::default()),"tools.py","child"),I::MissingImplementation);
    let d=idx(&[("m.py","class First:\n    def run(self):\n        pass\nclass Second:\n    def run(self):\n        return 1\n")]);
    assert_eq!(diagnose(&d,Some(&Index::default()),"m.py","run"),I::Ambiguous);
}
#[test]
fn limits_and_private_or_unsupported_scope_never_emit_source() {
    let c=idx(&[("a.py","def f():\n    return 1\n")]);
    for req in ["Alvo sem crase a.py#f","Alvo `a.py#f` e `a.py#g`","Alvo `../a.py#f`","Alvo `secrets.py#f`"] {
        let rows=explicit_diagnostics(&c,Some(&c),&[req.into()],&["a.py","../a.py","secrets.py"]);
        assert!(rows[0]["prova_de_conclusao"]==false);
        assert!(matches!(rows[0]["observacao_estatica"].as_str(),Some("sem_vinculo"|"vinculo_ambiguo")));
        assert!(!rows[0].to_string().contains("return 1"));
    }
    assert_eq!(explicit_diagnostics(&c,None,&vec!["Aprovado!".into();12],&[]).len(),8);
    assert_eq!(diagnose(&c,None,"a.py","f"),I::NoBaseline);
}

#[test]
fn abstract_python_contract_or_ambiguous_binding_never_suggests_correction() {
    let src="from abc import ABC\nimport abc\nclass Reader(ABC):\n    @abc.abstractmethod\n    def read(self):\n        raise NotImplementedError\n";
    let c=idx(&[("api.py",src)]);
    assert_eq!(diagnose(&c,Some(&Index::default()),"api.py","read"),I::NeedsBehaviorCheck);
    let r=explicit_diagnostics(&c,None,&["Referências `alpha` e `beta`.".into()],&["alpha","beta"]);
    assert_eq!(r[0]["observacao_estatica"],"vinculo_ambiguo");
}
