//! Device-independent placement. Sizes, alignments and offsets use the same unit.
use std::collections::{BTreeMap, BTreeSet};

pub(super) use vork_limits::MAX_STORAGE_PLAN_BACKTRACK_ATTEMPTS;

#[derive(Debug)]
pub(super) struct Column {
    pub class: usize,
    pub size: u64,
    pub alignment: u64,
    pub current: Vec<usize>,
    pub previous: Vec<usize>,
}

#[derive(Debug)]
pub(super) struct Pass {
    pub fixed: usize,
    pub slots: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Failure {
    InvalidDeclaration,
    Page {
        column: usize,
        requested: u128,
        limit: u64,
    },
    Slots {
        pass: usize,
        requested: usize,
        limit: usize,
    },
    Reservation {
        role: String,
        requested: u64,
    },
    PlanningBudget,
}

#[derive(Debug, Default)]
struct Page {
    class: usize,
    // Members in packing order. Alignment and size give every aligned extent.
    members: Vec<(u64, usize, u64)>,
    current: BTreeSet<usize>,
    previous: BTreeSet<usize>,
}

impl Page {
    /// Where a member would go and the packed bytes with it, leaving the page unchanged.
    fn extent_with(&self, member: (u64, usize, u64)) -> (usize, u128) {
        let order = |&(alignment, i, _): &(u64, usize, u64)| (std::cmp::Reverse(alignment), i);
        let position = self.members.partition_point(|m| order(m) < order(&member));
        let pack = |end, &(alignment, _, size): &(u64, usize, u64)| aligned(end, alignment) + u128::from(size);
        let end = pack(self.members[..position].iter().fold(0, pack), &member);
        (position, self.members[position..].iter().fold(end, pack))
    }
}

fn aligned(offset: u128, alignment: u64) -> u128 {
    offset.next_multiple_of(u128::from(alignment))
}

pub(super) fn place(
    columns: &[Column],
    passes: &[Pass],
    limit: u64,
    budget: usize,
) -> Result<Vec<(usize, u64)>, Failure> {
    place_with_reservation(columns, passes, limit, budget, |_| Ok(())).map(|(witness, ())| witness)
}

// A capacity rejection releases the candidate before the next partition is tried.
// Fatal device errors can be returned inside T to stop the search immediately.
pub(super) fn place_with_reservation<T>(
    columns: &[Column],
    passes: &[Pass],
    limit: u64,
    budget: usize,
    mut reserve: impl FnMut(&[(usize, u64)]) -> Result<T, Failure>,
) -> Result<(Vec<(usize, u64)>, T), Failure> {
    for (i, c) in columns.iter().enumerate() {
        if !c.alignment.is_power_of_two()
            || c.current
                .iter()
                .chain(&c.previous)
                .any(|p| *p >= passes.len())
        {
            return Err(Failure::InvalidDeclaration);
        }
        if c.size > limit {
            return Err(Failure::Page {
                column: i,
                requested: c.size.into(),
                limit,
            });
        }
    }
    for (i, p) in passes.iter().enumerate() {
        if p.fixed > p.slots {
            return Err(Failure::Slots {
                pass: i,
                requested: p.fixed,
                limit: p.slots,
            });
        }
    }
    let mut order: Vec<_> = (0..columns.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(columns[i].size), i));
    let mut search = Search {
        columns,
        passes,
        limit,
        order,
        budget,
        assignment: vec![0; columns.len()],
        pages: Vec::new(),
        used: passes.iter().map(|p| p.fixed).collect(),
    };
    let mut admitted = None;
    let mut last_reservation = None;
    let result = search.visit(|assignment| {
        let witness = pack(columns, assignment);
        match reserve(&witness) {
            Ok(handles) => {
                admitted = Some((witness, handles));
                Ok(())
            }
            Err(error) => {
                last_reservation = Some(error.clone());
                Err(error)
            }
        }
    });
    match result {
        Ok(()) => Ok(admitted.unwrap()),
        Err(Failure::PlanningBudget) => Err(Failure::PlanningBudget),
        Err(error) => Err(last_reservation.unwrap_or(error)),
    }
}

fn pack(columns: &[Column], assignment: &[usize]) -> Vec<(usize, u64)> {
    let mut packing: Vec<_> = (0..columns.len()).collect();
    packing.sort_by_key(|&i| (assignment[i], std::cmp::Reverse(columns[i].alignment), i));
    let mut witness = vec![(0, 0); columns.len()];
    let mut ends = vec![0; columns.len()];
    for i in packing {
        let page = assignment[i];
        let offset = aligned(ends[page], columns[i].alignment);
        witness[i] = (page, offset as u64);
        ends[page] = offset + u128::from(columns[i].size);
    }
    witness
}

/// Page numbers and the identities of interchangeable columns are arbitrary in
/// a partition. Bind those names to unchanged backing before testing its cost.
pub(super) struct RetainedPages {
    kinds: Vec<usize>,
    pages: BTreeMap<Vec<(u64, usize)>, Vec<(usize, Vec<usize>)>>,
}

impl RetainedPages {
    pub fn new(columns: &[Column], previous: BTreeMap<usize, Vec<(usize, u64)>>) -> Self {
        let mut kinds = BTreeMap::new();
        let readers = |v: &[usize]| v.iter().copied().collect::<BTreeSet<_>>();
        let kinds: Vec<_> = columns.iter().map(|c| {
            let next = kinds.len();
            *kinds.entry((c.class, c.size, c.alignment, readers(&c.current), readers(&c.previous)))
                .or_insert(next)
        }).collect();
        let mut pages = BTreeMap::<_, Vec<_>>::new();
        for (page, mut members) in previous {
            members.sort_by_key(|&(i, offset)| (offset, kinds[i], i));
            let signature = members.iter().map(|&(i, offset)| (offset, kinds[i])).collect();
            pages.entry(signature).or_default().push((page, members.into_iter().map(|(i, _)| i).collect()));
        }
        Self { kinds, pages }
    }

    pub fn bind(&self, canonical: &[(usize, u64)]) -> Vec<(usize, u64)> {
        let mut pages = BTreeMap::<usize, Vec<(usize, u64)>>::new();
        for (i, &(page, offset)) in canonical.iter().enumerate() {
            pages.entry(page).or_default().push((i, offset));
        }
        let mut used = BTreeSet::new();
        let mut witness = vec![None; canonical.len()];
        let mut unmatched = Vec::new();
        let mut candidates = self.pages.iter().map(|(k, v)| (k, v.iter())).collect::<BTreeMap<_, _>>();
        for mut members in pages.into_values() {
            members.sort_by_key(|&(i, offset)| (offset, self.kinds[i], i));
            let signature: Vec<_> = members.iter().map(|&(i, offset)| (offset, self.kinds[i])).collect();
            if let Some((page, prior)) = candidates.get_mut(&signature).and_then(|pages| pages.next()) {
                used.insert(*page);
                for (&column, &(_, offset)) in prior.iter().zip(&members) {
                    witness[column] = Some((*page, offset));
                }
            } else {
                unmatched.push(members);
            }
        }
        let mut remaining = BTreeMap::<usize, Vec<usize>>::new();
        for (i, slot) in witness.iter().enumerate().rev() {
            if slot.is_none() { remaining.entry(self.kinds[i]).or_default().push(i); }
        }
        let free_pages = (0..).filter(|page| !used.contains(page));
        for (page, members) in free_pages.zip(unmatched) {
            for (i, offset) in members {
                let column = remaining.get_mut(&self.kinds[i]).unwrap().pop().unwrap();
                witness[column] = Some((page, offset));
            }
        }
        witness.into_iter().map(Option::unwrap).collect()
    }
}

struct Search<'a> {
    columns: &'a [Column],
    passes: &'a [Pass],
    limit: u64,
    order: Vec<usize>,
    budget: usize,
    assignment: Vec<usize>,
    // The partial partition, changed in place and restored on backtrack.
    pages: Vec<Page>,
    // Bindings each pass needs: its fixed ones plus one per page per reader role.
    used: Vec<usize>,
}

/// One placement's changes to the partial partition, enough to undo it.
struct Placed {
    slot: usize,
    position: usize,
    new_page: bool,
    current: Vec<usize>,
    previous: Vec<usize>,
}

impl Search<'_> {
    fn place(&mut self, slot: usize, i: usize) -> Result<Placed, Failure> {
        let c = &self.columns[i];
        let member = (c.alignment, i, c.size);
        let new_page = slot == self.pages.len();
        let (position, bytes) = self.pages.get(slot)
            .map_or((0, u128::from(c.size)), |page| page.extent_with(member));
        if bytes > u128::from(self.limit) {
            return Err(Failure::Page { column: i, requested: bytes, limit: self.limit });
        }
        if new_page {
            self.pages.push(Page { class: c.class, ..Page::default() });
        }
        let page = &mut self.pages[slot];
        page.members.insert(position, member);
        let current: Vec<_> = c.current.iter().copied().filter(|&pass| page.current.insert(pass)).collect();
        let previous: Vec<_> = c.previous.iter().copied().filter(|&pass| page.previous.insert(pass)).collect();
        for &pass in current.iter().chain(&previous) {
            self.used[pass] += 1;
        }
        // Only passes this page newly binds can exceed their limit.
        let violation = current.iter().chain(&previous).copied()
            .filter(|&pass| self.used[pass] > self.passes[pass].slots)
            .min()
            .map(|pass| Failure::Slots { pass, requested: self.used[pass], limit: self.passes[pass].slots });
        let placed = Placed { slot, position, new_page, current, previous };
        match violation {
            Some(reason) => {
                self.undo(placed);
                Err(reason)
            }
            None => Ok(placed),
        }
    }

    fn undo(&mut self, placed: Placed) {
        let page = &mut self.pages[placed.slot];
        page.members.remove(placed.position);
        for pass in &placed.current {
            page.current.remove(pass);
            self.used[*pass] -= 1;
        }
        for pass in &placed.previous {
            page.previous.remove(pass);
            self.used[*pass] -= 1;
        }
        if placed.new_page {
            self.pages.pop();
        }
    }

    /// Depth-first over partitions in restricted-growth form, with equal
    /// columns kept in nondecreasing page order. Each partial partition is
    /// visited once, so there are no repeated states to memoize, and the
    /// search holds one undo record per depth. The first descent is the
    /// first-fit witness: it costs at most columns × pages steps and is not
    /// charged to the backtracking budget, so a trivially feasible placement never
    /// exhausts it. The budget bounds backtracking.
    fn visit(
        &mut self,
        mut accept: impl FnMut(&[usize]) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        struct Frame {
            next: usize,
            failure: Option<Failure>,
            placed: Option<Placed>,
        }
        let mut equivalent = BTreeMap::new();
        let mut predecessor = vec![None; self.columns.len()];
        for &i in &self.order {
            let c = &self.columns[i];
            let readers = |ids: &[usize]| ids.iter().copied().collect::<BTreeSet<_>>();
            predecessor[i] = equivalent.insert(
                (
                    c.size,
                    c.alignment,
                    c.class,
                    readers(&c.current),
                    readers(&c.previous),
                ),
                i,
            );
        }
        let mut stack = vec![Frame {
            next: 0,
            failure: None,
            placed: None,
        }];
        let mut backtracking = false;
        loop {
            let depth = stack.len() - 1;
            if depth == self.order.len() {
                match accept(&self.assignment) {
                    Ok(()) => return Ok(()),
                    Err(reason) => {
                        backtracking = true;
                        let Some(placed) = stack.pop().unwrap().placed else {
                            return Err(reason);
                        };
                        self.undo(placed);
                        stack.last_mut().unwrap().failure = Some(reason);
                        continue;
                    }
                }
            }
            let frame = stack.last_mut().unwrap();
            let i = self.order[depth];
            let slot = frame.next;
            if slot > self.pages.len() {
                backtracking = true;
                let frame = stack.pop().unwrap();
                let reason = frame.failure.expect("a new page always yields a verdict");
                let Some(placed) = frame.placed else {
                    return Err(reason);
                };
                self.undo(placed);
                stack.last_mut().unwrap().failure = Some(reason);
                continue;
            }
            frame.next += 1;
            if backtracking {
                self.budget = self.budget.checked_sub(1).ok_or(Failure::PlanningBudget)?;
            }
            if slot < self.pages.len() && self.pages[slot].class != self.columns[i].class {
                continue;
            }
            match self.place(slot, i) {
                Err(reason) => stack.last_mut().unwrap().failure = Some(reason),
                Ok(placed) => {
                    self.assignment[i] = slot;
                    let next = self
                        .order
                        .get(depth + 1)
                        .and_then(|&j| predecessor[j])
                        .map_or(0, |prev| self.assignment[prev]);
                    stack.push(Frame {
                        next,
                        failure: None,
                        placed: Some(placed),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Enumerate labelled pages. Recompute offsets and binding counts from the
    // complete assignment, independently of the search's partial-state pruning.
    fn valid(cs: &[Column], ps: &[Pass], limit: u64, assignment: &[usize]) -> bool {
        let mut slots: Vec<_> = ps.iter().map(|p| p.fixed).collect();
        for page in 0..cs.len() {
            let mut group: Vec<_> = (0..cs.len()).filter(|&i| assignment[i] == page).collect();
            group.sort_by_key(|&i| (std::cmp::Reverse(cs[i].alignment), i));
            let mut end = 0u64;
            for &i in &group {
                if cs[i].class != cs[group[0]].class {
                    return false;
                }
                end = end.div_ceil(cs[i].alignment) * cs[i].alignment + cs[i].size;
            }
            if end > limit {
                return false;
            }
            for (p, used) in slots.iter_mut().enumerate() {
                *used += usize::from(group.iter().any(|&i| cs[i].current.contains(&p)));
                *used += usize::from(group.iter().any(|&i| cs[i].previous.contains(&p)));
            }
        }
        slots.iter().zip(ps).all(|(used, p)| *used <= p.slots)
    }

    #[test]
    fn partition_oracle() {
        for pattern in 0..16 {
            let columns: Vec<_> = [3, 3, 2, 2]
                .into_iter()
                .enumerate()
                .map(|(i, size)| Column {
                    size,
                    class: 0,
                    alignment: if pattern & 1 != 0 && i == 3 { 2 } else { 1 },
                    current: if pattern & 2 == 0 {
                        vec![0]
                    } else {
                        vec![i % 2]
                    },
                    previous: if pattern & 4 == 0 {
                        vec![]
                    } else if i == 0 {
                        vec![0, 1]
                    } else {
                        vec![i % 2]
                    },
                })
                .collect();
            for slots in 1..=6 {
                let passes = [
                    Pass {
                        fixed: pattern >> 3,
                        slots,
                    },
                    Pass { fixed: 0, slots },
                ];
                let feasible = (0..256).any(|bits| {
                    valid(
                        &columns,
                        &passes,
                        5,
                        &(0..4).map(|i| (bits >> (2 * i)) & 3).collect::<Vec<_>>(),
                    )
                });
                let result = place(&columns, &passes, 5, 10_000);
                assert_eq!(result.is_ok(), feasible);
                if let Ok(witness) = result {
                    assert!(valid(
                        &columns,
                        &passes,
                        5,
                        &witness.iter().map(|p| p.0).collect::<Vec<_>>()
                    ));
                    for (i, &(page, offset)) in witness.iter().enumerate() {
                        assert_eq!(offset % columns[i].alignment, 0);
                        assert!(offset + columns[i].size <= 5);
                        for (j, &(other, start)) in witness[..i].iter().enumerate() {
                            assert!(
                                page != other
                                    || start + columns[j].size <= offset
                                    || offset + columns[i].size <= start
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn deep_equal_columns() {
        for odd in [false, true] {
            let columns: Vec<_> = (0..513)
                .map(|i| Column {
                    class: 0,
                    size: if odd && i < 3 { 7 + i } else { 1 },
                    alignment: 1,
                    current: vec![0],
                    previous: vec![],
                })
                .collect();
            let start = std::time::Instant::now();
            let witness = place(&columns, &[Pass { fixed: 1, slots: 2 }], 1024, 513).unwrap();
            eprintln!("513 columns (mixed={odd}): {:?}", start.elapsed());
            assert!(witness.iter().all(|p| p.0 == 0));
            assert_eq!(witness.len(), 513);
        }
    }

    #[test]
    fn exact_capacity_can_retain_an_unchanged_page() {
        let columns = [3, 2].map(|size| Column {
            size,
            alignment: 1,
            class: 0,
            current: vec![0],
            previous: vec![],
        });
        let mut attempts = vec![];
        let (witness, allocated) =
            place_with_reservation(&columns, &[Pass { fixed: 0, slots: 2 }], 5, 10, |witness| {
                // Column 1 already owns a two-unit page. Three units are free.
                let bytes = if witness[0].0 == witness[1].0 { 5 } else { 3 };
                attempts.push(bytes);
                if bytes > 3 {
                    Err(Failure::Reservation {
                        role: "current".into(),
                        requested: bytes,
                    })
                } else {
                    Ok(bytes)
                }
            })
            .unwrap();
        assert_eq!(attempts, [5, 3]);
        assert_eq!(allocated, 3);
        assert_ne!(witness[0].0, witness[1].0);
    }

    #[test]
    fn interchangeable_columns_retain_an_identity_specific_page() {
        let columns = [4, 3, 3].map(|size| Column {
            size, alignment: 1, class: 0, current: vec![0], previous: vec![],
        });
        // The unchanged second column occupies page 7. The canonical
        // partition pairs it with column 0. Its interchangeable peer can fill
        // that position while the previous single-column page stays live.
        let retained = RetainedPages::new(&columns, BTreeMap::from([(7, vec![(1, 0)])]));
        let canonical = place(&columns, &[Pass { fixed: 0, slots: 2 }], 7, 100).unwrap();
        assert_eq!(retained.bind(&canonical), [(0, 0), (7, 0), (0, 4)]);
    }

    #[test]
    fn exhausted_budget_is_distinct() {
        let columns = [1, 1].map(|size| Column {
            size,
            class: 0,
            alignment: 1,
            current: vec![0],
            previous: vec![],
        });
        // The first-fit witness is free. Refusing it leaves a search that the
        // budget then bounds.
        let refuse = |_: &[(usize, u64)]| -> Result<(), Failure> {
            Err(Failure::Reservation { role: "current".into(), requested: 2 })
        };
        assert_eq!(
            place_with_reservation(&columns, &[Pass { fixed: 0, slots: 2 }], 2, 0, refuse).map(|_| ()),
            Err(Failure::PlanningBudget)
        );
    }

    #[test]
    fn first_fit_witness_does_not_spend_the_budget() {
        // Each column takes more than half a page, so first fit tries every
        // earlier page before opening its own: n^2/2 steps for n columns.
        let n = 500;
        let columns: Vec<_> = (0..n).map(|i| Column {
            size: (n + 1 + i) as u64, class: 0, alignment: 1, current: vec![], previous: vec![],
        }).collect();
        let witness = place(&columns, &[], 2 * n as u64, MAX_STORAGE_PLAN_BACKTRACK_ATTEMPTS).unwrap();
        assert_eq!(witness.iter().map(|p| p.0).max(), Some(n - 1));
    }

    /// A seed of many small columns fits one page. Planning it must hold
    /// state linear in the columns, not one copy of the page per depth.
    #[cfg(unix)]
    #[test]
    fn trivially_feasible_placement_uses_linear_memory() {
        const CHILD: &str = "VORK_PLANNER_MEMORY_CHILD";
        fn peak() -> u64 {
            let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
            assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) }, 0);
            let peak = unsafe { usage.assume_init() }.ru_maxrss as u64;
            if cfg!(target_os = "macos") { peak } else { peak * 1024 }
        }
        if std::env::var_os(CHILD).is_some() {
            let columns: Vec<_> = (0..10_000).map(|i| Column {
                size: 1 + i % 3, class: 0, alignment: 1, current: vec![], previous: vec![],
            }).collect();
            let before = peak();
            let witness = place(&columns, &[], u64::MAX, MAX_STORAGE_PLAN_BACKTRACK_ATTEMPTS).unwrap();
            let grown = peak().saturating_sub(before);
            assert!(witness.iter().all(|p| p.0 == 0));
            // The page itself holds 10,000 members (240 KB). Copying it at
            // every depth would hold about 2.4 GB.
            assert!(grown < 64 << 20, "placement grew peak memory by {grown} bytes");
            return;
        }
        // A separate process measures only this placement's peak.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "buffers_storage_planner::tests::trivially_feasible_placement_uses_linear_memory", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}{}",
            String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"), "the child ran no test");
    }
}
