use crate::index::{Index, Set};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
fn page<T: serde::Serialize>(items: &[T], offset: usize, max: usize) -> Value {
    let start = offset.min(items.len());
    let end = (start + max).min(items.len());
    json!({"total":items.len(),"itens":&items[start..end],"proximo":(end<items.len()).then_some(end)})
}
fn subset(set: &Set, max: usize) -> Value {
    json!({"total":set.len(),"amostra":set.iter().take(max).collect::<Vec<_>>()})
}
fn lower(s: &str) -> String {
    s.to_lowercase()
}
pub fn lookup(i: &Index, q: &str, offset: usize) -> Value {
    let needle = lower(q);
    let mut hits = Vec::new();
    for (path, entry) in &i.files {
        if lower(path).contains(&needle) {
            hits.push((
                if lower(path) == needle { 0 } else { 2 },
                path,
                0,
                "arquivo",
                "",
            ))
        }
        if q.is_empty() {
            continue;
        }
        for sym in &entry.symbols {
            let name = lower(&sym.name);
            if name.contains(&needle) {
                hits.push((
                    if name == needle { 1 } else { 3 },
                    path,
                    sym.line,
                    &sym.kind,
                    &sym.name,
                ))
            }
        }
    }
    hits.sort_unstable();
    let rows: Vec<_> = hits
        .iter()
        .map(|(_, path, l, k, n)| json!({"arquivo":path,"linha":l,"tipo":k,"nome":n}))
        .collect();
    json!({"indice":i.stats(),"busca":page(&rows,offset,15)})
}
pub fn impact(i: &Index, path: &str, offset: usize) -> Value {
    let Some(e) = i.files.get(path) else {
        return json!({"erro":"arquivo fora do índice"});
    };
    let transitive = i.affected(&Set::from([path.to_string()]));
    let mut refs = Set::new();
    let ids: Set = e
        .symbols
        .iter()
        .filter(|s| s.name.len() >= 4 && !s.test)
        .map(|s| s.name.clone())
        .collect();
    for (p, other) in &i.files {
        if p != path && !ids.is_disjoint(&other.ids) {
            refs.insert(p.clone());
        }
    }
    json!({"arquivo":path,"sha256":e.hash,"sintaxe_parcial":e.incomplete,"simbolos":page(&e.symbols,offset,10),
    "dependencias":subset(i.deps.get(path).unwrap_or(&Set::new()),10),
    "dependentes_diretos":subset(i.rev.get(path).unwrap_or(&Set::new()),10),
    "impacto_transitivo_estimado":subset(&transitive,15),"coincidencias_de_nomes_sem_vinculo_confirmado":subset(&refs,10),
    "limite":"Importações estáticas locais. Nomes iguais podem indicar símbolos distintos."})
}
pub fn audit(i: &Index, base: Option<&Index>, scope: &str, query: &str, offset: usize) -> Value {
    let mut added = Set::new();
    let mut removed = Set::new();
    let mut edited = Set::new();
    let mut selected = Set::new();
    for (p, e) in &i.files {
        if let Some(b) = base {
            match b.files.get(p) {
                None => {
                    added.insert(p.clone());
                }
                Some(prev) if e.hash != prev.hash => {
                    edited.insert(p.clone());
                }
                _ => continue,
            }
        }
        selected.insert(p.clone());
    }
    if let Some(b) = base {
        removed.extend(
            b.files
                .keys()
                .filter(|k| !i.files.contains_key(*k))
                .cloned(),
        );
        selected.extend(removed.clone());
    }
    if !scope.is_empty() {
        if !i.files.contains_key(scope) && !removed.contains(scope) {
            return json!({"erro":"arquivo fora do índice"});
        }
        selected.retain(|p| p == scope);
    }
    let mut risks = i.affected(&selected);
    if let Some(b) = base {
        risks.extend(b.affected(&selected))
    }
    let mut flags = vec![];
    let mut unchanged = 0usize;
    let mut bodies: BTreeMap<&str, Vec<(&str, usize)>> = BTreeMap::new();
    for (p, e) in &i.files {
        for s in &e.symbols {
            if let Some(h) = s.body.as_deref() {
                bodies.entry(h).or_default().push((p, s.line))
            }
        }
        if !selected.contains(p) {
            continue;
        }
        if e.incomplete {
            flags.push(json!({"arquivo":p,"regra":"analise_sintatica_parcial"}))
        }
        // With a reference, keep the audit focused on declarations with changed content.
        let old: Set = base
            .and_then(|b| b.files.get(p))
            .into_iter()
            .flat_map(|e| e.symbols.iter().map(|s| s.digest.clone()))
            .collect();
        let ranges: Vec<_> = e
            .symbols
            .iter()
            .filter(|s| old.contains(&s.digest))
            .map(|s| s.line..=s.end)
            .collect();
        for finding in &e.flags {
            if ranges.iter().any(|range| range.contains(&finding.line)) {
                unchanged += 1;
                continue;
            }
            flags.push(json!({"arquivo":p,"linha":finding.line,"regra":finding.rule}))
        }
    }
    for copies in bodies.values().filter(|v| v.len() > 1) {
        for &(p, l) in copies.iter().filter(|(p, _)| selected.contains(*p)) {
            let Some(other) = copies.iter().find(|c| **c != (p, l)) else {
                continue;
            };
            flags.push(
                json!({"arquivo":p,"linha":l,"regra":"corpo_identico_revisar","outro":other}),
            );
        }
    }
    flags.sort_by_key(|v| match v["regra"].as_str() {
        Some("funcao_longa_revisar") => 2,
        Some("corpo_identico_revisar") => 1,
        _ => 0,
    });
    let mut delta = Vec::new();
    if let Some(b) = base {
        for p in &selected {
            let old = b.files.get(p);
            let new = i.files.get(p);
            let oldset: Set = old
                .into_iter()
                .flat_map(|e| e.symbols.iter().map(|s| s.digest.clone()))
                .collect();
            let newset: Set = new
                .into_iter()
                .flat_map(|e| e.symbols.iter().map(|s| s.digest.clone()))
                .collect();
            for (entry, other, version) in [(new, &oldset, "atual"), (old, &newset, "base")] {
                if let Some(e) = entry {
                    for s in &e.symbols {
                        if !other.contains(&s.digest) {
                            delta.push(json!({"arquivo":p,"nome":s.name,"linhas":[s.line,s.end],"versao":version}))
                        }
                    }
                }
            }
        }
    }
    let mut criteria = vec![];
    for term in query
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(8)
    {
        let mut code = vec![];
        let mut tests = vec![];
        for (path, e) in &i.files {
            let test_file = Path::new(path)
                .components()
                .any(|s| matches!(s.as_os_str().to_str(), Some("tests" | "__tests__" | "test")));
            if !e.ids.contains(term) && !e.symbols.iter().any(|s| s.name == term) {
                continue;
            }
            for s in &e.symbols {
                if s.name == term && !s.test && !test_file && code.len() < 4 {
                    code.push((path, s.line))
                }
            }
            if let Some(line) = e.test_refs.get(term)
                && tests.len() < 4
            {
                tests.push((path, line))
            }
        }
        criteria.push(json!({"simbolo":term,"definicoes":code,"referencias_em_contexto_de_teste":tests,"estado":"NAO_VERIFICADO"}))
    }
    json!({"indice":i.stats(),"base":base.map(|b|b.stats()),"adicionados":subset(&added,5),"alterados":subset(&edited,5),
        "ausentes_no_indice_atual":subset(&removed,5),"escopo":subset(&selected,5),"impacto_estimado":subset(&risks,8),
        "alertas_em_simbolos_inalterados_filtrados":unchanged,"simbolos_diferentes":page(&delta,offset,8),"alertas":page(&flags,offset,8),"criterios":criteria,
        "limites":"Inspeção estática dos arquivos selecionados. Alertas podem ser anteriores. Coincidências não provam cobertura. Nenhum teste executado ou requisito aprovado."})
}
