// Session-only B4 evidence. No transcript bytes or resource guesses are stored here.
const B4_INSPECTOR_PAGE: i32 = 15;
const B4_VERIFIER_PAGE: i32 = 16;

#[derive(Default)]
struct B4Ui {
    pending: Option<B4Turn>,
    replies: std::collections::VecDeque<B4Reply>,
    last_interrupt: Option<B4Reply>,
    verify_target: Option<(i32, i32)>,
    view_epoch: i32,
    transient: u64,
    next_turn: u64,
    verify_serial: i32,
}

#[derive(Clone, PartialEq)]
struct B4Conversation {
    file: Option<PathBuf>,
    revision: Option<history::Revision>,
    transient: u64,
}

struct B4Turn {
    id: u64,
    accepted: Instant,
    first_applied: Option<Instant>,
    last_applied: Option<Instant>,
    max_pause: Option<Duration>,
    advances: u32,
    evidence: Option<Box<crate::response_metrics::ResponseEvidence>>,
}

struct B4Reply {
    conversation: B4Conversation,
    row: usize,
    turn: B4Turn,
    ended: Instant,
    stopped: bool,
}

impl B4Turn {
    fn accepted(id: u64, accepted: Instant) -> Self {
        Self {
            id, accepted, first_applied: None, last_applied: None, max_pause: None, advances: 0,
            evidence: None,
        }
    }

    fn applied(&mut self, at: Instant) {
        if let Some(previous) = self.last_applied {
            let pause = at.saturating_duration_since(previous);
            self.max_pause = self.max_pause.max(Some(pause));
        } else {
            self.first_applied = Some(at);
        }
        self.last_applied = Some(at);
        self.advances = self.advances.saturating_add(1);
    }
}

impl B4Ui {
    fn rebind(&mut self, file: &Path, old: Option<history::Revision>, new: history::Revision) {
        for entry in self.replies.iter_mut().chain(self.last_interrupt.iter_mut()) {
            let key = &mut entry.conversation;
            if key.file.as_deref() == Some(file) && key.revision == old {
                key.revision = Some(new);
            }
        }
    }

    fn insert(&mut self, reply: B4Reply) {
        self.replies.retain(|r| r.row != reply.row || r.conversation != reply.conversation);
        self.replies.push_back(reply);
        const LIMIT: usize = 128;
        if self.replies.len() > LIMIT { self.replies.pop_front(); }
    }

    fn lookup(&self, key: &B4Conversation, row: usize) -> Option<&B4Reply> {
        self.replies.iter().find(|r| r.row == row && r.conversation == *key)
    }
}

impl State {
    fn b4_conversation(&self) -> B4Conversation {
        B4Conversation {
            file: self.file.clone(),
            revision: self.revision,
            transient: if self.file.is_none() { self.b4.transient } else { 0 },
        }
    }

    fn b4_row(&self, row: i32, epoch: i32) -> Option<usize> {
        let row = usize::try_from(row).ok()?;
        (epoch == self.b4.view_epoch && row % 2 == 1 && row < self.history.len()).then_some(row)
    }

    fn b4_interruption_available(&self, epoch: i32) -> bool {
        epoch == self.b4.view_epoch && self.b4.last_interrupt.as_ref()
            .is_some_and(|r| r.conversation == self.b4_conversation())
    }

    fn b4_open_verifier(&mut self, a: &App, row: i32, epoch: i32) {
        if !crate::response_metrics::mode().verifier || a.get_busy() || a.get_page() != 0 { return; }
        let interrupted = row == -1;
        if (interrupted && !self.b4_interruption_available(epoch))
            || (!interrupted && self.b4_row(row, epoch).is_none()) { return; }
        self.b4.verify_serial = self.b4.verify_serial.wrapping_add(1);
        a.set_b4_verify_serial(self.b4.verify_serial);
        self.b4.verify_target = Some((row, epoch));
        a.set_b4_title(if interrupted { "Verificar interrupção" } else { "Verificar resposta" }.into());
        a.set_b4_verify_stopped(interrupted);
        a.set_b4_verify_rule(if interrupted { 4 } else { 0 });
        a.set_b4_verify_input("".into());
        a.set_b4_verify_result("Escolha um critério e selecione Verificar.".into());
        a.set_page(B4_VERIFIER_PAGE);
        a.invoke_b4_focus_modal();
    }

    fn b4_run_verifier(&self, a: &App, rule: i32, input: &str, serial: i32) {
        use crate::response_format::{self, Completion, Criterion};
        if a.get_busy() || a.get_page() != B4_VERIFIER_PAGE || serial != self.b4.verify_serial { return; }
        let Some((row, epoch)) = self.b4.verify_target else { return; };
        if row == -1 && self.b4_interruption_available(epoch) {
            if rule == 4 {
                let report = response_format::verify("", Criterion::Interrupted, Completion::Stopped);
                a.set_b4_verify_result(format!("{}\n\nParar foi acionado nesta conversa. Não há resposta guardada para verificar o formato.", report.message()).into());
            } else {
                a.set_b4_verify_result("Não foi possível verificar o formato: a resposta foi interrompida e não foi guardada.".into());
            }
            return;
        }
        let Some(i) = self.b4_row(row, epoch) else {
            a.set_b4_verify_result("Não foi possível verificar: a resposta selecionada mudou.".into());
            return;
        };
        if input.len() > 512 {
            a.set_b4_verify_result("Não foi possível verificar: use até 512 bytes de critérios.".into());
            return;
        }
        let fields = input.split(',').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>();
        let criterion = match rule {
            0 => Criterion::None,
            1 => Criterion::Json,
            2 => match input.trim().parse::<usize>() {
                Ok(n) => Criterion::ArrayLen(n),
                Err(_) => {
                    a.set_b4_verify_result("Não foi possível verificar: informe uma quantidade inteira não negativa.".into());
                    return;
                }
            },
            3 => Criterion::RequiredFields(&fields),
            4 => Criterion::Interrupted,
            _ => return,
        };
        let saved = self.history[i].as_str();
        let (mut body, mut completion, mut original) = (saved, Completion::Unknown, false);
        if let Some(evidence) = self.b4.lookup(&self.b4_conversation(), i).and_then(|r| r.turn.evidence.as_ref()) {
            completion = match evidence.end {
                crate::response_metrics::EngineEnd::Stop => Completion::Complete,
                crate::response_metrics::EngineEnd::Length => Completion::Limit,
                crate::response_metrics::EngineEnd::ContentFilter => Completion::Filtered,
                crate::response_metrics::EngineEnd::Cancelled => Completion::Stopped,
                crate::response_metrics::EngineEnd::TransportIncomplete => Completion::TransportIncomplete,
                crate::response_metrics::EngineEnd::Unknown => Completion::Unknown,
            };
            if let Some(raw) = evidence.raw_visible(saved) {
                body = raw;
                original = true;
            } else if !matches!(criterion, Criterion::None | Criterion::Interrupted) {
                a.set_b4_verify_result("Não foi possível verificar: a parte original da resposta não está identificada com segurança.".into());
                return;
            }
        }
        let basis = if original { "Texto original deste turno, antes de avisos." }
            else { "Texto armazenado na conversa. Sem confirmação independente do original do motor." };
        let report = response_format::verify(body, criterion, completion);
        a.set_b4_verify_result(format!("{}\n\n{}\n{}", criterion.label(), report.message(), basis).into());
    }

    fn b4_inspect(&self, a: &App, row: i32, epoch: i32) {
        if !crate::response_metrics::mode().inspector || a.get_busy() || a.get_page() != 0 || epoch != self.b4.view_epoch { return; }
        let key = self.b4_conversation();
        let (reply, ordinary) = if row == -1 {
            let Some(interrupted) = self.b4.last_interrupt.as_ref().filter(|r| r.conversation == key) else { return; };
            (Some(interrupted), None)
        } else {
            let Some(i) = self.b4_row(row, epoch) else { return; };
            (self.b4.lookup(&key, i), self.telemetry.get(i / 2).and_then(Option::as_ref))
        };
        let (headline, details) = b4_inspector_view(reply, ordinary);
        a.set_b4_title("Desempenho da resposta".into());
        a.set_b4_headline(headline.into());
        a.set_b4_details(details.into());
        a.set_b4_expanded(false);
        a.set_page(B4_INSPECTOR_PAGE);
        a.invoke_b4_focus_modal();
    }
}

fn connect_b4_tools(a: &App, tx: &Tx) {
    let mode = crate::response_metrics::mode();
    a.set_b4_allow_inspect(mode.inspector);
    a.set_b4_allow_verify(mode.verifier);
    let t = tx.clone();
    let w = a.as_weak();
    a.on_b4_inspect(move |row| {
        if let Some(a) = w.upgrade() {
            let _ = t.send(Event::B4Inspect(row, a.get_b4_view_epoch()));
        }
    });
    let t = tx.clone();
    let w = a.as_weak();
    a.on_b4_verify(move |row| {
        if let Some(a) = w.upgrade() {
            let _ = t.send(Event::B4Verify(row, a.get_b4_view_epoch()));
        }
    });
    let t = tx.clone();
    let w = a.as_weak();
    a.on_b4_verify_run(move |rule, input| {
        if let Some(a) = w.upgrade() {
            let _ = t.send(Event::B4VerifyRun(rule, input, a.get_b4_verify_serial()));
        }
    });
}

fn b4_inspector_view(reply: Option<&B4Reply>, ordinary: Option<&history::TurnTelemetry>) -> (String, String) {
    let Some(reply) = reply else {
        return (
            "Os tempos por etapa não estão disponíveis nesta sessão para esta resposta.".into(),
            crate::conversation_views::b4_legacy_telemetry(ordinary),
        );
    };
    let turn = &reply.turn;
    let base = turn.accepted;
    let elapsed = |t: Option<Instant>| t.and_then(|at| at.checked_duration_since(base));
    let show = crate::conversation_views::b4_milliseconds;
    #[derive(Default)]
    struct Wire {
        worker_start: Option<Duration>,
        prepared: Option<Duration>,
        first_content: Option<Duration>,
        first_filtered: Option<Duration>,
        first_queued: Option<Duration>,
        last_queued: Option<Duration>,
        worker_finished: Option<Duration>,
        enqueue_pause: Option<Duration>,
        snapshots: Option<u32>,
    }
    let wire = turn.evidence.as_ref().map(|e| &e.timeline).map(|t| Wire {
        worker_start: elapsed(Some(t.turn_started)),
        prepared: elapsed(t.prepared),
        first_content: elapsed(t.first_content),
        first_filtered: elapsed(t.first_visible),
        first_queued: elapsed(t.first_enqueued),
        last_queued: elapsed(t.last_enqueued),
        worker_finished: elapsed(Some(t.ended)),
        enqueue_pause: t.max_enqueue_pause,
        snapshots: Some(t.snapshots),
    }).unwrap_or_default();
    let Wire { worker_start, prepared, first_content, first_filtered, first_queued, last_queued,
        worker_finished, enqueue_pause, snapshots } = wire;
    let first_applied = elapsed(turn.first_applied);
    let delay = first_queued.zip(first_applied).and_then(|(q, a)| a.checked_sub(q));
    let heading = match (reply.stopped, first_content, first_applied, delay) {
        (true, _, None, _) => "Interrompida antes de aplicar texto à interface.".into(),
        (true, _, Some(time), _) => format!("Interrompida após aplicar o primeiro texto em {}.", show(Some(time))),
        (_, Some(content), Some(_), Some(stage)) => format!(
            "O primeiro conteúdo chegou em {}. O primeiro trecho levou {} entre entrar na fila e ser aplicado à interface.",
            show(Some(content)), show(Some(stage))
        ),
        (_, _, Some(time), _) => format!("Primeiro texto aplicado à interface em {}. Nem todas as etapas puderam ser medidas.", show(Some(time))),
        _ => "Não foi possível medir quando o primeiro texto foi aplicado.".into(),
    };
    let end_label = if reply.stopped { "Parar recebido" } else { "Conclusão aplicada" };
    let details = format!(
        "Turno local {} · tempos desde o envio aceito\n\nInício no worker: {}\nPreparo: {}\nPrimeiro conteúdo disponível ao cliente: {}\nPrimeiro trecho após filtro: {}\nPrimeiro trecho enfileirado: {}\nPrimeiro texto aplicado à interface: {}\nFila até primeiro texto aplicado: {}\nÚltimo avanço aplicado: {}\nÚltimo trecho enfileirado: {}\nFim do transporte/worker: {}\n{}: {}\n\nAvanços aplicados: {}\nSnapshots enfileirados: {}\nMaior intervalo entre avanços aplicados: {}\nMaior intervalo entre snapshots: {}\n\n{}\nPintura de pixels não medida; tempos não devem ser somados.",
        turn.id, show(worker_start), show(prepared), show(first_content), show(first_filtered), show(first_queued), show(first_applied), show(delay),
        show(elapsed(turn.last_applied)), show(last_queued), show(worker_finished), end_label, show(elapsed(Some(reply.ended))),
        turn.advances, snapshots.map_or_else(|| "indisponível".into(), |n| n.to_string()),
        show(turn.max_pause), show(enqueue_pause), crate::conversation_views::b4_legacy_telemetry(ordinary)
    );
    (heading, details)
}

#[cfg(test)]
mod b4_inspector_tests {
    use super::*;

    #[test]
    fn sparse_advances_and_stop_are_honest_and_unstored() {
        let base = Instant::now();
        let mut t = B4Turn::accepted(7, base);
        let key = B4Conversation { file: None, revision: None, transient: 4 };
        let r = B4Reply { conversation: key.clone(), row: 1, turn: B4Turn::accepted(8, base), ended: base + Duration::from_millis(50), stopped: true };
        assert!(b4_inspector_view(Some(&r), None).0.contains("antes de aplicar"));
        t.applied(base + Duration::from_millis(320));
        t.applied(base + Duration::from_millis(365));
        let mut ui = B4Ui::default();
        ui.insert(B4Reply { conversation: key.clone(), row: 1, turn: t, ended: base + Duration::from_millis(370), stopped: false });
        let (headline, detail) = b4_inspector_view(ui.lookup(&key, 1), None);
        assert!(headline.contains("320") && detail.contains("45") && detail.contains("Pintura de pixels não medida"));
        assert!(ui.lookup(&B4Conversation { transient: 5, ..key }, 1).is_none());
    }
}
