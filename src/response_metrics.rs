//! Per-response, bounded numeric measurements; no transcript I/O.
use std::time::Duration;
#[derive(Clone, Copy)]
pub(crate) struct ToolMode { pub inspector: bool, pub verifier: bool }
pub(crate) fn mode() -> ToolMode {
    static MODE: std::sync::OnceLock<ToolMode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("GUME_RESPONSE_TOOLS").as_deref() {
        Ok("off") => ToolMode { inspector: false, verifier: false },
        Ok("inspector") => ToolMode { inspector: true, verifier: false },
        Ok("verifier") => ToolMode { inspector: false, verifier: true },
        _ => ToolMode { inspector: true, verifier: true },
    })
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EngineEnd {
    Stop,
    Length,
    ContentFilter,
    Cancelled,
    TransportIncomplete,
    Unknown,
}

impl EngineEnd {
    pub(crate) fn from_reason(reason: Option<&str>) -> Self {
        match reason {
            Some("stop") => Self::Stop,
            Some("length" | "max_tokens") => Self::Length,
            Some("content_filter") => Self::ContentFilter,
            _ => Self::Unknown,
        }
    }
}

/// Overall local-turn clock, with no text or persisted history fields.
/// Worker marks use the same process monotonic clock as accepted/applied UI marks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ResponseTimeline {
    pub(crate) turn_started: std::time::Instant,
    pub(crate) prepared: Option<std::time::Instant>,
    pub(crate) first_content: Option<std::time::Instant>,
    pub(crate) first_visible: Option<std::time::Instant>,
    pub(crate) first_enqueued: Option<std::time::Instant>,
    pub(crate) last_enqueued: Option<std::time::Instant>,
    pub(crate) snapshots: u32,
    pub(crate) max_enqueue_pause: Option<Duration>,
    pub(crate) ended: std::time::Instant,
}

impl ResponseTimeline {
    pub(crate) fn new(now: std::time::Instant) -> Self {
        Self {
            turn_started: now,
            prepared: None,
            first_content: None,
            first_visible: None,
            first_enqueued: None,
            last_enqueued: None,
            snapshots: 0,
            max_enqueue_pause: None,
            ended: now,
        }
    }

    pub(crate) fn enqueued(&mut self, at: std::time::Instant) {
        self.first_enqueued.get_or_insert(at);
        if let Some(last) = self.last_enqueued.replace(at) {
            let pause = at.saturating_duration_since(last);
            self.max_enqueue_pause = Some(self.max_enqueue_pause.unwrap_or_default().max(pause));
        }
        self.snapshots = self.snapshots.saturating_add(1);
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ResponseEvidence {
    pub(crate) timeline: ResponseTimeline,
    pub(crate) end: EngineEnd,
    /// Length of the exact visible answer slice before finish_text appended a notice.
    /// Only applicable to that generation's successfully returned answer.
    pub(crate) raw_visible_bytes: Option<usize>,
}

impl ResponseEvidence {
    pub(crate) fn raw_visible<'a>(&self, answer: &'a str) -> Option<&'a str> {
        let n = self.raw_visible_bytes?;
        let prefix = answer.get(..n)?;
        let tail = answer.get(n..)?;
        (tail.is_empty()
            || (self.end == EngineEnd::Length && tail == crate::chat::TRUNCATED_REPLY_SUFFIX))
            .then_some(prefix)
    }
}

#[cfg(test)]
mod response_evidence_tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn raw_span_is_exact_unicode_and_does_not_strip_model_literal() {
        let raw = " [\"ação\", \"🙂\"] ";
        let mut evidence = ResponseEvidence {
            timeline: ResponseTimeline::new(Instant::now()),
            end: EngineEnd::Length,
            raw_visible_bytes: Some(raw.len()),
        };
        let answer = format!("{raw}{}", crate::chat::TRUNCATED_REPLY_SUFFIX);
        assert_eq!(evidence.raw_visible(&answer), Some(raw));
        evidence.end = EngineEnd::Stop;
        assert_eq!(evidence.raw_visible(&answer), None);
        evidence.raw_visible_bytes = Some(answer.len());
        assert_eq!(evidence.raw_visible(&answer), Some(answer.as_str()));
        evidence.raw_visible_bytes = Some(answer.find('🙂').unwrap() + 1);
        assert!(evidence.raw_visible(&answer).is_none());
        evidence.raw_visible_bytes = None;
        assert!(evidence.raw_visible(raw).is_none());
    }

    #[test]
    fn timeline_does_not_invent_first_event_or_pause() {
        let begin = Instant::now();
        let mut marks = ResponseTimeline::new(begin);
        assert_eq!(marks.first_enqueued, None);
        assert_eq!(marks.max_enqueue_pause, None);
        let first = begin + Duration::from_millis(20);
        marks.enqueued(first);
        assert_eq!(marks.first_enqueued, Some(first));
        assert_eq!(marks.max_enqueue_pause, None);
        marks.enqueued(first + Duration::from_millis(40));
        marks.enqueued(first + Duration::from_millis(50));
        assert_eq!(marks.snapshots, 3);
        assert_eq!(marks.last_enqueued, Some(first + Duration::from_millis(50)));
        assert_eq!(marks.max_enqueue_pause, Some(Duration::from_millis(40)));
    }
}
