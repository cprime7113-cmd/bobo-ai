//! Volatile provenance of the current turn. No prompts, assistant text, page text,
//! model reasoning, raw failure strings, headers or credentials are stored here.
use super::*;
use std::sync::atomic::AtomicI32;

const CAP: usize = 48;
static NEXT: AtomicI32 = AtomicI32::new(1);
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PanelRow {
    pub title: String,
    pub detail: String,
    pub source_index: i32,
    url: Option<String>,
}
#[derive(Default)]
pub(super) struct Log {
    rows: Vec<PanelRow>,
    finished: bool,
}
impl Log {
    fn push(&mut self, title: &str, detail: String, url: Option<String>) {
        // Suppress identical terminal states; independent requests remain observable.
        let id = if url.is_some() {
            NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < i32::MAX).then(|| n + 1)
            })
            .unwrap_or(-1)
        } else {
            -1
        };
        if self.rows.len() >= CAP {
            self.rows.remove(0);
        }
        self.rows.push(PanelRow {
            title: title.to_owned(),
            detail,
            source_index: id,
            url,
        });
    }
}
fn link(s: &str) -> Option<Target> {
    if s.len() > 1300
        || s.contains(['?', '#', '@', '%'])
        || research::private_url(s)
        || !crate::windows::public_url(s)
    {
        return None;
    }
    target(s)
        .ok()
        .filter(|t| t.secure && t.port == 443 && t.host.contains('.'))
}
fn cited(text: &str, u: &str) -> bool {
    static LINKS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"https?://[^\s<>"'\x60\]\)]+"#).unwrap());
    LINKS
        .find_iter(text)
        .any(|m| m.as_str().trim_end_matches(['.', ',', ';', ':', '!']) == u)
}
impl Turn {
    pub(crate) fn panel_processing(&self) -> bool {
        self.panel_inflight.load(Ordering::Acquire) > 0
    }
    pub(crate) fn panel_is_watched(&self) -> bool {
        self.panel_watched.load(Ordering::Relaxed)
    }
    pub(crate) fn watch_panel(&self, v: bool) {
        self.panel_watched.store(v, Ordering::Relaxed);
    }
    pub(crate) fn panel_rows(&self) -> Vec<PanelRow> {
        self.panel.lock().unwrap().rows.clone()
    }
    pub(crate) fn panel_sent(&self, query: Option<&str>, _provider: &str) {
        let Some(q) = query else { return };
        let approved = self
            .planned_queries()
            .is_some_and(|inputs| inputs.iter().any(|allowed| allowed == q));
        let detail = if approved {
            q.chars().take(160).collect()
        } else {
            "Consulta pública; termos manuais ocultos.".into()
        };
        self.panel
            .lock()
            .unwrap()
            .push("Consulta enviada", detail, None);
    }
    pub(crate) fn panel_opened(&self, source: &WebSource) {
        if !self.ledger.lock().unwrap().contains_page(&source.url) {
            return;
        }
        let Some(t) = target(&source.url)
            .ok()
            .filter(|t| t.secure && t.port == 443)
        else {
            return;
        };
        let detail = if source.from_cache {
            format!("{} · cache local", t.host)
        } else {
            t.host
        };
        let url = link(&source.url).map(|t| t.url);
        let mut log = self.panel.lock().unwrap();
        if log
            .rows
            .iter()
            .any(|r| r.title == "Página aberta" && r.url.is_some() && r.url == url)
        {
            return;
        }
        log.push("Página aberta", detail, url);
    }
    pub(crate) fn panel_failed(&self) {
        let mut log = self.panel.lock().unwrap();
        if !log.rows.last().is_some_and(|r| r.title == "Falha") {
            log.push(
                "Falha",
                "Uma consulta ou leitura não foi concluída.".into(),
                None,
            )
        }
    }
    pub(crate) fn panel_finished(&self, answer: Option<&str>) {
        let mut log = self.panel.lock().unwrap();
        if log.finished || log.rows.is_empty() {
            return;
        }
        log.finished = true;
        let sources = log
            .rows
            .iter()
            .filter(|r| r.title == "Página aberta")
            .filter_map(|r| r.url.clone())
            .collect::<Vec<_>>();
        let mut used = false;
        for url in sources {
            if answer.is_some_and(|s| cited(s, &url))
                && let Some(t) = link(&url)
            {
                log.push("Fonte citada", t.host, Some(url));
                used = true;
            }
        }
        if !used {
            log.push(
                "Não verificado",
                "A resposta não citou uma página pública aberta neste turno.".into(),
                None,
            );
        }
    }
    pub(crate) fn panel_url(&self, index: i32) -> Option<String> {
        if index < 0 {
            return None;
        }
        let url = self
            .panel
            .lock()
            .unwrap()
            .rows
            .iter()
            .find(|r| r.source_index == index)?
            .url
            .clone()?;
        let t = link(&url)?;
        self.ledger
            .lock()
            .unwrap()
            .contains_page(&t.url)
            .then_some(t.url)
    }
    pub(crate) fn clear_panel(&self) {
        *self.panel.lock().unwrap() = Log::default();
    }
    #[cfg(feature = "qa")]
    pub(crate) fn panel_fixture_open(&self, s: &WebSource) {
        self.ledger.lock().unwrap().open(
            s.clone(),
            "Leitura sintética pública exclusivamente para o teste controlado do painel.",
            None,
            None,
        );
        self.panel_opened(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_rows_are_redacted_and_never_turn_manual_text_into_links() {
        let w = Turn::default();
        for _ in 0..80 {
            w.panel_sent(Some("private-project-XYZ C:\\Users\\Private\\x"), "ignored");
        }
        let rows = w.panel_rows();
        assert_eq!(rows.len(), 48);
        assert!(rows.iter().all(|r| r.title == "Consulta enviada"
            && !r.detail.contains("Private")
            && r.source_index < 0));
        w.panel_failed();
        w.panel_finished(Some("https://example.org/unknown"));
        assert_eq!(w.panel_rows().last().unwrap().title, "Não verificado");
        assert!(w.panel_rows().iter().all(|r| r.source_index < 0));
    }
    #[test]
    fn similar_or_unopened_links_are_not_citations_and_unsafe_urls_are_inert() {
        assert!(cited(
            "Abrimos [a](https://example.org/a).",
            "https://example.org/a"
        ));
        for s in [
            "https://example.org/ab",
            "https://example.org/a?private=x",
            "https://other.example.org/a",
        ] {
            assert!(!cited(s, "https://example.org/a"));
        }
        for u in [
            "http://example.org/a",
            "file:///C:/private",
            "https://example.org/?token=value",
            "https://name@example.org/a",
            "https://127.0.0.1/a",
            "https://example.org/a#part",
            "https://example.org/%40private",
        ] {
            assert!(link(u).is_none());
        }
        let w = Turn::default();
        let source = WebSource {
            url: "https://example.org/unopened".into(),
            title: "private".into(),
            domain: "example.org".into(),
            authority: "geral".into(),
            from_cache: false,
            fetched_at: None,
        };
        w.panel_opened(&source);
        assert!(w.panel_rows().is_empty());
    }
}
