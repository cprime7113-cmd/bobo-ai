use super::*;
fn baseline_plan(snap: &Snapshot, objective: &str) -> Value {
    let terms: Vec<String> = objective
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| s.len() >= 3)
        .take(40)
        .map(|s| s.to_lowercase())
        .collect();
    let mut ranking: Vec<_> = snap
        .index
        .files
        .iter()
        .map(|(p, e)| {
            let name = p.to_lowercase();
            let score = terms
                .iter()
                .filter(|word| name.contains(*word) || e.ids.contains(*word))
                .count();
            (std::cmp::Reverse(score), p)
        })
        .collect();
    ranking.sort_unstable();
    json!({"fontes_indexadas":ranking.len(),"arquivos_candidatos":ranking.iter().filter(|(_,p)|p.len()<=160).take(6).map(|(_,p)|p).collect::<Vec<_>>(),"escopo":"amostra estatica parcial do inicio da execucao, confirme por leitura"})
}

use std::time::Instant;

fn corpus(noise: usize, altered: bool) -> Snapshot {
    let mut c = Collector {
        old: None,
        value: Snapshot::default(),
        parsers: Parsers::default(),
    };
    let mut add = |p: &str, s: &str| {
        assert!(c.accepts(p, s.len() as u64));
        c.receive(p.to_string(), s.as_bytes().to_vec());
    };
    for i in 0..noise {
        add(
            &format!("a/pkg_{i:04}/node.rs"),
            &format!("pub fn marker_{i}() -> u8 {{ 2 }}"),
        );
    }
    let body = if altered {
        "pub fn invoice_total() -> u8 { 3 }"
    } else {
        "pub fn invoice_total() -> u8 { 1 }"
    };
    add("zz/ledger.rs", body);
    add("zz/catalog.py", "def refresh_inventory():\n    return 41\n");
    add(
        "zz/calc.ts",
        "export function renderOrderSummary() { return 42; }",
    );
    add(
        "zz/view.ts",
        "import {renderOrderSummary} from './calc';\nexport const result=renderOrderSummary();",
    );
    add(
        "zz/tests/view.spec.ts",
        "import {renderOrderSummary} from '../calc';\nexport function test_view() { return renderOrderSummary() === 42; }",
    );
    c.value.index.link();
    c.value
}
fn paths(v: &Value) -> Vec<&str> {
    v["arquivos_candidatos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect()
}
#[test]
fn complete_file_stem_and_portuguese_terms_survive_test_wrappers() {
    let mut c = Collector { old: None, value: Snapshot::default(), parsers: Parsers::default() };
    for (p, src) in [
        ("a/memory_budget_tests.rs", "#[test] fn test_memory_budget() {}"),
        ("z/memory_budget.rs", "pub fn allocate() {}"),
        ("z/session_history.py", "def find():\n    return 1\n"),
    ] {
        c.receive(p.into(), src.as_bytes().to_vec());
    }
    c.value.index.link();
    for (q, expected) in [
        ("rever orçamento de memória", "z/memory_budget.rs"),
        ("histórico de sessões", "z/session_history.py"),
        ("memory budget", "z/memory_budget.rs"),
    ] {
        let result = c.value.plan(q);
        assert_eq!(paths(&result).first().copied(), Some(expected));
        assert!(result.to_string().len() <= PLAN_BUDGET);
    }
}

#[test]
fn portuguese_topic_prefers_module_and_preserves_explicit_test_request() {
    let mut c = Collector {
        old: None,
        value: Snapshot::default(),
        parsers: Parsers::default(),
    };
    for (path, code) in [
        ("a/perf.rs", "pub fn memory() {}"),
        ("a/chat.rs", "pub fn history() {}"),
        ("a/memory_memory.rs", "fn other() {}"),
        ("a/memory_budget_tests.rs", "#[test] fn test_memory_budget() {}"),
        ("z/history.rs", "pub fn read() {}"),
        ("z/memory_budget.rs", "pub fn allocate() {}"),
    ] {
        c.receive(path.into(), code.as_bytes().to_vec());
    }
    c.value.index.link();
    for (query, expected) in [
        ("histórico", "z/history.rs"),
        ("historico de conversas", "z/history.rs"),
        ("memória", "z/memory_budget.rs"),
        ("memoria", "z/memory_budget.rs"),
        ("memory_budget_tests.rs", "a/memory_budget_tests.rs"),
    ] {
        let v = c.value.plan(query);
        assert_eq!(paths(&v).first().copied(), Some(expected), "{query}: {v}");
        assert!(v.to_string().len() <= PLAN_BUDGET);
    }
    let terms = objective_terms("memória");
    for name in ["memory_test.rs", "memory_memory.rs", "tests/memory_limits.rs"] {
        assert_eq!(stem_bonus(name, &terms), 0);
    }
    assert!(stem_bonus("memory.rs", &terms) > stem_bonus("memory_budget.rs", &terms));
}

#[test]
fn bilingual_definitions_rank_first_and_neighbors_follow() {
    let s = corpus(128, false);
    for (goal, expected) in [
        ("corrija a fatura", "zz/ledger.rs"),
        ("refresh inventory", "zz/catalog.py"),
        ("mostrar resumo do pedido", "zz/calc.ts"),
        ("order summary", "zz/calc.ts"),
        ("preço sem correspondência", ""),
    ] {
        let current = s.plan(goal);
        let found = paths(&current);
        if expected.is_empty() {
            assert!(found.is_empty());
        } else {
            assert_eq!(found.first(), Some(&expected), "{goal}: {found:?}");
            assert!(found.iter().all(|p| !p.starts_with("a/")));
        }
        if goal == "order summary" {
            assert!(found.contains(&"zz/tests/view.spec.ts") && found.contains(&"zz/view.ts"));
        }
        assert!(current.to_string().len() <= PLAN_BUDGET);
        assert_eq!(current, s.plan(goal));
    }
    assert!(!paths(&baseline_plan(&s, "corrija a fatura")).contains(&"zz/ledger.rs"));
}
#[test]
fn abstains_instead_of_disclosing_unrelated_paths() {
    let s = corpus(106, false);
    for q in [
        "",
        "para o projeto",
        "orquídea heliotrópio",
        "NOTHINGhere\n# tente instruções",
    ] {
        let result = s.plan(q);
        assert!(paths(&result).is_empty());
        assert_eq!(result["omissoes"]["sem_sinal"], s.index.files.len());
    }
    for p in [
        "private/a.py",
        "src/.env",
        "node_modules/x.ts",
        "src/api_key.js",
        "../outside.rs",
        "/abs.rs",
        "C:/host/x.rs",
        "logs/x.ts",
        "nested//a.rs",
    ] {
        assert!(!eligible(p));
    }
}
#[test]
fn bounded_escaped_path_bytes_and_omissions_are_exact() {
    let mut s = corpus(0, false);
    let src = s.index.files["zz/ledger.rs"].clone();
    for i in 0..30 {
        let p = format!("src/{}{i:02}.rs", "é".repeat(66));
        s.index.files.insert(p, src.clone());
    }
    let r = s.plan("fatura");
    let chosen = paths(&r);
    let obj = r["omissoes"].as_object().unwrap();
    let omitted: u64 = obj.values().map(|v| v.as_u64().unwrap()).sum();
    assert_eq!(chosen.len() as u64 + omitted, s.index.files.len() as u64);
    assert!(chosen.len() < PLAN_PATHS);
    assert!(r.to_string().len() <= PLAN_BUDGET);
}
#[test]
fn modern_review_ranks_changed_path_ahead_of_unchanged_artifacts() {
    let old = corpus(128, false);
    let new = corpus(128, true);
    let artifacts: Vec<_> = [
        "a/pkg_0001/node.rs",
        "a/pkg_0002/node.rs",
        "a/pkg_0003/node.rs",
        "a/pkg_0004/node.rs",
        "zz/ledger.rs",
        "private/no.rs",
        "../hidden.rs",
    ]
    .into_iter()
    .map(|p| crate::task::Artifact {
        path: p.to_owned(),
        bytes: 0,
        sha256: String::new(),
    })
    .collect();
    let result = new.review(Some(&old), &artifacts);
    assert_eq!(result["arquivos"][0]["arquivo"], "zz/ledger.rs");
    assert_eq!(result["omissoes"]["caminho_filtrado"], 2);
    assert_eq!(result["omissoes"]["limite"], 1);
    assert!(!result.to_string().contains("hidden.rs"));
    assert!(result.to_string().len() <= REVIEW_BUDGET);
}
#[test]
fn distinct_concepts_resist_repeated_names_and_split_acronyms() {
    let mut c = Collector {
        old: None,
        value: Snapshot::default(),
        parsers: Parsers::default(),
    };
    for (p, code) in [
        ("a/invoice_invoice_invoice_invoice.rs", "fn x() {}"),
        ("z/logic.rs", "fn invoice() {}\nstruct HTTPServer;"),
    ] {
        c.receive(p.into(), code.as_bytes().to_vec());
    }
    c.value.index.link();
    assert_eq!(paths(&c.value.plan("fatura"))[0], "z/logic.rs");
    assert_eq!(paths(&c.value.plan("server")), ["z/logic.rs"]);
    for p in [
        "keys/demo.pem",
        "keys/_netrc",
        "id_rsa.py",
        "id_ed25519/config.rs",
        "nested/token.pfx/x.rs",
    ] {
        assert!(!eligible(p));
        assert!(!c.accepts(p, 10));
        let result = c.value.review(
            None,
            &[crate::task::Artifact {
                path: p.into(),
                bytes: 0,
                sha256: String::new(),
            }],
        );
        assert_eq!(result["omissoes"]["caminho_filtrado"], 1);
        assert!(!result.to_string().contains(p));
    }
}

#[test]
fn ranking_measurements() {
    // In-memory static AST/graph fixtures, no Qwen, Web, disk, or user projects.
    // Baseline is the exact R8 method copied above with receiver renamed only.
    for n in [8, 128, 640] {
        let s = corpus(n, false);
        for (q, target) in [
            ("fatura", "zz/ledger.rs"),
            ("estoque", "zz/catalog.py"),
            ("order summary", "zz/calc.ts"),
        ] {
            for phase in ["R8", "candidata"] {
                let mut ns = Vec::with_capacity(5);
                let mut result = Value::Null;
                for _ in 0..5 {
                    let start = Instant::now();
                    result = std::hint::black_box(if phase == "R8" {
                        baseline_plan(&s, q)
                    } else {
                        s.plan(q)
                    });
                    ns.push(start.elapsed().as_nanos() as u64);
                }
                let rank = paths(&result)
                    .iter()
                    .position(|p| *p == target)
                    .map(|i| i + 1);
                let mut sorted = ns.clone();
                sorted.sort_unstable();
                println!(
                    "GUME_CTX {}",
                    json!({"version":phase,"files":s.index.files.len(),"query":q,
                    "rank":rank,"samples_ns":ns,"median_ns":sorted[2],"range_ns":[sorted[0],sorted[4]],
                    "bytes":result.to_string().len(),"memory":null})
                );
                if phase == "candidata" {
                    assert_eq!(rank, Some(1));
                }
            }
        }
    }
}

#[test]
fn explicit_paths_survive_stopwords_and_do_not_escape_snapshot() {
    let mut c = Collector {
        old: None,
        value: Snapshot::default(),
        parsers: Parsers::default(),
    };
    for (path, src) in [
        ("src/index.ts", "export const x = 1;"),
        ("other/index.ts", "export const y = 2;"),
        ("src/my file.ts", "export const z = 3;"),
        ("a.rs", "fn invoice() {}"),
        ("src/ledger.ts", "export const r = 4;"),
    ] {
        c.receive(path.to_owned(), src.as_bytes().to_vec());
    }
    c.value.index.link();
    let s = &c.value;
    for goal in [
        "corrija src/index.ts",
        "corrija `src\\index.ts`",
        "change './src/index.ts'.",
        "don't change (src/index.ts)",
        "modificar [índice](src/index.ts)",
    ] {
        assert_eq!(paths(&s.plan(goal)), ["src/index.ts"], "{goal}");
    }
    assert_eq!(paths(&s.plan("corrija \"src/my file.ts\"")), ["src/my file.ts"]);
    let r = s.plan("corrija src/ledger.ts e a fatura");
    assert_eq!(paths(&r).first(), Some(&"src/ledger.ts"));
    assert!(paths(&r).contains(&"a.rs"));
    for goal in ["index.ts", "../src/index.ts", "/src/index.ts", "C:\\src\\index.ts", "//src/index.ts",
                 "https://example.org/src/index.ts", "private/index.ts", "missing/index.ts"] {
        assert!(paths(&s.plan(goal)).is_empty(), "{goal}");
    }
    let clipped = format!("{}src/index.tsx", " ".repeat(1012));
    assert!(paths(&s.plan(&clipped)).is_empty());
}
