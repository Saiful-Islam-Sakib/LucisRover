#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Presence {
    Unknown,
    Missing,
    Installed,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOperation {
    Idle,
    Installing,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runtime {
    NotRequired,
    Unknown,
    Ready,
    Starting,
    Stopped,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentCapability {
    pub presence: Presence,
    pub operation: InstallOperation,
    pub runtime: Runtime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Requirement {
    Rclone,
    WinFsp,
    EverythingEngine,
    EverythingDatabase,
    Git,
    WslRuntime,
    WslDistribution,
    WindowsSearch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    CloudDrives,
    EverythingSearch,
    GitBadges,
    LinuxFiles,
    WindowsSearch,
    BuiltInSearch,
}

impl Feature {
    pub fn requirements(self) -> &'static [Requirement] {
        use Requirement as R;
        match self {
            Self::CloudDrives => &[R::Rclone, R::WinFsp],
            Self::EverythingSearch => &[R::EverythingEngine, R::EverythingDatabase],
            Self::GitBadges => &[R::Git],
            Self::LinuxFiles => &[R::WslRuntime, R::WslDistribution],
            Self::WindowsSearch => &[R::WindowsSearch],
            Self::BuiltInSearch => &[],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequirementState {
    Ready,
    Starting,
    Stopped,
    Missing,
    Unknown,
    Installing,
    Failed(String),
}

impl RequirementState {
    pub fn from_component(component: &ComponentCapability) -> Self {
        match &component.presence {
            Presence::Installed => match &component.runtime {
                Runtime::NotRequired | Runtime::Ready => Self::Ready,
                Runtime::Unknown => Self::Unknown,
                Runtime::Starting => Self::Starting,
                Runtime::Stopped => Self::Stopped,
                Runtime::Failed(error) => Self::Failed(error.clone()),
            },
            Presence::Missing => pending_installation(&component.operation, Self::Missing),
            Presence::Unknown => pending_installation(&component.operation, Self::Unknown),
            Presence::Failed(error) => Self::Failed(error.clone()),
        }
    }
}

fn pending_installation(
    operation: &InstallOperation,
    otherwise: RequirementState,
) -> RequirementState {
    match operation {
        InstallOperation::Idle => otherwise,
        InstallOperation::Installing => RequirementState::Installing,
        InstallOperation::Failed(error) => RequirementState::Failed(error.clone()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequirementStatus {
    pub requirement: Requirement,
    pub state: RequirementState,
}

impl RequirementStatus {
    pub fn from_component(requirement: Requirement, component: &ComponentCapability) -> Self {
        Self {
            requirement,
            state: RequirementState::from_component(component),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeatureAvailability {
    Disabled,
    Ready,
    Checking(Vec<Requirement>),
    Installing(Vec<Requirement>),
    Missing(Vec<Requirement>),
    Waiting(Vec<(Requirement, RequirementState)>),
    Failed(Vec<(Requirement, String)>),
}

pub fn feature_availability(
    feature: Feature,
    enabled: bool,
    statuses: &[RequirementStatus],
) -> FeatureAvailability {
    if !enabled {
        return FeatureAvailability::Disabled;
    }

    let states: Vec<_> = feature
        .requirements()
        .iter()
        .map(|requirement| {
            let state = statuses
                .iter()
                .find(|status| status.requirement == *requirement)
                .map_or(RequirementState::Unknown, |status| status.state.clone());
            (*requirement, state)
        })
        .collect();

    let failed: Vec<_> = states
        .iter()
        .filter_map(|(requirement, state)| match state {
            RequirementState::Failed(error) => Some((*requirement, error.clone())),
            _ => None,
        })
        .collect();
    if !failed.is_empty() {
        return FeatureAvailability::Failed(failed);
    }

    let installing: Vec<_> = states
        .iter()
        .filter_map(|(requirement, state)| {
            matches!(state, RequirementState::Installing).then_some(*requirement)
        })
        .collect();
    if !installing.is_empty() {
        return FeatureAvailability::Installing(installing);
    }

    let missing: Vec<_> = states
        .iter()
        .filter_map(|(requirement, state)| {
            matches!(state, RequirementState::Missing).then_some(*requirement)
        })
        .collect();
    if !missing.is_empty() {
        return FeatureAvailability::Missing(missing);
    }

    let checking: Vec<_> = states
        .iter()
        .filter_map(|(requirement, state)| {
            matches!(state, RequirementState::Unknown).then_some(*requirement)
        })
        .collect();
    if !checking.is_empty() {
        return FeatureAvailability::Checking(checking);
    }

    let waiting: Vec<_> = states
        .iter()
        .filter_map(|(requirement, state)| {
            matches!(
                state,
                RequirementState::Starting | RequirementState::Stopped
            )
            .then_some((*requirement, state.clone()))
        })
        .collect();
    if !waiting.is_empty() {
        return FeatureAvailability::Waiting(waiting);
    }

    FeatureAvailability::Ready
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(requirement: Requirement, state: RequirementState) -> RequirementStatus {
        RequirementStatus { requirement, state }
    }

    fn component(
        presence: Presence,
        operation: InstallOperation,
        runtime: Runtime,
    ) -> ComponentCapability {
        ComponentCapability {
            presence,
            operation,
            runtime,
        }
    }

    #[test]
    fn features_require_the_declared_prerequisites_without_affecting_builtin_search() {
        assert_eq!(
            Feature::CloudDrives.requirements(),
            &[Requirement::Rclone, Requirement::WinFsp]
        );
        assert_eq!(
            Feature::EverythingSearch.requirements(),
            &[
                Requirement::EverythingEngine,
                Requirement::EverythingDatabase
            ]
        );
        assert_eq!(
            Feature::LinuxFiles.requirements(),
            &[Requirement::WslRuntime, Requirement::WslDistribution]
        );
        assert_eq!(
            Feature::WindowsSearch.requirements(),
            &[Requirement::WindowsSearch]
        );
        assert_eq!(
            feature_availability(Feature::BuiltInSearch, true, &[]),
            FeatureAvailability::Ready
        );
        assert_eq!(
            feature_availability(
                Feature::BuiltInSearch,
                false,
                &[status(
                    Requirement::EverythingEngine,
                    RequirementState::Failed("not used".into())
                )]
            ),
            FeatureAvailability::Disabled
        );
    }

    #[test]
    fn cloud_readiness_reports_each_missing_prerequisite_and_accepts_partial_installation() {
        assert_eq!(
            feature_availability(
                Feature::CloudDrives,
                true,
                &[
                    status(Requirement::Rclone, RequirementState::Ready),
                    status(Requirement::WinFsp, RequirementState::Missing)
                ]
            ),
            FeatureAvailability::Missing(vec![Requirement::WinFsp])
        );
        assert_eq!(
            feature_availability(
                Feature::CloudDrives,
                true,
                &[
                    status(Requirement::Rclone, RequirementState::Ready),
                    status(Requirement::WinFsp, RequirementState::Ready)
                ]
            ),
            FeatureAvailability::Ready
        );
    }

    #[test]
    fn stopped_everything_and_wsl_without_a_distribution_are_not_reported_ready() {
        assert_eq!(
            feature_availability(
                Feature::EverythingSearch,
                true,
                &[
                    status(Requirement::EverythingEngine, RequirementState::Stopped),
                    status(Requirement::EverythingDatabase, RequirementState::Ready)
                ]
            ),
            FeatureAvailability::Waiting(vec![(
                Requirement::EverythingEngine,
                RequirementState::Stopped
            )])
        );
        assert_eq!(
            feature_availability(
                Feature::LinuxFiles,
                true,
                &[
                    status(Requirement::WslRuntime, RequirementState::Ready),
                    status(Requirement::WslDistribution, RequirementState::Missing)
                ]
            ),
            FeatureAvailability::Missing(vec![Requirement::WslDistribution])
        );
    }

    #[test]
    fn component_presence_install_activity_and_runtime_are_independent_dimensions() {
        let installed_but_stopped = component(
            Presence::Installed,
            InstallOperation::Idle,
            Runtime::Stopped,
        );
        assert_eq!(
            RequirementStatus::from_component(
                Requirement::EverythingEngine,
                &installed_but_stopped
            )
            .state,
            RequirementState::Stopped
        );

        let missing_but_installing = component(
            Presence::Missing,
            InstallOperation::Installing,
            Runtime::Unknown,
        );
        assert_eq!(
            RequirementState::from_component(&missing_but_installing),
            RequirementState::Installing
        );

        let install_failed = component(
            Presence::Missing,
            InstallOperation::Failed("download refused".into()),
            Runtime::Unknown,
        );
        assert_eq!(
            RequirementState::from_component(&install_failed),
            RequirementState::Failed("download refused".into())
        );

        let failed_update = component(
            Presence::Installed,
            InstallOperation::Failed("update failed".into()),
            Runtime::NotRequired,
        );
        assert_eq!(
            RequirementState::from_component(&failed_update),
            RequirementState::Ready
        );
    }

    #[test]
    fn incomplete_installing_and_failed_requirements_remain_distinct() {
        assert_eq!(
            feature_availability(Feature::GitBadges, true, &[]),
            FeatureAvailability::Checking(vec![Requirement::Git])
        );
        assert_eq!(
            feature_availability(
                Feature::GitBadges,
                true,
                &[status(Requirement::Git, RequirementState::Installing)]
            ),
            FeatureAvailability::Installing(vec![Requirement::Git])
        );
        assert_eq!(
            feature_availability(
                Feature::GitBadges,
                true,
                &[status(
                    Requirement::Git,
                    RequirementState::Failed("access denied".into())
                )]
            ),
            FeatureAvailability::Failed(vec![(Requirement::Git, "access denied".into())])
        );
        assert_eq!(
            feature_availability(
                Feature::WindowsSearch,
                true,
                &[status(
                    Requirement::WindowsSearch,
                    RequirementState::Starting
                )]
            ),
            FeatureAvailability::Waiting(vec![(
                Requirement::WindowsSearch,
                RequirementState::Starting
            )])
        );
    }

    #[test]
    fn disabled_preference_is_independent_from_installation_and_runtime_state() {
        assert_eq!(
            feature_availability(
                Feature::EverythingSearch,
                false,
                &[
                    status(Requirement::EverythingEngine, RequirementState::Ready),
                    status(Requirement::EverythingDatabase, RequirementState::Ready)
                ]
            ),
            FeatureAvailability::Disabled
        );
    }
}
