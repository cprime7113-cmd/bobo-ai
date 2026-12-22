//! Read-only conversation views. The transcript stores *pairs*, with identically
//! padded activity/telemetry/source slots. A task record is not a turn ID.
use crate::{
    activity::{Kind, Status, Trail},
    activity_privacy,
    history::{TurnTelemetry, WebSource},
    task::Usage,
    task_store,
};
use std::borrow::Cow;

pub(crate) fn b4_milliseconds(value: Option<std::time::Duration>) -> String {
    value.map_or_else(|| "indisponível".into(), |time|
        format!("{:.1} ms", time.as_secs_f64() * 1000.0).replace('.', ","))
}

pub(crate) fn b4_legacy_telemetry(data: Option<&TurnTelemetry>) -> String {
    let perf = data.map_or_else(
        || "Tokens/s e duração registrada: indisponíveis".into(),
        |turn| {
            let estimation = if turn.estimated { " (estimados)" } else { " (relatados)" };
            let rate = if turn.tokens > 0 && turn.generation_ms > 0 {
                format!("{:.1}", turn.tokens as f64 * 1000.0 / turn.generation_ms as f64).replace('.', ",")
            } else { "indisponíveis".into() };
            format!("Tokens/s{estimation}: {rate} · duração registrada: {} ms", turn.elapsed_ms)
        },
    );
    format!("{perf}\nRAM e VRAM deste turno: indisponíveis (sem amostra atribuível ao turno).")
}


pub(crate) struct Group<'a> {
    pub title: String,
    pub subtitle: String,
    pub trail: Option<Cow<'a, Trail>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Metric {
    pub label: String,
    pub value: String,
    pub detail: String,
}

const NO_DATA: &str = "—";
const GENERIC: &str = "Pedido do usuário";

fn request_title(raw: &str) -> String {
    // Use only a bounded, complete first line of the *user's own message*.
    // Never fall through to tool output, embedded files, or the assistant reply.
    const LIMIT: usize = 512;
    let end = raw
        .as_bytes()
        .iter()
        .take(LIMIT + 1)
        .position(|&c| c == b'\n');
    let line = match end {
        Some(n) => &raw[..n],
        None if raw.len() <= LIMIT => raw,
        None => return GENERIC.into(),
    }
    .trim();
    // Reuse the activity storage policy (credentials, email, private paths,
    // raw stdout/stderr and reasoning markers) before making a second display.
    const EXTRA: &[&str] = &[
        "senha",
        "token",
        "api key",
        "api-key",
        "chave",
        "cookie",
        "chain_of_thought",
        "sk-",
        "ssh-",
        "://",
        "-----",
    ];
    let lower = line.to_lowercase();
    let suspicious_word = |word: &str| {
        let word = word.trim_matches(|c: char| {
            matches!(
                c,
                '.' | ',' | ':' | ';' | '?' | '!' | '(' | ')' | '"' | '\'' | '\u{60}'
            )
        });
        word.len() > 48 || (word.contains('/') && activity_privacy::relative_path(word).is_none())
    };
    if line.is_empty()
        || activity_privacy::unsafe_display_text(line)
        || line.contains(['<', '>', '{', '}', '|', '=', '$', '\\', '@'])
        || line.starts_with(['[', '#', '~', '\u{60}'])
        || EXTRA.iter().any(|marker| lower.contains(marker))
        || line.split_whitespace().any(suspicious_word)
    {
        return GENERIC.into();
    }
    let text = task_store::redact_text(line);
    if text != line {
        return GENERIC.into();
    }
    let mut chars = text.chars();
    let mut title: String = chars.by_ref().take(84).collect();
    if chars.next().is_some() {
        title.push('…');
    }
    title
}

fn matches_filter(filter: i32, kind: Kind, status: Status) -> bool {
    match filter {
        1 => matches!(
            kind,
            Kind::Read | Kind::List | Kind::Edit | Kind::Write | Kind::Backup
        ),
        2 => matches!(kind, Kind::Command | Kind::Verify),
        3 => matches!(kind, Kind::Search | Kind::WebSearch | Kind::WebRead),
        4 => status == Status::Error,
        _ => true,
    }
}

// UTC calendar date from the saved Unix timestamp. No invented date for old
// histories and no call to the clock; 400-year cycles repeat in 146097 days.
fn when(ms: Option<u64>) -> Option<String> {
    let ms = ms.filter(|x| (1..=253_402_300_799_999).contains(x))?;
    let days = (ms / 86_400_000) as i64 + 719_468;
    let era = days / 146_097;
    let day = days % 146_097;
    let year_in_era = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    let day_in_year = day - (365 * year_in_era + year_in_era / 4 - year_in_era / 100);
    let march_month = (5 * day_in_year + 2) / 153;
    let d = day_in_year - (153 * march_month + 2) / 5 + 1;
    let m = if march_month < 10 {
        march_month + 3
    } else {
        march_month - 9
    };
    let y = year_in_era + era * 400 + i64::from(m <= 2);
    let h = ms / 3_600_000 % 24;
    let min = ms / 60_000 % 60;
    Some(format!("{d:02}/{m:02}/{y:04} · {h:02}:{min:02} UTC"))
}

fn recorded(t: &Trail) -> bool {
    t.count() != 0 || t.started_ms.is_some()
}

fn n_actions(n: usize) -> String {
    format!("{n} {}", if n == 1 { "ação" } else { "ações" })
}

pub(crate) fn group<'a>(title: &str, trail: Option<&'a Trail>, filter: i32) -> Group<'a> {
    let title = request_title(title);
    let Some(t) = trail.filter(|t| recorded(t)) else {
        return Group {
            title,
            subtitle: "Sem trilha registrada para este turno.".into(),
            trail: None,
        };
    };
    let all = !(1..=4).contains(&filter);
    // Use the persistence privacy allowlist here too: immediately after saving,
    // history can still contain the in-memory rather than decoded entry.
    let mut safe = Trail {
        workdir: t
            .workdir
            .as_deref()
            .and_then(activity_privacy::relative_path),
        sequence: t.sequence,
        omitted: if all { t.omitted } else { 0 },
        started_ms: t.started_ms,
        ended_ms: t.ended_ms,
        active_ms: t.active_ms,
        ..Trail::default()
    };
    safe.entries = t
        .entries
        .iter()
        .filter(|e| matches_filter(filter, e.kind, e.status))
        .map(activity_privacy::durable_entry)
        .collect();
    let mut desc = if all {
        format!(
            "{} {}",
            n_actions(safe.count()),
            if safe.count() == 1 {
                "registrada"
            } else {
                "registradas"
            }
        )
    } else if safe.entries.is_empty() {
        "Nenhuma ação identificada neste filtro".into()
    } else {
        format!("{} neste filtro", n_actions(safe.entries.len()))
    };
    if !all && t.omitted != 0 {
        desc.push_str(&format!(
            " · {} sem classificação",
            n_actions(t.omitted as usize)
        ));
    }
    if let Some(at) = when(t.started_ms) {
        desc.push_str(" · ");
        desc.push_str(&at);
    }
    let displayed = if safe.count() == 0 {
        None
    } else if &safe == t {
        Some(Cow::Borrowed(t))
    } else {
        Some(Cow::Owned(safe))
    };
    Group {
        title,
        subtitle: desc,
        trail: displayed,
    }
}

pub(crate) fn groups<'a>(messages: &[String], trails: &'a [Trail], filter: i32) -> Vec<Group<'a>> {
    groups_page(messages, trails, filter, 0, usize::MAX)
}

pub(crate) fn groups_page<'a>(
    messages: &[String],
    trails: &'a [Trail],
    filter: i32,
    from_pair: usize,
    limit: usize,
) -> Vec<Group<'a>> {
    messages
        .as_chunks::<2>()
        .0
        .iter()
        .enumerate()
        .skip(from_pair)
        .take(limit)
        .map(|(i, pair)| {
            let mut g = group(&pair[0], trails.get(i), filter);
            g.title = format!("{} · {}", i + 1, g.title);
            g
        })
        .collect()
}

fn card(label: &str, value: String, detail: String) -> Metric {
    Metric {
        label: label.into(),
        value,
        detail,
    }
}
fn coverage(n: usize, total: usize) -> String {
    if n == 0 {
        return "Sem medição registrada".into();
    }
    format!(
        "{n} de {total} {}",
        if total == 1 { "turno" } else { "turnos" }
    )
}
fn value(n: usize, text: impl FnOnce() -> String) -> String {
    if n == 0 { NO_DATA.into() } else { text() }
}
fn sec(ms: u128) -> String {
    if ms < 1_000 {
        return format!("{ms} ms");
    }
    let s = ms / 1_000;
    if s >= 3600 {
        format!("{} h {:02} min", s / 3600, s / 60 % 60)
    } else if s >= 60 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{},{} s", s, ms % 1_000 / 100)
    }
}

pub(crate) fn metrics(
    pairs: usize,
    telemetry: &[Option<TurnTelemetry>],
    sources: &[Vec<WebSource>],
    trails: &[Trail],
    current_task: Option<&Usage>,
) -> Vec<Metric> {
    let (mut elapsed, mut tokens, mut rated_tokens, mut gen_ms) = (0u128, 0u128, 0u128, 0u128);
    let (mut n_time, mut n_tokens, mut n_rate) = (0, 0, 0);
    let (mut estimated, mut estimated_rate) = (false, false);
    for t in telemetry.iter().take(pairs).flatten() {
        elapsed += u128::from(t.elapsed_ms);
        n_time += 1;
        if t.tokens != 0 {
            tokens += u128::from(t.tokens);
            n_tokens += 1;
            estimated |= t.estimated;
            if t.generation_ms != 0 {
                gen_ms += u128::from(t.generation_ms);
                rated_tokens += u128::from(t.tokens);
                n_rate += 1;
                estimated_rate |= t.estimated;
            }
        }
    }
    let (mut actions, mut errors, mut n_trails, mut omitted) = (0u128, 0u128, 0, false);
    for t in trails.iter().take(pairs).filter(|t| recorded(t)) {
        n_trails += 1;
        actions += t.count() as u128;
        omitted |= t.omitted != 0;
        errors += t
            .entries
            .iter()
            .filter(|e| e.status == Status::Error)
            .count() as u128;
    }
    let (mut sources_found, mut n_sources) = (0u128, 0);
    for s in sources.iter().take(pairs).filter(|s| !s.is_empty()) {
        n_sources += 1;
        sources_found += s.len() as u128;
    }
    let counts = |n: u128, est: bool| format!("{}{n}", if est { "~" } else { "" });
    let mut error_detail = coverage(n_trails, pairs);
    if omitted {
        error_detail.push_str(" · ações agrupadas sem estado individual");
    }
    let mut cards = vec![
        card(
            "Tempo das respostas",
            value(n_time, || sec(elapsed)),
            coverage(n_time, pairs),
        ),
        card(
            "Tokens gerados",
            value(n_tokens, || counts(tokens, estimated)),
            coverage(n_tokens, pairs),
        ),
        card(
            "Velocidade de geração",
            value(n_rate, || {
                let rate10 = (rated_tokens * 10_000 + gen_ms / 2) / gen_ms;
                format!(
                    "{}{},{} tok/s",
                    if estimated_rate { "~" } else { "" },
                    rate10 / 10,
                    rate10 % 10
                )
            }),
            coverage(n_rate, pairs),
        ),
        card(
            "Fontes registradas",
            value(n_sources, || sources_found.to_string()),
            if n_sources == 0 {
                "Sem fontes registradas".into()
            } else {
                format!("Somadas por turno · {}", coverage(n_sources, pairs))
            },
        ),
        card(
            "Ações registradas",
            value(n_trails, || actions.to_string()),
            coverage(n_trails, pairs),
        ),
        card(
            "Erros registrados",
            value(n_trails, || {
                format!("{}{errors}", if omitted { "≥" } else { "" })
            }),
            error_detail,
        ),
    ];
    for (label, n) in [
        ("Continuações", current_task.map(|u| u.continuations)),
        ("Lotes rejeitados", current_task.map(|u| u.rejected_batches)),
    ] {
        cards.push(card(
            label,
            n.map_or_else(|| NO_DATA.into(), |v| v.to_string()),
            if n.is_some() {
                "Tarefa durável mais recente".into()
            } else {
                "Sem registro de tarefa associado".into()
            },
        ));
    }
    cards
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::Entry;

    fn row(i: u64, k: Kind, s: Status) -> Entry {
        Entry {
            id: i,
            sequence: i,
            kind: k,
            status: s,
            target: String::new(),
            path: None,
            detail: None,
            started_ms: 10,
            duration_ms: Some(123),
        }
    }
    fn trail(entries: Vec<Entry>) -> Trail {
        Trail {
            sequence: entries.len() as u64,
            entries,
            ..Default::default()
        }
    }
    fn metric<'a>(m: &'a [Metric], label: &str) -> &'a Metric {
        m.iter().find(|m| m.label == label).unwrap()
    }
    fn tel(
        tokens: u64,
        elapsed_ms: u64,
        generation_ms: u64,
        estimated: bool,
    ) -> Option<TurnTelemetry> {
        Some(TurnTelemetry {
            tokens,
            elapsed_ms,
            generation_ms,
            estimated,
            reasoning_ms: None,
        })
    }

    #[test]
    fn pair_slots_not_last_task_or_message_ordinals() {
        let messages = [
            "Primeiro",
            "não usar esta resposta",
            "Segundo",
            "nem esta",
            "Terceiro",
            "segredo da resposta",
            "par incompleto",
        ]
        .map(String::from);
        let t = [
            Trail::default(),
            trail(vec![row(1, Kind::Read, Status::Completed)]),
        ];
        let gs = groups(&messages, &t, 0);
        assert_eq!(
            gs.iter().map(|g| g.title.as_str()).collect::<Vec<_>>(),
            ["1 · Primeiro", "2 · Segundo", "3 · Terceiro"]
        );
        assert_eq!(
            gs.iter().map(|g| g.trail.is_some()).collect::<Vec<_>>(),
            [false, true, false]
        );
        assert!(gs[2].subtitle.contains("Sem trilha"));
        assert!(groups(&[], &t, 4).is_empty());
        let page = groups_page(&messages, &t, 0, 1, 1);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].title, gs[1].title);
        assert!(groups_page(&messages, &t, 0, usize::MAX, 24).is_empty());
    }

    #[test]
    fn filters_preserve_chronology_and_do_not_guess_omitted_kinds_or_states() {
        use Kind::*;
        use Status::*;
        let kinds = [
            Read, List, Search, Edit, Write, Command, Verify, WebSearch, WebRead, Plan, Backup,
            Other,
        ];
        let mut t = trail(
            kinds
                .into_iter()
                .enumerate()
                .map(|(i, k)| {
                    row(
                        i as u64 + 1,
                        k,
                        match i {
                            0 | 8 => Error,
                            5 => Interrupted,
                            _ => Completed,
                        },
                    )
                })
                .collect(),
        );
        t.omitted = 7;
        for (f, ids) in [
            (1, vec![1, 2, 4, 5, 11]),
            (2, vec![6, 7]),
            (3, vec![3, 8, 9]),
            (4, vec![1, 9]),
        ] {
            let g = group("Teste", Some(&t), f);
            let projected = g.trail.unwrap();
            assert_eq!(
                projected.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
                ids
            );
            assert_eq!(projected.omitted, 0);
            assert!(g.subtitle.contains("7 ações sem classificação"));
            assert_eq!(projected.entries[0].duration_ms, Some(123));
        }
        let all = group("Teste", Some(&t), 0);
        assert_eq!(all.trail.unwrap().count(), 19);
        assert_eq!(t.omitted, 7);
        let only_omitted = Trail {
            omitted: 7,
            ..Default::default()
        };
        let filtered = group("Teste", Some(&only_omitted), 4);
        assert!(filtered.trail.is_none());
        assert!(filtered.subtitle.contains("Nenhuma ação identificada"));
        assert!(filtered.subtitle.contains("7 ações sem classificação"));
    }

    #[test]
    fn trajectory_reuses_persistence_redaction_and_never_uses_raw_payloads() {
        let mut e = row(1, Kind::Command, Status::Error);
        e.target = "tool.exe private-password".into();
        e.detail = Some("secret stderr or hidden thought".into());
        e.path = Some(r"C:\Users\Private\secret".into());
        let mut t = trail(vec![e]);
        t.workdir = Some("../escape".into());
        let g = group("Inspecione a tela\nprivate file payload", Some(&t), 0);
        assert_eq!(g.title, "Inspecione a tela");
        let filtered = g.trail.unwrap();
        let e = &filtered.entries[0];
        assert!(!e.target.contains("private"));
        assert!(e.detail.is_none() && e.path.is_none() && filtered.workdir.is_none());
        assert_eq!(e.status, Status::Error);
        for prompt in [
            "token=0123456",
            "<think>raw</think>",
            "https://local/private?ticket=xxx",
            "Email: pessoa@example.org",
            "Leia \u{202e} disfarce",
            "-----BEGIN PRIVATE KEY-----",
        ] {
            assert_eq!(group(prompt, None, 0).title, GENERIC);
        }
        assert_eq!(request_title(&"x".repeat(100_000)), GENERIC);
    }

    #[test]
    fn scoped_relative_path_and_line_suffix_survive_filters() {
        let mut e = row(1, Kind::Read, Status::Completed);
        e.path = Some("src/main.rs".into());
        e.target = "src/main.rs · linha 12".into();
        let mut t = trail(vec![e]);
        t.workdir = Some("projeto".into());
        let g = group("Teste", Some(&t), 1);
        let e = &g.trail.as_ref().unwrap().entries[0];
        assert_eq!(e.path.as_deref(), Some("src/main.rs"));
        assert_eq!(e.target, "src/main.rs · linha 12");
        assert_eq!(
            g.trail.as_ref().unwrap().workdir.as_deref(),
            Some("projeto")
        );
    }

    #[test]
    fn metrics_sum_only_available_rows_and_weight_speed_by_generation_time() {
        // 10/1s + 60/3s -> 70/4s = 17.5; estimated row without
        // generation duration contributes to tokens, not rate.
        let t = [
            tel(10, 2_000, 1_000, false),
            None,
            tel(60, 4_000, 3_000, false),
            tel(20, 1_000, 0, true),
            tel(9_999, 1, 1, true),
        ];
        let mut a = trail(vec![
            row(1, Kind::Read, Status::Error),
            row(2, Kind::Command, Status::Interrupted),
        ]);
        a.omitted = 3;
        let scope = [
            Trail::default(),
            a,
            Trail::default(),
            Trail::default(),
            trail(vec![row(1, Kind::Other, Status::Error)]),
        ];
        let usage = Usage {
            continuations: 2,
            rejected_batches: 0,
            tool_errors: 90,
            ..Default::default()
        };
        let cards = metrics(4, &t, &[], &scope, Some(&usage));
        for (k, v) in [
            ("Tempo das respostas", "7,0 s"),
            ("Tokens gerados", "~90"),
            ("Velocidade de geração", "17,5 tok/s"),
            ("Fontes registradas", "—"),
            ("Ações registradas", "5"),
            ("Erros registrados", "≥1"),
            ("Continuações", "2"),
            ("Lotes rejeitados", "0"),
        ] {
            assert_eq!(metric(&cards, k).value, v, "{k}");
        }
        assert_eq!(metric(&cards, "Tokens gerados").detail, "3 de 4 turnos");
        assert_eq!(
            metric(&cards, "Velocidade de geração").detail,
            "2 de 4 turnos"
        );
        assert!(
            metric(&cards, "Erros registrados")
                .detail
                .contains("1 de 4 turnos")
        );
        assert!(
            metric(&cards, "Continuações")
                .detail
                .contains("Tarefa durável")
        );
        assert_eq!(
            metric(
                &metrics(1, &[tel(5, 1000, 1000, true)], &[], &[], None),
                "Velocidade de geração"
            )
            .value,
            "~5,0 tok/s"
        );
    }

    #[test]
    fn old_or_empty_history_has_no_guessed_zeroes_or_tool_errors() {
        for pairs in [0, 2] {
            let m = metrics(pairs, &[], &[], &[], None);
            assert_eq!(m.len(), 8);
            assert!(m.iter().all(|x| x.value == NO_DATA));
        }
        let t = Trail {
            started_ms: Some(1234),
            ..Default::default()
        };
        let m = metrics(1, &[tel(0, 0, 0, false)], &[], &[t], None);
        assert_eq!(metric(&m, "Ações registradas").value, "0");
        assert_eq!(metric(&m, "Erros registrados").value, "0");
        assert_eq!(metric(&m, "Tokens gerados").value, NO_DATA);
        assert_eq!(metric(&m, "Velocidade de geração").value, NO_DATA);
        assert_eq!(metric(&m, "Tempo das respostas").value, "0 ms");
    }

    #[test]
    fn sources_are_counts_of_saved_references_not_unique_domains_or_downloads() {
        let s = WebSource {
            url: "https://example.org".into(),
            domain: "example.org".into(),
            title: "Not for display".into(),
            authority: "geral".into(),
            from_cache: true,
            fetched_at: None,
        };
        let by_turn = vec![vec![s.clone()], vec![], vec![s.clone()], vec![s]];
        let m = metrics(3, &[], &by_turn, &[], None);
        let c = metric(&m, "Fontes registradas");
        assert_eq!(c.value, "2");
        assert!(c.detail.contains("2 de 3 turnos"));
        assert!(!format!("{m:?}").contains("example.org"));
    }

    #[test]
    fn date_comes_only_from_checked_persisted_timestamp() {
        assert_eq!(when(None), None);
        assert_eq!(when(Some(u64::MAX)), None);
        assert_eq!(
            when(Some(951_782_400_000)).as_deref(),
            Some("29/02/2000 · 00:00 UTC")
        );
        assert_eq!(
            when(Some(4_107_542_400_000)).as_deref(),
            Some("01/03/2100 · 00:00 UTC")
        );
        assert_eq!(
            when(Some(253_402_300_799_999)).as_deref(),
            Some("31/12/9999 · 23:59 UTC")
        );
    }

    #[test]
    fn long_conversation_pages_are_bounded_and_do_not_clone_answers() {
        let messages: Vec<_> = (0..1000)
            .flat_map(|i| [format!("Pedido {i}"), "resposta ".repeat(128)])
            .collect();
        let trails: Vec<_> = (0..1000)
            .map(|_| trail(vec![row(1, Kind::Plan, Status::Completed)]))
            .collect();
        let last = groups_page(&messages, &trails, 0, 976, 24);
        assert_eq!(last.len(), 24);
        assert_eq!(last[0].title, "977 · Pedido 976");
        assert_eq!(last[23].title, "1000 · Pedido 999");
        assert_eq!(
            metric(&metrics(1000, &[], &[], &trails, None), "Ações registradas").value,
            "1000"
        );
    }
}
