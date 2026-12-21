use super::{
    ACCESSIBLE_INTERFACE, REGISTRY_ROOT_PATH, REGISTRY_SERVICE, SharedBus, owner_process_id, within,
};
use crate::system::app::app_names::{NAMES_DIR, RuntimeTextStore, named_stem};
use crate::system::bus::bus_slice::within_slice;
use crate::system::context::cached_connection::ReadView;
use crate::system::context::service_owner::PeerLocality;
use crate::system::process::process_facts::{self, ProcessFacts};
use crate::system::process::process_instance::contradicts_run;
use crate::system::process::process_lookup::Lookup;
use crate::system::process::{foreign, proc_stat};
use crate::system::registry::registry_app::{AppQuery, RegistryApp, assemble, skipped};
use crate::tree::AtspiElement;
use crate::tree::properties::node_read::read_name;
use crate::tree::properties::toolkit_id::ToolkitId;
use crate::tree::properties::toolkit_trust::read_toolkit;
use agent_desktop_core::{AdapterError, Deadline};
use futures_util::future::join;
use futures_util::stream::{self, StreamExt, TryStreamExt};
use serde_json::Value;
use std::time::Duration;
use zbus::Connection;

pub(crate) const ROOT_SLICE: Duration = Duration::from_millis(300);
const APPS_IN_FLIGHT: usize = 32;

/// Every application on the registry, and those that could not be read.
pub(crate) struct Registry {
    pub(crate) apps: Vec<RegistryApp>,
    pub(crate) skipped: Vec<Value>,
}

pub(crate) async fn toolkit(connection: &Connection, root: &AtspiElement) -> ToolkitId {
    read_toolkit(connection, root).await.unwrap_or_default()
}

/// What a read of one root learned beyond its process facts.
enum Learned {
    Nothing,
    Read {
        name: Option<Option<String>>,
        toolkit: ToolkitId,
    },
    Recalled(Option<String>),
}

/// How much of a root is read once its process facts say it is wanted: the
/// bus is asked for its name and toolkit only for a running process, a
/// stopped one is listed from what it answered before it stopped, and a
/// process query that asked for no enrichment reads nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Enrichment {
    Skip,
    Read,
    Recall,
}

fn enrichment(query: &AppQuery<'_>, stopped: bool) -> Enrichment {
    match (query.enrich, stopped) {
        (false, _) => Enrichment::Skip,
        (true, false) => Enrichment::Read,
        (true, true) => Enrichment::Recall,
    }
}

fn excluded_by_pid(query: &AppQuery<'_>, pid: u32) -> bool {
    query.pid.is_some_and(|wanted| wanted != pid)
}

/// The candidate for a root with readable process facts, or `Excluded` when
/// the query's selector declines it. Nothing is read from the bus before this
/// passes.
fn screen(
    query: &AppQuery<'_>,
    root: &AtspiElement,
    facts: ProcessFacts,
) -> Result<RegistryApp, AppRead> {
    let candidate = if query.enrich {
        assemble(root.clone(), facts, None, ToolkitId::default())
    } else {
        RegistryApp::from_process(root.clone(), facts)
    };
    if (query.select)(&candidate) {
        Ok(candidate)
    } else {
        Err(AppRead::Excluded)
    }
}

fn unreadable_process(root: &AtspiElement, lookup: Lookup) -> AppRead {
    AppRead::Skipped(skipped(
        root.bus_name(),
        Some(root.pid()),
        "the process identity could not be read",
        lookup == Lookup::Gone,
    ))
}

/// Folds what was learned into the candidate, then checks the process is
/// still the one the facts came from. The name worth keeping is returned
/// beside a listed app.
fn conclude(
    mut candidate: RegistryApp,
    learned: Learned,
    current: Lookup,
    root: &AtspiElement,
) -> (AppRead, Option<String>) {
    match learned {
        Learned::Nothing => {}
        Learned::Read { name, toolkit } => candidate.apply_root_answer(name, toolkit),
        Learned::Recalled(name) => candidate.registry_name = name,
    }
    if !matches!(&current, Lookup::Found(current) if !contradicts_run(&current.instance, &candidate.facts.instance))
    {
        let record = skipped(
            root.bus_name(),
            Some(root.pid()),
            "the process changed during the read",
            current == Lookup::Gone,
        );
        return (AppRead::Skipped(record), None);
    }
    let remember = candidate
        .registry_name
        .clone()
        .filter(|_| candidate.answered);
    (AppRead::Listed(Box::new(candidate)), remember)
}

async fn learn(
    connection: &Connection,
    root: &AtspiElement,
    how: Enrichment,
    instance: &str,
) -> Learned {
    match how {
        Enrichment::Skip => Learned::Nothing,
        Enrichment::Read => {
            let (name, toolkit) = join(
                within_slice(ROOT_SLICE, read_name(connection, root)),
                within_slice(ROOT_SLICE, self::toolkit(connection, root)),
            )
            .await;
            Learned::Read {
                name: name.flatten(),
                toolkit: toolkit.unwrap_or_default(),
            }
        }
        Enrichment::Recall => Learned::Recalled(
            RuntimeTextStore::in_runtime_dir(NAMES_DIR)
                .and_then(|names| names.recall(&named_stem(root.bus_name(), instance))),
        ),
    }
}

async fn read_known(connection: &Connection, root: AtspiElement, query: &AppQuery<'_>) -> AppRead {
    let pid = root.pid();
    if excluded_by_pid(query, pid) {
        return AppRead::Excluded;
    }
    let foreign_instance = (!matches!(PeerLocality::of(connection).await, PeerLocality::Local(_)))
        .then(|| foreign::instance_of(&connection.server_guid().to_string(), root.bus_name()));
    if let Some(instance) = &foreign_instance {
        foreign::record(pid, instance.clone());
    }
    let lookup = || match &foreign_instance {
        Some(instance) => Lookup::Found(foreign::facts(instance.clone())),
        None => process_facts::lookup(pid),
    };
    let facts = match lookup() {
        Lookup::Found(facts) => facts,
        other => return unreadable_process(&root, other),
    };
    let candidate = match screen(query, &root, facts) {
        Ok(candidate) => candidate,
        Err(excluded) => return excluded,
    };
    let how = enrichment(query, query.enrich && proc_stat::is_stopped(pid));
    let instance = candidate.facts.instance.clone();
    let learned = learn(connection, &root, how, &instance).await;
    let (read, remember) = conclude(candidate, learned, lookup(), &root);
    if let (Some(name), Some(names)) = (remember, RuntimeTextStore::in_runtime_dir(NAMES_DIR)) {
        names.remember(&named_stem(root.bus_name(), &instance), &name);
    }
    read
}

async fn read_app(
    shared: &SharedBus,
    connection: &zbus::blocking::Connection,
    address: (String, String),
    query: &registry_app::AppQuery<'_>,
) -> Result<AppRead, AdapterError> {
    let (bus_name, path) = address;
    let pid = match owner_process_id(connection.inner(), &bus_name).await {
        Ok(pid) => pid,
        Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == super::NAME_HAS_NO_OWNER => {
            return Ok(AppRead::Skipped(skipped(
                &bus_name,
                None,
                "the bus name has no owner",
                true,
            )));
        }
        Err(error) => {
            if super::bus::is_connection_failure(&error) {
                shared.forget(connection);
            }
            return Err(super::bus::classify(&error));
        }
    };
    Ok(read_known(
        connection.inner(),
        AtspiElement::new(bus_name, path, pid),
        query,
    )
    .await)
}

pub(crate) fn read_processes(
    bus: &SharedBus,
    deadline: Deadline,
) -> Result<Registry, AdapterError> {
    read_registry_query(
        bus,
        &registry_app::AppQuery {
            pid: None,
            select: &|_| true,
            enrich: false,
        },
        deadline,
    )
}

/// One pass over the registry for one process, or for every process when
/// `pid` is `None`. Another process's application is left out of the result
/// and its facts, name and toolkit are never read.
pub(crate) fn read_registry_for(
    bus: &SharedBus,
    pid: Option<u32>,
    deadline: Deadline,
) -> Result<Registry, AdapterError> {
    read_registry_query(
        bus,
        &registry_app::AppQuery {
            pid,
            select: &|_| true,
            enrich: true,
        },
        deadline,
    )
}

pub(crate) fn read_registry_query(
    bus: &SharedBus,
    query: &registry_app::AppQuery<'_>,
    deadline: Deadline,
) -> Result<Registry, AdapterError> {
    let view = ReadView::begin(bus, deadline)?;
    let connection = &view.connection;
    let listed = within(deadline, async {
        let reply = connection
            .inner()
            .call_method(
                Some(REGISTRY_SERVICE),
                REGISTRY_ROOT_PATH,
                Some(ACCESSIBLE_INTERFACE),
                "GetChildren",
                &(),
            )
            .await
            .map_err(|error| {
                if super::bus::is_connection_failure(&error) {
                    bus.forget(connection);
                }
                super::bus::classify(&error)
            })?;
        let children = reply
            .body()
            .deserialize::<Vec<(String, zbus::zvariant::OwnedObjectPath)>>()
            .map_err(|error| super::bus::classify(&error))?;
        let reads: Vec<AppRead> = stream::iter(
            children
                .into_iter()
                .filter(|(bus, path)| !bus.is_empty() && path.as_str() != "/org/a11y/atspi/null")
                .map(|(name, path)| read_app(bus, connection, (name, path.to_string()), query)),
        )
        .buffered(APPS_IN_FLIGHT)
        .try_collect()
        .await?;
        let mut listed = Registry {
            apps: Vec::new(),
            skipped: Vec::new(),
        };
        for read in reads {
            match read {
                AppRead::Listed(app) => listed.apps.push(*app),
                AppRead::Skipped(record) => listed.skipped.push(record),
                AppRead::Excluded => {}
            }
        }
        Ok(listed)
    })?;
    view.finish(deadline)?;
    Ok(listed)
}

pub(super) mod listed_window;
pub(super) mod registry_app;
pub(super) mod registry_frames;

pub(in crate::system) enum AppRead {
    Listed(Box<RegistryApp>),
    Skipped(Value),
    Excluded,
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
