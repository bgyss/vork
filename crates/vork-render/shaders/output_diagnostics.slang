// Exposure-wide 64-bit counters, using portable 32-bit atomics on Vulkan and Metal.
// The low word is at `word`, the high word after it; a wrapped add carries one.
public void add_counter64(RWStructuredBuffer<uint> counters,uint word,uint count) {
    uint previous;InterlockedAdd(counters[word],count,previous);
    if(previous>0xffffffffu-count) {InterlockedAdd(counters[word+1u],1u);}
}
public void check_nonfinite(RWStructuredBuffer<uint> counters,uint stage,float4 value) {
    if(!all(isfinite(value)) && counters[0]!=0u) {add_counter64(counters,stage,1u);}
}
