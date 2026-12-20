//! Snapshot tests only for the immutable baseline, never wired into the candidate.
#[path = "wire.rs"]
mod wire;

use crate::{Event, Result};
use serde_json::json;
use std::{fs, sync::mpsc, thread};

fn deny_all(events: mpsc::Receiver<Event>) -> thread::JoinHandle<(Vec<String>, usize)> {
    thread::spawn(move || {
        let mut tools = Vec::new();
        let mut reviews = 0;
        for e in events {
            match e {
                Event::Tool(tool) => tools.push(tool),
                Event::Review(_, reply)
                | Event::LocalDiff(_, _, reply)
                | Event::WebReview(_, _, reply)
                | Event::McpReview(_, reply)
                | Event::LspApproval(_, reply)
                | Event::KnowledgeReview(_, reply) => {
                    let _ = reply.send(false);
                    reviews += 1;
                }
                _ => {}
            }
        }
        (tools, reviews)
    })
}

#[test]
fn s16_baseline_reproduces_text_length_taken_as_success_without_files() -> Result<()> {
    let fixture = wire::Fixture::new("before-text-length")?;
    fs::write(fixture.project.join("anotacoes.txt"), "Produto exemplo\n")?;
    let mocked = wire::Mock::start(vec![
        wire::step(|req| {
            assert_eq!(req["max_tokens"], 3_072);
            assert!(wire::has_tool(req, "repo_map"));
            assert!(
                req["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|m| { m["role"] == "user" && m["content"] == wire::SITE_REQUEST })
            );
            Ok(wire::calls(
                "tool_calls",
                vec![
                    wire::call("mapped", "repo_map", json!({})),
                    wire::call("listed", "list_files", json!({"path":"."})),
                ],
            ))
        }),
        wire::step(move |req| {
            for id in ["mapped", "listed"] {
                assert!(
                    req["messages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|m| { m["role"] == "tool" && m["tool_call_id"] == id })
                );
            }
            Ok(wire::text(
                "length",
                "Começo do plano de loja: primeiro a estrutura",
                3_072,
            ))
        }),
    ])?;
    let (chat, events) = wire::chat(&fixture, mocked.endpoint())?;
    let guard = deny_all(events);
    let result = chat.run(
        &[],
        wire::SITE_REQUEST,
        true,
        &fixture.install,
        ("Equilibrado", "high"),
        false,
    );
    drop(chat);
    assert_eq!(mocked.finish()?.len(), 2);
    let (tools, reviews) = guard.join().unwrap();
    let incorrectly_successful = result?;
    assert!(incorrectly_successful.contains("Resposta cortada pelo limite"));
    assert!(incorrectly_successful.contains("Peça para continuar"));
    assert_eq!(reviews, 0);
    assert_eq!(tools.len(), 2);
    assert!(tools[0].starts_with("repo_map: sucesso"));
    assert!(tools[1].starts_with("list_files: sucesso"));
    assert_eq!(wire::project_entries(&fixture.project)?, ["anotacoes.txt"]);
    println!(
        "baseline incident: 3072 requested; 2 HTTP requests, repo_map/list_files, fake successful truncation, no artifact"
    );
    Ok(())
}

#[test]
fn s16_baseline_rejects_partial_write_but_aborts_entire_turn() -> Result<()> {
    let fixture = wire::Fixture::new("before-write-length")?;
    let mocked = wire::Mock::start(vec![wire::reply(wire::calls(
        "length",
        vec![
            wire::call(
                "would-be-valid",
                "write_file",
                json!({"path":"never.txt", "content":"não publicar"}),
            ),
            wire::raw_call(
                "truncated",
                "write_file",
                "{\"path\":\"broken.txt\",\"content\":\"<html",
            ),
        ],
    ))])?;
    let (chat, events) = wire::chat(&fixture, mocked.endpoint())?;
    let guard = deny_all(events);
    let result = chat.run(
        &[],
        wire::SITE_REQUEST,
        true,
        &fixture.install,
        ("Equilibrado", "high"),
        false,
    );
    drop(chat);
    let (tools, reviews) = guard.join().unwrap();
    assert_eq!(
        mocked.finish()?.len(),
        1,
        "baseline emits no corrective continuation"
    );
    assert!(result.unwrap_err().to_string().contains("Lote incompleto"));
    assert!(tools.is_empty());
    assert_eq!(reviews, 0);
    assert!(wire::project_entries(&fixture.project)?.is_empty());
    println!("baseline torn-write: one request, zero dispatches/reviews/files, no recovery");
    Ok(())
}
