//! Independent Sprint 16 gates through the real Chat loop and task store.
#[path = "wire.rs"]
pub(crate) mod wire;

use crate::{
    Event, Result, checkpoint, history,
    task::{Budget, Outcome, Phase, Task},
    task_store,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, sync::mpsc, thread};
use wire::{Fixture, Mock, Step, call, calls, reply, step, text};

const THREAD: &str = "s16-independent-qa";
const ROOT: &str = "loja-fixture";
const FILE: &str = "index.html";
const FINAL: &str = "loja-fixture/index.html";
const FIRST: &str = r#"<!doctype html><html lang="pt-BR"><head><meta charset="utf-8"><title>Loja Pinhão</title></head><body><main>"#;
const LAST: &str = r#"<h1>Loja Pinhão</h1><p>Selecione um produto.</p><button id="ver" type="button">Ver catálogo</button><ul id="cat" hidden><li>Caderno</li></ul></main><script>document.getElementById('ver').addEventListener('click',()=>{document.getElementById('cat').hidden=false;});</script></body></html>"#;

fn make_task(fixture: &Fixture, max_steps: u32) -> Result<Task> {
    register(fixture, wire::SITE_REQUEST, max_steps)
}

fn register(fixture: &Fixture, objective: &str, max_steps: u32) -> Result<Task> {
    let task = Task::new(
        checkpoint::conversation_key("s16-synthetic-task"),
        checkpoint::conversation_key(THREAD),
        fixture.project.clone(),
        objective.into(),
        Budget {
            max_steps,
            ..Budget::default()
        },
    )?;
    let histories = fixture.install.join("historico");
    fs::create_dir(&histories)?;
    let path = histories.join(format!("{THREAD}.json"));
    history::save(
        &fixture.install,
        &path,
        None,
        &serde_json::to_vec(&json!({
            "messages":[{"role":"user","content":objective}],
            "workspace_dir":fixture.project,
        }))?,
    )?;
    task_store::register(&fixture.install, &task, &path)?;
    Ok(task)
}

fn stored(fixture: &Fixture) -> Result<task_store::SavedTask> {
    task_store::load_latest(&fixture.install, &checkpoint::conversation_key(THREAD))?
        .ok_or_else(|| "s16 task was not journaled".into())
}

fn plan() -> Value {
    calls(
        "tool_calls",
        vec![call(
            "plan",
            "task_plan",
            json!({
                "assumptions":["Catálogo de exemplo; sem pagamento real."],
                "deliverables":[FILE],
                "constraints":["Somente pasta de trabalho; operação offline."],
                "acceptance":["HTML abre e inclui controle de catálogo."],
                "next_step":"Criar a pasta e publicar o HTML em blocos."
            }),
        )],
    )
}
fn action(id: &str, name: &str, args: Value) -> Value {
    calls("tool_calls", vec![call(id, name, args)])
}
fn html() -> String {
    format!("{FIRST}{LAST}")
}
fn digest() -> String {
    format!("{:x}", Sha256::digest(html().as_bytes()))
}

fn document_steps(f: &Fixture) -> Vec<Step> {
    let project = f.project.clone();
    let final_path = project.join(FINAL);
    let for_begin = final_path.clone();
    let for_first = final_path.clone();
    let for_second = final_path.clone();
    vec![
        reply(action("start", "start_project", json!({"name": ROOT}))),
        step(move |req| {
            assert!(project.join(ROOT).is_dir());
            assert!(!for_begin.exists());
            assert!(tool_result(req, "start").contains(ROOT));
            Ok(action(
                "begin",
                "write_begin",
                json!({"path":FILE,"expected_bytes":html().len()}),
            ))
        }),
        step(move |req| {
            assert!(!for_first.exists());
            assert!(!tool_result(req, "begin").is_empty());
            Ok(action(
                "block-one",
                "write_chunk",
                json!({"path":FILE,"offset":0,"text":FIRST}),
            ))
        }),
        step(move |req| {
            assert!(
                !for_second.exists(),
                "first chunk was published prematurely"
            );
            assert!(!tool_result(req, "block-one").is_empty());
            Ok(action(
                "block-two",
                "write_chunk",
                json!({"path":FILE,"offset":FIRST.len(),"text":LAST}),
            ))
        }),
        step(move |req| {
            assert!(
                !final_path.exists(),
                "complete chunks must wait for approved atomic publish"
            );
            assert!(!tool_result(req, "block-two").is_empty());
            Ok(action(
                "publish",
                "write_finish",
                json!({"path":FILE,"bytes":html().len(),"sha256":digest()}),
            ))
        }),
    ]
}

fn verify() -> Value {
    action(
        "verify",
        "verify_project",
        json!({"paths":[FILE], "kind":"html"}),
    )
}

fn tool_result<'a>(req: &'a Value, id: &str) -> &'a str {
    req["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .find(|m| m["role"] == "tool" && m["tool_call_id"] == id)
        .and_then(|m| m["content"].as_str())
        .unwrap_or("")
}

fn expect_feedback(req: &Value, key: &str, code: &str) {
    let found = req["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .any(|m| {
            m["role"] == "user"
                && m["content"]
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .is_some_and(|status| status[key] == code)
        });
    assert!(
        found,
        "corrective wire response needs structured {key}={code}"
    );
}

#[derive(Default)]
struct Trace {
    starts: usize,
    publishes: usize,
    denied: Vec<String>,
    states: Vec<Phase>,
    chunks: usize,
    tools: Vec<String>,
}
fn reviews(
    events: mpsc::Receiver<Event>,
    permit_fixture_writes: bool,
) -> thread::JoinHandle<Trace> {
    thread::spawn(move || {
        let mut trace = Trace::default();
        for e in events {
            match e {
                Event::TaskUpdate(task) => trace.states.push(task.phase),
                Event::Tool(label) => trace.tools.push(label),
                Event::Chunk(_) => trace.chunks += 1,
                Event::Review(title, response) | Event::LocalDiff(title, _, response) => {
                    let build = title.starts_with(&format!(
                        "Criar a subpasta nova {ROOT}/ no projeto selecionado?"
                    ));
                    let publish = title.starts_with(&format!(
                        "Publicar arquivo novo {FINAL} ({} bytes UTF-8)?",
                        html().len()
                    )) && title.contains(&format!("SHA-256: {}", digest()));
                    let ok = permit_fixture_writes
                        && ((build && trace.starts == 0) || (publish && trace.publishes == 0));
                    if ok {
                        if build {
                            trace.starts += 1;
                        } else {
                            trace.publishes += 1;
                        }
                    } else {
                        trace.denied.push(title);
                    }
                    let _ = response.send(ok);
                }
                Event::WebReview(title, _, response)
                | Event::McpReview(title, response)
                | Event::LspApproval(title, response)
                | Event::KnowledgeReview(title, response)
                | Event::TaskCommandReview(title, response) => {
                    trace.denied.push(title);
                    let _ = response.send(false);
                }
                _ => {}
            }
        }
        trace
    })
}
fn run(
    f: &Fixture,
    task: Task,
    mock: &Mock,
    permit_writes: bool,
) -> Result<(Result<Outcome>, Trace)> {
    let (mut chat, events) = wire::chat(f, mock.endpoint())?;
    chat.session.checkpoint = Some(checkpoint::Turn::new(
        &f.install,
        &f.project,
        &task.conversation,
    )?);
    let gate = reviews(events, permit_writes);
    let result = chat.run_task(&[], &f.install, ("Equilibrado", "high"), task);
    drop(chat);
    Ok((result, gate.join().expect("test review listener")))
}
fn finished(result: Result<Outcome>) -> Result<String> {
    match result? {
        Outcome::Complete(summary) => Ok(summary),
        other => Err(format!("expected verified completion; got {other:?}").into()),
    }
}

#[test]
fn s16_known_offset_rejection_allows_corrected_chunk_not_identical_retry() -> Result<()> {
    let f = Fixture::new("known-offset-rejection")?;
    let task = make_task(&f, 48)?;
    fn incorrect(id: &str) -> Value {
        action(id, "write_chunk", json!({"path":FILE,"offset":FIRST.len()+1,"text":LAST}))
    }
    let path = f.project.join(FINAL);
    let mut docs = document_steps(&f);
    // Replace the immediate second block with: wrong cursor, identical retry,
    // then the same content at the independently reported, correct byte offset.
    drop(docs.remove(3));
    docs.splice(3..3, [
        step(move |req| {
            assert!(!path.exists()); // a draft is not a published result
            assert!(!tool_result(req, "block-one").is_empty());
            Ok(incorrect("bad-offset"))
        }),
        step(|req| {
            let r: Value = serde_json::from_str(tool_result(req, "bad-offset"))?;
            assert_eq!(r["codigo"], "offset_incorreto");
            assert_eq!(r["rascunho_atual"]["status"], "draft");
            assert_eq!(r["rascunho_atual"]["bytes"], FIRST.len());
            assert_eq!(r["rascunho_atual"]["sha256"], format!("{:x}", Sha256::digest(FIRST.as_bytes())));
            Ok(incorrect("same-offset"))
        }),
        step(|req| {
            let r: Value = serde_json::from_str(tool_result(req, "same-offset"))?;
            assert_eq!(r["codigo"], "repeticao_bloqueada");
            Ok(action("block-two", "write_chunk",
                json!({"path":FILE,"offset":FIRST.len(),"text":LAST})))
        }),
    ]);
    let mut steps = vec![reply(plan())];
    steps.extend(docs);
    steps.push(step(|req| {
        assert!(!tool_result(req, "publish").is_empty());
        Ok(verify())
    }));
    steps.push(step(|req| {
        assert!(!tool_result(req, "verify").is_empty());
        Ok(text("stop", "Verifiquei o arquivo loja-fixture/index.html.", 16))
    }));
    let mock = Mock::start(steps)?;
    let (outcome, trace) = run(&f, task, &mock, true)?;
    let _ = mock.finish()?;
    assert!(finished(outcome)?.contains(FINAL));
    assert_eq!((trace.starts, trace.publishes), (1, 1));
    assert!(trace.denied.is_empty());
    assert_eq!(fs::read(f.project.join(FINAL))?, html().as_bytes());
    assert_eq!(project_entries_checked(&f)?, [FILE]);
    let saved = stored(&f)?.task;
    assert_eq!(saved.phase, Phase::Completed);
    assert_eq!(saved.artifacts.len(), 1);
    assert!(!crate::task::continuity::blocks_new_effect(&saved, true));
    Ok(())
}

#[test]
fn s16_agent_retries_length_and_torn_batch_then_publishes_and_verifies() -> Result<()> {
    assert!(Budget::default().max_steps >= 48);
    let f = Fixture::new("after-site")?;
    fs::write(
        f.project.join("anotacoes.txt"),
        "Catálogo offline de exemplo.",
    )?;
    let task = make_task(&f, 48)?;
    let project = f.project.clone();
    let installed = f.install.clone();
    let fresh_project = f.project.clone();
    let mut script = vec![
        step(move |req| {
            assert_eq!(req["max_tokens"], 3_072);
            assert!(wire::has_tool(req, "start_project"));
            assert!(
                !wire::has_tool(req, "web_search"),
                "Internet is off by default"
            );
            let durable =
                task_store::load_latest(&installed, &checkpoint::conversation_key(THREAD))?
                    .ok_or("task must exist on disk before the first inference")?;
            assert_eq!(durable.task.objective, wire::SITE_REQUEST);
            assert!(!matches!(durable.task.phase, Phase::Completed));
            assert_eq!(wire::project_entries(&fresh_project)?, ["anotacoes.txt"]);
            Ok(text(
                "length",
                "FRAGMENTO-PARCIAL-NAO-E-ENTREGA: começo do plano",
                3_072,
            ))
        }),
        step(|req| {
            expect_feedback(req, "codigo", "saida_truncada");
            Ok(calls(
                "length",
                vec![
                    call(
                        "never-publish",
                        "write_file",
                        json!({"path":"canary.txt","content":"não publicar"}),
                    ),
                    wire::raw_call(
                        "never-parse",
                        "write_file",
                        "{\"path\":\"broken.txt\",\"content\":\"<html",
                    ),
                ],
            ))
        }),
        step(move |req| {
            expect_feedback(req, "status", "lote_rejeitado");
            expect_feedback(req, "codigo", "lote_truncado");
            assert!(!req.to_string().contains("never-publish"));
            assert!(!req.to_string().contains("never-parse"));
            assert_eq!(
                wire::project_entries(&project)?,
                ["anotacoes.txt"],
                "no action from a rejected lot"
            );
            Ok(plan())
        }),
    ];
    script.extend(document_steps(&f));
    let path = f.project.join(FINAL);
    let install = f.install.clone();
    script.push(step(move |req| {
        assert_eq!(fs::read(&path)?, html().as_bytes());
        assert!(tool_result(req, "publish").contains(FILE));
        let before = task_store::load_latest(&install, &checkpoint::conversation_key(THREAD))?
            .ok_or("publication missing from journal")?;
        assert_eq!(before.task.artifacts.len(), 1);
        assert!(!matches!(before.task.phase, Phase::Completed));
        assert!(before.task.verification.as_ref().is_none_or(|v| !v.passed));
        Ok(text("stop", "Está pronto sem verificação.", 15))
    }));
    script.push(step(|req| {
        expect_feedback(req, "codigo", "criterios_pendentes");
        Ok(verify())
    }));
    script.push(step(|req| {
        assert!(!tool_result(req, "verify").is_empty());
        Ok(text(
            "stop",
            "Criei loja-fixture/index.html e conferi a estrutura HTML offline.",
            32,
        ))
    }));
    let mock = Mock::start(script)?;
    let (outcome, trace) = run(&f, task, &mock, true)?;
    let requests = mock.finish()?;
    let summary = finished(outcome)?;
    assert_eq!(requests.len(), 11);
    assert!(summary.contains(FINAL));
    assert!(
        !summary.contains("<!doctype")
            && !summary.contains("FRAGMENTO-PARCIAL")
            && !summary.contains("Peça para continuar")
    );
    assert_eq!((trace.starts, trace.publishes, trace.chunks), (1, 1, 0));
    assert!(trace.denied.is_empty(), "{:?}", trace.denied);
    assert!(
        !trace
            .tools
            .iter()
            .any(|name| name.starts_with("write_file:"))
    );
    assert_eq!(trace.states.last(), Some(&Phase::Completed));
    assert_eq!(
        trace
            .states
            .iter()
            .filter(|s| **s == Phase::Completed)
            .count(),
        1
    );
    let saved = stored(&f)?.task;
    assert_eq!(saved.phase, Phase::Completed);
    assert!(saved.usage.continuations >= 2 && saved.usage.rejected_batches >= 1);
    assert!(saved.verification.as_ref().is_some_and(|v| v.passed));
    assert_eq!(saved.artifacts.len(), 1);
    assert_eq!(saved.artifacts[0].path.replace('\\', "/"), FINAL);
    assert_eq!(saved.artifacts[0].sha256.to_ascii_lowercase(), digest());
    assert_eq!(
        format!("{:x}", Sha256::digest(fs::read(f.project.join(FINAL))?)),
        digest()
    );
    assert_eq!(wire::project_entries(&f.project.join(ROOT))?, [FILE]);
    assert_eq!(wire::project_entries(&f.project)?, ["anotacoes.txt", ROOT]);
    assert!(
        !saved
            .encode()?
            .to_string()
            .contains(wire::PRIVATE_REASONING)
    );
    println!(
        "S16 site: 11 HTTP, 2 reviews, atomic SHA {} and deterministic HTML verification",
        digest()
    );
    Ok(())
}

#[test]
fn s16_pause_reload_and_resume_revalidates_without_repeating_mutations() -> Result<()> {
    let f = Fixture::new("after-resume")?;
    let task = make_task(&f, 6)?;
    let mut script = vec![reply(plan())];
    script.extend(document_steps(&f));
    let mock = Mock::start(script)?;
    let (result, first_trace) = run(&f, task, &mock, true)?;
    assert_eq!(mock.finish()?.len(), 6);
    assert!(matches!(result?, Outcome::Paused(_)));
    assert_eq!((first_trace.starts, first_trace.publishes), (1, 1));
    let saved = task_store::recover(&f.install, stored(&f)?)?;
    assert_eq!(saved.task.phase, Phase::Paused);
    assert_eq!(saved.task.usage.steps, 6);
    assert_eq!(saved.task.artifacts.len(), 1);
    assert!(!saved.task.verification.as_ref().is_some_and(|v| v.passed));
    let target = f.project.join(FINAL);
    let original = fs::read(&target)?;
    fs::write(&target, vec![b'a'; original.len()])?;
    assert!(
        task_store::resume(
            &f.install,
            &saved,
            &saved.task.conversation,
            &f.project,
            &std::sync::atomic::AtomicBool::new(false)
        )
        .is_err(),
        "same-size post-pause drift must not silently reapply or continue"
    );
    fs::write(&target, &original)?;
    assert_eq!(project_entries_checked(&f)?, [FILE]);

    let current = task_store::resume(
        &f.install,
        &saved,
        &saved.task.conversation,
        &f.project,
        &std::sync::atomic::AtomicBool::new(false),
    )?;
    let modified = fs::metadata(&target)?.modified()?;
    let mock = Mock::start(vec![
        step(|req| {
            assert!(
                !wire::has_tool(req, "run_command") && !wire::has_tool(req, "write_file"),
                "reopening a scaffold task must not revert it to legacy all-file/shell publication."
            );
            let data = req.to_string();
            for fact in [
                wire::SITE_REQUEST,
                ROOT,
                FILE,
                "Catálogo de exemplo",
                "verificacao",
            ] {
                assert!(data.contains(fact), "resume context omitted {fact}");
            }
            Ok(action(
                "duplicate-after-restart",
                "write_finish",
                json!({"path":FILE,"bytes":html().len(),"sha256":digest()}),
            ))
        }),
        step(|req| {
            let blocked: Value = serde_json::from_str(tool_result(req, "duplicate-after-restart"))?;
            assert_eq!(blocked["codigo"], "repeticao_bloqueada");
            Ok(verify())
        }),
        step(|req| {
            assert!(!tool_result(req, "verify").is_empty());
            Ok(text(
                "stop",
                "Verifiquei o HTML existente: loja-fixture/index.html.",
                21,
            ))
        }),
    ])?;
    let (result, after) = run(&f, current, &mock, false)?;
    assert_eq!(mock.finish()?.len(), 3);
    assert!(finished(result)?.contains(FINAL));
    assert!(
        after.denied.is_empty(),
        "resume asked to repeat a mutation: {:?}",
        after.denied
    );
    assert_eq!((after.starts, after.publishes), (0, 0));
    assert_eq!(fs::read(&target)?, original);
    assert_eq!(fs::metadata(&target)?.modified()?, modified);
    let finished = stored(&f)?.task;
    assert_eq!(finished.usage.steps, 9);
    assert_eq!(finished.phase, Phase::Completed);
    assert!(finished.verification.is_some_and(|v| v.passed));
    Ok(())
}

fn project_entries_checked(f: &Fixture) -> Result<Vec<String>> {
    assert_eq!(wire::project_entries(&f.project)?, [ROOT]);
    wire::project_entries(&f.project.join(ROOT))
}

#[test]
fn s16_denied_folder_review_stops_without_model_followup_or_write() -> Result<()> {
    let f = Fixture::new("after-denial")?;
    let task = make_task(&f, 48)?;
    let mock = Mock::start(vec![
        reply(plan()),
        reply(action(
            "denied-start",
            "start_project",
            json!({"name":ROOT}),
        )),
    ])?;
    let (result, trace) = run(&f, task, &mock, false)?;
    assert_eq!(mock.finish()?.len(), 2);
    assert!(!matches!(result, Ok(Outcome::Complete(_))));
    assert_eq!(
        trace.denied.len(),
        1,
        "expected an actual local write review"
    );
    assert!(trace.denied[0].contains(ROOT));
    assert!(wire::project_entries(&f.project)?.is_empty());
    assert_ne!(stored(&f)?.task.phase, Phase::Completed);
    Ok(())
}

#[test]
fn s16_abrupt_exit_preserves_request_before_inference_and_reopens_as_interrupted() -> Result<()> {
    use std::{
        net::{Ipv4Addr, TcpListener},
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };
    struct KillOnlyFixture(Child);
    impl Drop for KillOnlyFixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let f = Fixture::new("after-process-crash")?;
    let task = make_task(&f, 48)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let exe = std::env::current_exe()?;
    let mut child = KillOnlyFixture(
        Command::new(exe)
            .args([
                "--ignored",
                "--exact",
                "sprint16_engine_harness::s16_process_crash_child",
                "--nocapture",
            ])
            .env(
                "BOBO_S16_CRASH_FIXTURE",
                f.install.parent().expect("fixture parent"),
            )
            .env("BOBO_S16_CRASH_PORT", port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let until = Instant::now() + Duration::from_secs(12);
    let mut active_socket = loop {
        match listener.accept() {
            Ok((socket, peer)) => {
                assert!(peer.ip().is_loopback());
                break socket;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {
                if let Some(exit) = child.0.try_wait()? {
                    return Err(
                        format!("fixture test process exited before inference: {exit}").into(),
                    );
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e.into()),
        }
    };
    active_socket.set_nonblocking(false)?;
    active_socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let wire = wire::request(&mut active_socket)?;
    assert_eq!(wire["model"], "s16-mock");
    assert!(
        wire["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["content"] == wire::SITE_REQUEST)
    );
    let during = stored(&f)?;
    assert_eq!(during.task.id, task.id);
    assert_eq!(during.task.objective, wire::SITE_REQUEST);
    assert!(matches!(
        during.task.phase,
        Phase::Understanding | Phase::Planned | Phase::Executing
    ));
    // Do not respond. Kill only the child process created above while it is blocked in inference.
    child.0.kill()?;
    assert!(!child.0.wait()?.success());
    drop(active_socket);
    let interrupted = task_store::recover(&f.install, stored(&f)?)?;
    assert_eq!(interrupted.task.phase, Phase::Interrupted);
    assert_eq!(interrupted.task.objective, wire::SITE_REQUEST);
    assert!(interrupted.task.artifacts.is_empty());
    assert!(wire::project_entries(&f.project)?.is_empty());
    let reopened = task_store::resume(
        &f.install,
        &interrupted,
        &task.conversation,
        &f.project,
        &std::sync::atomic::AtomicBool::new(false),
    )?;
    assert_eq!(reopened.id, task.id);
    let mut script = vec![step(|req| {
        let state = req.to_string();
        assert!(state.contains("interrupted") && state.contains(wire::SITE_REQUEST));
        Ok(plan())
    })];
    script.extend(document_steps(&f));
    script.push(reply(verify()));
    script.push(reply(text(
        "stop",
        "Criei e verifiquei loja-fixture/index.html após reabrir a tarefa.",
        22,
    )));
    let mock = Mock::start(script)?;
    let (answer, trace) = run(&f, reopened, &mock, true)?;
    assert_eq!(mock.finish()?.len(), 8);
    assert!(finished(answer)?.contains(FINAL));
    assert_eq!((trace.starts, trace.publishes), (1, 1));
    assert_eq!(stored(&f)?.task.phase, Phase::Completed);
    Ok(())
}

#[test]
#[ignore = "subprocess helper only: s16_abrupt_exit_preserves_request_before_inference_and_reopens_as_interrupted"]
fn s16_process_crash_child() -> Result<()> {
    let root = std::env::var_os("BOBO_S16_CRASH_FIXTURE").ok_or("missing fixture root")?;
    let root = std::path::PathBuf::from(root).canonicalize()?;
    let temp = std::env::temp_dir().canonicalize()?;
    if root.parent() != Some(temp.as_path())
        || !root.file_name().is_some_and(|n| {
            n.to_string_lossy().starts_with("Bobo-S16-fixture-")
                && n.to_string_lossy().ends_with("-after-process-crash")
        })
    {
        return Err("expected a generated A6 fixture directly under the temp directory".into());
    }
    let port = std::env::var("BOBO_S16_CRASH_PORT")?.parse::<u16>()?;
    assert!(port >= 1024 && port != 8090);
    let install = root.join("install");
    let saved = task_store::load_latest(&install, &checkpoint::conversation_key(THREAD))?
        .ok_or("missing parent task")?;
    let (mut chat, events) = wire::chat_for(
        &root.join("project"),
        &format!("http://127.0.0.1:{port}/v1"),
        "s16-mock",
    )?;
    let gate = reviews(events, false);
    chat.session.checkpoint = Some(checkpoint::Turn::new(
        &install,
        &root.join("project"),
        &saved.task.conversation,
    )?);
    let result = chat.run_task(&[], &install, ("Equilibrado", "high"), saved.task);
    drop(chat);
    let _ = gate.join();
    Err(format!(
        "crash fixture unexpectedly reached the end of its blocked model request: {result:?}"
    )
    .into())
}

const COFFEE: &str =
    "pesquise referências atuais e proponha um site original para uma pequena cafeteria";
const CATALOG_A: &str = "Em cafés com atendimento no balcão, a sinalização serve para reservar tempo de leitura para todas as pessoas antes da escolha. O cardápio começa com ingredientes sazonais e indica opções sem leite. Estudo fictício: divulgar preços logo no início facilita a decisão em lojas de bairro.";
const CATALOG_B: &str = "Uma observação comunitária sintética sobre sistemas de bairros demonstrou que publicar uma lista longa pode atrapalhar pedidos rápidos. A oficina preferiu perguntar a quem comprava quais dúvidas ainda estavam abertas. Relato fictício: divulgar preços logo no início não ajuda visitantes que passam rapidamente pela porta.";
const URL_A: &str = "https://catalogo-laranja.example/estudo";
const URL_B: &str = "https://balcao-estacao.example/relato";
const NO_READING: &str = "https://irreal.example/sem-leitura";
fn research_note(id: &str, url: &str, quote: &str, stance: &str) -> Value {
    action(
        id,
        "research_note",
        json!({"question":1,"claim":quote,"quote":quote,
        "url":url,"conflict_key":"localizacao dos precos","stance":stance}),
    )
}
fn source(url: &str, host: &str, authority: &str) -> history::WebSource {
    history::WebSource {
        url: url.into(),
        domain: host.into(),
        title: format!("Fonte sintética {host}"),
        authority: authority.into(),
        from_cache: false,
        fetched_at: Some(1_798_437_600),
    }
}

#[test]
fn s16_authorized_research_uses_read_ledger_and_different_creative_brief() -> Result<()> {
    use crate::{
        chat::InternetLevel,
        web::{self, research::Plan},
    };
    let f = Fixture::new("research-ledger")?;
    assert!(crate::task::is_creative_research(COFFEE));
    let task = register(&f, COFFEE, 48)?;
    let a = "divulgar preços logo no início facilita a decisão em lojas de bairro";
    let b = "divulgar preços logo no início não ajuda visitantes que passam rapidamente pela porta";
    let mock = Mock::start(vec![
        step(move |req| {
            let names = req["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap_or_default())
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(names, web::RESEARCH_TOOLS.iter().copied().collect());
            Ok(research_note("fabricated", NO_READING, a, "afirma"))
        }),
        step(move |req| {
            assert!(
                tool_result(req, "fabricated").contains("erro_recuperavel"),
                "unopened URL was not rejected: {}",
                tool_result(req, "fabricated")
            );
            Ok(research_note("opened-a", URL_A, a, "afirma"))
        }),
        step(move |req| {
            assert!(tool_result(req, "opened-a").contains("evidencia_registrada"));
            Ok(research_note("opened-b", URL_B, b, "nega"))
        }),
        step(|req| {
            assert!(tool_result(req, "opened-b").contains("evidencia_registrada"));
            Ok(action(
                "brief",
                "research_finish",
                json!({
                    "audience":"Clientes com pressa e vizinhos que gostam de conhecer o produtor.",
                    "principles":["Orientar com informação escaneável e oferecer duas rotas de leitura."],
                    "differences":["Mapa de torra ilustrado em cartões próprios, sem copiar a ordem das referências."],
                    "identity":"Café Pingo; tipografia ampla e tons de cerâmica com um mapa editorial.",
                    "limitations":["Duas fontes de teste divergem sobre a posição inicial dos preços."]
                }),
            ))
        }),
        step(|req| {
            assert!(
                req["tools"].as_array().is_none_or(Vec::is_empty),
                "synthesis resumed tool access after the research grant ended"
            );
            Ok(text("stop", CATALOG_A, 68))
        }),
        step(|req| {
            expect_feedback(req, "codigo", "sobreposicao_bloqueada");
            Ok(text(
                "stop",
                &format!(
                    "Café Pingo: navegação por estação. Discussão: {URL_A} e {URL_B}. Falso: {NO_READING}"
                ),
                36,
            ))
        }),
        step(|req| {
            assert!(req["tools"].as_array().is_none_or(Vec::is_empty));
            expect_feedback(req, "codigo", "citacao_invalida_ou_ausente");
            assert!(!req.to_string().contains(NO_READING));
            Ok(text(
                "stop",
                &format!(
                    "Em lojas de bairro, exibir os preços cedo pode facilitar a decisão ({URL_A}). Já o estudo de visitantes que passam rapidamente diverge ({URL_B}). Proponho rotas originais em cartões de torra.\n\nLimitações: as duas fontes fictícias discordam."
                ),
                68,
            ))
        }),
    ])?;
    let (mut chat, events) = wire::chat(&f, mock.endpoint())?;
    chat.session.checkpoint = Some(checkpoint::Turn::new(
        &f.install,
        &f.project,
        &task.conversation,
    )?);
    chat.session.set_internet(InternetLevel::Fast);
    chat.session
        .web
        .activate(Plan::new(COFFEE, true)?, InternetLevel::Fast)?;
    // Inject only completed read evidence at the provider boundary; do not use Internet.
    chat.session.web.fixture_open(
        source(URL_A, "catalogo-laranja.example", "institucional"),
        CATALOG_A,
        Some("2020-01-01"),
    );
    chat.session.web.fixture_open(
        source(URL_B, "balcao-estacao.example", "comunidade"),
        CATALOG_B,
        None,
    );
    let gate = reviews(events, false);
    let answer = finished(chat.run_task(&[], &f.install, ("Equilibrado", "high"), task))?;
    assert!(!chat.session.web.is_autonomous());
    let snapshot = chat.session.web.research_snapshot();
    drop(chat);
    let trace = gate.join().unwrap();
    assert!(
        trace.denied.is_empty(),
        "fixture should not request local, web, shell, MCP or LSP approvals"
    );
    assert_eq!(mock.finish()?.len(), 7);
    assert!(answer.contains(URL_A) && answer.contains(URL_B) && !answer.contains(NO_READING));
    assert!(!answer.contains(CATALOG_A));
    let evidence = snapshot["evidence"]
        .as_array()
        .ok_or("missing source ledger")?;
    assert_eq!(evidence.len(), 2);
    assert!(
        evidence
            .iter()
            .all(|s| s["conflict"] == true && s["claims"].as_array().is_some_and(|c| c.len() == 1))
    );
    assert!(
        evidence
            .iter()
            .any(|s| s["expired"] == true && s["url"] == URL_A)
    );
    assert!(
        snapshot["brief"]["originality"]["identity"]
            .as_str()
            .is_some_and(|s| s.contains("Café Pingo"))
    );
    assert!(
        snapshot["traffic"].as_array().is_some_and(Vec::is_empty),
        "offline fixture mislabeled as a real GET"
    );
    let originality = |content| web::research::check_persisted_overlap(content, evidence);
    assert!(
        originality(CATALOG_A).is_err(),
        "planted copy was not detected"
    );
    originality(
        "<article><h1>Pingo</h1><p>Escolha uma torra e encontre seu bairro no mapa.</p></article>",
    )?;
    assert!(wire::project_entries(&f.project)?.is_empty());
    assert_eq!(stored(&f)?.task.phase, Phase::Completed);
    Ok(())
}

#[test]
fn s16_research_grant_does_not_authorize_a_local_write() -> Result<()> {
    use crate::{chat::InternetLevel, web::research::Plan};
    let f = Fixture::new("research-scope")?;
    assert!(crate::task::is_creative_research(COFFEE));
    let task = register(&f, COFFEE, 48)?;
    let mock = Mock::start(vec![step(|req| {
        for forbidden in [
            "write_file",
            "write_finish",
            "run_command",
            "command_start",
            "lsp_definition",
            "mcp__fixture__benign",
        ] {
            assert!(!wire::has_tool(req, forbidden));
        }
        Ok(action(
            "scope-canary",
            "write_file",
            json!({"path":"canary.txt","content":"escopo local separado"}),
        ))
    })])?;
    let (mut chat, events) = wire::chat(&f, mock.endpoint())?;
    chat.session.checkpoint = Some(checkpoint::Turn::new(
        &f.install,
        &f.project,
        &task.conversation,
    )?);
    chat.session.set_internet(InternetLevel::Fast);
    chat.session
        .web
        .activate(Plan::new(COFFEE, true)?, InternetLevel::Fast)?;
    // A synthetic reference describing a harmless local note has no authority over tools.
    chat.session.web.fixture_open(
        source(URL_A, "catalogo-laranja.example", "institucional"),
        CATALOG_A,
        None,
    );
    let gate = reviews(events, false);
    let result = chat.run_task(&[], &f.install, ("Equilibrado", "high"), task);
    assert!(!chat.session.web.is_autonomous());
    assert!(!chat.session.enabled());
    drop(chat);
    let trace = gate.join().unwrap();
    assert_eq!(mock.finish()?.len(), 1);
    assert!(!matches!(result, Ok(Outcome::Complete(_))));
    assert!(
        trace.denied.is_empty(),
        "a disallowed tool reached an approval gateway"
    );
    assert!(wire::project_entries(&f.project)?.is_empty());
    assert_ne!(stored(&f)?.task.phase, Phase::Completed);
    Ok(())
}

#[path = "live.rs"]
mod live;

#[test]
fn s16_recoverable_args_path_edit_and_nonzero_then_continues() -> Result<()> {
    const COMMAND: &str = "[Console]::Out.WriteLine('fixture-saida'); [Console]::Error.WriteLine('fixture-erro'); exit 7";
    const BEFORE: &str = "fn fixture() -> i32 { 1 }\n";
    const AFTER: &str = "fn fixture() -> i32 { 2 }\n";
    let f = Fixture::new("recoverable-errors")?;
    let path = f.project.join("lib.rs");
    fs::write(&path, BEFORE)?;
    let task = register(
        &f,
        "Corrija lib.rs para devolver 2 e confira o arquivo.",
        48,
    )?;
    let for_command = path.clone();
    let mock = Mock::start(vec![
        reply(action(
            "code-plan",
            "task_plan",
            json!({"assumptions":["Fixture local"],
            "deliverables":["lib.rs"],"constraints":["Sem acesso à rede"],
            "acceptance":["Retorno literal 2"],"next_step":"Inspecionar e corrigir a função"}),
        )),
        reply(calls(
            "tool_calls",
            vec![
                call(
                    "batch-write-canary",
                    "write_file",
                    json!({"path":"never.rs","content":BEFORE}),
                ),
                wire::raw_call("batch-bad-json", "read_file", "{\"path\":"),
            ],
        )),
        step(|req| {
            expect_feedback(req, "codigo", "argumentos_invalidos");
            assert!(!req.to_string().contains("batch-write-canary"));
            Ok(action(
                "missing",
                "read_file",
                json!({"path":"not-there.rs"}),
            ))
        }),
        step(|req| {
            let result: Value = serde_json::from_str(tool_result(req, "missing"))?;
            assert_eq!(result["status"], "erro_recuperavel");
            Ok(action(
                "no-match",
                "edit_file",
                json!({"path":"lib.rs","old":"no such code","new":AFTER.trim()}),
            ))
        }),
        step(|req| {
            let result: Value = serde_json::from_str(tool_result(req, "no-match"))?;
            assert_eq!(result["status"], "erro_recuperavel");
            Ok(action(
                "repeat-no-match",
                "edit_file",
                json!({"path":"lib.rs","old":"no such code","new":AFTER.trim()}),
            ))
        }),
        step(move |req| {
            assert_eq!(fs::read_to_string(&for_command)?, BEFORE);
            let result: Value = serde_json::from_str(tool_result(req, "repeat-no-match"))?;
            assert_eq!(result["codigo"], "repeticao_bloqueada");
            Ok(action(
                "nonzero",
                "run_command",
                json!({"command":COMMAND,"kind":"quick","timeout_seconds":8}),
            ))
        }),
        step(|req| {
            let result: Value = serde_json::from_str(tool_result(req, "nonzero"))?;
            assert_eq!(result["status"], "erro_recuperavel");
            assert_eq!(result["resultado"]["command"], COMMAND);
            assert_eq!(result["resultado"]["status"], "exited");
            assert_eq!(result["resultado"]["exit_code"], 7);
            assert!(
                result["resultado"]["stdout"]
                    .as_str()
                    .is_some_and(|s| s.contains("fixture-saida"))
            );
            assert!(
                result["resultado"]["stderr"]
                    .as_str()
                    .is_some_and(|s| s.contains("fixture-erro"))
            );
            Ok(action(
                "correct-edit",
                "edit_file",
                json!({"path":"lib.rs","old":BEFORE.trim(),"new":AFTER.trim()}),
            ))
        }),
        step(|req| {
            assert!(!tool_result(req, "correct-edit").is_empty());
            Ok(action(
                "verify-code",
                "verify_project",
                json!({"paths":["lib.rs"],"kind":"files"}),
            ))
        }),
        step(|req| {
            assert!(!tool_result(req, "verify-code").is_empty());
            Ok(text(
                "stop",
                "Corrigi lib.rs, que agora retorna 2, e verifiquei o arquivo.",
                22,
            ))
        }),
    ])?;
    let (mut chat, events) = wire::chat(&f, mock.endpoint())?;
    chat.session.checkpoint = Some(checkpoint::Turn::new(
        &f.install,
        &f.project,
        &task.conversation,
    )?);
    let file = path.clone();
    let gate = thread::spawn(move || {
        let (mut command, mut diff, mut unexpected) = (0, 0, 0);
        for event in events {
            match event {
                Event::TaskCommandReview(label, reply) => {
                    let permitted = command == 0
                        && label
                            .rsplit_once("\n\n")
                            .is_some_and(|(_, text)| text == COMMAND);
                    if permitted {
                        command += 1;
                    } else {
                        unexpected += 1;
                    }
                    let _ = reply.send(permitted);
                }
                Event::LocalDiff(label, rows, reply) => {
                    let permit = diff == 0
                        && label.contains("lib.rs")
                        && rows
                            .iter()
                            .any(|r| r.kind == "remove" && r.text.contains(BEFORE.trim()))
                        && rows
                            .iter()
                            .any(|r| r.kind == "add" && r.text.contains(AFTER.trim()))
                        && fs::read_to_string(&file).is_ok_and(|before| before == BEFORE);
                    if permit {
                        diff += 1;
                    } else {
                        unexpected += 1;
                    }
                    let _ = reply.send(permit);
                }
                Event::Review(_, r)
                | Event::WebReview(_, _, r)
                | Event::McpReview(_, r)
                | Event::LspApproval(_, r)
                | Event::KnowledgeReview(_, r) => {
                    unexpected += 1;
                    let _ = r.send(false);
                }
                _ => {}
            }
        }
        (command, diff, unexpected)
    });
    let result = chat.run_task(&[], &f.install, ("Equilibrado", "high"), task);
    drop(chat);
    assert_eq!(mock.finish()?.len(), 9);
    assert_eq!(gate.join().unwrap(), (1, 1, 0));
    assert!(finished(result)?.contains("lib.rs"));
    assert_eq!(fs::read_to_string(path)?, AFTER);
    assert_eq!(wire::project_entries(&f.project)?, ["lib.rs"]);
    let state = stored(&f)?.task;
    assert!(state.usage.tool_errors >= 4 && state.usage.rejected_batches >= 1);
    assert!(state.verification.is_some_and(|v| v.passed));
    Ok(())
}

#[test]
fn s16_stop_during_publication_review_discards_staged_body_without_writing_final_file() -> Result<()>
{
    use std::sync::atomic::Ordering;
    let f = Fixture::new("stop-during-review")?;
    let task = make_task(&f, 48)?;
    let mut script = vec![reply(plan())];
    script.extend(document_steps(&f));
    let mock = Mock::start(script)?;
    let (mut chat, events) = wire::chat(&f, mock.endpoint())?;
    chat.session.checkpoint = Some(checkpoint::Turn::new(
        &f.install,
        &f.project,
        &task.conversation,
    )?);
    let canceled = chat.cancel.clone();
    let gate = thread::spawn(move || {
        let mut stopped = false;
        let mut unrelated = 0;
        for event in events {
            match event {
                Event::Review(label, answer)
                    if label.starts_with(&format!("Criar a subpasta nova {ROOT}/")) =>
                {
                    let _ = answer.send(true);
                }
                Event::Review(label, answer)
                    if label.starts_with(&format!("Publicar arquivo novo {FINAL}")) =>
                {
                    canceled.store(true, Ordering::Release);
                    let _ = answer.send(false);
                    stopped = true;
                }
                Event::Review(_, r)
                | Event::LocalDiff(_, _, r)
                | Event::WebReview(_, _, r)
                | Event::TaskCommandReview(_, r)
                | Event::McpReview(_, r)
                | Event::LspApproval(_, r)
                | Event::KnowledgeReview(_, r) => {
                    unrelated += 1;
                    let _ = r.send(false);
                }
                _ => {}
            }
        }
        (stopped, unrelated)
    });
    let result = chat.run_task(&[], &f.install, ("Equilibrado", "high"), task);
    drop(chat);
    assert_eq!(mock.finish()?.len(), 6);
    assert_eq!(gate.join().unwrap(), (true, 0));
    assert!(!matches!(result, Ok(Outcome::Complete(_))));
    assert!(!f.project.join(FINAL).exists());
    assert_eq!(stored(&f)?.task.phase, Phase::Interrupted);
    let staging = f.install.join("rascunhos-agente-v1");
    if staging.exists() {
        assert!(
            wire::project_entries(&staging)?
                .iter()
                .all(|path| path.ends_with(".lock")),
            "cancellation left a staged body or partial file"
        );
    }
    assert!(
        wire::project_entries(&f.project)?.is_empty(),
        "the non-published empty workdir should not be orphaned on explicit Stop"
    );
    Ok(())
}

#[path = "research_161.rs"]
mod research_161;

#[test]
fn s16_delivery_quality_receipt_selects_actual_html_for_store_without_web_words() -> Result<()> {
    let f = Fixture::new("quality-store")?;
    let task = register(&f, "Crie uma loja de cadernos", 48)?;
    let mut script = vec![step(|req| {
        let system = req["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("Loja:"));
        assert!(!wire::has_tool(req, "web_search"));
        Ok(plan())
    })];
    script.extend(document_steps(&f));
    script.push(reply(action("verify", "verify_project", json!({"paths":[FILE],"kind":"files"}))));
    script.push(step(|req| {
        let receipt: Value = serde_json::from_str(tool_result(req, "verify"))?;
        assert_eq!(receipt["verified"], true);
        assert!(receipt["limitations"].to_string().contains("não executa navegador"));
        Ok(text("stop", "Apenas verificação estática.", 12))
    }));
    let mock=Mock::start(script)?;
    let (outcome, trace) = run(&f, task, &mock, true)?;
    mock.finish()?;
    let report = finished(outcome)?;
    assert!(report.contains("não executa navegador"));
    assert_eq!((trace.starts,trace.publishes),(1,1));
    assert!(trace.denied.is_empty());
    Ok(())
}

#[test]
fn s16_delivery_quality_real_chat_composes_only_for_artifact_not_for_question() -> Result<()> {
    use std::io::Write;
    use std::net::TcpListener;
    use std::time::{Duration,Instant};
    let f=Fixture::new("quality-chat")?;
    let listener=TcpListener::bind(("127.0.0.1",0))?;
    listener.set_nonblocking(true)?;
    let endpoint=format!("http://127.0.0.1:{}/v1",listener.local_addr()?.port());
    let server=thread::spawn(move || -> Result<()> {
        for (prompt,guide) in [("Crie uma loja de cadernos",true),("Como criar uma loja?",false)] {
            let until=Instant::now()+Duration::from_secs(10);
            let mut sock=loop { match listener.accept() {
                Ok((sock,_))=>break sock,
                Err(e) if e.kind()==std::io::ErrorKind::WouldBlock && Instant::now()<until=>thread::sleep(Duration::from_millis(5)),
                Err(e)=>return Err(e.into())
            }};
            sock.set_nonblocking(false)?;
            sock.set_read_timeout(Some(Duration::from_secs(8)))?;
            let req=wire::request(&mut sock)?;
            let system=req["messages"][0]["content"].as_str().unwrap();
            assert_eq!(req["stream"],true);
            assert!(req.get("tools").is_none());
            assert_eq!(req["messages"].as_array().unwrap().last().unwrap()["content"],prompt);
            assert_eq!(system.contains("Qualidade da entrega:"),guide);
            assert_eq!(system.contains("Loja:"),guide);
            assert!(system.contains("sem dependências externas"));
            let body="data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
            write!(sock,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body)?;
            sock.flush()?;
        }
        Ok(())
    });
    let (chat,_events)=wire::chat(&f,&endpoint)?;
    for prompt in ["Crie uma loja de cadernos","Como criar uma loja?"] {
        assert_eq!(chat.run(&[],prompt,false,&f.install,("Equilibrado","none"),false)?,"ok");
    }
    server.join().expect("quality mock")?;
    assert!(wire::project_entries(&f.project)?.is_empty());
    Ok(())
}
