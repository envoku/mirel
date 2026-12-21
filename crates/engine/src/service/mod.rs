//! The browser process's side of the renderers (M34, docs/design/
//! processes.md): starting them and holding them ([`process`]). What the
//! browser keeps for every renderer and checks each one against grows
//! here step by step: the network and storage services, the frame tree,
//! the session history, the compositor and the session's proxy.

#[cfg(test)]
mod adversarial_tests;
mod audio;
#[cfg(test)]
mod audio_tests;
mod awake;
#[cfg(test)]
mod compromised_tests;
#[cfg(test)]
mod context_tests;
mod frames;
mod gpu;
#[cfg(test)]
mod gpu_tests;
mod handover;
mod network;
#[cfg(test)]
mod network_tests;
#[cfg(test)]
mod oopif_tests;
mod orb;
mod process;
#[cfg(test)]
mod sites_tests;
#[cfg(test)]
mod stopped_tests;
mod storage;
#[cfg(test)]
mod storage_tests;
mod tab;
#[cfg(test)]
mod tab_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod unresponsive_tests;
mod workers;
#[cfg(test)]
mod workers_tests;

pub use audio::AudioService;
pub use gpu::{GPU_HANG, GPU_HANG_CAP, GpuRelay, MAX_GPU_RESTARTS, RESTART_WINDOW, Watch};
pub use handover::{HANDOVER_TIMEOUT, HandoverNotice, Handovers, MAX_HANDOVER_BUFFER};
pub use network::{FrameGrant, Grant, Grants, Lock, MAX_RENDERER_FETCHES, NetworkService};
pub use process::{
    Event, Gone, HELLO_TIMEOUT, Launched, Launcher, MAX_RENDERER_MEMORY, Renderer, RendererProcess,
    Serve, Services, ThreadLauncher,
};
pub use storage::StorageService;
pub use tab::{MAX_RENDERERS, RemoteTab, UNRESPONSIVE_AFTER};
pub(crate) use workers::Claimed;
pub use workers::{WORKER_RENDERER_IDLE, WorkerRenderers};
