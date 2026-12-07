//! A render session keeps the diagnostic policy it started with.
use std::io::Write as _;
use std::sync::OnceLock;

#[derive(Clone, Copy)]
pub(crate) enum Group {
    Response = 1,
    Constant = 2,
    Coverage = 4,
    Fog = 8,
    Stages = 16,
}

impl Group {
    pub(crate) fn disabled(self) -> bool {
        static MASK: OnceLock<u8> = OnceLock::new();
        let mask = MASK.get_or_init(|| {
            let selection = std::env::var("VORK_NO_PROOFS").unwrap_or_default();
            let mut mask = 0;
            for name in selection.split(',') {
                mask |= match name {
                    "" => 0,
                    "all" | "1" => 31,
                    "response" => Self::Response as u8,
                    "constant" => Self::Constant as u8,
                    "coverage" => Self::Coverage as u8,
                    "fog" => Self::Fog as u8,
                    "stages" => Self::Stages as u8,
                    _ => {
                        let _ = writeln!(std::io::stderr(), "unknown VORK_NO_PROOFS group {name:?}");
                        0
                    }
                };
            }
            if mask != 0 {
                let _ = writeln!(std::io::stderr(), "VORK_NO_PROOFS active={selection}");
            }
            mask
        });
        mask & self as u8 != 0
    }
}
