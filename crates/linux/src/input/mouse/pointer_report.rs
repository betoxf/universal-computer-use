use agent_desktop_core::OperationReport;
use serde_json::json;

use crate::input::deliver::Delivery;

pub(crate) fn with_event_count(report: OperationReport, delivery: &Delivery) -> OperationReport {
    let mut details = json!({ "delivered_events": delivery.delivered_events });
    if delivery.emergency_release_posted {
        details["emergency_release_posted"] = true.into();
        details["emergency_release_acknowledged"] = true.into();
    }
    OperationReport {
        result: report.result.with_details(details),
        target: report.target,
    }
}

#[cfg(test)]
#[path = "pointer_report_tests.rs"]
mod tests;
