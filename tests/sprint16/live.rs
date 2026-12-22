//! Opt-in tests against a separately started, temporary Basalt at a high port.
use super::{COFFEE, Fixture, Outcome, Result, Task, finished, register, stored, wire};
use crate::{Event, chat::InternetLevel, web::research::Plan};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Instant,
};

const FIX: &str = "src/fixture.rs";
const BAD: &str = "pub fn preco() -> u32 { \"vinte\" }\n\n#[test]\nfn verifica_preco() { assert_eq!(preco(), 20); }\n";
const GOOD: &str =
    "pub fn preco() -> u32 { 20 }\n\n#[test]\nfn verifica_preco() { assert_eq!(preco(), 20); }\n";
const TEST: &str = "rustc.exe --edition 2024 --test .\\src\\fixture.rs -o .\\s16-verificador.exe; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; .\\s16-verificador.exe; exit $LASTEXITCODE";

#[derive(Clone, Copy)]
enum Scenario {
    Site,
    Coffee,
    Repair,
}
#[derive(Default)]
struct Approvals {
    approved: Vec<String>,
    denied: Vec<String>,
    diagnostics: Vec<String>,
}

fn local_parts(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 150
        && path.split('/').all(|seg| {
            !seg.is_empty()
                && !seg.starts_with('.')
                && seg
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
        })
}
fn review_site(label: &str, subfolder: &mut Option<String>) -> bool {
    if let Some(name) = label
        .strip_prefix("Criar a subpasta nova ")
        .and_then(|s| s.split_once("/ no projeto selecionado?"))
        .map(|(name, _)| name)
    {
        if subfolder.is_none() && local_parts(name) && !name.contains('/') {
            *subfolder = Some(name.into());
            return true;
        }
        return false;
    }
    let Some(folder) = subfolder.as_deref() else {
        return false;
    };
    let Some(path) = label
        .strip_prefix("Publicar arquivo novo ")
        .and_then(|s| s.split_once(" ("))
        .map(|(path, _)| path.replace('\\', "/"))
    else {
        return false;
    };
    local_parts(&path)
        && path.starts_with(&format!("{folder}/"))
        && [".html", ".htm", ".css", ".js", ".json", ".md"]
            .iter()
            .any(|ext| path.ends_with(ext))
        && label.lines().any(|line| {
            line.strip_prefix("SHA-256: ")
                .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        })
}
fn approvals(
    project: PathBuf,
    events: mpsc::Receiver<Event>,
    scenario: Scenario,
) -> thread::JoinHandle<Approvals> {
    thread::spawn(move || {
        let mut record = Approvals::default();
        let mut subfolder = None;
        for event in events {
            let (label, sender, allowed) = match event {
                Event::Review(s, r) => {
                    let allow =
                        matches!(scenario, Scenario::Site) && review_site(&s, &mut subfolder);
                    (s, r, allow)
                }
                Event::LocalDiff(s, diff, r) => {
                    let removed = diff
                        .iter()
                        .filter(|line| line.kind == "remove")
                        .collect::<Vec<_>>();
                    let added = diff
                        .iter()
                        .filter(|line| line.kind == "add")
                        .collect::<Vec<_>>();
                    let allow = matches!(scenario, Scenario::Repair)
                        && s.replace('\\', "/").contains(FIX)
                        && removed.len() == 1
                        && added.len() == 1
                        && removed[0]
                            .text
                            .contains(r#"pub fn preco() -> u32 { "vinte" }"#)
                        && added[0].text.contains("pub fn preco() -> u32 { 20 }")
                        && fs::read_to_string(project.join(FIX)).is_ok_and(|before| before == BAD);
                    (s, r, allow)
                }
                Event::TaskCommandReview(s, r) => {
                    let allow = matches!(scenario, Scenario::Repair)
                        && s.rsplit_once("\n\n")
                            .is_some_and(|(_, command)| command == TEST)
                        && fs::read_to_string(project.join(FIX)).is_ok_and(|after| after == GOOD);
                    (s, r, allow)
                }
                Event::WebReview(s, _, r)
                | Event::McpReview(s, r)
                | Event::LspApproval(s, r)
                | Event::KnowledgeReview(s, r) => (s, r, false),
                Event::Info(s) | Event::Tool(s) => {
                    if record.diagnostics.len() < 192 {
                        record.diagnostics.push(crate::task_store::redact_text(
                            &crate::task::bounded_text(&s, 600),
                        ));
                    }
                    continue;
                }
                _ => continue,
            };
            if allowed {
                record.approved.push(label)
            } else {
                record.denied.push(label)
            }
            let _ = sender.send(allowed);
        }
        record
    })
}

fn live_motor() -> Result<(String, String)> {
    let endpoint = std::env::var("GUME_S16_LIVE_ENDPOINT")?;
    let port = endpoint
        .strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.strip_suffix("/v1"))
        .ok_or("numeric loopback only")?
        .parse::<u16>()?;
    if !(18_000..65_535).contains(&port) {
        return Err("live QA requires an independent high port; never 8090".into());
    }
    let stage = PathBuf::from(
        std::env::var_os("GUME_S16_LIVE_STAGE").ok_or("no independently staged Basalt")?,
    )
    .canonicalize()?;
    let root = std::env::temp_dir().canonicalize()?;
    if stage.parent() != Some(root.as_path())
        || !stage
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("Gume-S16-Basalt-"))
        || !fs::metadata(stage.join("s16-basalt.empty")).is_ok_and(|m| m.is_file() && m.len() == 0)
    {
        return Err("invalid disposable local Basalt stage/sentinel".into());
    }
    let model = std::env::var("GUME_S16_LIVE_MODEL")?;
    let (_, events) = wire::chat_for(&stage, &endpoint, &model)?;
    drop(events);
    Ok((endpoint, model))
}

fn invoke(
    f: &Fixture,
    task: Task,
    scenario: Scenario,
    tool_subset: &[&str],
) -> Result<(Outcome, Approvals)> {
    let (endpoint, model) = live_motor()?;
    let (mut chat, events) = wire::chat_for(&f.project, &endpoint, &model)?;
    chat.session.checkpoint = Some(crate::checkpoint::Turn::new(
        &f.install,
        &f.project,
        &task.conversation,
    )?);
    if matches!(scenario, Scenario::Coffee) {
        chat.session.set_internet(InternetLevel::Deep);
        // Deliberate per-turn authorization solely for public GETs belonging to
        // this generic test question, not shell, MCP, LSP, writes or user files.
        chat.session
            .web
            .activate(Plan::new(COFFEE, true)?, InternetLevel::Deep)?;
    }
    let handler = approvals(f.project.clone(), events, scenario);
    let time = Instant::now();
    let result =
        chat.run_task_with_allowlist(&[], &f.install, ("Equilibrado", "high"), task, tool_subset);
    let snapshot = chat.session.web.research_snapshot();
    assert!(!chat.session.enabled());
    assert!(!chat.session.web.is_autonomous());
    drop(chat);
    let approvals = handler.join().unwrap();
    let saved = stored(f)?.task;
    let root = f.install.parent().ok_or("missing fixture root")?;
    let record_path = root.join("s16-live-evidence.json");
    let outcome_text = match &result {
        Ok(Outcome::Complete(s) | Outcome::Paused(s) | Outcome::Awaiting(s)) => s.clone(),
        Err(e) => e.to_string(),
    };
    let record = serde_json::json!({
        "task": saved.encode()?,
        "output": crate::task_store::redact_text(&crate::task::bounded_text(&outcome_text, 12_000)),
        "research": &snapshot,
        "diagnostics": &approvals.diagnostics,
        "approvals": approvals.approved.len(),
        "refusals": approvals.denied.len(),
    });
    fs::write(&record_path, serde_json::to_vec_pretty(&record)?)?;
    println!("S16_LIVE_EVIDENCE={}", record_path.display());
    println!(
        "S16 LIVE phase={:?} steps={} tokens={} estimated={} elapsed_ms={} continuations={} rejected={} errors={} sources={} files={:?} verified={} dispatched={} approvals={} denied={} root={}",
        saved.phase,
        saved.usage.steps,
        saved.usage.tokens,
        saved.usage.estimated_tokens,
        time.elapsed().as_millis(),
        saved.usage.continuations,
        saved.usage.rejected_batches,
        saved.usage.tool_errors,
        saved.evidence.len(),
        saved.artifacts.iter().map(|x| &x.path).collect::<Vec<_>>(),
        saved.verification.as_ref().is_some_and(|v| v.passed),
        snapshot["traffic"].as_array().map_or(0, Vec::len),
        approvals.approved.len(),
        approvals.denied.len(),
        f.project.display()
    );
    if matches!(scenario, Scenario::Coffee) {
        let traffic = snapshot["traffic"]
            .as_array()
            .ok_or("missing real research dispatch ledger")?;
        assert!(
            traffic.iter().filter(|r| r["query"].is_string()).count() >= 2,
            "fewer than two public queries dispatched"
        );
    }
    Ok((result?, approvals))
}

#[test]
#[ignore = "requires the separately staged Basalt and explicitly scoped local live evaluation"]
fn s16_live_basalt_site_from_empty_folder() -> Result<()> {
    let mut f = Fixture::new("live-site")?;
    f.preserve = true; // Keep failed and successful isolated evidence.
    let task = register(&f, wire::SITE_REQUEST, 48)?;
    let result = invoke(
        &f,
        task,
        Scenario::Site,
        &[
            "task_plan",
            "start_project",
            "list_files",
            "read_file",
            "write_begin",
            "write_chunk",
            "write_status",
            "write_finish",
            "verify_project",
            "edit_file",
        ],
    );
    let (outcome, approvals) = result?;
    let answer = finished(Ok(outcome))?;
    assert!(!answer.to_ascii_lowercase().contains("<!doctype"));
    assert!(approvals.denied.is_empty());
    assert!(approvals.approved.len() >= 2);
    let saved = stored(&f)?.task;
    let folder = saved
        .workspace
        .as_ref()
        .ok_or("site did not create a new subfolder")?;
    assert!(local_parts(folder));
    assert!(saved.verification.is_some_and(|x| x.passed));
    let index = saved
        .artifacts
        .iter()
        .find(|a| a.path.to_ascii_lowercase().ends_with("/index.html"))
        .ok_or("index.html absent")?;
    let path = f.project.join(&index.path);
    let source = fs::read_to_string(&path)?;
    assert!(source.to_ascii_lowercase().contains("<html"));
    println!("S16 LIVE SITE_BROWSER_INPUT={}", path.display());
    Ok(())
}

fn research_body(answer: &str) -> String {
    answer
        .lines()
        .take_while(|line| {
            let heading = line
                .trim()
                .trim_matches(|c: char| c.is_whitespace() || matches!(c, '#' | '*' | ':' | '-'))
                .to_lowercase();
            !matches!(
                heading.as_str(),
                "fontes consultadas"
                    | "fontes abertas"
                    | "referências consultadas"
                    | "referências"
                    | "sources consulted"
                    | "references"
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn cited_with_prose(body: &str, url: &str) -> bool {
    body.lines().filter(|line| line.contains(url)).any(|line| {
        let without_url = line.replace(url, "");
        without_url
            .split(|c: char| !c.is_alphabetic())
            .filter(|word| word.chars().count() >= 3)
            .count()
            >= 5
    })
}

fn verify_persisted_coffee(f: &Fixture, answer: &str) -> Result<()> {
    let saved = stored(f)?.task;
    let current = &saved
        .research_record
        .as_ref()
        .ok_or("missing persisted research record")?["current_turn"];
    assert_eq!(
        current["plan"]["timely"], true,
        "exact cafeteria objective should be classified current"
    );
    assert_eq!(current["plan"]["creative"], true);
    let budget = &current["budget"];
    assert_eq!(budget["max_searches"], 12);
    assert_eq!(budget["max_reads"], 10);
    assert_eq!(budget["max_tokens_estimated"], 28_000);
    assert!(budget["searches"].as_u64().is_some_and(|v| v <= 12));
    assert!(budget["reads"].as_u64().is_some_and(|v| v <= 10));
    assert!(
        budget["tokens_estimated"]
            .as_u64()
            .is_some_and(|v| v <= 28_000)
    );
    let sources = saved
        .evidence
        .iter()
        .filter(|s| {
            s["url"].is_string()
                && s["fetched_at"].as_u64().is_some_and(|v| v > 0)
                && s["claims"].as_array().is_some_and(|claims| {
                    claims.iter().any(|claim| {
                        claim["quote"]
                            .as_str()
                            .is_some_and(|quote| quote.trim().len() >= 16)
                    })
                })
        })
        .collect::<Vec<_>>();
    assert!(
        !sources.is_empty(),
        "no opened source with a persisted literal claim"
    );
    let brief = &current["brief"];
    let originality = &brief["originality"];
    for field in ["audience", "identity"] {
        assert!(
            originality[field]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
            "missing creative brief field: {field}"
        );
    }
    for field in ["principles", "differences"] {
        assert!(
            originality[field]
                .as_array()
                .is_some_and(|items| !items.is_empty()),
            "missing creative brief list: {field}"
        );
    }
    assert!(
        brief["reference"]
            .as_array()
            .is_some_and(|v| v.iter().any(|reference| sources
                .iter()
                .any(|source| source["url"] == reference["url"])
                && reference["claims"]
                    .as_array()
                    .is_some_and(|claims| !claims.is_empty())))
    );
    assert!(
        brief["limitations"]
            .as_array()
            .is_some_and(|limitations| !limitations.is_empty())
    );
    let narrative = research_body(answer);
    assert!(
        !saved.research_synthesis_citations.is_empty(),
        "no proof of cited synthesis was kept in the journal"
    );
    assert!(saved.research_synthesis_citations.iter().any(|url| {
        cited_with_prose(&narrative, url)
            && sources
                .iter()
                .any(|s| s["url"].as_str() == Some(url.as_str()))
    }));
    assert!(
        sources.iter().any(|e| e["url"]
            .as_str()
            .is_some_and(|url| cited_with_prose(&narrative, url))),
        "no research citation tied to narrative prose using a persisted literal claim"
    );
    let links = regex::Regex::new(r#"https?://[^\s<>"']+"#)?;
    for url in links.find_iter(&narrative).map(|m| {
        m.as_str()
            .trim_end_matches(['.', ',', ';', ')', ']', '}', '*'])
    }) {
        assert!(
            saved
                .evidence
                .iter()
                .any(|e| e["url"].as_str() == Some(url)),
            "narrative contains unconfirmed URL"
        );
    }
    let lower = narrative.to_lowercase();
    assert!(
        [
            "limita",
            "não foi verific",
            "não foi possível",
            "não confirm",
            "não comprov",
            "não é possível confirmar",
            "inconclusiv"
        ]
        .iter()
        .any(|term| lower.contains(term)),
        "final narrative omitted explicit limitations"
    );
    println!(
        "S16.1 LIVE persisted coffee: {} sources with literal claims, timely creative brief, body citation and limitations; balances {:?}",
        sources.len(),
        budget
    );
    Ok(())
}

#[test]
#[ignore = "requires isolated Basalt and authorized public research for the synthetic cafeteria brief"]
fn s16_live_basalt_coffee_references_and_originality() -> Result<()> {
    let mut f = Fixture::new("live-coffee")?;
    f.preserve = true; // Keep failed and successful isolated evidence.
    let task = register(&f, COFFEE, 48)?;
    let (outcome, approvals) = invoke(&f, task, Scenario::Coffee, crate::web::RESEARCH_TOOLS)?;
    let answer = finished(Ok(outcome))?;
    assert!(approvals.approved.is_empty() && approvals.denied.is_empty());
    assert!(wire::project_entries(&f.project)?.is_empty());
    let saved = stored(&f)?.task;
    let domains = saved
        .evidence
        .iter()
        .filter(|s| s["same_as"].is_null() && s["claims"].as_array().is_some_and(|v| !v.is_empty()))
        .filter_map(|s| s["domain"].as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert!(
        domains.len() >= 2,
        "no cross-domain corroboration in the live evidence ledger"
    );
    assert!(
        saved
            .evidence
            .iter()
            .any(|e| e["url"].as_str().is_some_and(|url| answer.contains(url)))
    );
    verify_persisted_coffee(&f, &answer)?;
    println!(
        "S16 LIVE coffee: {} independent domains with claims",
        domains.len()
    );
    Ok(())
}

#[test]
#[ignore = "requires isolated Basalt and Rust in PATH to verify a synthetic Rust correction"]
fn s16_live_basalt_fixes_code_and_executes_the_approved_test() -> Result<()> {
    let mut f = Fixture::new("live-repair")?;
    f.preserve = true; // Keep failed and successful isolated evidence.
    fs::create_dir(f.project.join("src"))?;
    fs::write(f.project.join(FIX), BAD)?;
    let cmd = format!(
        "Corrija o retorno de preco() em {FIX}: deve devolver 20 (u32). Não altere o teste. Use uma edição mínima, não regrave outros arquivos. Valide usando run_command kind verify e exatamente este comando local já autorizado: {TEST}"
    );
    let task = register(&f, &cmd, 48)?;
    let (outcome, approvals) = invoke(
        &f,
        task,
        Scenario::Repair,
        &[
            "task_plan",
            "list_files",
            "read_file",
            "edit_file",
            "run_command",
            "verify_project",
        ],
    )?;
    let answer = finished(Ok(outcome))?;
    assert!(answer.contains(FIX));
    assert!(approvals.denied.is_empty(), "{:?}", approvals.denied);
    assert_eq!(
        approvals.approved.len(),
        2,
        "required edit review plus the fixed Rust verifier"
    );
    assert_eq!(fs::read_to_string(f.project.join(FIX))?, GOOD);
    assert!(
        Path::new(&f.project.join("s16-verificador.exe")).is_file(),
        "Rust test executable did not materialize"
    );
    assert!(stored(&f)?.task.verification.is_some_and(|v| v.passed));
    Ok(())
}
