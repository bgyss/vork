//! Fixed-spacing 8³ tiles. The solver fills the support mask and consumes the
//! committed page and key columns. All allocation and retries belong to grow.
use super::Assembly;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub(super) struct TilePool {
    coarse: [u32; 3],
    tiles: u32,
    seed: u32,
    fixed_directory: bool,
}

impl TilePool {
    pub fn new(cells: [u32; 3], entire_domain_required: bool) -> Result<Self> {
        let coarse = cells.map(|axis| axis.div_ceil(8));
        let tiles = coarse
            .into_iter()
            .try_fold(1u32, u32::checked_mul)
            .context("reduce sparse grid resolution")?;
        ensure!(
            tiles > 0,
            "sparse grid must be nonempty"
        );
        Ok(Self {
            coarse,
            tiles,
            // An unbounded source must visit the entire domain at init. Admit
            // that known extent once in the normal storage planner.
            seed: if entire_domain_required { tiles } else { 1 },
            fixed_directory: entire_domain_required,
        })
    }

    pub fn tile_count(&self) -> u32 {
        self.tiles
    }
    pub fn tile_dims(&self) -> [u32; 3] {
        self.coarse
    }

    // Called after the support producer and before any consumer. It installs
    // ordinary scene columns and passes, and one storage-model demand receipt.
    pub fn install(&self, assembly: &mut Assembly, columns: &[(&str, &str, u32)]) -> Result<()> {
        let blocks = self.tiles.div_ceil(256);
        for (name, dims) in [
            ("support", self.coarse),
            ("page", self.coarse),
            ("blocks", [blocks, 1, 1]),
            ("required", [1, 1, 1]),
        ] {
            assembly.add_json_buffer(name, &json!({"type":"u32","dims":dims}))?;
            assembly.part.state.push(assembly.resource(name));
        }
        let mut grown = Vec::new();
        for (name, kind, width) in [("keys", "u32", 1), ("neighbours", "u32", 6)]
            .into_iter()
            .chain(columns.iter().copied())
        {
            let length = self
                .seed
                .checked_mul(width)
                .context("sparse seed column exceeds u32")?;
            ensure!(width > 0, "empty sparse column {name}");
            assembly.add_json_buffer(name, &json!({"type":kind,"dims":[length,1,1]}))?;
            let key = assembly.resource(name);
            assembly.part.state.push(key.clone());
            grown.push(key);
        }
        let start = assembly.part.steps.len();
        for (name, lanes, source, slots) in [
            (
                "tile_count",
                blocks * 64,
                include_str!("../../../../libraries/sim/sparse/count.slang"),
                &["support", "page", "blocks"][..],
            ),
            (
                "tile_offsets",
                1,
                include_str!("../../../../libraries/sim/sparse/offsets.slang"),
                &["blocks", "required"],
            ),
            (
                "tile_scatter",
                self.tiles,
                include_str!("../../../../libraries/sim/sparse/scatter.slang"),
                &["page", "blocks", "keys"],
            ),
            (
                "tile_neighbours",
                self.tiles,
                include_str!("../../../../libraries/sim/sparse/neighbours.slang"),
                &["page", "neighbours"],
            ),
        ] {
            assembly.add(
                "programs",
                name,
                json!({"schedule":"simulation","dispatch":lanes,"source":source}),
            )?;
            let inputs: serde_json::Map<String, Value> = slots
                .iter()
                .map(|&slot| (slot.to_owned(), json!({"buffer":assembly.resource(slot)})))
                .collect();
            let pass = assembly.resource(name);
            assembly.add("materials", name, json!({"program":pass,"inputs":inputs}))?;
            if !self.fixed_directory { assembly.part.steps.push(pass.clone()); }
            assembly.part.init.push(pass);
        }
        assembly
            .part
            .repeats
            .push(json!({"start":start,"end":assembly.part.steps.len(),
            "iterations":1,"grow":{"count":assembly.resource("required"),"buffers":grown}}));
        Ok(())
    }
}

pub(super) fn cell_source(source: &str, tile_lanes: u32) -> String {
    let preamble = include_str!("../../../../libraries/sim/sparse/cell_pass.slang");
    let traverse = include_str!("../../../../libraries/sim/sparse/traverse.slang");
    format!("{preamble}\n#define SPARSE_TILE_LANES {tile_lanes}u\n{source}\n{traverse}")
}
