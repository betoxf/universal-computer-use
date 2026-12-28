use std::collections::VecDeque;

/// One caller's place in the queue and the application locks it asks for. No
/// stem is a claim on the whole machine.
#[derive(Debug, PartialEq, Eq)]
struct Claim {
    ticket: u64,
    stems: Vec<String>,
}

impl Claim {
    fn conflicts_with(&self, other: &Self) -> bool {
        self.stems.is_empty()
            || other.stems.is_empty()
            || self.stems.iter().any(|stem| other.stems.contains(stem))
    }
}

/// The in-process interaction lease as a queue of claims in arrival order.
///
/// Claims on different applications are held together. A claim is granted only
/// when it conflicts with no held claim and with no claim that waits ahead of
/// it, so a machine-wide claim is not passed for good by application claims
/// that arrive after it, and a releaser that comes straight back queues behind
/// every conflicting claim that already waited. With machine-wide claims alone
/// this is a first-in first-out queue.
#[derive(Debug)]
pub(crate) struct ScopedLeaseQueue {
    held: Vec<Claim>,
    waiting: VecDeque<Claim>,
    next_ticket: u64,
}

impl ScopedLeaseQueue {
    pub(crate) const fn new() -> Self {
        Self {
            held: Vec::new(),
            waiting: VecDeque::new(),
            next_ticket: 0,
        }
    }

    pub(crate) fn enqueue(&mut self, stems: &[String]) -> u64 {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.waiting.push_back(Claim {
            ticket,
            stems: stems.to_vec(),
        });
        ticket
    }

    pub(crate) fn try_grant(&mut self, ticket: u64) -> bool {
        let Some(place) = self.waiting.iter().position(|claim| claim.ticket == ticket) else {
            return false;
        };
        let claim = &self.waiting[place];
        let blocked = self
            .held
            .iter()
            .chain(self.waiting.iter().take(place))
            .any(|other| claim.conflicts_with(other));
        if blocked {
            return false;
        }
        self.held.extend(self.waiting.remove(place));
        true
    }

    pub(crate) fn abandon(&mut self, ticket: u64) {
        self.waiting.retain(|claim| claim.ticket != ticket);
    }

    pub(crate) fn release(&mut self, ticket: u64) {
        self.held.retain(|claim| claim.ticket != ticket);
    }
}

#[cfg(test)]
#[path = "scoped_lease_queue_tests.rs"]
mod tests;
