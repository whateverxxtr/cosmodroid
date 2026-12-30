//! Shared Host <-> Android Guest Agent RPC protocol over `virtio-vsock`.
//!
//! Messages are encoded as length-prefixed `MessagePack` frames (`u32` big-endian length
//! followed by `rmp-serde` payload) so they stay compact, fast, and independent of ADB.

pub mod daemon;
pub mod framing;
pub mod messages;

pub use daemon::{
    AppUpdateAppliedInfo, AppUpdateCheckInfo, AppUpdateInfo, DAEMON_PROTOCOL_VERSION,
    DaemonEnvelope, DaemonEvent, DaemonPayload, DaemonRequest, DaemonResponse, GamepadInfo,
    HostMediaDevicesInfo, HostWebcamInfo, ImageUpdateSummary, InstanceSummary, InstanceTelemetry,
    KeymapSummary, OverlaySummary, ResourceBudgetInfo, SingleAppWindowInfo, SnapshotSummary,
    StoreDetailsInfo, StoreSearchSummary, SupportBundleInfo, SyncStatusInfo, WindowRectInfo,
};
pub use framing::{
    MAX_FRAME_SIZE, ProtoError, read_frame, read_typed_frame, write_frame, write_typed_frame,
};
pub use messages::{
    Envelope, GuestEvent, GuestRequest, GuestResponse, GuestTouchAction, GuestTouchPoint,
    InstalledAppInfo, PackagePart, PackagePartKind, Payload, VirtualDisplayInfo, keycodes,
};

/// Current wire protocol version negotiated during `Handshake`.
pub const PROTOCOL_VERSION: u32 = 1;

/// Default `virtio-vsock` port that `cosmodroid-guest-agent` listens on inside Android.
pub const DEFAULT_VSOCK_PORT: u32 = 5500;
