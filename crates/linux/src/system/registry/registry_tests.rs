use super::{AppRead, Enrichment, Learned, conclude, enrichment, excluded_by_pid, screen};
use crate::system::process::process_facts::ProcessFacts;
use crate::system::process::process_lookup::Lookup;
use crate::system::registry::registry_app::{AppQuery, RegistryApp};
use crate::tree::AtspiElement;
use crate::tree::properties::toolkit_id::ToolkitId;

const FIRST: &str = "0123456789abcdef0123456789abcdef:1";
const SECOND: &str = "0123456789abcdef0123456789abcdef:2";

fn facts(instance: &str) -> ProcessFacts {
    ProcessFacts {
        executable: None,
        comm: "x".into(),
        exe_basename: Some("x".into()),
        instance: instance.into(),
    }
}

fn root(pid: u32) -> AtspiElement {
    AtspiElement::new(":1.9", "/org/a11y/atspi/accessible/root", pid)
}

fn query(pid: Option<u32>, enrich: bool) -> AppQuery<'static> {
    AppQuery {
        pid,
        select: &|_| true,
        enrich,
    }
}

fn candidate(enrich: bool) -> RegistryApp {
    screen(&query(None, enrich), &root(7), facts(FIRST)).unwrap_or_else(|_| panic!("selected"))
}

fn answered(name: &str) -> Learned {
    Learned::Read {
        name: Some(Some(name.to_owned())),
        toolkit: ToolkitId::default(),
    }
}

fn listed(read: AppRead) -> Box<RegistryApp> {
    match read {
        AppRead::Listed(app) => app,
        _ => panic!("expected a listed app"),
    }
}

#[test]
fn a_process_filter_excludes_other_pids_before_anything_is_read() {
    assert!(excluded_by_pid(&query(Some(8), true), 7));
    assert!(!excluded_by_pid(&query(Some(8), true), 8));
    assert!(!excluded_by_pid(&query(None, true), 7));
}

#[test]
fn an_unrelated_root_is_excluded_by_the_selector_before_it_is_enriched() {
    let select = |app: &RegistryApp| {
        crate::system::context::inventory::matches(
            agent_desktop_core::AppInventoryQuery::NameOrAlias("other"),
            app,
        )
    };
    let query = AppQuery {
        pid: None,
        select: &select,
        enrich: true,
    };
    assert!(matches!(
        screen(&query, &root(8), facts(FIRST)),
        Err(AppRead::Excluded)
    ));
}

#[test]
fn enrichment_follows_the_query_and_whether_the_process_is_stopped() {
    assert_eq!(enrichment(&query(None, false), false), Enrichment::Skip);
    assert_eq!(enrichment(&query(None, false), true), Enrichment::Skip);
    assert_eq!(enrichment(&query(None, true), false), Enrichment::Read);
    assert_eq!(enrichment(&query(None, true), true), Enrichment::Recall);
}

#[test]
fn launch_owner_inventory_reads_no_ui_metadata() {
    let (read, remember) = conclude(
        candidate(false),
        Learned::Nothing,
        Lookup::Found(facts(FIRST)),
        &root(8),
    );
    assert_eq!(listed(read).facts.instance, FIRST);
    assert!(remember.is_none());
}

#[test]
fn a_running_process_is_listed_answered_and_its_name_is_kept() {
    let (read, remember) = conclude(
        candidate(true),
        answered("App"),
        Lookup::Found(facts(FIRST)),
        &root(7),
    );
    let app = listed(read);
    assert!(app.answered);
    assert_eq!(app.registry_name.as_deref(), Some("App"));
    assert_eq!(remember.as_deref(), Some("App"));
}

#[test]
fn a_blank_or_missing_name_is_not_kept() {
    for name in [Some(Some("  ".to_owned())), Some(None), None] {
        let learned = Learned::Read {
            name,
            toolkit: ToolkitId::default(),
        };
        let (read, remember) = conclude(
            candidate(true),
            learned,
            Lookup::Found(facts(FIRST)),
            &root(7),
        );
        assert!(listed(read).registry_name.is_none());
        assert!(remember.is_none());
    }
}

#[test]
fn a_stopped_process_is_listed_unanswered_and_keeps_its_remembered_label_only() {
    let (read, remember) = conclude(
        candidate(true),
        Learned::Recalled(Some("QtApp".to_owned())),
        Lookup::Found(facts(FIRST)),
        &root(7),
    );
    let app = listed(read);
    assert!(!app.answered);
    assert_eq!(app.registry_name.as_deref(), Some("QtApp"));
    assert!(!app.matches("qtapp"));
    assert!(app.matches("x"));
    assert!(!app.matches("unknown-app"));
    assert!(remember.is_none());
}

#[test]
fn a_process_replaced_during_root_enrichment_is_incomplete_not_a_live_candidate() {
    let (read, remember) = conclude(
        candidate(true),
        answered("App"),
        Lookup::Found(facts(SECOND)),
        &root(7),
    );
    let AppRead::Skipped(record) = read else {
        panic!("a replaced process must not authorize an app lookup")
    };
    assert_eq!(record["pid"], 7);
    assert!(record["reason"].as_str().unwrap().contains("changed"));
    assert!(remember.is_none());
}

#[test]
fn a_confirmed_exit_during_enrichment_remains_positive_absence() {
    for next in [Lookup::Gone, Lookup::Unreadable] {
        let (read, _) = conclude(candidate(true), answered("App"), next.clone(), &root(7));
        let AppRead::Skipped(record) = read else {
            panic!("no live candidate")
        };
        assert_eq!(
            record["confirmed_gone"].as_bool(),
            (next == Lookup::Gone).then_some(true)
        );
    }
}

/// P16-4 measured that two tokens with an unreadable boot id and one start time still named one process.
#[test]
fn a_process_with_an_unreadable_boot_id_stays_listed_when_its_start_time_agrees() {
    let unreadable = "unknown:1";
    let mut app = candidate(true);
    app.facts = facts(unreadable);
    let (read, _) = conclude(
        app,
        answered("App"),
        Lookup::Found(facts(unreadable)),
        &root(7),
    );
    assert!(matches!(read, AppRead::Listed(_)));
}
