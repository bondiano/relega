//! JSON wire data-transfer objects re-exported from [`relega_inspect_wire`].

pub use relega_inspect_wire::wire::{
    ActionResultResponse, ActiveStreamWire, ActorDetailResponse, ActorRowWire, ActorsListResponse,
    AgentForkRequestWire, AgentRunSummaryWire, AgentStepTraceWire, AgentsSnapshotWire, AuditEntry,
    CaseDeliveryActionWire, CaseDeliveryMetricsWire, CaseDeliveryRetryRequestWire,
    CaseDeliveryRowWire, CaseDeliverySnapshotWire, ChannelsSnapshotWire, CompactShardRequest,
    ErrorResponse, HealthSnapshot, HitlApprovalWire, HitlDecisionRequestWire, InjectEventRequest,
    InjectEventResponse, LinkedAccountWire, McpServerWire, NodeSummaryResponse, OmniChannelWire,
    PatchMode, PatchStateRequest, PatchStateResponse, QuarantinedWire, ReconcileEffectRequest,
    ReconfigureVotersRequest, RegistrySummaryWire, ResetStateRequest, RetryHeadRequest,
    RouteHeatmapWire, RouteInfoWire, RoutesResponse, RuntimeEventWire, ShadowWarningWire,
    StageCountWire, TapEventWire, TriggerSyncRequest, TurnRecordWire,
};
