use std::collections::{HashMap, HashSet};

use zbus::zvariant::{OwnedValue, Structure};

type Layout = Vec<(u32, u32, Vec<Item>)>;

pub(super) async fn resolve(
    connection: &zbus::Connection,
    bus: &str,
    path: &str,
    labels: &[String],
) -> Result<Option<ResolvedAction>, zbus::Error> {
    let proxy = zbus::Proxy::new(connection, bus, path, "org.gtk.Menus").await?;
    let mut groups = HashSet::new();
    let result = resolve_subscribed(&proxy, labels, &mut groups).await;
    if !groups.is_empty() {
        let mut subscribed: Vec<_> = groups.into_iter().collect();
        subscribed.sort_unstable();
        let ended: Result<(), zbus::Error> = proxy.call("End", &(subscribed,)).await;
        ended?;
    }
    result
}

async fn resolve_subscribed(
    proxy: &zbus::Proxy<'_>,
    labels: &[String],
    groups: &mut HashSet<u32>,
) -> Result<Option<ResolvedAction>, zbus::Error> {
    if labels.is_empty() || labels.len() > 16 {
        return Ok(None);
    }
    let mut menus = Menus::new();
    let mut root = (0, 0);
    let mut root_depth = 0;
    let mut ancestry = HashSet::new();
    let mut item_count = 0usize;
    for (index, label) in labels.iter().enumerate() {
        if !ancestry.insert(root) {
            return Ok(None);
        }
        let candidate = loop {
            match find(&menus, groups, root, root_depth, label) {
                Search::Load(group) => {
                    if groups.len() >= 32 {
                        return Ok(None);
                    }
                    groups.insert(group);
                    let layout: Layout = proxy.call("Start", &(vec![group],)).await?;
                    if layout.len() > 512 {
                        return Ok(None);
                    }
                    for (returned_group, menu, items) in layout {
                        item_count = item_count.saturating_add(items.len());
                        if returned_group != group
                            || item_count > 512
                            || menus.insert((returned_group, menu), items).is_some()
                        {
                            return Ok(None);
                        }
                    }
                }
                Search::Found(menu, item, depth) => {
                    root_depth = depth + 1;
                    break &menus[&menu][item];
                }
                Search::Invalid => return Ok(None),
            }
        };
        if index + 1 < labels.len() {
            let Some(submenu) = candidate.get(":submenu").and_then(link) else {
                return Ok(None);
            };
            root = submenu;
        } else {
            return Ok(resolve_action(candidate));
        }
    }
    Ok(None)
}

fn resolve_action(candidate: &Item) -> Option<ResolvedAction> {
    if candidate.contains_key(":submenu") || candidate.contains_key(":section") {
        return None;
    }
    let name = <&str>::try_from(candidate.get("action")?).ok()?;
    if name.is_empty() {
        return None;
    }
    let target = candidate
        .get("target")
        .map(OwnedValue::try_clone)
        .transpose()
        .ok()?;
    Some(ResolvedAction {
        name: name.to_owned(),
        target,
    })
}

pub(super) struct ResolvedAction {
    pub name: String,
    pub target: Option<OwnedValue>,
}

pub(super) type MenuId = (u32, u32);
pub(super) type Item = HashMap<String, OwnedValue>;
pub(super) type Menus = HashMap<MenuId, Vec<Item>>;

pub(super) enum Search {
    Load(u32),
    Found(MenuId, usize, usize),
    Invalid,
}

pub(super) fn find(
    menus: &Menus,
    groups: &HashSet<u32>,
    root: MenuId,
    root_depth: usize,
    label: &str,
) -> Search {
    let mut pending = vec![(root, root_depth)];
    let mut visited = HashSet::new();
    let mut found = None;
    while let Some((id, depth)) = pending.pop() {
        if depth >= 16 || !visited.insert(id) {
            return Search::Invalid;
        }
        if !groups.contains(&id.0) {
            return Search::Load(id.0);
        }
        let Some(items) = menus.get(&id) else {
            return Search::Invalid;
        };
        for (index, item) in items.iter().enumerate() {
            if let Some(section) = item.get(":section") {
                let Some(section) = link(section) else {
                    return Search::Invalid;
                };
                pending.push((section, depth + 1));
            }
            if item.get(":submenu").is_some_and(|v| link(v).is_none()) {
                return Search::Invalid;
            }
            if let Some(value) = item.get("label") {
                let Ok(text) = <&str>::try_from(value) else {
                    return Search::Invalid;
                };
                if strip_mnemonic(text).trim() == label.trim() {
                    if found.is_some() || item.contains_key(":section") {
                        return Search::Invalid;
                    }
                    found = Some((id, index, depth));
                }
            }
        }
    }
    match found {
        Some((menu, item, depth)) => Search::Found(menu, item, depth),
        None => Search::Invalid,
    }
}

pub(super) fn link(value: &OwnedValue) -> Option<MenuId> {
    let structure = <&Structure<'_>>::try_from(value).ok()?;
    let [group, menu] = structure.fields() else {
        return None;
    };
    Some((u32::try_from(group).ok()?, u32::try_from(menu).ok()?))
}

pub(super) fn strip_mnemonic(text: &str) -> String {
    let mut chars = text.chars();
    let mut result = String::new();
    while let Some(ch) = chars.next() {
        if ch == '_' {
            if let Some(next) = chars.next() {
                result.push(next);
            }
        } else {
            result.push(ch);
        }
    }
    result
}

#[cfg(test)]
#[path = "native_menu_model_tests.rs"]
mod native_menu_model_tests;
