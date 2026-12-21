pub(crate) struct NodeReadContext<'a> {
    pub(crate) tree: &'a crate::tree::TreeBuildContext,
    pub(crate) stats: &'a mut agent_desktop_core::LocatorStats,
    pub(crate) usage: &'a mut crate::tree::observation_usage::ObservationUsage,
    pub(crate) requirements: agent_desktop_core::EvidenceRequirements,
    pub(crate) value_mode: crate::tree::properties::node_attribute_names::ValueReadMode,
    pub(crate) deadline: agent_desktop_core::Deadline,
    pub(crate) child_plan: super::child_read_plan::ChildReadPlan,
}
