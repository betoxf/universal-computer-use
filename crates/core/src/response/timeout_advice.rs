use crate::RetryDisposition;

pub(crate) const RETRY_ONCE: &str = "The operation did not finish within its deadline; retry once, and if it repeats report the timeout instead of retrying";

const DO_NOT_RETRY: &str = "The operation did not finish within its deadline and its effect may have happened. Do not retry it: read the current state with a fresh snapshot or list-windows, then decide.";

pub(crate) fn reconcile(suggestion: Option<String>, retry: RetryDisposition) -> Option<String> {
    match suggestion.as_deref() {
        Some(RETRY_ONCE) if retry == RetryDisposition::Unsafe => Some(DO_NOT_RETRY.to_owned()),
        _ => suggestion,
    }
}

#[cfg(test)]
#[path = "timeout_advice_tests.rs"]
mod tests;
