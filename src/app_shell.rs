//! Navigation and display-only commands for the Sprint 18 shell.
use super::{App, Event, Result, State, Tx, windows};
use std::io::Read;

pub(super) fn connect(a: &App, tx: &Tx) {
    let tab = tx.clone();
    a.on_conversation_view_changed(move |_| {
        let _ = tab.send(Event::RefreshShell);
    });
    let filter = tx.clone();
    a.on_trajectory_filter_changed(move |_| {
        let _ = filter.send(Event::RefreshShell);
    });
    let pages = tx.clone();
    a.on_trajectory_page_changed(move |_| {
        let _ = pages.send(Event::RefreshShell);
    });
    let command = tx.clone();
    a.on_shell_command(move |name| {
        let _ = command.send(Event::ShellCommand(name.into()));
    });
}

impl State {
    pub(super) fn shell_command(&mut self, a: &App, name: &str) -> Result<()> {
        if name == "quit" {
            return self.action(a, "exit");
        }
        if a.get_page() != 0 {
            return Ok(());
        }
        if name == "copy-last" {
            if self.history.len() >= 2
                && self.history.len().is_multiple_of(2)
                && let Some(answer) = self.history.last()
            {
                clipboard_win::set_clipboard_string(answer)
                    .map_err(|_| "Não foi possível copiar")?;
                a.set_note("Última resposta copiada.".into());
            }
            return Ok(());
        }
        if a.get_busy() {
            return Ok(());
        }
        let (title, body) = match name {
            "about" => {
                a.invoke_show_about(
                    format!(
                        "Gume · Sprint 18\nVersão {}\nAssistente local para Windows.",
                        env!("CARGO_PKG_VERSION")
                    )
                    .into(),
                );
                return Ok(());
            }
            "guide" => {
                // Only the installed guide, read as text. No shell, HTML,
                // dynamic destination, or opening of other local documents.
                const LIMIT: u64 = 256 * 1024;
                let mut text = String::new();
                let guide = self.root.join("painel/Guia-Gume.md");
                // Fall back only when the new filename is absent, never on validation errors.
                let guide = match std::fs::symlink_metadata(&guide) {
                    Ok(_) => guide,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        self.root.join("painel/Guia-Bobo-AI.md")
                    }
                    Err(e) => return Err(e.into()),
                };
                windows::regular(&guide)?
                    .take(LIMIT + 1)
                    .read_to_string(&mut text)?;
                if text.len() as u64 > LIMIT {
                    return Err("O Guia do Gume excedeu o limite de leitura.".into());
                }
                (
                    "Guia do Gume",
                    text.trim_start_matches('\u{feff}').to_owned(),
                )
            }
            _ => return Ok(()),
        };
        self.link_task_details(a, &body, &[]);
        a.set_overview_title(title.into());
        a.set_status_text(body.into());
        a.set_page(13);
        Ok(())
    }
}
