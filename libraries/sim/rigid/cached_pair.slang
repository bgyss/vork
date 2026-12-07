static const uint missingPair = 0xffffffff;

interface IPairRows {
    uint2 loadPair(uint row);
}

struct CachedPairRows : IPairRows {
    uint2 loadPair(uint row) { return uint2(cached_a_load(row), cached_b_load(row)); }
}

// Pair streams use canonical lexicographic order. Try the row hint first
// because the broad phase usually keeps a surviving pair in the same row.
uint findPair<Rows : IPairRows>(Rows rows, uint count, uint hint, uint2 key) {
    if (hint < count && all(rows.loadPair(hint) == key)) return hint;
    uint lo = 0, hi = count;
    while (lo < hi) {
        uint mid = lo + (hi - lo) / 2;
        uint2 candidate = rows.loadPair(mid);
        if (candidate.x < key.x || (candidate.x == key.x && candidate.y < key.y)) lo = mid + 1;
        else hi = mid;
    }
    return lo < count && all(rows.loadPair(lo) == key) ? lo : missingPair;
}

uint cachedPair(uint hint, uint a, uint b) {
    return findPair(CachedPairRows(), cached_count_load(0), hint, uint2(a, b));
}
