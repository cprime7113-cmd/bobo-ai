use super::*;
use serde_json::json;

fn config() -> Value {
    json!({"version":2,"server":{"port":8090,"lazy":true},"engine":{"resident-experts":true,"vram-reserve-mib":1024},
        "models":[{"alias":"unbound","model":"example.basalt","max-context":131072,"kv":"nvfp4","gpu":0,"vision":"dynamic"}]})
}
fn model() -> Model {
    Model::read(&config()).unwrap()
}
fn current() -> Choice {
    Choice {
        ctx: 131072,
        kv: "nvfp4".into(),
    }
}
fn plan() -> Value {
    json!({"error":"","model":"fixture","visible_count":1,"max_context":131072,"cards":[{"smi":0,"visible":0,"name":"test gpu"}],"kv":{"supported":["nvfp4","int8"],"experimental":[]},
       "memory":{"kv":"nvfp4","context":131072,"verdict":"ram",
         "host":{"available": 20480*MIB,"total":19456*MIB},
         "cards":[{"device":0,"visible":0,"role":"main","free":10240*MIB,"used":9216*MIB,
            "total":12288*MIB,"reclaimed":0,"reserve":1024*MIB,"kv":{"bytes":96*MIB,"full":985*MIB}}],
         "largest_context":{"nvfp4":{"starts":131072,"fits":0},"int8":{"starts":131072,"fits":0}}}})
}
fn evaluate(p: &Value) -> Result<Assessment> {
    assess(p, &model(), &current())
}

#[test]
fn ram_is_a_supported_split_not_failure() {
    let a = evaluate(&plan()).unwrap();
    assert!(a.possible && a.message.contains("na RAM"));
    let m = a.meters.unwrap();
    assert!(m.caption.contains("início 96 MiB, cheio 985 MiB"));
}
#[test]
fn low_host_ram_is_not_offset_by_spare_vram() {
    let mut v = plan();
    v["memory"]["host"]["available"] = json!(20480 * MIB - 1);
    v["memory"]["cards"][0]["free"] = json!(12288 * MIB);
    let a = evaluate(&v).unwrap();
    assert!(!a.possible && a.message.contains("1 MiB de RAM"));
}
#[test]
fn vram_reserve_and_kv_are_counted_once() {
    let mut p = plan();
    p["memory"]["verdict"] = json!("fits");
    p["memory"]["largest_context"]["nvfp4"]["fits"] = json!(131072);
    assert!(evaluate(&p).unwrap().possible);
    p["memory"]["cards"][0]["used"] = json!(9216 * MIB + 1);
    let a = evaluate(&p).unwrap();
    assert!(!a.possible && a.message.contains("1 MiB de VRAM"));
}
#[test]
fn positive_verdict_requires_consistent_native_limits() {
    for (verdict, limits) in [
        ("ram", Value::Null),
        ("ram", json!({"starts": true, "fits": 0})),
        ("ram", json!({"starts": 131072})),
        ("ram", json!({"starts": 0, "fits": 0})),
        ("ram", json!({"starts": 65536, "fits": 0})),
        ("fits", json!({"starts": 131072, "fits": 0})),
        ("fits", json!({"starts": 65536, "fits": 131072})),
    ] {
        let mut p = plan();
        p["memory"]["verdict"] = json!(verdict);
        p["memory"]["largest_context"]["nvfp4"] = limits;
        assert!(evaluate(&p).is_err(), "{verdict}: {p}");
    }
}

#[test]
fn both_shortfalls_visible() {
    let mut p = plan();
    p["memory"]["host"]["available"] = json!(20472 * MIB);
    p["memory"]["cards"][0]["free"] = json!(10238 * MIB);
    assert!(
        evaluate(&p)
            .unwrap()
            .message
            .contains("8 MiB de RAM e 2 MiB de VRAM")
    );
}
#[test]
fn unsupported_or_malformed_memories_cannot_be_green() {
    for field in [
        "/memory",
        "/model",
        "/visible_count",
        "/cards/0/name",
        "/memory/cards/0/kv/full",
        "/memory/cards/0/reserve",
        "/memory/host/available",
        "/memory/host/total",
        "/memory/context",
        "/memory/kv",
        "/memory/verdict",
        "/error",
        "/max_context",
        "/cards/0/smi",
    ] {
        let mut p = plan();
        *p.pointer_mut(field).unwrap() = Value::Null;
        assert!(evaluate(&p).is_err(), "{field}");
    }
}
#[test]
fn reject_wrong_device_reclaim_and_overflow() {
    for (field, bad) in [
        ("/visible_count", 2),
        ("/memory/host/total", 0),
        ("/memory/cards/0/reclaimed", 1),
        ("/memory/host/total", u64::MAX),
        ("/memory/cards/0/used", u64::MAX),
        ("/cards/0/smi", 1),
        ("/memory/cards/0/reserve", 0),
        ("/memory/cards/0/free", 15000 * MIB),
    ] {
        let mut p = plan();
        *p.pointer_mut(field).unwrap() = json!(bad);
        assert!(evaluate(&p).is_err(), "{field}");
    }
}
#[test]
fn missing_and_malformed_experimental_classification_are_unavailable() {
    for invalid in [Value::Null, json!({}), json!([null]), json!(["nvfp4"])] {
        let mut p = plan();
        p["kv"]["experimental"] = invalid;
        assert!(evaluate(&p).is_err());
    }
    let mut p = plan();
    p["memory"]["verdict"] = json!("no");
    let mut reached_int8 = false;
    let advice = choose(&current(), |choice| {
        let mut p = p.clone();
        if choice.kv == "int8" {
            reached_int8 = true;
            p["kv"]["experimental"] = json!(["int8"]);
            p["memory"]["verdict"] = json!("ram");
            p["memory"]["kv"] = json!("int8");
        }
        p["max_context"] = json!(choice.ctx);
        p["memory"]["context"] = json!(choice.ctx);
        assess(&p, &model(), choice)
    }).unwrap();
    assert!(reached_int8 && advice.alternative.is_none());
}

#[test]
fn single_gpu_and_known_options_only() {
    for (field, bad) in [
        ("/models/0/gpu", json!([0, 1])),
        ("/models/0/alias", json!("other")),
        ("/models/0/alias", Value::Null),
        ("/models/0/vision", json!("other")),
        ("/engine/resident-experts", json!(false)),
    ] {
        let mut v = config();
        *v.pointer_mut(field).unwrap() = bad;
        assert!(Model::read(&v).is_err());
    }
    let mut v = config();
    v["engine"]["unrecognized-flag"] = json!("test");
    assert!(Model::read(&v).is_err());
    let mut v = config();
    v["models"].as_array_mut().unwrap().push(json!({}));
    assert!(Model::read(&v).is_err());
}
#[test]
fn unsafe_model_names_are_rejected() {
    for path in [
        "../x.basalt",
        "C:\\other.basalt",
        "data.basalt:flag",
        "--help.basalt",
        "dir\\x.basalt",
        ".hidden.basalt",
        "x.gguf",
    ] {
        let mut v = config();
        v["models"][0]["model"] = json!(path);
        assert!(Model::read(&v).is_err());
    }
}
#[test]
fn only_explicit_plan_arguments() {
    let c = model().command(Path::new("C:/fixture"), &current());
    let args = c
        .get_args()
        .map(|s| s.to_string_lossy())
        .collect::<Vec<_>>();
    assert_eq!(args[0], "--gpu-plan");
    assert!(args.iter().any(|s| s == "--vision"));
    assert!(!args.iter().any(|s| matches!(
        s.as_ref(),
        "serve" | "--config" | "--tokens" | "--plan-reclaim-mib"
    )));
}
#[test]
fn no_unnecessary_second_probe() {
    let mut n = 0;
    let a = choose(&current(), |_| {
        n += 1;
        evaluate(&plan())
    })
    .unwrap();
    assert_eq!(n, 1);
    assert!(a.alternative.is_none());
}
#[test]
fn largest_context_is_only_a_hint() {
    let mut p = plan();
    p["memory"]["largest_context"]["nvfp4"]["starts"] = json!(98304 - 1024);
    p["memory"]["verdict"] = json!("no");
    let mut calls = vec![];
    let a = choose(&current(), |c| {
        calls.push(c.clone());
        if c.kv == "int8" {
            return Err(UNAVAILABLE.into());
        }
        let mut q = p.clone();
        if c.ctx == 65536 {
            q["max_context"] = json!(65536);
            q["memory"]["context"] = json!(65536);
            q["memory"]["verdict"] = json!("ram");
        }
        assess(&q, &model(), c)
    })
    .unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[1].ctx, 131072);
    assert_eq!(calls[1].kv, "int8");
    assert_eq!(
        a.alternative,
        Some(Choice {
            ctx: 65536,
            kv: "nvfp4".into()
        })
    );
}
#[test]
fn no_offer_if_all_probes_refused() {
    let mut p = plan();
    p["memory"]["verdict"] = json!("no");
    let a = choose(&current(), |_| evaluate(&p)).unwrap();
    assert!(a.alternative.is_none());
}
#[test]
fn never_increase_context_or_offer_experimental() {
    let mut p = plan();
    p["kv"]["experimental"] = json!(["int8"]);
    let options = alternatives(
        &p,
        &Choice {
            ctx: 32768,
            kv: "nvfp4".into(),
        },
    );
    assert_eq!(
        options,
        vec![Choice {
            ctx: 16384,
            kv: "nvfp4".into()
        }]
    );
}
#[test]
fn cancellation_and_timeout_prevent_spawn() {
    let mut cmd = Command::new("no-such-tool");
    for (cancel, age) in [(true, Duration::ZERO), (false, TIMEOUT)] {
        let e = run(&mut cmd, &AtomicBool::new(cancel), Instant::now() - age).unwrap_err();
        assert_eq!(e.to_string(), UNAVAILABLE);
    }
}

#[cfg(feature = "qa")]
#[test]
#[ignore = "isolated software renderer with explicitly selected local Basalt dry run"]
fn local_budget_offscreen() -> Result<()> {
    use slint::{
        LogicalSize,
        platform::{
            EventLoopProxy, Platform, WindowAdapter, WindowEvent, set_platform,
            software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        },
    };
    use std::{rc::Rc, sync::mpsc};
    type Callback = Box<dyn FnOnce() + Send>;
    #[derive(Clone)]
    struct Proxy(mpsc::Sender<Callback>);
    impl Platform for Proxy {
        fn create_window_adapter(
            &self,
        ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }
        fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
            Some(Box::new(self.clone()))
        }
    }
    impl EventLoopProxy for Proxy {
        fn quit_event_loop(&self) -> std::result::Result<(), slint::EventLoopError> {
            Ok(())
        }
        fn invoke_from_event_loop(
            &self,
            event: Callback,
        ) -> std::result::Result<(), slint::EventLoopError> {
            self.0
                .send(event)
                .map_err(|_| slint::EventLoopError::EventLoopTerminated)
        }
    }
    let work = std::env::current_dir()?;
    assert!(work.ends_with("test-profile"));
    let base =
        PathBuf::from(std::env::var_os("BOBO_MEMORY_QA_ROOT").ok_or("Provide local QA root")?);
    let before = std::fs::read(super::super::config(&base))?;
    let config = serde_json::from_slice(before.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&before))?;
    let model = Model::read(&config)?;
    let (_root, _pins) = pin_managed_installation(&base)?;
    let _weights = pin_managed_file(&home(&base).join(&model.file))?;
    for (ctx, kv) in [(65536, "nvfp4"), (65536, "int8"), (131072, "nvfp4"), (131072, "int8")] {
        let choice = Choice { ctx, kv: kv.into() };
        let plan = run(&mut model.command(&base, &choice), &AtomicBool::new(false), Instant::now())?;
        let summary = assess(&plan, &model, &choice)?;
        let memory = &plan["memory"];
        let card = &memory["cards"][0];
        println!("B4-PLAN {}", json!({
            "context": ctx, "cache": kv, "verdict": memory["verdict"],
            "app_margin": summary.possible, "host": memory["host"],
            "used": card["used"], "free": card["free"], "reserve": card["reserve"],
            "kv_initial": card["kv"]["bytes"], "kv_full": card["kv"]["full"],
            "largest": memory["largest_context"][kv],
            "gpu_index": plan["cards"][0]["smi"],
        }));
    }
    let (tx, rx) = mpsc::channel();
    set_platform(Box::new(Proxy(tx)))?;
    let a = App::new()?;
    let mut state = crate::article_stop_qa::state(base.clone());
    let size = LogicalSize::new(760., 560.);
    a.window().set_size(size);
    a.window().dispatch_event(WindowEvent::Resized { size });
    a.set_busy(false);
    a.set_page(0);
    crate::State::apply_engine_health(&a, &json!({"status":"ok","loaded":true}));
    state.action(&a, "settings")?;
    state.action(&a, "memory-check")?;
    assert!(!a.get_budget_busy() && a.get_budget_note().contains("ocupa memória"));
    crate::State::apply_engine_health(&a, &Value::Null);
    assert_eq!(a.get_page(), 1);
    let choice = Choice::from_ui(&a).unwrap();
    state.action(&a, "memory-check")?;
    assert!(a.get_budget_busy());
    state.action(&a, "memory-reset")?;
    assert!(!a.get_budget_busy());
    rx.recv_timeout(Duration::from_secs(32))?();
    assert!(a.get_budget_note().is_empty());
    slint::platform::update_timers_and_animations();
    let _ = a.window().take_snapshot()?;
    let (actions, queue) = mpsc::channel();
    a.on_action(move |s| {
        let _ = actions.send(s.to_string());
    });
    let position = slint::LogicalPosition::new(179., 329.);
    a.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    let button = slint::platform::PointerEventButton::Left;
    a.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    a.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    let request = queue.try_recv()?;
    assert_eq!(request, "memory-check");
    state.action(&a, &request)?;
    assert!(a.get_budget_busy());
    rx.recv_timeout(Duration::from_secs(32))?();
    assert!(!a.get_budget_busy());
    println!("{} · {} · {}", choice.ctx, choice.kv, a.get_budget_note());
    assert!(a.get_budget_caption().contains("MiB") || a.get_budget_note().contains("recusou"));
    println!(
        "RAM {} · VRAM {} · {}",
        a.get_budget_ram(),
        a.get_budget_vram(),
        a.get_budget_caption()
    );
    assert_eq!(Choice::from_ui(&a).as_ref(), Some(&choice));
    a.set_ctx("65536".into());
    state.action(&a, "memory-reset")?;
    state.action(&a, "memory-check")?;
    a.set_kv("int8".into());
    state.action(&a, "memory-reset")?;
    state.action(&a, "memory-check")?;
    // A late cancelled request must not clear the newer state/result.
    for _ in 0..2 { rx.recv_timeout(Duration::from_secs(32))?(); }
    assert!(!a.get_budget_busy());
    assert_eq!(Choice::from_ui(&a).unwrap().ctx, 65536);
    assert_eq!(Choice::from_ui(&a).unwrap().kv, "int8");
    assert!(!a.get_budget_note().is_empty());
    slint::platform::update_timers_and_animations();
    crate::snapshot(&a, "orcamento.png")?;
    assert!(!a.window().is_visible());
    a.set_ctx("131072".into());
    a.set_kv("nvfp4".into());
    state.action(&a, "memory-reset")?;
    assert_eq!(Choice::from_ui(&a).as_ref(), Some(&choice));
    a.set_budget_ctx("65536".into());
    a.set_budget_kv("int8".into());
    let mut limited = plan();
    limited["memory"]["host"]["available"] = json!((20480 - 620) * MIB);
    let synthetic = evaluate(&limited)?;
    let m = synthetic.meters.unwrap();
    a.set_budget_note(synthetic.message.into());
    a.set_budget_ram(m.ram.into());
    a.set_budget_vram(m.vram.into());
    a.set_budget_ram_share(m.ram_share);
    a.set_budget_vram_share(m.vram_share);
    a.set_budget_caption(m.caption.into());
    slint::platform::update_timers_and_animations();
    crate::snapshot(&a, "alternativa-simulada.png")?;
    let position = slint::LogicalPosition::new(395., 329.);
    a.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    a.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    a.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    assert_eq!(a.get_ctx(), "65536");
    assert_eq!(a.get_kv(), "int8");
    let next = queue.try_recv()?;
    assert_eq!(next, "memory-check");
    state.action(&a, &next)?;
    assert!(a.get_budget_busy());
    state.action(&a, "accept")?;
    assert_eq!(a.get_page(), 1);
    state.action(&a, "reject")?;
    rx.recv_timeout(Duration::from_secs(32))?();
    assert_eq!(a.get_page(), 0);
    assert!(a.get_budget_ram().is_empty());
    assert!(a.get_budget_note().is_empty());
    assert_eq!(std::fs::read(super::super::config(&base))?, before);
    Ok(())
}


#[cfg(feature = "qa")]
#[test]
#[ignore = "child role of the isolated B4 Job fixture; never run by itself"]
fn b4_budget_job_fixture() -> Result<()> {
    use std::os::windows::process::CommandExt;
    let tag = std::env::var_os("BOBO_B4_JOB_FIXTURE").ok_or("fixture path absent")?;
    let dir = PathBuf::from(tag);
    assert!(dir.starts_with(std::env::temp_dir()));
    assert!(dir.join("b4-owned-job").is_file());
    if std::env::var_os("BOBO_B4_JOB_GRANDCHILD").is_some() {
        std::fs::write(dir.join("grandchild.pid"), std::process::id().to_string())?;
        thread::sleep(Duration::from_secs(10));
        return Ok(());
    }
    std::fs::write(dir.join("child.pid"), std::process::id().to_string())?;
    let mut grandchild = Command::new(std::env::current_exe()?)
        .args(["--ignored", "--exact", "engine::memory_budget::tests::b4_budget_job_fixture"])
        .env("BOBO_B4_JOB_GRANDCHILD", "1")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()?;
    let _ = grandchild.wait()?;
    Ok(())
}

#[cfg(feature = "qa")]
#[test]
#[ignore = "actual Windows job startup with two self-owned synthetic processes"]
fn b4_budget_cancel_and_deadline_kill_only_own_job() -> Result<()> {
    use std::os::windows::{io::{FromRawHandle, OwnedHandle, AsRawHandle}, process::CommandExt};
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    }};
    let workspace = std::env::current_dir()?;
    assert!(workspace.ends_with("test-profile"));
    for expiry in [false, true] {
        let dir = std::env::temp_dir().join(format!("b4-budget-job-{}-{expiry}", std::process::id()));
        std::fs::create_dir(&dir)?;
        std::fs::write(dir.join("b4-owned-job"), b"")?;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let mut command = Command::new(std::env::current_exe()?);
        command.args(["--ignored", "--exact", "engine::memory_budget::tests::b4_budget_job_fixture"])
            .env("BOBO_B4_JOB_FIXTURE", &dir)
            .env_remove("BOBO_B4_JOB_GRANDCHILD")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
            .creation_flags(0x0800_0000);
        let wall = Instant::now();
        let start = if expiry { wall - (TIMEOUT - Duration::from_secs(4)) } else { wall };
        let handle = thread::spawn(move || run(&mut command, &worker_stop, start).is_err());
        let see_owned = |name: &str| -> Result<OwnedHandle> {
            while wall.elapsed() < Duration::from_secs(3) {
                if let Ok(text) = std::fs::read_to_string(dir.join(name))
                    && let Ok(pid) = text.parse::<u32>()
                {
                    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
                    if !h.is_null() {
                        return Ok(unsafe { OwnedHandle::from_raw_handle(h) });
                    }
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err("Fixture não registrou processo próprio dentro do limite.".into())
        };
        let child = see_owned("child.pid");
        let descendant = see_owned("grandchild.pid");
        if !expiry || child.is_err() || descendant.is_err() {
            stop.store(true, Ordering::Release);
        }
        assert!(handle.join().map_err(|_| "worker em pânico")?);
        let (child, descendant) = (child?, descendant?);
        for p in [child, descendant] {
            assert_eq!(unsafe { WaitForSingleObject(p.as_raw_handle(), 1000) }, WAIT_OBJECT_0);
        }
        let elapsed = wall.elapsed();
        if expiry { assert!((Duration::from_secs(4)..Duration::from_secs(6)).contains(&elapsed)); }
        else { assert!(elapsed < Duration::from_secs(4)); }
        println!("B4-JOB-control deadline={expiry} elapsed_ms={} child_exited=true descendant_exited=true", elapsed.as_millis());
    }
    Ok(())
}
