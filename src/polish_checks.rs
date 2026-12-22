//! Isolated polish regressions. No installed engine, model or project is used.

use super::{Chat, Connection, Session, ToolScope};
use crate::{Event, Result, checkpoint, engine};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener},
    os::windows::fs::MetadataExt,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

struct Fixture {
    temp: PathBuf,
    root: PathBuf,
    install: PathBuf,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let temp = std::env::temp_dir().canonicalize()?;
        let root = temp.join(format!(
            "gume-polish-regression-{}-{}",
            std::process::id(),
            crate::stamp()
        ));
        fs::create_dir(&root)?;
        let fixture = Self {
            temp,
            install: root.join("install"),
            project: root.join("project"),
            root,
        };
        fs::create_dir(&fixture.install)?;
        fs::create_dir(&fixture.project)?;
        Ok(fixture)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let checked = self.root.canonicalize().ok();
        if checked.as_ref() == Some(&self.root)
            && self.root.parent() == Some(self.temp.as_path())
            && self
                .root
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("gume-polish-regression-"))
            && self
                .root
                .symlink_metadata()
                .is_ok_and(|meta| meta.file_attributes() & 0x400 == 0)
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn early_stop_before_socket_registration_closes_peer_without_post() -> Result<()> {
    let fixture = Fixture::new()?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let url = format!("http://127.0.0.1:{}/v1", listener.local_addr()?.port());
    let profile = engine::EngineProfile::new(
        engine::EngineKind::Custom,
        Some(&url),
        Some("fixture-local"),
        None,
    )?;
    let cancel = Arc::new(AtomicBool::new(false));
    let connection = Connection::default();
    let chat = Chat {
        session: Session {
            engine: profile,
            ..Session::default()
        },
        connection: connection.clone(),
        detached: false,
        folder: fixture.project.clone(),
        tx: mpsc::channel().0,
        cancel: cancel.clone(),
    };
    let reached = std::cell::Cell::new(false);
    let completion = chat.completion_inner(
        &json!({"model":"fixture-local", "messages":[]}),
        || {
            reached.set(true);
            cancel.store(true, Ordering::Release);
            connection.stop();
        },
    );
    assert!(reached.get(), "fixture did not reach the connected, unregistered phase");
    listener.set_nonblocking(true)?;
    let until = Instant::now() + Duration::from_secs(1);
    let (mut peer, remote) = loop {
        match listener.accept() {
            Ok(connection) => break connection,
            Err(error) if error.kind() == ErrorKind::WouldBlock && Instant::now() < until => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(format!("No connected loopback peer: {error}").into()),
        }
    };
    assert!(remote.ip().is_loopback());
    peer.set_nonblocking(false)?;
    peer.set_read_timeout(Some(Duration::from_millis(750)))?;
    let slot_empty = connection.0.lock().unwrap().is_none();
    let observed = peer.read(&mut [0_u8; 1]);
    // Clear any retained socket in the negative baseline before asserting.
    connection.stop();
    let canceled = completion.err().is_some_and(|error| {
        matches!(
            error.downcast_ref::<super::task_runner::Stop>(),
            Some(super::task_runner::Stop::Cancelled)
        )
    });
    let peer_closed = matches!(&observed, Ok(0))
        || matches!(&observed, Err(e) if matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted));
    assert!(canceled, "expected cancellation before writing a POST");
    assert!(
        slot_empty && peer_closed,
        "pre-register Stop left clone or peer open: slot_empty={slot_empty}, observed={observed:?}"
    );
    eprintln!("pre-register Stop: slot empty, peer closed with zero POST bytes");
    Ok(())
}

#[test]
fn full_chat_turn_stops_after_visible_loopback_chunk() -> Result<()> {
    let fixture = Fixture::new()?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let url = format!("http://127.0.0.1:{}/v1", listener.local_addr()?.port());
    let profile = engine::EngineProfile::new(
        engine::EngineKind::Custom,
        Some(&url),
        Some("fixture-local"),
        None,
    )?;
    let (stopped, wait_for_stop) = mpsc::channel();
    let (peer_done, peer_result) = mpsc::channel();
    let retry_listener = listener.try_clone()?;
    let witness_peer = move || -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, address)) if address.ip().is_loopback() => break socket,
                Ok(_) => return Err("Mock received a non-loopback connection".into()),
                Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e.into()),
            }
        };
        // Winsock accept inherits the listening socket mode. Only accept
        // is polled, so reads on the accepted peer must use blocking deadlines.
        socket
            .set_nonblocking(false)
            .map_err(|error| format!("Could not configure the mock peer: {error}"))?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        socket.set_write_timeout(Some(Duration::from_secs(3)))?;
        let body = {
            let mut reader = BufReader::new(&mut socket);
            let mut line = String::new();
            reader
                .read_line(&mut line)
                .map_err(|error| format!("Could not read the fixture request line: {error}"))?;
            assert_eq!(line.trim_end(), "POST /v1/chat/completions HTTP/1.1");
            let mut length = 0usize;
            for _ in 0..16 {
                line.clear();
                if reader.read_line(&mut line)? == 0 || line.trim_end().is_empty() {
                    break;
                }
                if let Some(value) = line.strip_prefix("Content-Length: ") {
                    length = value.trim().parse()?;
                }
            }
            assert!((1..=65_536).contains(&length));
            let mut body = vec![0; length];
            reader
                .read_exact(&mut body)
                .map_err(|error| format!("Could not read the fixture request body: {error}"))?;
            body
        };
        let request: Value = serde_json::from_slice(&body)?;
        assert_eq!(request["model"], "fixture-local");
        assert_eq!(request["stream"], true);
        assert_eq!(
            request["messages"]
                .as_array()
                .and_then(|messages| messages.last())
                .and_then(|message| message["content"].as_str()),
            Some("Pergunta descartavel de QA")
        );

        // Deliver the headers and the only delta together. Leave the body unfinished.
        socket.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 4096\r\n\r\n\
              data: {\"choices\":[{\"delta\":{\"content\":\"TRECHO-LOOPBACK\"}}]}\n\n",
        )?;
        // Arm the existing three-second peer read deadline only after Stop was called.
        wait_for_stop
            .recv_timeout(Duration::from_secs(7))
            .map_err(|error| format!("Mock did not reach the Stop phase: {error}"))?;
        let mut witness = [0u8; 1];
        match socket.read(&mut witness) {
            Ok(0) => Ok(()),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                ) =>
            {
                Ok(())
            }
            Ok(_) => Err("Mock peer received unexpected data after Stop".into()),
            Err(e) => Err(format!("Mock peer did not observe EOF or reset after Stop: {e}").into()),
        }
    };
    let mock = thread::spawn(move || {
        let _ = peer_done.send(witness_peer());
    });
    let cancel = Arc::new(AtomicBool::new(false));
    let connection = Connection::default();
    let (tx, rx) = mpsc::channel();
    let (done, result) = mpsc::channel();
    let chat = Chat {
        session: Session {
            engine: profile,
            ..Default::default()
        },
        connection: connection.clone(),
        detached: false,
        tx,
        folder: fixture.project.clone(),
        cancel: cancel.clone(),
    };
    let install = fixture.install.clone();
    let worker = thread::spawn(move || {
        let answer = chat.run(
            &[],
            "Pergunta descartavel de QA",
            false,
            &install,
            ("Econômico", "none"),
            false,
        );
        let _ = done.send(answer);
    });
    let until = Instant::now() + Duration::from_secs(5);
    let mut saw_chunk = false;
    while let Ok(event) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
        if matches!(event, Event::Chunk(text) if text.contains("TRECHO-LOOPBACK")) {
            saw_chunk = true;
            break;
        }
    }
    let was_active = connection.0.lock().unwrap().is_some();
    let returned_before_stop = !matches!(result.try_recv(), Err(mpsc::TryRecvError::Empty));
    let stop = Instant::now();
    cancel.store(true, Ordering::Release);
    connection.stop();
    let _ = stopped.send(());
    let slot_cleared = connection.0.lock().unwrap().is_none();

    // Run cleanup before reporting a missing chunk, and never join hung workers.
    let res = result.recv_timeout(Duration::from_secs(2));
    let stop_elapsed = stop.elapsed();
    let peer = peer_result.recv_timeout(Duration::from_secs(4));
    if res.is_ok() {
        worker.join().expect("Chat worker panicked");
    }
    if peer.is_ok() {
        mock.join().expect("Loopback mock panicked");
    }
    assert!(
        saw_chunk,
        "The first visible response chunk was not emitted"
    );
    assert!(was_active, "Stop did not have an active socket to close");
    assert!(!returned_before_stop, "Chat worker returned before Stop");
    assert!(slot_cleared, "Stop retained the active socket");
    let res = res.map_err(|error| format!("Chat worker did not return after Stop: {error}"))?;
    assert!(res.is_err(), "Partial result was incorrectly committed");
    peer.map_err(|error| format!("Mock peer did not finish after Stop: {error}"))??;
    // The cloned Winsock listener must be explicitly nonblocking before
    // asserting that a second connection is not waiting.
    retry_listener.set_nonblocking(true)?;
    assert!(
        matches!(retry_listener.accept(), Err(error) if error.kind() == ErrorKind::WouldBlock),
        "Stop opened an extra loopback connection"
    );
    eprintln!(
        "loopback Stop: confirmed visible chunk, closed peer, {} ms",
        stop_elapsed.as_millis()
    );
    Ok(())
}

#[test]
fn approved_powershell_mutation_is_not_labeled_checkpointed() -> Result<()> {
    let fixture = Fixture::new()?;
    let tracked = fixture.project.join("tracked.txt");
    let shell = fixture.project.join("shell.txt");
    fs::write(&tracked, b"original")?;
    let key = checkpoint::conversation_key("polish-audit-fixture");
    let turn = checkpoint::Turn::new(&fixture.install, &fixture.project, &key)?;
    let (tx, rx) = mpsc::channel();
    let owner = Chat {
        session: Session {
            checkpoint: Some(turn.clone()),
            ..Default::default()
        },
        connection: Default::default(),
        detached: false,
        tx,
        folder: fixture.project.clone(),
        cancel: Default::default(),
    };
    let install = fixture.install.clone();
    let (done, result) = mpsc::channel();
    let worker = thread::spawn(move || {
        let operation = (|| -> Result<()> {
            let mut scope = ToolScope::new(true, Some(&install), Duration::from_secs(12));
            let edit = json!({"name":"write_file","arguments":json!({"path":"tracked.txt","content":"novo"}).to_string()});
            owner.execute_tool(&edit, &mut scope)?;
            let shell = json!({"name":"run_command","arguments":json!({"command":"$ErrorActionPreference = 'Stop'; [IO.File]::WriteAllText((Join-Path (Get-Location) 'shell.txt'), 'shell aprovado')"}).to_string()});
            let report = owner.execute_tool(&shell, &mut scope)?;
            assert!(report.starts_with("OK "), "{report}");
            Ok(())
        })();
        let _ = done.send(operation);
    });
    let mut reviewed_diff = false;
    let mut reviewed_shell = false;
    let until = Instant::now() + Duration::from_secs(18);
    while !reviewed_shell {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now()))? {
            Event::LocalDiff(title, _, reply) => {
                assert!(!reviewed_diff && title.contains("tracked.txt"));
                reviewed_diff = true;
                reply.send(true)?;
            }
            Event::Review(text, reply) => {
                assert!(reviewed_diff && text.contains("PowerShell") && text.contains("shell.txt"));
                reviewed_shell = true;
                reply.send(true)?;
            }
            _ => {}
        }
    }
    result.recv_timeout(Duration::from_secs(15))??;
    worker.join().expect("Agent worker panicked");
    assert_eq!(fs::read(&tracked)?, b"novo");
    assert_eq!(fs::read(&shell)?, b"shell aprovado");
    let plan = checkpoint::preview(
        &fixture.install,
        &fixture.project,
        &key,
        &turn
            .id()
            .ok_or("Tracked write did not produce a checkpoint")?,
    )?;
    assert!(plan.text().contains("tracked.txt"));
    assert!(plan.text().contains("Comandos de shell"));
    assert!(!plan.text().contains("shell.txt"));
    checkpoint::restore(&plan, &AtomicBool::new(false))?;
    assert_eq!(fs::read(&tracked)?, b"original");
    assert_eq!(fs::read(&shell)?, b"shell aprovado");
    Ok(())
}
