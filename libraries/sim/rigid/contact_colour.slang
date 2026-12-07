uint chooseColour(inout uint batch, inout uint usedA, inout uint usedB) {
    uint available = ~(usedA | usedB);
    if (available == 0) {
        ++batch;
        usedA = usedB = 0;
        available = 0xffffffff;
    }
    uint slot = firstbitlow(available);
    uint bit = 1u << slot;
    usedA |= bit;
    usedB |= bit;
    return batch * 32 + slot;
}
