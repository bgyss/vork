//! cargo run --release -p vork-encode --example synthetic -- auto out.mp4 48
mod common;

fn main() -> anyhow::Result<()> {
    pollster::block_on(common::run(
        1920,
        1080,
        [80, 640, 80],
        Some(vork_encode::Time::integer(24)),
    ))
}
