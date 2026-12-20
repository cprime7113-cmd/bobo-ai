#![windows_subsystem = "windows"]
mod activity;
mod activity_privacy;
mod app_activity;
mod app_shell;
mod auto_policy;
#[cfg(feature = "qa")]
mod auto_ui_qa;
mod backup;
mod bm25;
mod cache;
mod chat;
mod checkpoint;
mod context;
mod conversation_views;
mod creation;
mod engine;
mod executor;
mod explorer;
mod history;
mod investigate;
mod knowledge;
mod local_paths;
mod long;
mod lsp;
mod lsp_proto;
mod mcp;
mod perf;
mod project;
mod repomap;
#[cfg(feature = "qa")]
mod research_panel_qa;
mod search;
mod skills;
#[cfg(test)]
#[path = "../tests/sprint16/engine.rs"]
mod sprint16_engine_harness;
#[cfg(test)]
#[path = "../tests/sprint17/mod.rs"]
mod sprint17_harness;
mod task;
mod task_store;
mod vision;
#[cfg(feature = "qa")]
mod vision_drop_qa;
#[cfg(feature = "qa")]
mod vision_layout_qa;
mod web;
mod window_chrome;
pub(crate) use web::research;
mod ui_text;
mod web_rank;
mod windows;
slint::slint! { #[edition = "1.19"] import { ResearchStep } from "pesquisa_painel.slint"; import { App, SourceRow, QuickEntry, MessageBlock, TextRun, ActivityRow, DiffRow, Turn, TrajectoryGroup, StatMetric } from "ui.slint"; export { ResearchStep, App, SourceRow, QuickEntry, MessageBlock, TextRun, ActivityRow, DiffRow, Turn, TrajectoryGroup, StatMetric } }
include!("app.rs");
