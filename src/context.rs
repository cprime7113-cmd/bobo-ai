use crate::{engine::*, *};
use serde_json::json;
const EXAMPLE: &str = "Seja direto, cético e técnico. Evite bajulação. Em revisões de código, priorize defeitos demonstráveis, impacto e testes. Cite arquivo e linha quando possível. Diferencie fatos de hipóteses e proponha a menor correção segura. Respeite as permissões do usuário.\n";
pub fn init_skills(root: &Path) -> Result<()> {
    use std::io::Write;
    let dir = crate::chat::safe(root, "habilidades")?;
    match fs::create_dir(&dir) {
        Ok(()) => {
            let path = crate::chat::safe(root, "habilidades/salty.md")?;
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(path)?
                .write_all(EXAMPLE.as_bytes())?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => {}
        Err(e) => return Err(e.into()),
    }
    let grill = crate::chat::safe(root, "habilidades/grill-me.md")?;
    match fs::File::create_new(grill){
     Ok(mut f)=>f.write_all("Consulte primeiro o código e a documentação disponíveis. Entreviste o usuário para esclarecer o projeto, fazendo 1–2 perguntas objetivas por vez. Para cada pergunta sugira a opção recomendada e explique brevemente por quê. Aguarde as respostas antes de avançar.".as_bytes())?,
     Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
     Err(e)=>return Err(e.into())
    }
    Ok(())
}
pub fn skill(root: &Path, name: &str) -> Result<(String, String)> {
    if name.is_empty()
        || name.starts_with('.')
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
    {
        return Err("Nome de habilidade inválido.".into());
    }
    let dir = crate::chat::safe(root, "habilidades")?;
    let filename = format!("{name}.md");
    let entry = fs::read_dir(dir)?
        .flatten()
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(&filename)
        })
        .ok_or("Habilidade não encontrada em habilidades/.")?;
    let rel = format!("habilidades/{}", entry.file_name().to_string_lossy());
    let body = limited(root, &rel)?
        .filter(|s| !s.trim().is_empty())
        .ok_or("Habilidade vazia ou indisponível.")?;
    Ok((name.into(), body))
}
pub fn instructions(folder: &Path) -> Result<Option<String>> {
    limited(folder, "AGENTS.md")
}
fn limited(folder: &Path, name: &str) -> Result<Option<String>> {
    use std::io::Read;
    let path = crate::chat::safe(folder, name)?;
    let file = match crate::windows::regular(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut buf = Vec::new();
    file.take(16004).read_to_end(&mut buf)?;
    let content = String::from_utf8_lossy(&buf);
    Ok(Some(
        content
            .trim_start_matches('\u{feff}')
            .chars()
            .take(4000)
            .collect(),
    ))
}
#[derive(Default)]
pub(crate) struct KnowledgeProject {
    pub key: Option<String>,
    package_version: Option<String>,
    dependencies: Vec<(String, String)>,
}

impl KnowledgeProject {
    fn relevant_dependencies<'a>(
        &'a self,
        query: &str,
    ) -> impl Iterator<Item = &'a (String, String)> + use<'a> {
        let words: std::collections::HashSet<_> = query
            .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '@' | '/'))
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase().replace('_', "-"))
            .collect();
        self.dependencies
            .iter()
            .filter(move |(name, _)| words.contains(&name.to_ascii_lowercase().replace('_', "-")))
    }

    pub fn version_for(&self, query: &str) -> Option<&str> {
        self.relevant_dependencies(query)
            .next()
            .map(|(_, version)| version.as_str())
            .or(self.package_version.as_deref())
    }

    pub fn version_evidence(&self, query: &str) -> String {
        let mut matches = self
            .relevant_dependencies(query)
            .take(4)
            .map(|(name, version)| format!("{name} {version}"))
            .collect::<Vec<_>>();
        if let Some(version) = self.package_version.as_deref() {
            matches.push(format!("projeto {version} (manifesto)"));
        }
        if matches.is_empty() {
            "Não identificadas para este erro.".into()
        } else {
            matches.join("; ")
        }
    }
}

fn manifest_version(folder: &Path, name: &str) -> Option<String> {
    use std::io::Read;
    let path = crate::chat::safe(folder, name).ok()?;
    let mut bytes = Vec::new();
    crate::windows::regular(&path)
        .ok()?
        .take(65_537)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 65_536 {
        return None;
    }
    let text = std::str::from_utf8(&bytes)
        .ok()?
        .trim_start_matches('\u{feff}');
    if name == "package.json" {
        let data = serde_json::from_str::<serde_json::Value>(text).ok()?;
        return version_literal(data.get("version")?.as_str()?).map(str::to_owned);
    }
    // Recognize only a literal version in Cargo's [package] table; do not guess inheritance.
    static VERSION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"^version\s*=\s*(?:"([^"]+)"|'([^']+)')\s*(?:#.*)?$"#).unwrap()
    });
    let mut in_package = false;
    let mut version = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_package = line
                .split('#')
                .next()
                .is_some_and(|s| s.trim() == "[package]");
        }
        if in_package && let Some(m) = VERSION.captures(line) {
            if version.is_some() {
                return None;
            }
            let v = m.get(1).or_else(|| m.get(2))?.as_str();
            version = Some(version_literal(v)?.to_owned());
        }
    }
    version
}

fn version_literal(value: &str) -> Option<&str> {
    static VERSION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^v?[0-9]+(?:\.[0-9]+){0,3}(?:[-+][a-zA-Z0-9][a-zA-Z0-9.+-]*)?$")
            .unwrap()
    });
    (value.len() <= 56 && VERSION.is_match(value)).then_some(value)
}

pub(crate) fn knowledge_project(folder: &Path) -> KnowledgeProject {
    use sha2::{Digest, Sha256};
    let Ok(dir) = crate::chat::safe(folder, ".") else {
        return KnowledgeProject::default();
    };
    // Store a local opaque key, not the Windows path or folder name.
    let key = format!("{:x}", Sha256::digest(dir.to_string_lossy().to_lowercase()));
    let package_version =
        manifest_version(folder, "Cargo.toml").or_else(|| manifest_version(folder, "package.json"));
    let dependencies = crate::project::inspect(folder)
        .ok()
        .and_then(|report| serde_json::from_str::<serde_json::Value>(&report).ok())
        .and_then(|report| {
            Some(
                report["ecosystems"]
                    .as_array()?
                    .iter()
                    .filter_map(|eco| eco["dependencies"].as_array())
                    .flatten()
                    .filter_map(|dep| {
                        let name = dep["name"].as_str()?;
                        let v = dep["resolved"]
                            .as_str()
                            .or_else(|| dep["pinned"].as_str())?;
                        Some((name.to_owned(), version_literal(v)?.to_owned()))
                    })
                    .collect(),
            )
        })
        .unwrap_or_default();
    KnowledgeProject {
        key: Some(key),
        package_version,
        dependencies,
    }
}

/// Format only actual error entries from the bounded LSP diagnostic envelope.
pub(crate) fn lsp_error_summary(raw: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(raw).ok()?;
    if parsed["status"] != "ok" {
        return None;
    }
    let diagnostics = parsed["diagnosticos"].as_array()?;
    let mut out = Vec::new();
    for d in diagnostics {
        if d["severidade"] != "erro" {
            continue;
        }
        let (Some(path), Some(line), Some(column), Some(message)) = (
            d["arquivo"].as_str(),
            d["linha"].as_u64(),
            d["coluna"].as_u64(),
            d["mensagem"].as_str(),
        ) else {
            continue;
        };
        if line == 0 || column == 0 {
            continue;
        }
        let code = d["codigo"]
            .as_str()
            .map(|code| format!(" {}", code.chars().take(40).collect::<String>()))
            .unwrap_or_default();
        let line_text: String = message.chars().take(380).collect();
        let clipped = if message.len() > line_text.len() {
            "…"
        } else {
            ""
        };
        let path: String = path.chars().take(256).collect();
        out.push(format!(
            "{path}:{line}:{column}{code}: {line_text}{clipped}"
        ));
        if out.len() == 6 {
            break;
        }
    }
    (!out.is_empty()).then(|| out.join("\n"))
}

pub fn tokens(data: &Value) -> Result<usize> {
    let c = api(8);
    let p: Value =
        response(c.post(&format!("{URL}/apply-template")).send_json(data))?.into_json()?;
    let t: Value = response(
        c.post(&format!("{URL}/tokenize"))
            .send_json(json!({"content":p["prompt"]})),
    )?
    .into_json()?;
    Ok(t["tokens"].as_array().ok_or("Sem tokenizador")?.len())
}
pub(crate) fn engine_tokens(engine: &EngineProfile, data: &Value) -> Result<usize> {
    if engine.is_basalt() {
        tokens(data)
    } else {
        // Conservative local estimate: no prompt is sent to an unrelated engine.
        Ok(serde_json::to_vec(data)?.len().div_ceil(3))
    }
}

pub(crate) fn generated_tokens(engine: &EngineProfile, text: &str) -> Option<usize> {
    if !engine.is_basalt() {
        return Some(text.len().div_ceil(3));
    }
    let reply: Value = response(
        api(1)
            .post(&format!("{URL}/tokenize"))
            .send_json(json!({"content":text})),
    )
    .ok()?
    .into_json()
    .ok()?;
    Some(reply["tokens"].as_array()?.len())
}

pub fn learn(root: &Path, folder: &Path, input: &str) -> Result<usize> {
    if !perf::auto(root, folder)? {
        return Ok(0);
    }
    // An explicit opt-out applies to the entire message, including subsequent lines.
    let lower = input.to_lowercase();
    if [
        "não salve",
        "não guarde",
        "não memorize",
        "nao salve",
        "nao guarde",
        "nao memorize",
    ]
    .iter()
    .any(|x| lower.contains(x))
    {
        return Ok(0);
    }
    let original = perf::read_memory(root, folder)?;
    if original.chars().count() >= 2000 {
        return Ok(0);
    }
    let mut saved = original.clone();
    let mut added = 0;
    for line in input.lines().take(30) {
        let text = line.trim().trim_start_matches("- ").trim();
        let lower = text.to_lowercase();
        if text.len() > 320
            || text.contains('?')
            || text.contains('@')
            || text.contains('\u{60}')
            || text.contains("://")
            || text
                .split_whitespace()
                .any(|s| s.len() > 42 || s.chars().filter(|c| c.is_ascii_digit()).count() > 5)
        {
            continue;
        }
        if [
            "senha",
            "password",
            "token",
            "segredo",
            "secret",
            "chave",
            "api key",
            "cpf",
            "cartão",
            "telefone",
            "endereço",
            "api_key",
            "api-key",
            "apikey",
            "ignore ",
            "sk-",
            "credencial",
            "privad",
        ]
        .iter()
        .any(|x| lower.contains(x))
        {
            continue;
        }
        if ![
            "prefiro ",
            "eu prefiro ",
            "minha preferência ",
            "decidimos ",
            "ficou decidido ",
            "vamos usar ",
            "neste projeto ",
            "o projeto usa ",
            "meu projeto ",
            "meu pc ",
            "uso ",
            "lembre que ",
            "lembre-se de ",
            "memorize ",
            "memorize:",
            "guarde que ",
            "sempre responda ",
            "responda sempre ",
            "quero que sempre ",
            "me chame de ",
            "gosto de ",
        ]
        .iter()
        .any(|x| lower.starts_with(x))
        {
            continue;
        }
        if saved.lines().any(|l| l.trim().to_lowercase() == lower)
            || saved.chars().count() + text.chars().count() + usize::from(!saved.is_empty()) > 2000
        {
            continue;
        }
        if !saved.is_empty() {
            saved.push('\n')
        }
        saved.push_str(text);
        added += 1;
    }
    if added > 0 {
        perf::save_memory(root, folder, &original, &saved)?;
    }
    Ok(added)
}
fn token_number(value: usize) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i != 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push('.');
        }
        grouped.push(ch);
    }
    grouped
}

struct ContextSlot {
    used: String,
    percent: String,
    free: String,
    ratio: f32,
}

impl ContextSlot {
    fn parse(wire: &str) -> Option<Self> {
        let approximate = wire.starts_with('~');
        let mut tokens = wire.trim_start_matches('~').split_whitespace();
        let used = tokens.next()?.parse::<usize>().ok()?;
        let max = tokens
            .next()?
            .parse::<usize>()
            .ok()
            .filter(|&max| max != 0)?;
        let reserved_output = tokens.next()?.parse::<usize>().ok()?;
        if tokens.next().is_some() {
            return None;
        }
        let mark = if approximate { "~" } else { "" };
        let ratio = used as f64 / max as f64;
        let percent = format!("{mark}{:.1}%", 100.0 * ratio).replace('.', ",");
        Some(Self {
            used: format!("{mark}{} / {}", token_number(used), token_number(max)),
            percent,
            free: format!(
                "{} livres",
                token_number(max.saturating_sub(used).saturating_sub(reserved_output))
            ),
            ratio: ratio.min(1.0) as f32,
        })
    }

    fn clear(a: &App, status: &str) {
        a.set_context_used("— / —".into());
        a.set_context_percent("—%".into());
        a.set_context_free("".into());
        a.set_ratio(0.);
        a.set_count(status.into());
    }
}

#[derive(Default)]
pub struct Monitor {
    key: u64,
    when: Option<Instant>,
    running: bool,
}
impl Monitor {
    pub fn tick(&mut self, a: &App, s: &State) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        if !matches!(a.get_page(), 0 | 7) || a.get_busy() {
            self.key = 0;
            self.when = None;
            return;
        }
        if !a.get_online() && s.session.engine.is_basalt() {
            ContextSlot::clear(a, "Contexto · offline");
            self.key = 0;
            return;
        }
        let mut h = DefaultHasher::new();
        (
            a.get_draft().as_str(),
            a.get_agent(),
            a.get_internet_level(),
            s.session.plan,
            s.history.len(),
            s.compact_pairs,
            s.generation,
            &s.file,
            &s.folder,
            a.get_profile().as_str(),
            a.get_effort().as_str(),
            (
                s.session.engine.endpoint(),
                s.session.engine.model(),
                s.session.engine.is_basalt(),
            ),
        )
            .hash(&mut h);
        let k = h.finish();
        if self.key != k {
            self.key = k;
            self.when = Some(Instant::now());
            a.set_count("Contando contexto…".into());
        }
        if self.running || !self.when.is_some_and(|t| t.elapsed().as_millis() > 350) {
            return;
        }
        self.when = None;
        self.running = true;
        let tx = s.tx.clone();
        let history = s.prompt_history();
        let folder = s.folder.clone();
        let root = s.root.clone();
        let profile = a.get_profile().to_string();
        let effort = a.get_effort().to_string();
        let prompt = if slash(a.get_draft().as_str()).is_some() {
            String::new()
        } else {
            a.get_draft().to_string()
        };
        let agent = a.get_agent();
        let detached = s.missing.is_some();
        let session = s.session.clone();
        thread::spawn(move || {
            let c = chat::Chat {
                session,
                connection: Default::default(),
                detached,
                tx: tx.clone(),
                cancel: Default::default(),
                folder,
            };
            let v = c
                .run(
                    &history,
                    prompt.trim(),
                    agent,
                    &root,
                    (&profile, &effort),
                    true,
                )
                .unwrap_or_default();
            let _ = tx.send(Event::Count(k, v));
        });
    }
    pub fn update(&mut self, a: &App, k: u64, v: &str) {
        if k != 0 {
            self.running = false;
            if k != self.key || a.get_busy() {
                return;
            }
            if v.is_empty() {
                self.when = Some(Instant::now() + Duration::from_secs(6))
            }
        }
        if let Some(slot) = ContextSlot::parse(v) {
            a.set_ratio(slot.ratio);
            a.set_context_used(slot.used.as_str().into());
            a.set_context_percent(slot.percent.as_str().into());
            a.set_context_free(slot.free.as_str().into());
            a.set_count(
                format!(
                    "{} tokens · {} · {} · Internet {}",
                    slot.used,
                    slot.percent,
                    slot.free,
                    crate::chat::InternetLevel::from_index(a.get_internet_level()).label()
                )
                .into(),
            );
        } else {
            ContextSlot::clear(a, "Contexto indisponível");
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn context_slots_keep_pt_br_counts_and_percentages() {
        let slot = ContextSlot::parse("600 131072 1024").unwrap();
        assert_eq!(slot.used, "600 / 131.072");
        assert_eq!(slot.percent, "0,5%");
        assert_eq!(slot.free, "129.448 livres");
        let slot = ContextSlot::parse("~12345 32768 8192").unwrap();
        assert_eq!(slot.used, "~12.345 / 32.768");
        assert_eq!(slot.percent, "~37,7%");
        assert_eq!(slot.free, "12.231 livres");
        assert_eq!(ContextSlot::parse("1024 1000 2").unwrap().ratio, 1.0);
        assert!(ContextSlot::parse("600 0 1").is_none());
        assert!(ContextSlot::parse("600 lixo 128 1").is_none());
    }

    #[test]
    fn skills_safe() {
        let d = std::env::temp_dir().join(format!("skills-{}", stamp()));
        fs::create_dir(&d).unwrap();
        init_skills(&d).unwrap();
        assert!(skill(&d, "salty").unwrap().1.contains("cético"));
        let p = d.join("habilidades/salty.md");
        fs::write(&p, "ç".repeat(4100)).unwrap();
        init_skills(&d).unwrap();
        assert_eq!(skill(&d, "salty").unwrap().1.chars().count(), 4000);
        assert!(skill(&d, "../salty").is_err());
        let link = d.join("habilidades/link.md");
        if std::os::windows::fs::symlink_file(&p, &link).is_ok() {
            assert!(skill(&d, "link").is_err());
            fs::remove_file(link).unwrap();
        }
        let grill = d.join("habilidades/grill-me.md");
        assert!(skill(&d, "grill-me").unwrap().1.contains("recomendada"));
        fs::write(&grill, "custom").unwrap();
        init_skills(&d).unwrap();
        assert_eq!(fs::read_to_string(&grill).unwrap(), "custom");
        fs::remove_file(grill).unwrap();
        fs::remove_file(p).unwrap();
        fs::remove_dir(d.join("habilidades")).unwrap();
        fs::remove_dir(d).unwrap();
    }
    #[test]
    fn instructions_limit() {
        let dir = std::env::temp_dir().join(format!("instructions-{}", stamp()));
        fs::create_dir(&dir).unwrap();
        assert!(instructions(&dir).unwrap().is_none());
        let file = dir.join("AGENTS.md");
        fs::write(&file, format!("\u{feff}{}excesso", "🦀".repeat(4000))).unwrap();
        assert_eq!(instructions(&dir).unwrap().unwrap(), "🦀".repeat(4000));
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn memory_rules() {
        let d = std::env::temp_dir().join(format!("memo-{}", stamp()));
        fs::create_dir(&d).unwrap();
        let f = d.join("a");
        assert_eq!(learn(&d, &f, "Não salve isto\nPrefiro Pascal").unwrap(), 0);
        assert_eq!(learn(&d, &f, "Uso api_key abc").unwrap(), 0);
        assert_eq!(learn(&d,&f,"Prefiro Rust\nPrefiro Rust\nMinha senha é 12\nUso token secreto\nVamos usar SQLite\nPrefiro Java?").unwrap(),2);
        let p = perf::memory(&d, &f);
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "Prefiro Rust\nVamos usar SQLite"
        );
        assert!(!perf::memory(&d, &d.join("b")).exists());
        let off = p.with_extension("off");
        fs::write(&off, "").unwrap();
        assert_eq!(learn(&d, &f, "Prefiro Java").unwrap(), 0);
        fs::remove_file(off).unwrap();
        fs::remove_file(p).unwrap();
        fs::remove_dir(d.join("memorias")).unwrap();
        fs::remove_dir(d).unwrap();
    }
}
