//! The native element token a Linux ref carries: the accessibility bus
//! instance, the owning process, the bus name, a fingerprint of the element's
//! identity fields and every object path from the window frame down to the
//! element. Resolution reads that chain again instead of searching the window,
//! and a live read of the element reproduces the token byte for byte only
//! while its chain and its identity both still hold.

use crate::tree::AtspiElement;
use crate::tree::vocabulary::role_numbers::{
    COMBO_BOX, MENU, MENU_BAR, POPUP_MENU, SCROLL_PANE, VIEWPORT, is_menu_item, is_web_document,
};
use crate::tree::walk::walker_expand::UNKNOWN_PID;
use agent_desktop_core::{LocatorEvidence, LocatorField};
use std::sync::Arc;

/// What a node needs after the walk, so later code never climbs the `Parent`
/// property — which the ledger records disagreeing with the walked parent
/// (L2-2): the window root, nearest scroll container, direct button parent,
/// and whether a web document encloses it. Ancestors are bare addresses,
/// with menu ancestors kept in walk order. The chain is every ancestor the
/// walk passed from the window frame down to the parent, frame first; the
/// children of one parent share it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Ancestry {
    frame: Option<Box<AtspiElement>>,
    scroll_container: Option<Box<AtspiElement>>,
    in_web_document: bool,
    button_parent: Option<Box<AtspiElement>>,
    menu_ancestors: Vec<AtspiElement>,
    combo_owner: Option<Box<AtspiElement>>,
    selecting_parent: bool,
    chain: Arc<[AtspiElement]>,
}

impl Ancestry {
    /// An ancestry from the two addresses and the web flag, each address kept
    /// without its own ancestry.
    pub(crate) fn of(
        frame: Option<AtspiElement>,
        scroll_container: Option<AtspiElement>,
        in_web_document: bool,
    ) -> Self {
        Self {
            frame: frame.map(|element| Box::new(element.address())),
            scroll_container: scroll_container.map(|element| Box::new(element.address())),
            in_web_document,
            button_parent: None,
            menu_ancestors: Vec::new(),
            combo_owner: None,
            selecting_parent: false,
            chain: Arc::from([]),
        }
    }

    fn rooted(&self, element: Option<&AtspiElement>) -> Option<AtspiElement> {
        let mut element = element?.clone();
        element.set_ancestry(Self::of(
            self.frame.as_deref().cloned(),
            None,
            self.in_web_document,
        ));
        Some(element)
    }

    pub(crate) fn button_parent(&self) -> Option<AtspiElement> {
        self.rooted(self.button_parent.as_deref())
    }

    pub(crate) fn frame(&self) -> Option<&AtspiElement> {
        self.frame.as_deref()
    }

    pub(crate) fn scroll_container(&self) -> Option<&AtspiElement> {
        self.scroll_container.as_deref()
    }

    pub(crate) fn in_web_document(&self) -> bool {
        self.in_web_document
    }

    /// Whether the parent the walk came through advertises the `Selection`
    /// interface, so the node can be selected through it.
    pub(crate) fn selecting_parent(&self) -> bool {
        self.selecting_parent
    }

    /// The same ancestry, recording whether the parent advertises `Selection`.
    pub(crate) fn with_selecting_parent(mut self, selecting: bool) -> Self {
        self.selecting_parent = selecting;
        self
    }

    pub(crate) fn chain(&self) -> &[AtspiElement] {
        &self.chain
    }

    pub(crate) fn menu_ancestors(&self) -> &[AtspiElement] {
        &self.menu_ancestors
    }

    pub(crate) fn combo_owner(&self) -> Option<AtspiElement> {
        self.rooted(self.combo_owner.as_deref())
    }
}

/// The ancestry of the walk's own root: a window root is its own frame and
/// sits above any web document.
pub(crate) fn of_root(element: &AtspiElement) -> Ancestry {
    Ancestry::of(Some(element.clone()), None, false)
}

/// The ancestry the node beneath `parent` records, from the parent's numeric
/// role: the frame is inherited, a scroll pane or a viewport parent is itself
/// the nearest container, and a web document parent, or a parent already
/// inside one, puts the child inside a web document.
pub(crate) fn child(parent: &AtspiElement, role: Option<u32>) -> Ancestry {
    let mut ancestry = Ancestry::of(
        parent.frame().cloned(),
        match role {
            Some(SCROLL_PANE | VIEWPORT) => Some(parent.address()),
            _ => parent.scroll_container().cloned(),
        },
        parent.in_web_document() || is_web_document(role),
    );
    ancestry.chain = parent
        .ancestry()
        .chain
        .iter()
        .cloned()
        .chain(std::iter::once(parent.address()))
        .collect();
    ancestry.combo_owner = match role {
        Some(COMBO_BOX) => Some(Box::new(parent.address())),
        _ => parent.ancestry().combo_owner.clone(),
    };
    if role != Some(MENU_BAR) {
        ancestry.menu_ancestors = parent.ancestry().menu_ancestors.clone();
        if role.is_some_and(|role| matches!(role, MENU | POPUP_MENU) || is_menu_item(role)) {
            ancestry.menu_ancestors.push(parent.address());
        }
    }
    if matches!(
        role,
        Some(
            crate::tree::vocabulary::role_numbers::PUSH_BUTTON
                | crate::tree::vocabulary::role_numbers::PUSH_BUTTON_MENU
        )
    ) {
        ancestry.button_parent = Some(Box::new(parent.address()));
    }
    ancestry
}

const TOKEN_PREFIX: &str = "atspi1:";
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// A decoded token: the bus instance and process it was taken under, the
/// object paths from the window frame (first) to the element (last), and
/// whether its fingerprint rested on the text a nameless node shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ElementToken {
    pub(crate) guid: String,
    pub(crate) pid: u32,
    pub(crate) bus: String,
    pub(crate) paths: Vec<String>,
    pub(crate) content: bool,
}

impl ElementToken {
    /// The window frame path the chain starts at.
    pub(crate) fn frame(&self) -> &str {
        self.paths.first().map(String::as_str).unwrap_or_default()
    }

    pub(crate) fn is_window(&self, frame: &AtspiElement) -> bool {
        frame.bus_name() == self.bus && frame.path() == self.frame() && frame.pid() == self.pid
    }

    /// Whether the token's last link is `element`'s address.
    pub(crate) fn names(&self, element: &AtspiElement) -> bool {
        self.bus == element.bus_name()
            && self.paths.last().map(String::as_str) == Some(element.path())
    }
}

/// The token of `element` on the bus instance `guid`, with `evidence` its
/// projected read. `None` when the chain is not rooted at the window frame,
/// leaves the frame's bus, the frame's process is unknown, or an identity
/// field was not read: such a read has nothing a later read could reproduce.
pub(crate) fn encode(
    guid: &str,
    element: &AtspiElement,
    evidence: &LocatorEvidence,
    content: Option<&str>,
) -> Option<String> {
    let frame = element.frame()?;
    let chain = element.ancestry().chain();
    let rooted = match chain.first() {
        Some(first) => first == frame,
        None => element == frame,
    };
    let pid = frame.pid();
    if !rooted || guid.is_empty() || pid == UNKNOWN_PID {
        return None;
    }
    let content = content.filter(|text| !text.trim().is_empty());
    let content_mark = if content.is_some() { "|c" } else { "" };
    let fingerprint = fingerprint(evidence, content)?;
    let links: Vec<&AtspiElement> = chain.iter().chain(std::iter::once(element)).collect();
    if links.iter().any(|link| link.bus_name() != frame.bus_name()) {
        return None;
    }
    let paths: Vec<&str> = links.iter().map(|link| link.path()).collect();
    let prefix = common_prefix(&paths);
    let suffixes: Vec<&str> = paths.iter().map(|path| &path[prefix.len()..]).collect();
    Some(format!(
        "{TOKEN_PREFIX}{guid}|{pid}|{}|{fingerprint:016x}|{prefix}|{}{content_mark}",
        frame.bus_name(),
        suffixes.join(",")
    ))
}

/// Reads a value [`encode`] produced. Anything else, including another
/// platform's token or a menu identity, is `None`.
pub(crate) fn decode(token: &str) -> Option<ElementToken> {
    let fields: Vec<&str> = token.strip_prefix(TOKEN_PREFIX)?.split('|').collect();
    let (fields, content) = match fields.as_slice() {
        [.., "c"] => (&fields[..fields.len() - 1], true),
        _ => (&fields[..], false),
    };
    let [guid, pid, bus, fingerprint, prefix, suffixes] = fields else {
        return None;
    };
    if guid.is_empty() || bus.is_empty() || fingerprint.len() != 16 || suffixes.is_empty() {
        return None;
    }
    Some(ElementToken {
        guid: (*guid).to_owned(),
        pid: pid.parse().ok()?,
        bus: (*bus).to_owned(),
        paths: suffixes
            .split(',')
            .map(|suffix| format!("{prefix}{suffix}"))
            .collect(),
        content,
    })
}

/// A hash of the fields resolution holds an element to: role, stable name,
/// description and native identifier. Values and bounds are never identity,
/// and neither is a name borrowed from a label when a native id is recorded.
/// A grid position is where a cell sits, not which cell it is, so it never
/// frees a borrowed name.
fn fingerprint(evidence: &LocatorEvidence, content: Option<&str>) -> Option<u64> {
    let role = evidence.role.known()?;
    let name = read(&evidence.name)?;
    let value = read(&evidence.value)?;
    let description = read(&evidence.description)?;
    if !evidence.identifiers.is_complete() {
        return None;
    }
    let native_id = evidence.identifiers.preferred_value();
    let names_the_element = evidence
        .identifiers
        .preferred_identifier()
        .is_some_and(|identifier| identifier.kind != agent_desktop_core::IdentifierKind::GridCell);
    let name = agent_desktop_core::refs::ref_identity::stable_name(role, name, value)
        .filter(|_| !(evidence.identifiers.name_is_borrowed() && names_the_element));
    let description = description.filter(|text| !text.trim().is_empty());
    let content = content.filter(|text| !text.trim().is_empty());
    let fields = [Some(role.as_str()), name, description, native_id, content];
    Some(fields.iter().fold(FNV_OFFSET, |hash, field| {
        let text = field.unwrap_or_default();
        let length = field.map_or(u64::MAX, |text| text.len() as u64);
        length
            .to_le_bytes()
            .into_iter()
            .chain(text.bytes())
            .fold(hash, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
            })
    }))
}

fn read(field: &LocatorField<String>) -> Option<Option<&str>> {
    match field {
        LocatorField::Known(text) => Some(Some(text.as_str())),
        LocatorField::Absent => Some(None),
        LocatorField::Unknown => None,
    }
}

fn common_prefix<'a>(paths: &[&'a str]) -> &'a str {
    let Some(first) = paths.first() else {
        return "";
    };
    let shared = paths.iter().skip(1).fold(first.len(), |shared, path| {
        first
            .bytes()
            .zip(path.bytes())
            .take(shared)
            .take_while(|(left, right)| left == right)
            .count()
    });
    first[..shared].rfind('/').map_or("", |cut| &first[..=cut])
}

#[cfg(test)]
#[path = "ancestry_tests.rs"]
mod ancestry_tests;

#[cfg(test)]
#[path = "element_token_tests.rs"]
mod element_token_tests;
