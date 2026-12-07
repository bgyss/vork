# opensubdiv-rs 0.5.0

Source: the unmodified crates.io `opensubdiv-rs` 0.5.0 package (upstream commit
c672796f9587c369b26ea7df03cff0a8534eecd2), except for the local changes below and
this file. Registry metadata `.cargo-ok`, `.cargo_vcs_info.json`,
`Cargo.toml.orig`, `.github/`, `.gitignore` and upstream's notes for coding
agents are omitted.
Upstream: https://github.com/doubleailes/OpenSubdiv-rs. Licensed MIT; LICENSE is
retained.

Why: vork admits a CPU subdivision bake against the host's memory before it
starts (`vork_mesh::Layout`), from the cage's sizes alone. That count must equal
what the bake holds, so it neither runs a host out of memory nor refuses a bake
that fits. Upstream builds each refinement level with a `HashMap` of its edges
and fills several arrays by pushing, so what a level holds depends on how the
standard library grows those containers. The patch builds those with
allocations whose sizes follow from the level's sizes, which `Layout` counts.
Every result is unchanged: edges keep their first-encounter numbering.

Local patch: `src/vtr/level.rs`, `Level::from_face_vertices` derives edges with
an open-addressed table of two edge ids per face corner (`edge_slot`) instead of
a `HashMap`, collects them in room for one edge per corner, and keeps an exact
copy.

Local patch: `src/vtr/refinement.rs`, `refine_quads` sizes the child faces'
sizes, vertices and parents exactly before filling them. (`refine_tris`, used
only by the Loop scheme, which vork does not use, is unchanged.)

Local patch: `src/far/fvar.rs`, the refiner and vork layout use the same
split corner numbering. The numbering pass fills supplied scratch and output
slices. Reused values retain their original first-encounter numbering.

Regression: `vork_mesh::layout_tests::a_plan_allocates_within_its_layout` and
`subdivision::tests::a_host_bake_takes_no_more_memory_than_its_admission` (a
counting allocator: held never exceeds the count, and the count is within a
few percent), and `stencils_match_opensubdiv_stencil_tables` with this crate's
own tests for unchanged results. Remove when upstream builds levels from
exactly sized arrays, or when vork builds its own levels.
