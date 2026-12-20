use crate::{engine::*, *};
use serde_json::json;
use std::io::{Read, Seek, SeekFrom};
fn memory_id(folder: &Path) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    folder
        .canonicalize()
        .unwrap_or(folder.into())
        .to_string_lossy()
        .to_lowercase()
        .hash(&mut h);
    h.finish()
}
#[cfg(test)]
pub fn memory(root: &Path, folder: &Path) -> PathBuf {
    root.join("memorias")
        .join(format!("{:016x}.txt", memory_id(folder)))
}
fn note_path(root: &Path, folder: &Path, extension: &str) -> Result<PathBuf> {
    chat::safe(
        root,
        &format!("memorias/{:016x}.{extension}", memory_id(folder)),
    )
}
const NOTE_CHARS: usize = 2000;
const EDIT_LIMIT: usize = 256 * 1024;
fn note_bytes(root: &Path, folder: &Path, limit: usize) -> Result<Vec<u8>> {
    let path = note_path(root, folder, "txt")?;
    let file = match windows::regular(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut buf = Vec::new();
    file.take(limit as u64).read_to_end(&mut buf)?;
    Ok(buf)
}
// Only the prompt is clipped. A legacy note must never be saved from the clipped text.
pub fn read_memory(root: &Path, folder: &Path) -> Result<String> {
    let buf = note_bytes(root, folder, NOTE_CHARS * 4 + 3)?;
    let text = String::from_utf8_lossy(&buf);
    Ok(text
        .trim_start_matches('\u{feff}')
        .chars()
        .take(NOTE_CHARS)
        .collect())
}
fn editable_memory(root: &Path, folder: &Path) -> Result<String> {
    let buf = note_bytes(root, folder, EDIT_LIMIT + 1)?;
    if buf.len() > EDIT_LIMIT {
        return Err("Memória maior que 256 KiB. Revise o arquivo de notas no disco.".into());
    }
    Ok(std::str::from_utf8(&buf)?
        .trim_start_matches('\u{feff}')
        .to_owned())
}
pub fn auto(root: &Path, folder: &Path) -> Result<bool> {
    Ok(!note_path(root, folder, "off")?.try_exists()?)
}
pub fn save_memory(root: &Path, folder: &Path, prior: &str, next: &str) -> Result<()> {
    if next == prior {
        return Ok(());
    }
    if next.chars().count() > NOTE_CHARS {
        return Err("Memória acima de 2.000 caracteres. Reduza o texto.".into());
    }
    let path = note_path(root, folder, "txt")?;
    fs::create_dir_all(path.parent().ok_or("Destino de memória inválido")?)?;
    atomic_checked(&path, next.as_bytes(), || {
        if note_path(root, folder, "txt")? != path || editable_memory(root, folder)? != prior {
            return Err("Notas alteradas no disco. Reabra as preferências.".into());
        }
        Ok(())
    })
}
pub fn profile(s: &str) -> (usize, usize, &'static str) {
    match s {
        "Econômico" => (1024, 7000, "low"),
        "Máximo" => (6144, 36000, "xhigh"),
        _ => (3072, 20000, "high"),
    }
}
pub fn init(root: &Path, a: &App) {
    let prefs = read(&root.join("perfil.json")).unwrap_or_default();
    a.set_backup_dir(
        crate::backup::destination(root)
            .unwrap_or_default()
            .to_string_lossy()
            .as_ref()
            .into(),
    );
    a.set_profile(prefs["profile"].as_str().unwrap_or("Equilibrado").into());
    a.set_effort(prefs["effort"].as_str().unwrap_or("high").into());
}
pub fn action(s: &mut State, a: &App, op: &str) -> Result<()> {
    match op {
        "perf" => {
            init(&s.root, a);
            a.set_auto_memo(auto(&s.root, &s.folder)?);
            s.memory_at_open = editable_memory(&s.root, &s.folder)?;
            a.set_memory(s.memory_at_open.as_str().into());
            a.set_note("".into());
            a.set_page(3)
        }
        "accept" => {
            let file = chat::safe(&s.root, "perfil.json")?;
            let mut prefs = if file.try_exists()? {
                read(&file)?
            } else {
                json!({})
            };
            if !prefs.is_object()
                || !std::path::Path::new(a.get_backup_dir().as_str()).is_absolute()
            {
                return Err("Perfil ou destino inválido".into());
            }
            prefs["profile"] = json!(a.get_profile().as_str());
            prefs["effort"] = json!(a.get_effort().as_str());
            prefs["backup_dir"] = json!(a.get_backup_dir().as_str());
            let off = note_path(&s.root, &s.folder, "off")?;
            save_memory(
                &s.root,
                &s.folder,
                &s.memory_at_open,
                a.get_memory().as_str(),
            )?;
            s.memory_at_open = a.get_memory().to_string();
            if !a.get_auto_memo() {
                fs::create_dir_all(off.parent().ok_or("Destino de memória inválido")?)?;
                atomic(&off, b"off")?
            } else if off.try_exists()? {
                fs::remove_file(off)?
            }
            atomic(&file, &serde_json::to_vec(&prefs)?)?;
            s.generation += 1;
            a.set_note("Preferências salvas.".into());
            a.set_page(0)
        }
        "reject" => {
            init(&s.root, a);
            s.memory_at_open.clear();
            a.set_page(0)
        }
        _ => {}
    }
    Ok(())
}
const FACTS: &str = "Fatos de programação (referência):\n";
const GOAL: &str = "Objetivo inicial: ";
const EXCERPTS: &str = "\nExtratos anteriores (podem estar incompletos):\n";
pub(crate) fn is_summary(text: &str) -> bool {
    text.starts_with(FACTS) && text.contains(EXCERPTS)
}
fn previous_summary(block: &[String]) -> Option<&str> {
    match block {
        [marker, summary, ..] if marker == crate::long::SUMMARY && is_summary(summary) => {
            Some(summary)
        }
        _ => None,
    }
}
// Only extract evidence from the block being shortened. Never promote it to system instructions.
fn facts(block: &[String]) -> String {
    use regex::Regex;
    use std::{collections::BTreeSet, sync::LazyLock};
    static PATHS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?ix)
        [\x60"']([^\x60"'\r\n]*(?:[/\\]|\.[a-z0-9_]+)[^\x60"'\r\n]*)[\x60"']
        |(?:[a-z]:)?(?:[\w.@+-]*[/\\])+[\w.@+-]+
        |(?:[\w@+-]+\.)+[\w+-]+
        |(?:^|\s)(?:\.[a-z_][\w.-]*|Dockerfile|Makefile|LICENSE|README)\b
        "#,
        )
        .unwrap()
    });
    static RULE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(?:n[aã]o|nunca|jamais|sempre|somente|apenas|proibid\w*|obrigat[oó]ri\w*|regra\w*|restriç\w*|requisito\w*|precisa|deve\w*|mantenha|manter|preserv\w*|evit\w*|garanta|use|utilize|sem|faça|exijo|must|always|never|only|do not|don't)\b").unwrap()
    });
    static TOOL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(list_files|read_file|edit_file|write_file|run_command|search_files|web_search|web_fetch|github_read|repo_read)\b[ \t:·=\-]*(sucesso|erro|ok|falha|error|success)\b").unwrap()
    });
    let mut paths = BTreeSet::new();
    let mut rules = BTreeSet::new();
    let mut tools = BTreeSet::new();
    let has_summary = previous_summary(block).is_some();
    for (idx, msg) in block.iter().enumerate() {
        if has_summary && idx == 0 {
            continue;
        }
        let prior = has_summary && idx == 1;
        for line in msg.lines() {
            if prior && line.starts_with("Objetivo inicial:") {
                break;
            }
            if let Some(v) = line.strip_prefix("Caminho: ").filter(|_| prior) {
                paths.insert(v.to_owned());
                continue;
            }
            if let Some(v) = line.strip_prefix("Regra: ").filter(|_| prior) {
                rules.insert(v.to_owned());
                continue;
            }
            for cap in PATHS.captures_iter(line) {
                let v = cap
                    .get(1)
                    .unwrap_or(cap.get(0).unwrap())
                    .as_str()
                    .trim()
                    .trim_end_matches('.');
                if !v.is_empty() && !v.chars().all(|c| c.is_ascii_digit() || c == '.') {
                    paths.insert(v.to_string());
                }
            }
            for c in TOOL.captures_iter(line) {
                tools.insert(format!("{}: {}", &c[1], &c[2]));
            }
            if idx % 2 == 0 && RULE.is_match(line) {
                rules.insert(line.trim().to_string());
            }
        }
    }
    let mut out = String::from(FACTS);
    for (label, set) in [("Caminho", paths), ("Ferramenta", tools), ("Regra", rules)] {
        for item in set {
            out.push_str(&format!("{label}: {item}\n"))
        }
    }
    out
}
pub fn compact(history: &[String], count: usize) -> String {
    let block = &history[..count];
    let prior = previous_summary(block);
    let goal = prior
        .and_then(|summary| {
            summary
                .split_once("\nObjetivo inicial: ")?
                .1
                .split_once(EXCERPTS)
                .map(|v| v.0)
        })
        .or_else(|| block.first().map(String::as_str))
        .unwrap_or_default();
    let first = goal.chars().take(350).collect::<String>();
    let mut out = facts(block);
    out += &format!("{GOAL}{first}{EXCERPTS}");
    for (i, msg) in
        block
            .iter()
            .enumerate()
            .skip(
                count
                    .saturating_sub(12)
                    .max(if prior.is_some() { 2 } else { 0 }),
            )
    {
        out.push_str(if i % 2 == 0 {
            "Usuário: "
        } else {
            "Resposta: "
        });
        if msg.chars().nth(210).is_none() {
            out.push_str(msg);
        } else {
            out.extend(msg.chars().take(150));
            out.push('…');
            out.extend(
                msg.chars()
                    .rev()
                    .take(60)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev(),
            );
        }
        out.push('\n');
    }
    out
}
#[repr(C)]
#[derive(Default)]
struct Ram {
    size: u32,
    load: u32,
    total: u64,
    free: u64,
    extra: [u64; 5],
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalMemoryStatusEx(m: *mut Ram) -> i32;
}
fn gpu() -> Option<(u64, u64, Option<u32>)> {
    unsafe {
        use windows_sys::Win32::System::LibraryLoader::*;
        static LIB: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let dll = *LIB.get_or_init(|| {
            LoadLibraryW(windows_sys::w!("C:\\Windows\\System32\\nvml.dll")) as usize
        }) as *mut std::ffi::c_void;
        if dll.is_null() {
            return None;
        }
        let init: unsafe extern "C" fn() -> i32 =
            std::mem::transmute(GetProcAddress(dll, c"nvmlInit_v2".as_ptr().cast())?);
        let quit: unsafe extern "C" fn() -> i32 =
            std::mem::transmute(GetProcAddress(dll, c"nvmlShutdown".as_ptr().cast())?);
        let device: unsafe extern "C" fn(u32, *mut usize) -> i32 = std::mem::transmute(
            GetProcAddress(dll, c"nvmlDeviceGetHandleByIndex_v2".as_ptr().cast())?,
        );
        let mem: unsafe extern "C" fn(usize, *mut u64) -> i32 = std::mem::transmute(
            GetProcAddress(dll, c"nvmlDeviceGetMemoryInfo".as_ptr().cast())?,
        );
        let util: unsafe extern "C" fn(usize, *mut u32) -> i32 = std::mem::transmute(
            GetProcAddress(dll, c"nvmlDeviceGetUtilizationRates".as_ptr().cast())?,
        );
        if init() != 0 {
            return None;
        }
        let mut id = 0;
        let mut m = [0u64; 3];
        let mut g = [0u32; 2];
        let ok = device(0, &mut id) == 0 && mem(id, m.as_mut_ptr()) == 0 && m[0] != 0;
        let load = (ok && util(id, g.as_mut_ptr()) == 0).then_some(g[0]);
        quit();
        ok.then_some((m[2], m[0], load))
    }
}
fn speed(root: &Path) -> Option<String> {
    let mut f = fs::File::open(root.join("painel/basalt.log")).ok()?;
    let n = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(n.saturating_sub(16000))).ok()?;
    let mut data = vec![];
    f.read_to_end(&mut data).ok()?;
    let log = String::from_utf8_lossy(&data);
    let line = log
        .lines()
        .rev()
        .find(|l| l.contains(" done ") && l.contains("t/s"))?;
    let speed = line
        .split("t/s")
        .next()?
        .split_whitespace()
        .last()?
        .parse::<f32>()
        .ok()?;
    Some(format!("{speed:.1} tok/s"))
}
pub(crate) struct ResourceMetrics {
    pub ram: String,
    pub vram: String,
    pub summary: String,
}

fn memory_slot(label: &str, used: u64, total: u64) -> String {
    if total == 0 {
        return format!("{label} —");
    }
    const GIB: f64 = 1_073_741_824.0;
    let used = format!("{:.1}", used as f64 / GIB).replace('.', ",");
    format!("{label} {used}/{:.0}G", total as f64 / GIB)
}

pub(crate) fn metrics(root: &Path) -> ResourceMetrics {
    let mut m = Ram {
        size: size_of::<Ram>() as u32,
        ..Default::default()
    };
    let ram = if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
        memory_slot("RAM", m.total.saturating_sub(m.free), m.total)
    } else {
        "RAM —".into()
    };
    let (used, total, load) = gpu().unwrap_or_default();
    let vram = memory_slot("VRAM", used, total);
    let gpu = load.map_or_else(|| "GPU —".into(), |value| format!("GPU {value}%"));
    let summary = format!(
        "{ram} · {vram} · {gpu} · Última: {}",
        speed(root).unwrap_or_else(|| "—".into())
    );
    ResourceMetrics { ram, vram, summary }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_is_bounded_and_unchanged_notes_are_preserved() {
        let root = std::env::temp_dir().join(format!("bobo-note-{}", stamp()));
        fs::create_dir_all(root.join("memorias")).unwrap();
        let path = memory(&root, &root);
        let note = format!("\u{feff}{} legado", "🦀".repeat(2000));
        fs::write(&path, &note).unwrap();
        let prompt = read_memory(&root, &root).unwrap();
        assert_eq!(prompt, "🦀".repeat(2000));
        let full = editable_memory(&root, &root).unwrap();
        assert!(full.ends_with("legado"));
        save_memory(&root, &root, &full, &full).unwrap();
        assert_eq!(context::learn(&root, &root, "Prefiro Python").unwrap(), 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), note);
        assert!(save_memory(&root, &root, "stale", "new").is_err());
        assert!(save_memory(&root, &root, &full, &"a".repeat(2001)).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), note);
        fs::hard_link(&path, root.join("alias")).unwrap();
        assert!(read_memory(&root, &root).is_err());
        assert!(context::learn(&root, &root, "Prefiro Python").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn project_notes_round_trip() {
        let d = std::env::temp_dir().join(format!("bobo-{}", stamp()));
        let path = memory(&d, Path::new("project-a"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        atomic(&path, b"Rust").unwrap();
        assert_eq!(
            fs::read_to_string(memory(&d, Path::new("project-a"))).unwrap(),
            "Rust"
        );
        assert!(!memory(&d, Path::new("project-b")).exists());
        fs::remove_file(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
        fs::remove_dir(d).unwrap();
    }
    #[test]
    fn code_facts_survive() {
        let mut h = vec![
            r#"Nunca altere "D:\Meu Projeto\src\lib.rs" sem testes. Veja Cargo.toml e src/app.rs."#
                .to_string(),
            "Ferramenta: edit_file: sucesso\nFerramenta: run_command: erro".into(),
        ];
        h.extend(vec!["rotina".into(); 20]);
        let one = compact(&h, h.len());
        let two = compact(&[crate::long::SUMMARY.into(), one], 2);
        assert!(!two.contains(crate::long::SUMMARY));
        assert!(two.contains("Objetivo inicial: Nunca altere"));
        let top = two.split("Objetivo inicial:").next().unwrap();
        for fact in [
            r"D:\Meu Projeto\src\lib.rs",
            "src/app.rs",
            "Cargo.toml",
            "Nunca altere",
            "sem testes",
            "edit_file: sucesso",
            "run_command: erro",
        ] {
            assert!(top.contains(fact), "{fact} ausente em {top}");
        }
    }
    #[test]
    fn repeated_summary_keeps_first_goal_and_does_not_duplicate_short_excerpts() {
        let short = "ab".repeat(90);
        let one = compact(
            &["Migrar o serviço\ncom segurança".into(), short.clone()],
            2,
        );
        assert!(one.ends_with(&format!("Resposta: {short}\n")));
        let two = compact(
            &[
                crate::long::SUMMARY.into(),
                one,
                "Use o Cargo.lock".into(),
                "OK".into(),
            ],
            4,
        );
        assert!(two.contains("Objetivo inicial: Migrar o serviço\ncom segurança"));
        assert!(two.contains("Regra: Use o Cargo.lock"));
        assert!(!two.contains(crate::long::SUMMARY));
        assert_eq!(two.matches(FACTS).count(), 1);
    }
    #[test]
    fn profiles() {
        assert!(profile("Máximo").0 > profile("Equilibrado").0);
        assert!(profile("Econômico").1 < profile("Equilibrado").1);
    }
    #[test]
    fn context() {
        let h = vec!["oi".repeat(5000); 20];
        assert!(compact(&h, 20).len() < 3500);
        assert_ne!(
            memory(Path::new("."), Path::new("A")),
            memory(Path::new("."), Path::new("B"))
        );
    }
    #[test]
    fn monitor() {
        let v = metrics(Path::new("fixture-metrics"));
        println!("{}", v.summary);
        assert!(v.ram.starts_with("RAM") && v.vram.starts_with("VRAM"));
        assert!(v.summary.contains(&v.ram) && v.summary.contains(&v.vram));
    }
}

const MAX_REASONING: usize = 8 * 1024;

pub(crate) fn usage_tokens(response: &Value) -> Option<u64> {
    response["usage"]["completion_tokens"]
        .as_u64()
        .or_else(|| response["timings"]["predicted_n"].as_u64())
        .filter(|n| (1..=8_000_000).contains(n))
}

pub(crate) fn reply_telemetry(
    reported: Option<u64>,
    text: &str,
    generated_elapsed: Duration,
    turn_elapsed: Duration,
    reasoning_span: Option<Duration>,
) -> history::TurnTelemetry {
    fn ms(value: Duration) -> u64 {
        value.as_millis().min(u64::MAX as u128) as u64
    }
    let generation_ms = ms(generated_elapsed);
    history::TurnTelemetry {
        tokens: reported.unwrap_or_else(|| (text.chars().count() as u64).div_ceil(4)),
        elapsed_ms: ms(turn_elapsed).max(generation_ms),
        generation_ms,
        estimated: reported.is_none(),
        reasoning_ms: reasoning_span
            .map(ms)
            .filter(|&n| n > 0 && n <= generation_ms),
    }
}

pub(crate) fn local_reasoning(value: &Value) -> Option<&str> {
    ["reasoning_content", "reasoning_text", "reasoning"]
        .into_iter()
        .find_map(|key| value[key].as_str().filter(|s| !s.is_empty()))
}

pub(crate) fn push_reasoning(buffer: &mut String, fragment: &str) {
    for ch in fragment.chars() {
        if buffer.len() + ch.len_utf8() > MAX_REASONING {
            break;
        }
        if !ch.is_control() || matches!(ch, '\n' | '\t') {
            buffer.push(ch);
        }
    }
}

// Leading model-local think blocks never enter the transcript or later prompts.
// Treat a not-yet-complete opening fence as pending during SSE streaming.
const THINK_OPEN: &str = "<think>";

pub(crate) fn separate_reasoning(content: &str) -> (Option<&str>, &str) {
    const CLOSE: &str = "</think>";
    let candidate = content.trim_start();
    if let Some(rest) = candidate.strip_prefix(THINK_OPEN) {
        if let Some((thought, answer)) = rest.split_once(CLOSE) {
            (Some(thought), answer.trim_start_matches(['\r', '\n']))
        } else {
            (Some(rest), "")
        }
    } else {
        (None, content)
    }
}

pub(crate) fn streamed_answer(content: &str) -> &str {
    let text = content.trim_start();
    if !text.is_empty() && THINK_OPEN.starts_with(text) {
        ""
    } else {
        separate_reasoning(content).1
    }
}

#[cfg(test)]
mod reply_telemetry_tests {
    use super::*;

    #[test]
    fn distinguish_observed_usage_and_estimates() {
        let actual = usage_tokens(&json!({"usage": {"completion_tokens": 80}}));
        let elapsed = Duration::from_secs(4);
        let generation = Duration::from_secs(2);
        let proof = reply_telemetry(actual, "arbitrary", generation, elapsed, None);
        assert_eq!(
            (proof.tokens, proof.elapsed_ms, proof.generation_ms),
            (80, 4000, 2000)
        );
        assert!(!proof.estimated);
        let approximation = reply_telemetry(None, "\u{1f680}abc", generation, elapsed, None);
        assert_eq!(approximation.tokens, 1);
        assert!(approximation.estimated);
        assert!(usage_tokens(&json!({"usage": {"completion_tokens":0}})).is_none());
    }

    #[test]
    fn preserves_visible_text_and_bounds_local_reasoning() {
        assert_eq!(
            separate_reasoning("<think>rascunho"),
            (Some("rascunho"), "")
        );
        assert_eq!(separate_reasoning("<thi"), (None, "<thi"));
        assert_eq!(streamed_answer("<thi"), "");
        assert_eq!(
            streamed_answer("codigo com <think> literal"),
            "codigo com <think> literal"
        );
        assert_eq!(
            separate_reasoning(" <think>x</think>\nTexto"),
            (Some("x"), "Texto")
        );
        assert_eq!(
            separate_reasoning("Texto <think>literal"),
            (None, "Texto <think>literal")
        );
        let mut text = String::new();
        push_reasoning(&mut text, &"\u{1f680}".repeat(MAX_REASONING));
        assert_eq!(text.len(), MAX_REASONING);
        push_reasoning(&mut text, "fora");
        assert!(!text.contains("fora"));
    }
}
