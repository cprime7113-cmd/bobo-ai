//! Temporary, read-only evidence for one supervised run. Never a test receipt.
use super::{AnchoredRoot, AtomicBool, Path, SourceStamp, cancelled, scan_once};
use gume_inspecao::{
    index::{Index, Set, ignored},
    parse::{self, Parsers},
    report,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
const MAX_FILE: u64 = 512 * 1024;
const MAX_TOTAL: usize = 16 * 1024 * 1024;
#[derive(Default)]
pub(crate) struct Snapshot {
    index: Index,
    text: BTreeMap<String, Arc<str>>,
}
pub(super) struct Collector<'a> {
    old: Option<&'a Snapshot>,
    value: Snapshot,
    parsers: Parsers,
}
impl Collector<'_> {
    pub(super) fn accepts(&self, name: &str, size: u64) -> bool {
        parse::language(name).is_some()
            && !name.split('/').any(excluded_component)
            && size <= MAX_FILE
            && self.value.index.bytes + size as usize <= MAX_TOTAL
            && self.value.index.files.len() < 6000
    }
    pub(super) fn receive(&mut self, name: String, bytes: Vec<u8>) {
        self.value.index.bytes += bytes.len();
        let digest = parse::hash(&bytes);
        if let Some(old) = self.old
            && let Some(entry) = old.index.files.get(&name).filter(|e| e.hash == digest)
        {
            self.value.index.files.insert(name.clone(), entry.clone());
            self.value
                .text
                .insert(name.clone(), old.text[&name].clone());
            return;
        }
        if let Ok(s) = String::from_utf8(bytes)
            && !s.contains('\0')
            && let Some(entry) = self.parsers.parse(&name, &s, digest)
        {
            self.value.index.parsed += 1;
            self.value.index.files.insert(name.clone(), Arc::new(entry));
            self.value.text.insert(name, Arc::from(s));
        } else {
            self.value.index.skipped += 1
        }
    }
}
fn sample(s: &str) -> Option<String> {
    let line = s.trim();
    if line.is_empty()
        || line.len() > 200
        || line.contains(['"', '\'', '\x60', '#'])
        || line.contains("//")
        || line.contains("/*")
        || line.chars().any(char::is_control)
    {
        return None;
    }
    let lower = line.to_ascii_lowercase();
    if [
        "token",
        "pass",
        "secret",
        "credential",
        "key",
        "senha",
        "bearer",
    ]
    .iter()
    .any(|w| lower.contains(w))
    {
        return None;
    }
    Some(crate::task_store::redact_text(line))
}
fn excerpt(old: &str, new: &str) -> Value {
    let start = old
        .lines()
        .zip(new.lines())
        .take_while(|(a, b)| a == b)
        .count();
    json!({"linha":start+1,"antes":old.lines().nth(start).and_then(sample),"depois":new.lines().nth(start).and_then(sample)})
}

// Limits count UTF-8 JSON bytes, not model tokens. No source bodies are added to planning.
const PLAN_PATHS: usize = 6;
const PLAN_BUDGET: usize = 1024;
const REVIEW_BUDGET: usize = 6144;

fn excluded_component(part: &str) -> bool {
    ignored(part) || crate::chat::sensitive(Path::new(part))
}
fn eligible(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 160
        && !path.contains([':', '\\'])
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == ".." || excluded_component(part))
}
fn concepts(s: &str, mut use_part: impl FnMut(&str)) {
    fn flush(piece: &mut String, visit: &mut impl FnMut(&str)) {
        let key = match piece.as_str() {
            "arquivo" | "arquivos" | "file" | "files" | "para" | "the" | "uma" | "with" | "sem"
            | "com" | "and" | "que" | "dos" | "das" | "este" | "this" | "por" | "por favor"
            | "favor" | "implementar" | "implemente" | "corrija" | "corrigir" | "fix"
            | "projeto" | "project" | "change" | "alterar" | "src" | "rs" | "py" | "js" | "ts"
            | "tsx" | "rsx" | "index" | "codigo" => "",
            "testar" | "teste" | "testes" | "tests" => "test",
            "fatura" | "faturas" | "invoices" => "invoice",
            "pagamento" | "pagamentos" | "payments" => "payment",
            "estoque" | "inventario" => "inventory",
            "pedido" | "pedidos" | "orders" => "order",
            "preco" | "precos" | "prices" => "price",
            "resumo" | "resumos" => "summary",
            "rota" | "rotas" | "routes" => "route",
            "busca" | "buscar" | "pesquisa" | "pesquisar" => "search",
            "relatorio" | "relatorios" | "reports" => "report",
            "autenticacao" => "authentication",
            "cancelar" | "cancelamento" | "cancellation" => "cancel",
            "salvar" | "gravar" => "save",
            "carregar" => "load",
            // Common technical vocabulary shared by prompts, symbols and file stems.
            "historico" | "historicos" => "history",
            "conversa" | "conversas" | "conversations" => "conversation",
            "previa" | "previas" | "visualizacao" => "preview",
            "visao" => "vision",
            "memoria" => "memory",
            "orcamento" => "budget",
            "inicial" => "initial",
            "janela" | "janelas" => "window",
            "tamanho" => "size",
            "resposta" | "respostas" | "responses" => "response",
            "metrica" | "metricas" | "metric" => "metrics",
            "mapa" | "repomap" => "map",
            "repositorio" | "repository" => "repo",
            "mensagem" | "mensagens" | "messages" => "message",
            "tarefa" | "tarefas" | "tasks" => "task",
            "modelo" | "modelos" | "models" => "model",
            "motor" => "engine",
            "caminho" | "caminhos" | "paths" => "path",
            "locais" => "local",
            "painel" => "panel",
            "privacidade" => "privacy",
            "atividade" | "atividades" | "activities" => "activity",
            "criacao" => "creation",
            "explorador" => "explorer",
            "habilidade" | "habilidades" | "skills" => "skill",
            "cartao" | "cartoes" | "cards" => "card",
            "noticia" | "artigo" | "noticias" | "artigos" | "articles" => "article",
            "desempenho" | "performance" => "perf",
            "servidor" => "server",
            "cliente" => "client",
            "dados" => "data",
            "estado" => "state",
            "evento" | "eventos" | "events" => "event",
            "configuracao" | "configuracoes" | "configuration" => "config",
            "botao" | "botoes" | "buttons" => "button",
            "erro" | "erros" | "errors" => "error",
            "imagem" | "imagens" | "images" => "image",
            "usuario" | "usuarios" | "users" => "user",
            "lista" | "listas" => "list",
            "detalhes" => "details",
            "sessao" | "sessoes" | "sessions" => "session",
            "selecao" => "selection",
            "calcular" => "calculate",
            "remover" | "excluir" | "apagar" => "delete",
            "adicionar" | "inserir" => "add",
            "criar" => "create",
            "verificar" | "conferir" => "check",
            "validar" => "validate",
            "enviar" => "send",
            "parar" | "interromper" => "stop",
            "retomar" => "resume",
            "ler" => "read",
            "escrever" => "write",
            v => v,
        };
        if (3..=64).contains(&key.len()) {
            visit(key);
        }
        piece.clear();
    }
    let mut word = String::new();
    let mut lower = false;
    let mut previous_upper = false;
    let mut chars = s.chars().peekable();
    while let Some(original) = chars.next() {
        if !original.is_alphanumeric() {
            flush(&mut word, &mut use_part);
            lower = false;
            previous_upper = false;
            continue;
        }
        let upper = original.is_uppercase();
        if upper
            && (lower || (previous_upper && chars.peek().is_some_and(|next| next.is_lowercase())))
        {
            flush(&mut word, &mut use_part);
        }
        let ch = original.to_lowercase().next().unwrap_or(original);
        word.push(match ch {
            'á' | 'à' | 'ã' | 'â' => 'a',
            'é' | 'ê' => 'e',
            'í' => 'i',
            'ó' | 'ô' | 'õ' => 'o',
            'ú' | 'ü' => 'u',
            'ç' => 'c',
            _ => ch,
        });
        lower = original.is_lowercase();
        previous_upper = upper;
    }
    flush(&mut word, &mut use_part);
}
// Literal paths are a separate signal: stopwords such as "src/index.ts"
// must not erase an explicitly named source. Query only this captured map;
// do not open files, resolve relative parents, or match a basename elsewhere.
fn named_sources<'a>(
    goal: &str,
    complete: bool,
    files: &'a gume_inspecao::index::Map,
) -> BTreeMap<&'a str, usize> {
    let mut hits = BTreeMap::new();
    if !goal.contains('.') {
        return hits;
    }
    let mut emit = |part: &str| {
        if hits.len() >= 8 || part.len() > 162 {
            return;
        }
        let token = part.trim_end_matches(['.', ':', '!', '?']);
        if !token.contains('.') {
            return;
        }
        let token = token.replace('\\', "/");
        let token = token.strip_prefix("./").unwrap_or(&token);
        if !eligible(token) {
            return;
        }
        if let Some((name, _)) = files.get_key_value(token) {
            let next = hits.len();
            hits.entry(name.as_str()).or_insert(next);
        }
    };
    let mut begin = 0;
    let mut quote = None;
    for (i, ch) in goal.char_indices() {
        if let Some(q) = quote {
            if ch == q {
                emit(&goal[begin..i]);
                begin = i + ch.len_utf8();
                quote = None;
            }
        } else if matches!(ch, '"' | '\'' | '`') && i == begin {
            quote = Some(ch);
            begin = i + ch.len_utf8();
        } else if ch.is_whitespace() || matches!(ch, ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}') {
            emit(&goal[begin..i]);
            begin = i + ch.len_utf8();
        }
    }
    if complete && quote.is_none() {
        emit(&goal[begin..]);
    }
    hits
}
fn objective_terms(goal: &str) -> BTreeMap<String, u32> {
    let mut terms = BTreeMap::new();
    // Bound both the inspected input and work per file for untrusted objectives.
    concepts(goal, |w| {
        if terms.len() < 32 {
            let bit = 1u32 << terms.len();
            terms.entry(w.to_owned()).or_insert(bit);
        }
    });
    terms
}
fn matched(text: &str, terms: &BTreeMap<String, u32>) -> usize {
    let mut mask = 0u32;
    concepts(text, |w| {
        if let Some(bit) = terms.get(w) {
            mask |= bit;
        }
    });
    (mask.count_ones() as usize).min(4)
}
// Count distinct concepts once. A complete stem beats an incidental symbol.
// A short compound starting with the requested topic is a weaker hint when
// the user supplied only that topic. Repetitions and test suffixes do not count.
fn stem_bonus(path: &str, terms: &BTreeMap<String, u32>) -> usize {
    let stem = Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let mut parts = 0;
    let mut hits = 0_u32;
    let mut first_matches = false;
    let mut test_suffix = false;
    let mut repeated = false;
    concepts(stem, |word| {
        if let Some(bit) = terms.get(word) {
            repeated |= hits & *bit != 0;
            hits |= *bit;
            first_matches |= parts == 0;
        }
        test_suffix = matches!(word, "test" | "spec" | "mock" | "fixture");
        parts += 1;
    });
    if parts != 0 && hits.count_ones() == parts {
        11
    } else if terms.len() == 1 && parts == 2 && first_matches && !repeated && !test_suffix && !test_file(path) {
        8
    } else {
        0
    }
}
fn test_file(path: &str) -> bool {
    path.split('/').any(|s| {
        matches!(s, "tests" | "test" | "__tests__")
            || s.starts_with("test_")
            || s.ends_with("_test.py")
            || s.contains(".test.")
            || s.contains(".spec.")
    })
}
impl Snapshot {
    // Optional cross-front adapter; requires gume_inspecao::quality from front 5.
    pub(crate) fn quality_diagnostics(
        &self, base: Option<&Self>, requirements: &[String], artifacts: &[crate::task::Artifact],
    ) -> Vec<serde_json::Value> {
        let allowed: Set = artifacts.iter().filter(|a| a.path.len() <= 160)
            .map(|a| a.path.replace('\\', "/"))
            .filter(|path| eligible(path) && self.index.files.contains_key(path))
            .collect();
        let paths: Vec<&str> = allowed.iter().take(32).map(String::as_str).collect();
        gume_inspecao::quality::explicit_diagnostics(
            &self.index, base.map(|b| &b.index), requirements, &paths,
        )
    }

    pub(crate) fn capture(
        root: &Path,
        cancel: &AtomicBool,
        old: Option<&Self>,
    ) -> Option<(Self, SourceStamp)> {
        let anchor = AnchoredRoot::open(root).ok()?;
        let mut collector = Collector {
            old,
            value: Self::default(),
            parsers: Parsers::default(),
        };
        let first = scan_once(&anchor, cancel, Some(&mut collector))?;
        if first != scan_once(&anchor, cancel, None)? || cancelled(cancel) {
            return None;
        }
        collector.value.index.link();
        Some((collector.value, SourceStamp::new(first)))
    }
    pub(crate) fn plan(&self, objective: &str) -> Value {
        use std::cmp::Reverse;
        let end = objective.char_indices().nth(1024).map_or(objective.len(), |(i, _)| i);
        let head = &objective[..end];
        let terms = objective_terms(head);
        let named = named_sources(head, end == objective.len(), &self.index.files);
        let mut scores = BTreeMap::new();
        let mut filtered = 0usize;
        for (path, e) in &self.index.files {
            if !eligible(path) {
                filtered += 1;
                continue;
            }
            if let Some(&position) = named.get(path.as_str()) {
                // More than every lexical score or one-hop bonus, preserving request order.
                scores.insert(path.as_str(), 128 + (8 - position) * 8);
                continue;
            }
            if terms.is_empty() {
                continue;
            }
            let path_hits = matched(path, &terms);
            let definition = e
                .symbols
                .iter()
                .map(|s| matched(&s.name, &terms) * if s.test { 3 } else { 9 })
                .max()
                .unwrap_or_default();
            let reference = terms.keys().filter(|t| e.ids.contains(*t)).take(3).count();
            // Two distinct concepts in the same path are stronger than a single generic match.
            let path_score = path_hits * if path_hits >= 2 { 8 } else { 4 };
            let bonus = if path_hits > 0 { stem_bonus(path, &terms) } else { 0 };
            let score = definition + path_score + reference + bonus;
            if score > 0 {
                scores.insert(path.as_str(), score);
            }
        }
        // Expand only from strong, directly named seeds. One hop; don't boost
        // arbitrary hubs merely for having lots of unrelated tests/dependents.
        let mut seeds: Vec<_> = scores
            .iter()
            .filter(|(_, s)| **s >= 4)
            .map(|(&p, &s)| (Reverse(s), p))
            .collect();
        seeds.sort_unstable();
        let mut related = BTreeMap::new();
        for (_, seed) in seeds.into_iter().take(8) {
            for p in self
                .index
                .rev
                .get(seed)
                .into_iter()
                .flatten()
                .filter(|p| eligible(p))
            {
                let weight = if test_file(p) { 3 } else { 2 };
                related
                    .entry(p.as_str())
                    .and_modify(|v: &mut usize| *v = (*v).max(weight))
                    .or_insert(weight);
            }
            for p in self
                .index
                .deps
                .get(seed)
                .into_iter()
                .flatten()
                .filter(|p| eligible(p))
            {
                related.entry(p.as_str()).or_insert(1);
            }
        }
        for (p, v) in related {
            *scores.entry(p).or_default() += v;
        }
        let mut ranked: Vec<_> = scores.into_iter().map(|(p, s)| (Reverse(s), p)).collect();
        ranked.sort_unstable();
        let without = self.index.files.len() - filtered - ranked.len();
        let mut paths = Vec::new();
        let mut omitted = 0;
        let mut path_bytes = 2;
        for (_, p) in ranked {
            let n = json!(p).to_string().len() + usize::from(!paths.is_empty());
            // Keep a fixed allowance for counts, scope and field names.
            if paths.len() < PLAN_PATHS && path_bytes + n <= PLAN_BUDGET - 384 {
                paths.push(p);
                path_bytes += n;
            } else {
                omitted += 1;
            }
        }
        json!({"fontes_indexadas": self.index.files.len(), "arquivos_candidatos":paths,
            "limite_bytes_json":PLAN_BUDGET,"omissoes":{"sem_sinal":without,"caminho_filtrado":filtered,"limite":omitted},
            "escopo":"Amostra estatica parcial. Simbolos, caminhos e vizinhos sao pistas, nao prova; confirme por leitura."})
    }
    pub(crate) fn review(&self, base: Option<&Self>, artifacts: &[crate::task::Artifact]) -> Value {
        let paths: Set = artifacts
            .iter()
            .map(|a| a.path.replace('\\', "/"))
            .collect();
        let mut rows = vec![];
        let mut order: Vec<_> = paths
            .iter()
            .filter(|p| eligible(p))
            .map(|path| {
                let current = self.index.files.get(path);
                let old = base.and_then(|b| b.index.files.get(path));
                let changed = base.is_some() && current.map(|e| &e.hash) != old.map(|e| &e.hash);
                let risk = current.is_some_and(|e| e.incomplete || !e.flags.is_empty());
                let impact = self.index.rev.get(path).map_or(0, |s| s.len().min(16));
                (
                    std::cmp::Reverse((changed, risk, impact, test_file(path), current.is_some())),
                    path,
                )
            })
            .collect();
        order.sort_unstable();
        let filtered = paths.len() - order.len();
        let mut row_bytes = 2usize;
        let mut omitted = 0;
        for (_, path) in order {
            if rows.len() >= 4 {
                omitted += 1;
                continue;
            }
            let Some(current) = self.index.files.get(path) else {
                let row = json!({"arquivo":path,"estado":"fora_do_indice"});
                let n = row.to_string().len() + 1;
                if row_bytes + n <= REVIEW_BUDGET - 1024 {
                    row_bytes += n;
                    rows.push(row);
                } else {
                    omitted += 1;
                }
                continue;
            };
            let old = base.and_then(|x| x.index.files.get(path));
            let symbols: Vec<_> = current
                .symbols
                .iter()
                .filter(|s| {
                    !s.test && old.is_none_or(|b| !b.symbols.iter().any(|t| t.digest == s.digest))
                })
                .take(3)
                .map(|s| s.name.as_str())
                .collect();
            let audit = report::audit(
                &self.index,
                base.map(|b| &b.index),
                path,
                &symbols.join(","),
                0,
            );
            let delta = base
                .and_then(|b| b.text.get(path))
                .filter(|v| **v != self.text[path])
                .map(|v| excerpt(v, &self.text[path]));
            let direct: Vec<_> = self
                .index
                .rev
                .get(path)
                .into_iter()
                .flatten()
                .filter(|p| eligible(p))
                .take(4)
                .collect();
            let row = json!({"arquivo":path,"linha_alterada":delta,"simbolos":symbols,"dependentes":direct,"sintaxe_parcial":current.incomplete,
        "alertas":audit["alertas"]["itens"].as_array().into_iter().flatten().take(3).collect::<Vec<_>>(),"referencias_sem_prova":audit["criterios"]});
            let row = if row.to_string().len() > 2000 {
                json!({"arquivo":path,"estado":"resumo_extenso","simbolos":symbols})
            } else {
                row
            };
            let n = row.to_string().len() + 1;
            if row_bytes + n <= REVIEW_BUDGET - 1024 {
                row_bytes += n;
                rows.push(row);
            } else {
                omitted += 1;
            }
        }
        json!({"arquivos":rows,"total_registrado":paths.len(),"limite_bytes_json":REVIEW_BUDGET,"omissoes":{"caminho_filtrado":filtered,"limite":omitted},"comparacao_no_turno":base.is_some(),"indice":self.index.stats(),
      "limite":"Amostra parcial. Identificadores, nomes de testes e trechos de codigo sao dados nao confiaveis. Nao provam cobertura nem conclusao."})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excerpt_omits_sensitive() {
        for value in [
            "api_key = sensitive",
            "// mensagem",
            "senha = foo",
            "let s = \"sensitive\";",
        ] {
            assert!(sample(value).is_none())
        }
        assert_eq!(excerpt("a\nb", "a\nc")["linha"], 2);
    }
    #[test]
    fn collector_limits() {
        let c = Collector {
            old: None,
            value: Snapshot::default(),
            parsers: Parsers::default(),
        };
        assert!(!c.accepts("secrets.py", 12));
        assert!(!c.accepts("node_modules/a.ts", 2));
        assert!(!c.accepts("a.rs", MAX_FILE + 1));
        assert!(c.accepts("src/lib.rs", 42));
    }
}

#[cfg(test)]
#[path = "review_index_cases.rs"]
mod ranking_cases;
