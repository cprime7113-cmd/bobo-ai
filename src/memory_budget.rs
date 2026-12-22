//! Read-only, opt-in estimator for the managed Basalt settings dialog.
use super::{Server, home, pin_managed_file, pin_managed_installation};
use crate::{App, Result, windows};
use serde_json::Value;
use slint::ComponentHandle;
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const MIB: u64 = 1 << 20;
const RAM_HEADROOM: u64 = 1024 * MIB;
const MAX_BYTES: u64 = 128 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
const LIFETIME: Duration = Duration::from_secs(15);
const CONTEXTS: [u64; 6] = [8192, 16384, 32768, 65536, 98304, 131072];
const CACHES: [&str; 2] = ["nvfp4", "int8"];
const UNAVAILABLE: &str = "O motor não confirmou um plano compatível. Mantenha os ajustes atuais.";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    ctx: u64,
    kv: String,
}

impl Choice {
    fn from_ui(a: &App) -> Option<Self> {
        let ctx = a.get_ctx().parse().ok()?;
        let kv = a.get_kv().to_string();
        (CONTEXTS.contains(&ctx) && CACHES.contains(&kv.as_str())).then_some(Self { ctx, kv })
    }
}

#[derive(Debug)]
struct Model {
    file: String,
    gpu: u64,
    reserve: u64,
    vision: bool,
}

fn number(v: &Value) -> Result<u64> {
    v.as_u64().ok_or_else(|| UNAVAILABLE.into())
}

fn known_keys(v: &Value, names: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|m| m.keys().all(|k| names.contains(&k.as_str())))
}

impl Model {
    fn read(cfg: &Value) -> Result<Self> {
        let e = &cfg["engine"];
        let m = &cfg["models"][0];
        // Only reproduce settings known to affect the native plan. Never pass arbitrary
        // options or paths from a profile to the child process.
        if cfg["version"] != 2
            || cfg["models"].as_array().map(Vec::len) != Some(1)
            || m["alias"].as_str() != Some("unbound")
            || !known_keys(cfg, &["engine", "server", "models", "version"])
            || !known_keys(e, &["resident-experts", "vram-reserve-mib"])
            || !known_keys(&cfg["server"], &["host", "port", "lazy"])
            || !known_keys(
                m,
                &[
                    "alias",
                    "fit-max-tokens",
                    "gpu",
                    "idle-unload",
                    "kv",
                    "max-context",
                    "model",
                    "script-filter",
                    "vision",
                ],
            )
        {
            return Err(UNAVAILABLE.into());
        }
        let file = m["model"].as_str().ok_or(UNAVAILABLE)?;
        let gpu = number(&m["gpu"])?;
        let reserve = number(&e["vram-reserve-mib"])?;
        let vision = match m["vision"].as_str() {
            Some("dynamic") => true,
            Some("off") => false,
            _ => return Err(UNAVAILABLE.into()),
        };
        if file.contains(['/', '\\', ':'])
            || !file.to_ascii_lowercase().ends_with(".basalt")
            || file.starts_with(['-', '.'])
            || file.chars().any(char::is_control)
            || gpu > 63
            || reserve > 1_048_576
        {
            return Err(UNAVAILABLE.into());
        }
        if e["resident-experts"] != true {
            return Err(UNAVAILABLE.into());
        }
        Ok(Self {
            file: file.into(),
            gpu,
            reserve,
            vision,
        })
    }

    fn command(&self, root: &Path, choice: &Choice) -> Command {
        let mut c = Server::command_at(root);
        c.args(["--gpu-plan", "--model"])
            .arg(home(root).join(&self.file))
            .args([
                "--gpu",
                &self.gpu.to_string(),
                "--serve",
                "--vram-reserve-mib",
                &self.reserve.to_string(),
                "--max-context",
                &choice.ctx.to_string(),
                "--kv",
                &choice.kv,
            ]);
        c.arg("--resident-experts");
        if self.vision {
            c.arg("--vision");
        }
        c.stdout(Stdio::piped()).stderr(Stdio::null());
        c
    }
}

#[derive(Debug)]
struct Meters {
    ram: String,
    vram: String,
    ram_share: f32,
    vram_share: f32,
    caption: String,
}

#[derive(Debug)]
struct Assessment {
    possible: bool,
    meters: Option<Meters>,
    message: String,
    candidates: Vec<Choice>,
}

fn mib(n: u64) -> u64 {
    n.div_ceil(MIB)
}

fn eligible_cache(plan: &Value, kv: &str) -> bool {
    let catalog = &plan["kv"];
    catalog["supported"].as_array().is_some_and(|entries| {
        entries.iter().all(Value::is_string) && entries.iter().any(|value| value == kv)
    }) && catalog["experimental"].as_array().is_some_and(|entries| {
        entries.iter().all(Value::is_string) && !entries.iter().any(|value| value == kv)
    })
}

fn alternatives(plan: &Value, current: &Choice) -> Vec<Choice> {
    let mut options = Vec::new();
    for kv in CACHES {
        let Some(limit) = plan["memory"]["largest_context"][kv]["starts"].as_u64() else {
            continue;
        };
        if !eligible_cache(plan, kv) {
            continue;
        }
        if let Some(ctx) = CONTEXTS
            .into_iter()
            .rev()
            .find(|&n| n <= limit && n <= current.ctx && (n != current.ctx || current.kv != kv))
        {
            options.push(Choice {
                ctx,
                kv: kv.to_owned(),
            });
        }
    }
    // Prefer preserving context, then preserving the selected KV type. The engine must
    // validate each candidate afresh before we display it as an alternative.
    options.sort_by_key(|c| (std::cmp::Reverse(c.ctx), c.kv != current.kv));
    options
}

fn assess(plan: &Value, model: &Model, choice: &Choice) -> Result<Assessment> {
    let mem = &plan["memory"];
    let named = |value: &Value| value.as_str().is_some_and(|name| !name.trim().is_empty());
    if plan["error"] != ""
        || !named(&plan["model"])
        || plan["visible_count"] != 1
        || plan["cards"].as_array().map(Vec::len) != Some(1)
        || !named(&plan["cards"][0]["name"])
        || plan["cards"][0]["smi"] != model.gpu
        || plan["cards"][0]["visible"] != 0
        || plan["max_context"] != choice.ctx
        || mem["context"] != choice.ctx
        || mem["kv"] != choice.kv
        || !eligible_cache(plan, &choice.kv)
    {
        return Err(UNAVAILABLE.into());
    }
    let verdict = mem["verdict"].as_str().ok_or(UNAVAILABLE)?;
    let candidates = alternatives(plan, choice);
    if verdict == "no" {
        return Ok(Assessment {
            possible: false,
            meters: None,
            message: "O motor recusou esse contexto e cache na memória livre agora.".into(),
            candidates,
        });
    }
    if !matches!(verdict, "ram" | "fits") {
        return Err(UNAVAILABLE.into());
    }
    // Native limits are in steps of 1024; every context offered by this UI is aligned.
    // ram can legitimately have no context fitting wholly on the GPU.
    let range = &mem["largest_context"][choice.kv.as_str()];
    let starts = number(&range["starts"])?;
    let fits = number(&range["fits"])?;
    if starts < choice.ctx || fits > starts || (verdict == "fits" && fits < choice.ctx) {
        return Err(UNAVAILABLE.into());
    }
    let card = &mem["cards"][0];
    if mem["cards"].as_array().map(Vec::len) != Some(1)
        || card["role"] != "main"
        || card["device"] != 0
        || card["visible"] != 0
        || card["reclaimed"] != 0
    {
        return Err(UNAVAILABLE.into());
    }
    let ram = number(&mem["host"]["total"])?;
    let available = number(&mem["host"]["available"])?;
    let free = number(&card["free"])?;
    let total = number(&card["total"])?;
    let used = number(&card["used"])?;
    let reserve = number(&card["reserve"])?;
    let kv_initial = number(&card["kv"]["bytes"])?;
    let kv_full = number(&card["kv"]["full"])?;
    if total == 0
        || (verdict == "ram" && ram == 0)
        || free > total
        || used == 0
        || reserve < model.reserve.checked_mul(MIB).ok_or(UNAVAILABLE)?
        || reserve > total
        || available == 0
        || kv_initial > used
        || kv_full < kv_initial
    {
        return Err(UNAVAILABLE.into());
    }
    let missing_ram = ram
        .checked_add(RAM_HEADROOM)
        .ok_or(UNAVAILABLE)?
        .saturating_sub(available);
    let missing_card = used
        .checked_add(reserve)
        .ok_or(UNAVAILABLE)?
        .saturating_sub(free);
    let possible = missing_ram == 0 && missing_card == 0;
    let status = if !possible {
        let mut gaps = vec![];
        if missing_ram > 0 {
            gaps.push(format!("{} MiB de RAM", mib(missing_ram)))
        }
        if missing_card > 0 {
            gaps.push(format!("{} MiB de VRAM", mib(missing_card)))
        }
        format!("Faltam {} para a margem.", gaps.join(" e "))
    } else if verdict == "ram" {
        "O modelo deve iniciar com parte dos pesos na RAM.".to_owned()
    } else {
        "O modelo deve iniciar com todos os especialistas na GPU.".to_owned()
    };
    let amounts = |required: u64, free: u64| {
        let gib = 1024.0 * MIB as f64;
        format!(
            "{:.2} de {:.2} GiB livres",
            required as f64 / gib,
            free as f64 / gib
        )
        .replace('.', ",")
    };
    let meters = Meters {
        ram: amounts(ram, available),
        vram: amounts(used, free),
        ram_share: (ram as f64 / available as f64).min(1.0) as f32,
        vram_share: (used as f64 / free.max(1) as f64).min(1.0) as f32,
        caption: format!(
            "Reservas: RAM 1 GiB, VRAM {} MiB · Cache KV: início {} MiB, cheio {} MiB",
            mib(reserve),
            mib(kv_initial),
            mib(kv_full)
        ),
    };
    Ok(Assessment {
        possible,
        message: status,
        meters: Some(meters),
        candidates,
    })
}

#[derive(Debug)]
struct Advice {
    message: String,
    meters: Option<Meters>,
    alternative: Option<Choice>,
}

fn choose(
    current: &Choice,
    mut evaluate: impl FnMut(&Choice) -> Result<Assessment>,
) -> Result<Advice> {
    let first = evaluate(current)?;
    if !first.possible {
        for next in first.candidates {
            if let Ok(a) = evaluate(&next)
                && a.possible
            {
                return Ok(Advice {
                    message: first.message,
                    meters: first.meters,
                    alternative: Some(next),
                });
            }
        }
    }
    Ok(Advice {
        message: first.message,
        meters: first.meters,
        alternative: None,
    })
}

fn run(cmd: &mut Command, stop: &AtomicBool, start: Instant) -> Result<Value> {
    let expired = || stop.load(Ordering::Acquire) || start.elapsed() >= TIMEOUT;
    if expired() {
        return Err(UNAVAILABLE.into());
    }
    let (mut child, job) = windows::spawn_job_checked(cmd, || {
        if expired() {
            Err(std::io::Error::other("cancelado"))
        } else {
            Ok(())
        }
    })?;
    let stream = child.stdout.take().ok_or(UNAVAILABLE)?;
    let reader = thread::Builder::new()
        .name("budget-output".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            stream.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
            Ok::<_, std::io::Error>(bytes)
        })?;
    let status = loop {
        if expired() {
            break None;
        }
        if let Some(s) = child.try_wait()? {
            break Some(s);
        }
        thread::sleep(Duration::from_millis(30));
    };
    drop(job);
    child.wait()?;
    let bytes = reader.join().map_err(|_| UNAVAILABLE)??;
    if expired() || !status.is_some_and(|s| s.success()) || bytes.len() as u64 > MAX_BYTES {
        return Err(UNAVAILABLE.into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn inspect(root: &Path, choice: &Choice, stop: &AtomicBool) -> Result<Advice> {
    let start = Instant::now();
    let (root, _pins) = pin_managed_installation(root)?;
    let mut bytes = Vec::new();
    pin_managed_file(&super::config(&root))?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(UNAVAILABLE.into());
    }
    let cfg: Value =
        serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))?;
    let model = Model::read(&cfg)?;
    let file = crate::chat::safe(&root, &format!("unbound-basalt-1.4/{}", model.file))?;
    let _weights = pin_managed_file(&file)?;
    let result = choose(choice, |c| {
        let raw = run(&mut model.command(&root, c), stop, start)?;
        assess(&raw, &model, c)
    })?;
    if start.elapsed() >= TIMEOUT || stop.load(Ordering::Acquire) {
        return Err(UNAVAILABLE.into());
    }
    Ok(result)
}

// Independent of the generation worker: never send a prompt or write a setting here.
#[derive(Default)]
pub(crate) struct Controller {
    token: Option<Arc<AtomicBool>>,
}

impl Drop for Controller {
    fn drop(&mut self) {
        if let Some(t) = self.token.take() {
            t.store(true, Ordering::Release)
        }
    }
}

fn clear(a: &App) {
    a.set_budget_ram("".into());
    a.set_budget_vram("".into());
    a.set_budget_caption("".into());
    a.set_budget_ram_share(0.);
    a.set_budget_vram_share(0.);
    a.set_budget_note("".into());
    a.set_budget_busy(false);
    a.set_budget_ctx("".into());
    a.set_budget_kv("".into());
}
impl Controller {
    pub(crate) fn reset(&mut self, a: &App) {
        if let Some(t) = self.token.take() {
            t.store(true, Ordering::Release)
        }
        clear(a);
    }

    pub(crate) fn start(&mut self, a: &App, root: PathBuf) {
        if a.get_budget_busy() {
            return;
        }
        self.reset(a);
        let Some(choice) = Choice::from_ui(a) else {
            a.set_budget_note(UNAVAILABLE.into());
            return;
        };
        if a.get_loaded() || a.get_model_starting() {
            a.set_budget_note(
                "O modelo já ocupa memória. Consulte com o modelo descarregado.".into(),
            );
            return;
        }
        let token = Arc::new(AtomicBool::new(false));
        self.token = Some(token.clone());
        let ui = a.as_weak();
        a.set_budget_busy(true);
        a.set_budget_note("Calculando com o Basalt local, sem carregar os pesos…".into());
        let spawned = thread::Builder::new()
            .name("memory-budget".into())
            .spawn(move || {
                let result = inspect(&root, &choice, &token);
                let measured = Instant::now();
                let _ = ui.upgrade_in_event_loop(move |a| {
                    if token.load(Ordering::Acquire) {
                        return;
                    }
                    clear(&a);
                    if a.get_page() != 1
                        || a.get_loaded()
                        || a.get_model_starting()
                        || Choice::from_ui(&a).as_ref() != Some(&choice)
                        || measured.elapsed() >= LIFETIME
                    {
                        return;
                    }
                    let Ok(advice) = result else {
                        a.set_budget_note(UNAVAILABLE.into());
                        return;
                    };
                    a.set_budget_note(advice.message.into());
                    if let Some(m) = advice.meters {
                        a.set_budget_ram(m.ram.into());
                        a.set_budget_vram(m.vram.into());
                        a.set_budget_ram_share(m.ram_share);
                        a.set_budget_vram_share(m.vram_share);
                        a.set_budget_caption(m.caption.into());
                    }
                    if let Some(s) = advice.alternative {
                        a.set_budget_ctx(s.ctx.to_string().into());
                        a.set_budget_kv(s.kv.into());
                    }
                    let again = a.as_weak();
                    slint::Timer::single_shot(
                        LIFETIME.saturating_sub(measured.elapsed()),
                        move || {
                            if !token.load(Ordering::Acquire)
                                && let Some(a) = again.upgrade()
                            {
                                clear(&a);
                            }
                        },
                    );
                });
            });
        if spawned.is_err() {
            self.reset(a);
            a.set_budget_note(UNAVAILABLE.into())
        }
    }
}

#[cfg(test)]
#[path = "memory_budget_tests.rs"]
mod tests;
