//! Sprint 17 end-to-end tests through Chat, task and history stores (loopback only).
use crate::{
    Event, Result,
    activity::{Entry, Kind, Status, Trail, Update},
    checkpoint, history,
    sprint16_engine_harness::wire::{self, Fixture, Mock, call, calls, has_tool, step, text},
    task::{Budget, Outcome, Phase, Task},
    task_store,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
    sync::{atomic::AtomicBool, mpsc},
    time::Duration,
};

const THREAD: &str = "s17-activity-independent";
const GOOD_PATH: &str = "src/fixture.rs";
const BAD_PATH: &str = "src/ausente.rs";
const OBJECTIVE: &str = "Confira a fixture local e diga o que encontrou.";
const ANSWER: &str = "Leitura local da fixture concluída; o segundo arquivo não existe.";
const RAW: &str = "s17-fixture-file-body-never-stored";
const JWT: &str = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJmaXh0dXJlIn0.FixtureSignature0123456789012";
const PRIVATE_URL: &str = "https://example.invalid/document?memo=s17-private-signed-url";
const HIDDEN: &str = "s17-unobservable-reasoning-fixture";
const RAW_STDOUT: &str = "s17-fixture-full-stdout-never-stored";
const RAW_COMMAND: &str = "s17-unreviewed-command-argument";

fn path(f: &Fixture) -> PathBuf {
    f.install.join("historico").join(format!("{THREAD}.json"))
}
fn save_legacy(f: &Fixture) -> Result<()> {
    let p = path(f);
    fs::create_dir(p.parent().ok_or("history fixture has no parent")?)?;
    history::save(
        &f.install,
        &p,
        None,
        &serde_json::to_vec(&json!({
            "messages":[
                {"role":"user","content":OBJECTIVE},
                {"role":"assistant","content":"Leia o arquivo de referência da fixture."}
            ],
            "workspace_dir":f.project,
        }))?,
    )?;
    Ok(())
}
fn registered(f: &Fixture) -> Result<Task> {
    save_legacy(f)?;
    let task = Task::new(
        checkpoint::conversation_key("s17-activity-task"),
        checkpoint::conversation_key(THREAD),
        f.project.clone(),
        OBJECTIVE.into(),
        Budget::default(),
    )?;
    task_store::register(&f.install, &task, &path(f))?;
    Ok(task)
}
fn saved(f: &Fixture) -> Result<task_store::SavedTask> {
    task_store::load_latest(&f.install, &checkpoint::conversation_key(THREAD))?
        .ok_or_else(|| "activity task was not stored".into())
}
fn journal(f: &Fixture, task: &Task) -> PathBuf {
    f.install
        .join("tarefas")
        .join(format!("conv-{}", task.conversation))
        .join(format!("task-{}.json", task.id))
}
fn private_fields_not_retained(value: &str) {
    for forbidden in [
        RAW,
        JWT,
        "FixtureSignature0123456789012",
        "s17-private-signed-url",
        HIDDEN,
        RAW_STDOUT,
        RAW_COMMAND,
        wire::PRIVATE_REASONING,
    ] {
        assert!(!value.contains(forbidden), "privacy failure: {forbidden}");
    }
}
fn fixture_read(f: &Fixture) -> Result<()> {
    fs::create_dir(f.project.join("src"))?;
    fs::write(
        f.project.join(GOOD_PATH),
        format!("fn fixture_marker() {{}}\n// {RAW}\n// {JWT}\n// {PRIVATE_URL}\n"),
    )?;
    Ok(())
}
fn tool_result<'a>(request: &'a Value, call_id: &str) -> &'a str {
    request["messages"]
        .as_array()
        .expect("OpenAI-compatible messages")
        .iter()
        .find(|message| message["role"] == "tool" && message["tool_call_id"] == call_id)
        .and_then(|message| message["content"].as_str())
        .unwrap_or("")
}
fn read_twice() -> Value {
    let mut envelope = calls(
        "tool_calls",
        vec![
            call("s17-read-known", "read_file", json!({"path":GOOD_PATH})),
            call("s17-read-missing", "read_file", json!({"path":BAD_PATH})),
        ],
    );
    envelope["choices"][0]["message"]["reasoning_content"] = json!(HIDDEN);
    envelope
}
fn read_script(release: mpsc::Receiver<()>, continuous: bool) -> Result<Mock> {
    Mock::start(vec![
        step(move |request| {
            assert!(has_tool(request, "read_file"));
            assert!(!has_tool(request, "web_fetch"));
            assert!(!has_tool(request, "web_search"));
            release.recv_timeout(Duration::from_secs(5))?;
            Ok(read_twice())
        }),
        step(move |request| {
            assert!(
                tool_result(request, "s17-read-known").contains(RAW),
                "prove the successful read happened, not a canned Trail"
            );
            let missing = tool_result(request, "s17-read-missing");
            if continuous {
                // The legacy wire intentionally reports missing paths as prose, unlike
                // the durable runner's JSON recovery envelope. Both update the typed Trail.
                assert_eq!(
                    missing,
                    "ERRO: caminho não encontrado. Confira o caminho relativo usando list_files."
                );
                let response = format!("{ANSWER}\n[CONCLUÍDO]");
                Ok(text("stop", &response, 33))
            } else {
                let error: Value = serde_json::from_str(missing)?;
                assert_eq!(error["status"], "erro_recuperavel");
                Ok(text("stop", ANSWER, 28))
            }
        }),
    ])
}
fn waiting_before_tools(rx: &mpsc::Receiver<Event>, continuous: bool) -> Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut cycle_seen = false;
    let mut backup_completed = false;
    loop {
        let event =
            rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))?;
        match event {
            Event::Activity(Update::Waiting { started_ms, .. }) => {
                assert!(started_ms > 0, "live wait needs a nonzero epoch");
                assert_eq!(
                    cycle_seen, continuous,
                    "the Loop must reach cycle 1/1 before analysis"
                );
                assert_eq!(
                    backup_completed, continuous,
                    "only the Loop must autosnapshot the isolated fixture"
                );
                return Ok(());
            }
            Event::Activity(Update::Trail(trail)) => {
                assert!(
                    trail
                        .entries
                        .iter()
                        .all(|e| continuous && e.kind == Kind::Backup),
                    "a model tool ran before its first reply"
                );
                backup_completed |= trail
                    .entries
                    .iter()
                    .any(|e| e.kind == Kind::Backup && e.status == Status::Completed);
            }
            Event::Cycle(label, _) => cycle_seen |= label.ends_with("1/1"),
            Event::Review(..)
            | Event::LocalDiff(..)
            | Event::TaskCommandReview(..)
            | Event::McpReview(..)
            | Event::WebReview(..)
            | Event::LspApproval(..) => panic!("No approval was requested by this fixture"),
            _ => {}
        }
    }
}
fn assert_observed_lifecycle(rx: mpsc::Receiver<Event>) -> Result<()> {
    let mut status_by_id: HashMap<_, Vec<Status>> = HashMap::new();
    let mut sequences = HashMap::new();
    let mut result_paths = Vec::new();
    for event in rx {
        match event {
            Event::Activity(Update::Trail(trail)) => {
                let serialized = serde_json::to_string(&trail)?;
                private_fields_not_retained(&serialized);
                let mut row_ids = HashSet::new();
                let mut row_sequence = 0;
                for entry in &trail.entries {
                    if entry.kind != Kind::Read {
                        continue;
                    }
                    assert!(
                        entry.id > 0 && row_ids.insert(entry.id),
                        "duplicated activity row"
                    );
                    assert!(entry.sequence > row_sequence, "out-of-order activity row");
                    row_sequence = entry.sequence;
                    if let Some(previous) = sequences.insert(entry.id, entry.sequence) {
                        assert_eq!(previous, entry.sequence, "completion changed sequence");
                    }
                    let history = status_by_id.entry(entry.id).or_default();
                    if history.last() != Some(&entry.status) {
                        history.push(entry.status);
                    }
                    match entry.status {
                        Status::Running => assert!(entry.duration_ms.is_none()),
                        Status::Completed | Status::Error => {
                            assert!(entry.duration_ms.is_some(), "completion has no timing");
                            if entry.status == Status::Completed {
                                result_paths
                                    .push(entry.path.as_deref().unwrap_or("").replace('\\', "/"));
                            }
                        }
                        _ => panic!("unexpected interruption of an ordinary local action"),
                    }
                }
            }
            Event::Review(..)
            | Event::LocalDiff(..)
            | Event::TaskCommandReview(..)
            | Event::McpReview(..)
            | Event::WebReview(..)
            | Event::LspApproval(..) => panic!("No approval was requested by this fixture"),
            _ => {}
        }
    }
    assert_eq!(
        status_by_id.len(),
        2,
        "a good and a missing read, exactly once each"
    );
    assert!(
        status_by_id
            .values()
            .any(|statuses| statuses == &[Status::Running, Status::Completed]),
        "successful read must update its existing row in place"
    );
    assert!(
        status_by_id
            .values()
            .any(|statuses| statuses == &[Status::Running, Status::Error]),
        "failed read must update its existing row in place"
    );
    assert!(
        !result_paths.is_empty() && result_paths.iter().all(|s| s == GOOD_PATH),
        "the good row must carry the actual linkable relative path"
    );
    Ok(())
}

#[test]
fn s17_durable_emits_a_live_trail_and_persists_only_safe_observable_facts() -> Result<()> {
    let f = Fixture::new("s17-durable")?;
    fixture_read(&f)?;
    let task = registered(&f)?;
    let journal = journal(&f, &task);
    let (resume, release) = mpsc::channel();
    let mock = read_script(release, false)?;
    let (chat, events) = wire::chat(&f, mock.endpoint())?;
    let root = f.install.clone();
    std::thread::scope(|scope| -> Result<()> {
        let worker = scope.spawn(move || chat.run_task(&[], &root, ("Normal", "Médio"), task));
        let before = waiting_before_tools(&events, false);
        // Always release, even when an assertion times out, so joining cannot hang.
        let _ = resume.send(());
        before?;
        let outcome = worker.join().expect("durable fixture worker panicked")?;
        assert!(matches!(outcome, Outcome::Complete(answer) if answer.contains(ANSWER)));
        Ok(())
    })?;
    assert_eq!(mock.finish()?.len(), 2);
    assert_observed_lifecycle(events)?;
    let reopened = saved(&f)?;
    assert_eq!(
        reopened
            .task
            .trail
            .entries
            .iter()
            .filter(|entry| entry.kind == Kind::Read)
            .map(|entry| entry.status)
            .collect::<Vec<_>>(),
        [Status::Completed, Status::Error]
    );
    let disk = fs::read_to_string(journal)?;
    private_fields_not_retained(&disk);
    let disk: Value = serde_json::from_str(&disk)?;
    assert!(
        disk["task"]["trail"]["entries"].is_array(),
        "no synthetic rehydration"
    );
    assert_eq!(
        fs::read_to_string(f.project.join(GOOD_PATH))?
            .lines()
            .count(),
        4
    );
    assert!(!f.project.join(BAD_PATH).exists());
    Ok(())
}

#[test]
fn s17_legacy_loop_publishes_equivalent_lifecycle_without_a_task_journal() -> Result<()> {
    let f = Fixture::new("s17-loop")?;
    fixture_read(&f)?;
    let (resume, release) = mpsc::channel();
    let mock = read_script(release, true)?;
    let (chat, events) = wire::chat(&f, mock.endpoint())?;
    let root = f.install.clone();
    std::thread::scope(|scope| -> Result<()> {
        let worker = scope.spawn(move || {
            chat.continuous(Vec::new(), OBJECTIVE, &root, ("Normal", "Médio"), "", 1)
        });
        let before = waiting_before_tools(&events, true);
        let _ = resume.send(());
        before?;
        let answer = worker.join().expect("legacy fixture worker panicked")?;
        assert!(answer.contains(ANSWER));
        Ok(())
    })?;
    assert_eq!(mock.finish()?.len(), 2);
    assert_observed_lifecycle(events)?;
    assert!(!f.install.join("tarefas").exists());
    assert_eq!(
        fs::read_dir(f.install.join("backups/projetos"))?.count(),
        1,
        "the Loop backup must stay inside its own disposable installation"
    );
    Ok(())
}

fn active_with_untrusted_strings() -> Trail {
    let mut trail = Trail::default();
    trail.entries.push(Entry {
        id: 1,
        sequence: 1,
        kind: Kind::Read,
        target: format!("raw:{RAW},{RAW_STDOUT},{RAW_COMMAND},{HIDDEN}"),
        path: Some(GOOD_PATH.into()),
        detail: Some(format!("Authorization: Bearer {JWT}\n{PRIVATE_URL}")),
        status: Status::Running,
        started_ms: crate::task::wall_ms(),
        duration_ms: None,
    });
    trail.sequence = 1;
    trail
}

#[test]
fn s17_reopening_and_resuming_preserve_activity_identity_never_active_work() -> Result<()> {
    let f = Fixture::new("s17-recovery")?;
    fixture_read(&f)?;
    let mut task = registered(&f)?;
    task.phase = Phase::Executing;
    task.trail = active_with_untrusted_strings();
    task_store::save(&f.install, &task)?;
    let file = journal(&f, &task);
    private_fields_not_retained(&fs::read_to_string(&file)?);
    let recovered = task_store::recover(&f.install, saved(&f)?)?;
    assert_eq!(recovered.task.phase, Phase::Interrupted);
    assert_eq!(recovered.task.trail.entries.len(), 1);
    let row = &recovered.task.trail.entries[0];
    assert_eq!(
        (row.id, row.sequence, row.status),
        (1, 1, Status::Interrupted)
    );
    assert_eq!(row.path.as_deref(), Some(GOOD_PATH));
    let reloaded = saved(&f)?;
    assert_eq!(reloaded.task.trail.entries[0].id, 1);
    let resumed = task_store::resume(
        &f.install,
        &reloaded,
        &task.conversation,
        &f.project,
        &AtomicBool::new(false),
    )?;
    assert_eq!(resumed.trail.entries.len(), 1);
    assert_eq!(resumed.trail.entries[0].status, Status::Interrupted);
    assert_eq!(resumed.trail.entries[0].id, 1);
    assert_eq!(
        resumed.trail.sequence, 1,
        "next action must not reuse the interrupted id"
    );
    private_fields_not_retained(&fs::read_to_string(&file)?);
    Ok(())
}

#[test]
fn s17_legacy_conversation_accepts_no_trail_and_round_trips_a_sanitized_sidecar() -> Result<()> {
    let f = Fixture::new("s17-history")?;
    save_legacy(&f)?;
    let file = path(&f);
    let original = fs::read(&file)?;
    let (mut legacy, revision) = history::load(&f.install, &file)?;
    let turns = history::decode_trails(&legacy, 1);
    assert!(turns.iter().all(|trail| trail.entries.is_empty()));
    assert_eq!(
        original,
        fs::read(&file)?,
        "reading old history must not migrate it"
    );
    let messages = legacy["messages"].clone();
    legacy["trails"] = history::encode_trails(&[active_with_untrusted_strings()]);
    history::save(
        &f.install,
        &file,
        Some(revision),
        &serde_json::to_vec(&legacy)?,
    )?;
    let persisted = fs::read_to_string(&file)?;
    private_fields_not_retained(&persisted);
    let (again, _) = history::load(&f.install, &file)?;
    assert_eq!(
        again["messages"], messages,
        "sidecar must not rewrite prose/markdown"
    );
    let turns = history::decode_trails(&again, 1);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].entries.len(), 1);
    let row = &turns[0].entries[0];
    assert_eq!(
        (row.id, row.sequence, row.status),
        (1, 1, Status::Interrupted)
    );
    assert_eq!(row.path.as_deref(), Some(GOOD_PATH));
    Ok(())
}

#[test]
fn s17_refused_command_is_visible_but_never_dispatched_or_stored_verbatim() -> Result<()> {
    let f = Fixture::new("s17-refused-command")?;
    let task = registered(&f)?;
    let path = journal(&f, &task);
    let marker = "s17-command-should-not-run.txt";
    let command = format!("[IO.File]::WriteAllText('{marker}','{RAW_COMMAND}')");
    let proposal = command.clone();
    let mock = Mock::start(vec![step(move |request| {
        assert!(has_tool(request, "run_command"));
        Ok(calls(
            "tool_calls",
            vec![call(
                "s17-command-refused",
                "run_command",
                json!({"command":proposal,"kind":"quick","timeout_seconds":5}),
            )],
        ))
    })])?;
    let (chat, events) = wire::chat(&f, mock.endpoint())?;
    let root = f.install.clone();
    let mut reviews = 0;
    let mut command_states = Vec::new();
    let mut ids = HashSet::new();
    std::thread::scope(|scope| -> Result<()> {
        let worker = scope.spawn(move || chat.run_task(&[], &root, ("Normal", "Médio"), task));
        for event in events {
            match event {
                Event::TaskCommandReview(description, decision) => {
                    reviews += 1;
                    // Respond before asserting so a failing fixture cannot deadlock.
                    decision.send(false)?;
                    assert!(
                        description.contains(&command),
                        "individual review must show the actual command, not a summary"
                    );
                }
                Event::Activity(Update::Trail(trail)) => {
                    private_fields_not_retained(&serde_json::to_string(&trail)?);
                    for entry in trail
                        .entries
                        .iter()
                        .filter(|entry| entry.kind == Kind::Command)
                    {
                        ids.insert(entry.id);
                        if command_states.last() != Some(&entry.status) {
                            command_states.push(entry.status);
                        }
                    }
                }
                _ => {}
            }
        }
        let outcome = worker
            .join()
            .expect("durable command fixture worker panicked");
        assert!(!matches!(outcome, Ok(Outcome::Complete(_))));
        Ok(())
    })?;
    assert_eq!(reviews, 1);
    assert_eq!(ids.len(), 1);
    assert_eq!(command_states, [Status::Running, Status::Interrupted]);
    assert!(
        !f.project.join(marker).exists(),
        "the refused command actually ran"
    );
    assert_eq!(mock.finish()?.len(), 1);
    let persisted = fs::read_to_string(&path)?;
    private_fields_not_retained(&persisted);
    assert!(
        !persisted.contains(marker),
        "unapproved arguments leaked to the task journal"
    );
    let recovered = saved(&f)?;
    let entries: Vec<_> = recovered
        .task
        .trail
        .entries
        .iter()
        .filter(|entry| entry.kind == Kind::Command)
        .collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].status, Status::Interrupted);
    Ok(())
}
