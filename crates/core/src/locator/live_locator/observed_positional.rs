use super::ObservedTree;
use crate::refs::ref_identity::ref_positional_id::positional_flags;

impl ObservedTree {
    /// Marks every node whose native id is its row position among same-role
    /// siblings, so a ref published from it records the name, not the id.
    pub(crate) fn mark_positional_native_ids(&mut self) {
        for parent in 0..self.nodes.len() {
            let children = self.nodes[parent].children.clone();
            let evidence: Vec<(&str, Option<&str>)> = children
                .iter()
                .map(|child| {
                    let evidence = &self.nodes[*child as usize].evidence;
                    (
                        evidence.role.known().map_or("", String::as_str),
                        evidence
                            .identifiers
                            .preferred_identifier()
                            .map(|id| id.value.as_str()),
                    )
                })
                .collect();
            let flags = positional_flags(&evidence);
            for (child, positional) in children.iter().zip(flags) {
                self.nodes[*child as usize].native_id_is_positional |= positional;
            }
        }
    }
}
