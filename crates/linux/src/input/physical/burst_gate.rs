//! The receiver proof before every burst of a pointer gesture, over values:
//! the gate takes each proof as a result and says whether the burst may go.

use agent_desktop_core::{AdapterError, Deadline};

use crate::input::mouse::press_clock::PressClock;
use crate::input::plan::Plan;
use crate::input::step::Step;

pub(crate) fn split_at_move(plans: Vec<Plan>) -> Vec<Plan> {
    plans
        .into_iter()
        .flat_map(|mut plan| {
            let boundary = plan
                .steps
                .iter()
                .position(|step| matches!(step, Step::MoveTo { .. }))
                .map(|index| index + 1);
            let Some(boundary) = boundary else {
                return vec![plan];
            };
            let buttons = Plan {
                steps: plan.steps.split_off(boundary),
                release_origin: plan.release_origin,
                receiver: None,
            };
            vec![plan, buttons]
        })
        .collect()
}

pub(crate) struct BurstGate {
    clicks: Vec<u32>,
    next: usize,
    clock: PressClock,
}

impl BurstGate {
    pub(crate) fn new(plans: &[Plan], press_budget: Option<std::time::Duration>) -> Self {
        let clicks = plans
            .iter()
            .map(|plan| {
                plan.steps
                    .iter()
                    .filter(|step| matches!(step, Step::Button { down: true, .. }))
                    .count() as u32
            })
            .collect();
        Self {
            clicks,
            next: 0,
            clock: PressClock::new(press_budget),
        }
    }

    pub(crate) fn admit(
        &mut self,
        deadline: Deadline,
        prove: impl FnOnce(Deadline, usize) -> Result<(), AdapterError>,
    ) -> Result<(), AdapterError> {
        let pressing = self.clicks[self.next] > 0;
        let proven = if pressing {
            self.clock.check_deadline(deadline)
        } else {
            Ok(deadline)
        }
        .and_then(|check| {
            prove(check, self.next).map_err(|error| self.clock.explain(error, check, deadline))
        });
        proven.map_err(|error| self.with_delivered_clicks(error))?;
        if pressing {
            self.clock.pressed();
        }
        self.next += 1;
        Ok(())
    }

    fn with_delivered_clicks(&self, mut error: AdapterError) -> AdapterError {
        let details = error.details.get_or_insert_with(|| serde_json::json!({}));
        details["delivered_clicks"] = self.clicks[..self.next].iter().sum::<u32>().into();
        error
    }
}
