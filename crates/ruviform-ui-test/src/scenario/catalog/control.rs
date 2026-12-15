//! Opt-in projection of a Rust scenario catalog onto the existing test
//! channel. One allowlisted case at a time runs against the borrowed app;
//! neither input payloads nor an executable scenario language cross the wire.
use super::{RunId, ScenarioCapability, ScenarioEntry, ScenarioReport, run_entry};
use crate::{DriverError, ScenarioVerdict, TestDriver, ops};
use ruviform_ui::ipc::MAX_INTENT_BYTES;
use ruviform_ui::{ErrorBody, Event, codes};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

/// Only a registered identity can be requested, not parameters or script text.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selector {
    /// Stable application-scoped scenario ID.
    pub scenario: String,
    /// Case within the scenario.
    pub case: String,
}

impl Selector {
    /// Parse an exact pair for both the CLI and server.
    ///
    /// # Errors
    /// Missing or extra fields, blank, control-bearing or oversized names.
    pub fn parse(value: Value) -> Result<Self, ErrorBody> {
        if !value.is_object() {
            return Err(invalid("expected a scenario/case object"));
        }
        let selector: Self = serde_json::from_value(value)
            .map_err(|_| invalid("expected only scenario and case strings"))?;
        selector.validate()?;
        Ok(selector)
    }

    fn validate(&self) -> Result<(), ErrorBody> {
        if [&self.scenario, &self.case]
            .iter()
            .any(|id| id.trim().is_empty() || id.len() > 128 || id.chars().any(char::is_control))
        {
            return Err(invalid(
                "scenario and case require nonblank IDs of at most 128 bytes",
            ));
        }
        Ok(())
    }
}

fn invalid(reason: &str) -> ErrorBody {
    ErrorBody::new(codes::INVALID_PARAMS, reason)
}

/// A registration, not a verdict or a claim about live capabilities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Case {
    /// The pair to send to `scenario.run`.
    pub selector: Selector,
    /// Requirements checked against the live adapter by `run_scenario`.
    pub required: BTreeSet<ScenarioCapability>,
}

impl Case {
    fn verify(&self, run: &str, report: &ScenarioReport) -> Result<(), ErrorBody> {
        if report.run_id.as_str() != run
            || report.scenario.as_str() != self.selector.scenario
            || report.case.as_ref().map(super::CaseId::as_str) != Some(&self.selector.case)
            || report.required != self.required
            || (report.verdict == ScenarioVerdict::Pass
                && (!report.required.is_subset(&report.capabilities)
                    || report
                        .timeout
                        .is_some_and(|t| t.timed_out || t.elapsed_ms > t.budget_ms)))
        {
            return Err(ErrorBody::new(
                codes::SERVICE_ERROR,
                "inconsistent scenario report identity, requirements or pass",
            ));
        }
        Ok(())
    }
}

fn validate_size(count: usize) -> Result<(), ErrorBody> {
    if count > 256 {
        return Err(invalid("at most 256 cases can be exposed"));
    }
    Ok(())
}

fn validate(cases: &[Case]) -> Result<(), ErrorBody> {
    validate_size(cases.len())?;
    let mut seen = BTreeSet::new();
    for case in cases {
        case.selector.validate()?;
        if !seen.insert(&case.selector) {
            return Err(invalid("duplicate scenario/case"));
        }
    }
    Ok(())
}

fn find(cases: &[Case], selector: &Selector) -> Result<usize, ErrorBody> {
    cases
        .iter()
        .position(|c| &c.selector == selector)
        .ok_or_else(|| invalid("unregistered scenario/case"))
}

type Invoke<'a> = dyn FnOnce(usize, &RunId) -> ScenarioReport + 'a;

/// A single request's borrow of local code and context. Not `Send`: neither
/// the application nor a toolkit context is moved to a control thread.
pub struct Catalog<'a> {
    cases: Vec<Case>,
    invoke: Box<Invoke<'a>>,
}

impl<'a> Catalog<'a> {
    /// Project only the entries explicitly selected by the app. Each entry
    /// must use the ordinary catalog contract, including live preflight.
    ///
    /// # Errors
    /// Invalid or duplicate IDs and catalogs over 256 entries.
    pub fn new<C>(app: &'a mut C, entries: &'a [ScenarioEntry<C>]) -> Result<Self, ErrorBody> {
        validate_size(entries.len())?;
        let cases: Vec<_> = entries
            .iter()
            .map(|e| Case {
                selector: Selector {
                    scenario: e.scenario.into(),
                    case: e.case.into(),
                },
                required: e.required.iter().copied().collect(),
            })
            .collect();
        validate(&cases)?;
        Ok(Self {
            cases,
            invoke: Box::new(move |i, run| run_entry(&entries[i], run, app)),
        })
    }

    pub(crate) fn cases(&self) -> &[Case] {
        &self.cases
    }

    pub(crate) fn run(self, run: &str, selector: &Selector) -> Result<ScenarioReport, ErrorBody> {
        let i = find(&self.cases, selector)?;
        let report = (self.invoke)(i, &RunId::new(run));
        self.cases[i].verify(run, &report)?;
        Ok(report)
    }
}

// Reject oversized evidence without dropping the channel, losing cleanup
// accounting, or silently truncating a report to something that looks valid.
pub(crate) fn reply(id: String, result: Result<Value, ErrorBody>) -> Event {
    match result {
        Err(error) => Event::result_err(id, error),
        Ok(value) => {
            let event = Event::result_ok(id.clone(), value);
            if event.to_json().len() > MAX_INTENT_BYTES {
                Event::result_err(
                    id,
                    ErrorBody::new(
                        codes::MESSAGE_TOO_LARGE,
                        "scenario evidence exceeds frame limit",
                    ),
                )
            } else {
                event
            }
        }
    }
}

impl TestDriver {
    /// Discover only allowlisted cases, not executable callbacks.
    ///
    /// # Errors
    /// Unsupported by default. Transport or malformed catalog errors propagate.
    pub fn scenario_cases(&mut self) -> Result<Vec<Case>, DriverError> {
        let value = self.call(ops::SCENARIO_LIST, serde_json::json!({}))?;
        let cases: Vec<Case> = serde_json::from_value(value)
            .map_err(|_| DriverError::Handshake("malformed scenario catalog".into()))?;
        validate(&cases)?;
        Ok(cases)
    }

    /// Execute through the same live session after checking case selection.
    /// `Ok` means the report was delivered, NOT that this case passed.
    ///
    /// # Errors
    /// Unknown cases, transport failures and inconsistent reports.
    pub fn run_case(&mut self, selector: &Selector) -> Result<ScenarioReport, DriverError> {
        selector.validate()?;
        let cases = self.scenario_cases()?;
        let case = &cases[find(&cases, selector)?];
        let value = self.call(ops::SCENARIO_RUN, serde_json::json!(selector))?;
        let report: ScenarioReport = serde_json::from_value(value)
            .map_err(|_| DriverError::Handshake("malformed scenario report".into()))?;
        case.verify(self.run_id(), &report)?;
        Ok(report)
    }
}
