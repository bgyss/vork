//! Exact encoder conformance: backend output count rational-rate [first-absolute-frame].
mod common;

fn main() -> anyhow::Result<()> {
    pollster::block_on(common::run(272, 128, [64, 136, 8], None))
}
