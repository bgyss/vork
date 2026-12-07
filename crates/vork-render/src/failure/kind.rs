//! The failure categories themselves: plain data with no renderer dependency, so a harness that
//! compiles one renderer file on its own builds this file as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Usage,
    /// An output would replace a file vork may not replace: one it did not write, or one the scene reads.
    Output,
    Scene,
    /// A scene writer refused the value or layout of a numeric buffer.
    BufferValue,
    /// GPU work failed: device loss, allocation, a device or renderer limit.
    Device,
    /// A GPU, encoder, denoiser or Slang toolchain could not be set up; `vork setup` reports them.
    Setup,
}
impl std::fmt::Display for FailureKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Usage => "invalid command usage",
            Self::Output => "output conflict",
            Self::Scene => "invalid scene",
            Self::BufferValue => "invalid buffer",
            Self::Device => "device or encoder failure",
            Self::Setup => "setup failure",
        })
    }
}
impl std::error::Error for FailureKind {}
