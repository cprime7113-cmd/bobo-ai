//! In-memory evidence for host-selected engineering checks.
//!
//! A process receipt establishes what the check reported, not correctness of
//! arbitrary repository code or coverage of any particular requirement. Repository
//! code can produce stdout; approved commands and grammar reject accidental or
//! model-only claims, not deliberately dishonest tests. Use independent sealed
//! cases to prove individual requirements. Neither
//! these types nor their constructors are exposed as model tool arguments.
#[path = "criterion_evidence.rs"]
pub(crate) mod criteria;
use crate::executor::{CommandReport, CommandStatus};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Check {
    Build,
    CargoTests,
    Pytest,
    Lint,
    Format,
}

impl Check {
    /// Pass this exact command through the existing project-scope and approval
    /// gateway. Repository-defined scripts are not silently selected.
    pub(crate) fn command(self) -> &'static str {
        match self {
            Self::Build => "cargo check --locked --color never",
            Self::CargoTests => "cargo test --locked --color never",
            Self::Pytest => "python -m pytest --color=no -ra",
            Self::Lint => "cargo clippy --locked --color never -- -D warnings",
            Self::Format => "cargo fmt --all -- --check",
        }
    }

    pub(crate) fn from_command(command: &str) -> Option<Self> {
        [
            Self::Build,
            Self::CargoTests,
            Self::Pytest,
            Self::Lint,
            Self::Format,
        ]
        .into_iter()
        .find(|check| check.command() == command)
    }

    /// Record only the trusted executor's terminal report. Both stamps must be
    /// complete host observations from the same scoped filesystem inventory.
    /// Stdout is intentionally not persisted or replayed as trusted evidence.
    pub(crate) fn record(
        self,
        before: Option<SourceStamp>,
        after: Option<SourceStamp>,
        report: &CommandReport,
    ) -> Receipt {
        let stable = before.filter(|stamp| Some(*stamp) == after);
        let outcome = if report.command != self.command() {
            Outcome::UnrecognizedCommand
        } else if report.status == CommandStatus::Exited
            && report.exit_code.is_some_and(|code| code != 0)
        {
            Outcome::Failed
        } else if report.status != CommandStatus::Exited || report.exit_code != Some(0) {
            Outcome::Incomplete
        } else if report.truncated {
            Outcome::UnreliableOutput
        } else {
            match self {
                Self::CargoTests => test_outcome(cargo_passed(&report.stdout)),
                Self::Pytest => test_outcome(pytest_passed(&report.stdout)),
                Self::Build | Self::Lint | Self::Format => Outcome::Passed { tests: None },
            }
        };

        Receipt {
            check: self,
            names: if self == Self::CargoTests
                && matches!(outcome, Outcome::Passed { tests: Some(_) })
            {
                report
                    .stdout
                    .lines()
                    .filter_map(|l| l.strip_prefix("test ")?.strip_suffix(" ... ok"))
                    .filter(|n| {
                        n.len() <= 96
                            && n.chars()
                                .all(|c| c.is_alphanumeric() || matches!(c, '_' | ':'))
                    })
                    .take(12)
                    .map(str::to_owned)
                    .collect()
            } else {
                Vec::new()
            },
            executor_id: report.id,
            duration_ms: report.duration_ms,
            stable,
            outcome,
        }
    }
}

/// A stable, complete fingerprint of host-observed inputs, scoped by workspace.
/// Include project identity and all relevant build/test/source files when
/// computing the digest; use None when scope is uncertain or scanning is capped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SourceStamp([u8; 32]);

impl SourceStamp {
    pub(crate) fn new(digest: [u8; 32]) -> Self {
        Self(digest)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Passed { tests: Option<u64> },
    Failed,
    Incomplete,
    NoTests,
    UnreliableOutput,
    UnrecognizedCommand,
    StaleOrUnobserved,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Receipt {
    pub(crate) names: Vec<String>,
    pub(crate) check: Check,
    pub(crate) executor_id: u64,
    pub(crate) duration_ms: u64,
    stable: Option<SourceStamp>,
    outcome: Outcome,
}

impl Receipt {
    pub(crate) fn assess(&self, current: Option<SourceStamp>) -> Outcome {
        if matches!(self.outcome, Outcome::Passed { .. })
            && (self.stable.is_none() || self.stable != current)
        {
            Outcome::StaleOrUnobserved
        } else {
            self.outcome
        }
    }
}

/// Called only after placing the old receipt outside the live ledger at the
/// start of an attempt. An error/cancel before here cannot revive old evidence.
/// A later non-test success does not require repeating a previously passed
/// suite if both operations still describe exactly the same project bytes.
pub(crate) fn after_check(previous: Option<Receipt>, current: Receipt, scope: Option<SourceStamp>) -> Receipt {
    if matches!(current.check, Check::Build | Check::Lint | Check::Format)
        && matches!(current.assess(scope), Outcome::Passed { tests: None })
        && let Some(prior) = previous
        && matches!(prior.assess(scope), Outcome::Passed { tests: Some(n) } if n > 0)
    {
        return prior;
    }
    current
}

/// Bounded host observations for one execution. Rewording a conclusion, changing
/// reported test counts or returning to an already reviewed revision is not progress.
#[derive(Default)]
pub(crate) struct ReviewAttempts(Vec<(SourceStamp, Check)>);

impl ReviewAttempts {
    pub(crate) fn offer(&mut self, stamp: SourceStamp, check: Check) -> bool {
        if !matches!(check, Check::CargoTests | Check::Pytest)
            || self.0.len() >= 3 || self.0.contains(&(stamp, check))
        {
            return false;
        }
        self.0.push((stamp, check));
        true
    }
}

#[cfg(test)]
#[test]
fn critic_stops_replays_and_caps_distinct_supervised_reviews() {
    let mut attempts = ReviewAttempts::default();
    let a = SourceStamp::new([1; 32]);
    let b = SourceStamp::new([2; 32]);
    assert!(!attempts.offer(a, Check::Build));
    assert!(attempts.offer(a, Check::CargoTests));
    assert!(!attempts.offer(a, Check::CargoTests));
    assert!(attempts.offer(b, Check::CargoTests));
    assert!(!attempts.offer(a, Check::CargoTests));
    assert!(attempts.offer(b, Check::Pytest));
    assert!(!attempts.offer(SourceStamp::new([3; 32]), Check::CargoTests));
}

fn test_outcome(count: Option<u64>) -> Outcome {
    match count {
        Some(0) => Outcome::NoTests,
        Some(tests) => Outcome::Passed { tests: Some(tests) },
        None => Outcome::UnreliableOutput,
    }
}

fn parse_count(field: &str, expected: &str) -> Option<u64> {
    let (digits, suffix) = field.trim().split_once(' ')?;
    if suffix != expected || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn harness_count(text: &str, singular: &str, plural: &str) -> Option<u64> {
    let n = parse_count(text, singular).or_else(|| parse_count(text, plural))?;
    let (_, unit) = text.trim().split_once(' ')?;
    ((n == 1 && unit == singular) || (n != 1 && unit == plural)).then_some(n)
}

fn cargo_passed(stdout: &str) -> Option<u64> {
    let mut total: Option<u64> = None;
    let mut pending = None;
    for line in stdout.lines().map(str::trim) {
        if let Some(n) = line
            .strip_prefix("running ")
            .and_then(|value| harness_count(value, "test", "tests"))
        {
            if pending.replace(n).is_some() {
                return None;
            }
            continue;
        }
        let Some(result) = line.strip_prefix("test result: ") else {
            continue;
        };
        let running = pending.take()?;
        let mut fields = result.strip_prefix("ok. ")?.split(';');
        let passed = parse_count(fields.next()?, "passed")?;
        if parse_count(fields.next()?, "failed")? != 0 {
            return None;
        }
        let ignored = parse_count(fields.next()?, "ignored")?;
        let measured = parse_count(fields.next()?, "measured")?;
        parse_count(fields.next()?, "filtered out")?;
        let time = fields.next()?.trim().strip_prefix("finished in ")?;
        parse_duration(time)?;
        if fields.next().is_some() || passed.checked_add(ignored)?.checked_add(measured)? != running
        {
            return None;
        }
        total = Some(total.unwrap_or(0).checked_add(passed)?);
    }
    pending.is_none().then_some(total).flatten()
}

fn parse_duration(text: &str) -> Option<()> {
    let seconds = text.strip_suffix('s')?;
    let (whole, fraction) = seconds.split_once('.')?;
    if whole.is_empty()
        || fraction.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(())
}

fn pytest_passed(stdout: &str) -> Option<u64> {
    let mut lines = stdout.lines().filter(|line| !line.trim().is_empty());
    let summary = lines.next_back()?.trim();
    if !(summary.starts_with("===") && summary.ends_with("===")) {
        return None;
    }
    let mut collected = None;
    for line in lines.map(str::trim) {
        if let Some(progress) = line.strip_prefix("collected ") {
            let number = progress.split(" / ").next()?;
            if collected
                .replace(harness_count(number, "item", "items")?)
                .is_some()
            {
                return None;
            }
        }
    }
    let collected = collected?;
    let (counts, duration) = summary.trim_matches('=').trim().rsplit_once(" in ")?;
    parse_duration(duration)?;
    if counts == "no tests ran" {
        return (collected == 0).then_some(0);
    }

    let mut seen = 0_u8;
    let mut passed = 0;
    let mut accounted: u64 = 0;
    for field in counts.split(',') {
        let (_, suffix) = field.trim().split_once(' ')?;
        let count = parse_count(field, suffix)?;
        let bit = match suffix {
            "passed" => {
                passed = count;
                1
            }
            "skipped" => 2,
            "deselected" => 4,
            "xfailed" => 8,
            "warning" | "warnings" => 16,
            _ => return None,
        };
        if seen & bit != 0 {
            return None;
        }
        seen |= bit;
        if bit != 16 {
            accounted = accounted.checked_add(count)?;
        }
    }
    // Collection-time skips may appear in the summary but aren't necessarily
    // collected items. Permit those only when no positive evidence depends on
    // guessing the discrepancy.
    if passed == 0 || accounted == collected {
        Some(passed)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARGO_OK: &str = "running 2 tests\n\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s";
    const CARGO_ZERO: &str = "running 3 tests\n\ntest result: ok. 0 passed; 0 failed; 3 ignored; 0 measured; 0 filtered out; finished in 0.00s";

    fn stamp(n: u8) -> Option<SourceStamp> {
        Some(SourceStamp::new([n; 32]))
    }

    fn process(check: Check, stdout: &str) -> CommandReport {
        CommandReport {
            id: 42,
            command: check.command().into(),
            status: CommandStatus::Exited,
            exit_code: Some(0),
            duration_ms: 128,
            stdout: stdout.into(),
            stderr: String::new(),
            truncated: false,
            diagnostic: None,
        }
    }

    #[test]
    fn cargo_counts_only_reported_passing_tests() {
        let check = Check::CargoTests;
        let report = process(check, &format!("{CARGO_OK}\n{CARGO_ZERO}\n{CARGO_OK}\n"));
        let receipt = check.record(stamp(1), stamp(1), &report);
        assert_eq!(receipt.assess(stamp(1)), Outcome::Passed { tests: Some(4) });
        assert_eq!(receipt.executor_id, 42);
        assert_eq!(receipt.duration_ms, 128);

        let report = process(check, CARGO_ZERO);
        assert_eq!(
            check.record(stamp(1), stamp(1), &report).assess(stamp(1)),
            Outcome::NoTests
        );
    }

    #[test]
    fn pytest_requires_terminal_recognized_summary_and_nonzero_passes() {
        let check = Check::Pytest;
        for (output, expected) in [
            (
                "collected 3 items\n====== 2 passed, 1 skipped, 1 warning in 0.05s ======",
                Outcome::Passed { tests: Some(2) },
            ),
            (
                "collected 4 items\n====== 4 skipped in 0.05s ======",
                Outcome::NoTests,
            ),
            (
                "collected 3 items\n====== 2 passed, 1 failed in 0.05s ======",
                Outcome::UnreliableOutput,
            ),
            (
                "collected 2 items\n====== 2 passed in 0.05s ======\nModel says done",
                Outcome::UnreliableOutput,
            ),
            (
                "collected 4 items\n====== 2 passed in 0.05s ======",
                Outcome::UnreliableOutput,
            ),
            (
                "collected 2 items\n====== 1 passed, 1 passed in 0.05s ======",
                Outcome::UnreliableOutput,
            ),
        ] {
            let report = process(check, output);
            assert_eq!(
                check.record(stamp(1), stamp(1), &report).assess(stamp(1)),
                expected
            );
        }
    }

    #[test]
    fn rejects_model_claim_empty_exit_fabricated_summary_and_wrong_command() {
        let check = Check::CargoTests;
        for fake in [
            "",
            "{\"success\":true}",
            "test result: ok. 5 passed",
            CARGO_OK.lines().last().unwrap(),
            "running 4 tests",
        ] {
            let report = process(check, fake);
            assert_eq!(
                check.record(stamp(1), stamp(1), &report).assess(stamp(1)),
                Outcome::UnreliableOutput
            );
        }
        assert_eq!(Check::from_command(check.command()), Some(check));
        assert_eq!(Check::from_command("exit 0"), None);
        let mut report = process(check, CARGO_OK);
        report.command = "exit 0".into();
        assert_eq!(
            check.record(stamp(1), stamp(1), &report).assess(stamp(1)),
            Outcome::UnrecognizedCommand
        );
    }

    #[test]
    fn rejects_changed_missing_and_later_stamps() {
        let check = Check::Build;
        let report = process(check, "");
        for (before, after, current) in [
            (stamp(1), stamp(2), stamp(2)),
            (None, None, None),
            (stamp(1), stamp(1), stamp(2)),
            (stamp(1), stamp(1), None),
        ] {
            assert_eq!(
                check.record(before, after, &report).assess(current),
                Outcome::StaleOrUnobserved
            );
        }
    }

    #[test]
    fn critic_later_non_test_failure_revokes_passed_suite_but_stable_lint_does_not() {
        let active = stamp(1);
        let t = Check::CargoTests.record(active, active, &process(Check::CargoTests, CARGO_OK));
        let mut report = process(Check::Lint, "");
        let ok = Check::Lint.record(active, active, &report);
        assert_eq!(after_check(Some(t.clone()), ok, active), t);
        report.exit_code = Some(1);
        let failed = Check::Lint.record(active, None, &report);
        assert_eq!(after_check(Some(t.clone()), failed, active).assess(active), Outcome::Failed);
        let moved = Check::Format.record(stamp(2),stamp(2),&process(Check::Format, ""));
        assert_ne!(after_check(Some(t),moved,stamp(2)).assess(stamp(2)), Outcome::Passed{tests:Some(2)});
    }

    #[test]
    fn failed_timed_out_and_truncated_are_not_successes() {
        let check = Check::CargoTests;
        let mut report = process(check, CARGO_OK);
        report.exit_code = Some(1);
        assert_eq!(
            check.record(stamp(1), stamp(1), &report).assess(stamp(1)),
            Outcome::Failed
        );
        report.status = CommandStatus::TimedOut;
        assert_eq!(
            check.record(stamp(1), stamp(1), &report).assess(stamp(1)),
            Outcome::Incomplete
        );
        report.status = CommandStatus::Exited;
        report.exit_code = Some(0);
        report.truncated = true;
        assert_eq!(
            check.record(stamp(1), stamp(1), &report).assess(stamp(1)),
            Outcome::UnreliableOutput
        );
    }
}
