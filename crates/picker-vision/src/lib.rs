//! The `Picker` trait and its implementations.
//!
//! M7 adds `GatewayPicker` (Vercel AI Gateway), `LocalPicker` (any loopback OpenAI-compatible
//! server), `HeuristicPicker` (sharpest, best-exposed frame) and `MockPicker`.

/// Where a pick came from. Recorded with every pick so a run can be attributed and re-scored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickSource {
    /// Answer from a remote vision model.
    Gateway { model: String, prompt_version: u32 },
    /// Answer from a model served on this machine.
    Local { model: String, prompt_version: u32 },
    /// No model: local scoring only.
    Heuristic,
    /// Adam changed it by hand in the review UI.
    Manual,
}
