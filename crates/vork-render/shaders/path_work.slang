#include "path_queue_tail.slang"

enum PathColumn : uint { PATH_FIXED_COLUMNS, PATH_PROCEDURAL_COLUMNS, VORK_PATH_TAIL_COLUMNS, End }


// The work ordinal owns its slot until all terminal results have been consumed.
struct PathWorkItem {
    uint ordinal;
    float3 origin;
    float3 direction;
    float maximum;
    float3 throughput;
    uint rng;
    uint event;
    uint light_groups;
    uint depth;
    uint3 lobe_depth; // diffuse, glossy and transmission interactions already taken
};

// A consumer requesting first endpoints reserves six planes beginning at the
// batch output offset. Plane zero is the tag and is initialized on admission.
// A slot has one owner at a time, including during compacted queue processing.
enum WorkEndpointKind : uint { Escape, Triangle, Field, Curve, Gaussian, Light, Medium }
struct WorkEndpoint {
    WorkEndpointKind kind;
    uint instance;
    uint primitive;
    float3 position;
};
// The fixed transport prefix precedes the optional slot columns and queues.
// All clients use the same structure of arrays in the live path pool.
uint work_column(PathColumn column, uint capacity, uint slot) {
    return PATH_FIXED_HEADER_WORDS + uint(column)*capacity + slot;
}

// A vector reserves three columns of capacity words. Queue entries carry
// the original slot, so keep that slot's components together after sorting.
uint work_vector_address(uint column_start, uint slot) {
    return column_start + 3u * slot;
}

float3 load_work_vector(RWStructuredBuffer<uint> pool, uint column_start, uint slot) {
    let at = work_vector_address(column_start, slot);
    return asfloat(uint3(pool[at], pool[at+1u], pool[at+2u]));
}

void store_work_vector(RWStructuredBuffer<uint> pool, uint column_start, uint slot, float3 value) {
    let at = work_vector_address(column_start, slot);
    for (uint component=0u; component<3u; ++component)
        pool[at+component] = asuint(value[component]);
}

// One 16-bit count per interaction class, in two 32-bit pool columns.
uint4 load_work_depths(RWStructuredBuffer<uint> pool,uint capacity,uint slot) {
    uint first=pool[work_column(PathColumn.TotalDiffuseDepth,capacity,slot)];
    uint second=pool[work_column(PathColumn.GlossyTransmissionDepth,capacity,slot)];
    return uint4(first&0xffffu,first>>16u,second&0xffffu,second>>16u);
}
void store_work_depths(RWStructuredBuffer<uint> pool,uint capacity,uint slot,uint4 depths) {
    pool[work_column(PathColumn.TotalDiffuseDepth,capacity,slot)]=depths.x|(depths.y<<16u);
    pool[work_column(PathColumn.GlossyTransmissionDepth,capacity,slot)]=depths.z|(depths.w<<16u);
}
void store_work_transport(RWStructuredBuffer<uint> pool, uint capacity, PathWorkItem work) {
    let slot = work.ordinal;
    store_work_vector(pool, work_column(PathColumn.OriginX,capacity,0u), slot, work.origin);
    store_work_vector(pool, work_column(PathColumn.DirectionX,capacity,0u), slot, work.direction);
    store_work_vector(pool, work_column(PathColumn.ThroughputR,capacity,0u), slot, work.throughput);
    store_work_vector(pool, work_column(PathColumn.RadianceR,capacity,0u), slot, float3(0.));
    pool[work_column(PathColumn.Maximum,capacity,slot)] = asuint(work.maximum);
    pool[work_column(PathColumn.Rng,capacity,slot)] = work.rng;
    pool[work_column(PathColumn.RayEvent,capacity,slot)] = work.event;
    pool[work_column(PathColumn.LightGroups,capacity,slot)] = work.light_groups;
    store_work_depths(pool,capacity,slot,uint4(work.depth,work.lobe_depth));
    pool[work_column(PathColumn.TransparentCount,capacity,slot)] = 0u;
    pool[work_column(PathColumn.PreviousPdf,capacity,slot)] = 0u;
}

struct PathWorkAddress {
    uint2 pixel;
    uint sample;
    uint stream;
    uint count;
};

// The consumer owns the meanings of ordinal and pixel. Neither is a queue
// index. Address planes are present only for producer-defined sample layouts.
struct PathWorkBatch {
    uint capacity;
    uint outputs;
    uint word(uint ordinal,uint plane) {return outputs + plane*capacity + ordinal;}

    void set_address(RWStructuredBuffer<uint> pool,uint ordinal,PathWorkAddress address) {
        pool[word(ordinal,PATH_WORK_OUTPUT_PIXEL_X)]=address.pixel.x;
        pool[word(ordinal,PATH_WORK_OUTPUT_PIXEL_Y)]=address.pixel.y;
        pool[word(ordinal,PATH_WORK_OUTPUT_SAMPLE)]=address.sample;
        pool[word(ordinal,PATH_WORK_OUTPUT_STREAM)]=address.stream;
        pool[word(ordinal,PATH_WORK_OUTPUT_SAMPLE_COUNT)]=address.count;
    }
    void accept(RWStructuredBuffer<uint> pool,uint ordinal,WorkEndpoint endpoint) {
        if(pool[word(ordinal,PATH_WORK_OUTPUT_KIND)] != uint(WorkEndpointKind.Escape)) return;
        pool[word(ordinal,PATH_WORK_OUTPUT_KIND)] = uint(endpoint.kind);
        pool[word(ordinal,PATH_WORK_OUTPUT_INSTANCE)] = endpoint.instance;
        pool[word(ordinal,PATH_WORK_OUTPUT_PRIMITIVE)] = endpoint.primitive;
        for(uint i=0u;i<3u;++i) pool[word(ordinal,PATH_WORK_OUTPUT_POSITION+i)] = asuint(endpoint.position[i]);
    }
    WorkEndpoint endpoint(RWStructuredBuffer<uint> pool,uint ordinal) {
        WorkEndpoint result={};
        result.kind=WorkEndpointKind(pool[word(ordinal,PATH_WORK_OUTPUT_KIND)]);
        if(result.kind!=WorkEndpointKind.Escape) {
            result.instance=pool[word(ordinal,PATH_WORK_OUTPUT_INSTANCE)];
            result.primitive=pool[word(ordinal,PATH_WORK_OUTPUT_PRIMITIVE)];
            for(uint i=0u;i<3u;++i) result.position[i]=asfloat(pool[word(ordinal,PATH_WORK_OUTPUT_POSITION+i)]);
        }
        return result;
    }
    float3 radiance(RWStructuredBuffer<uint> pool,uint ordinal) {
        return load_work_vector(pool, work_column(PathColumn.RadianceR,capacity,0u), ordinal);
    }
};

// Descriptor for direct submission into a live transport pool. The caller
// issues the path reset before submission and makes the writes visible before
// closest traversal or dielectric containment runs.
static const uint work_has_procedural_shift=0u, work_has_solids_shift=1u, work_has_medium_shift=2u, work_has_interior_shift=3u;
struct PathWorkAdmission {
    PathWorkBatch batch;
    uint header;
    uint optional_end;
    uint medium_end;
    uint features; // procedural hits, solids, medium, interior medium
    uint medium_word(uint column,uint slot) {
        let owner=uint((features&(1u<<work_has_interior_shift))!=0u && column<MediumColumn.LightPoints);
        return medium_end-(MediumColumn.Count+owner-column)*batch.capacity+slot;
    }
    void initialize(RWStructuredBuffer<uint> pool,PathWorkItem work,uint film_flags,
            bool endpoint,bool environment_weight,float film_measure,bool write_measure) {
        let slot=work.ordinal;
        let capacity=batch.capacity;
        store_work_transport(pool,capacity,work);
        if(endpoint) pool[batch.word(slot,PATH_WORK_OUTPUT_KIND)]=uint(WorkEndpointKind.Escape);
        pool[optional_end-capacity+slot]=asuint(1.);
        pool[work_column(PathColumn.FilmFlags,capacity,slot)]=film_flags;
        if((features&(1u<<work_has_procedural_shift))!=0u) {
            pool[work_column(PathColumn.SampleSeed,capacity,slot)]=work.rng;
            let at=work_column(PathColumn.PointWorldZ,capacity,0u)+capacity+PATH_GAUSSIAN_SOURCE_PLANES*slot;
            pool[at]=~0u;
            pool[at+1u]=~0u;
        }
        let solid=(features&(1u<<work_has_solids_shift))!=0u;
        if(solid) {
            pool[work_column(PathColumn.OpticalCount,capacity,slot)]=0u;
            pool[work_column(PathColumn.Interface,capacity,slot)]=0u;
            pool[work_column(PathColumn.CameraIor,capacity,slot)]=asuint(1.);
        }
        if((features&(1u<<work_has_medium_shift))!=0u) {
            pool[medium_word(MediumColumn.VolumeDepth,slot)]=0u;
            if(write_measure) pool[medium_word(MediumColumn.FilmMeasure,slot)]=asuint(film_measure);
            if(environment_weight) for(uint k=0u;k<3u;++k) pool[medium_word(MediumColumn.EnvironmentWeight+k,slot)]=asuint(1.);
        }
    }
    void enqueue(RWStructuredBuffer<uint> pool,uint slot,bool solid) {
        uint first=0u;
        let count=WaveActiveCountBits(true);
        if(WaveIsFirstLane()) InterlockedAdd(pool[header+(solid ? PATH_QUEUE_CAMERA_BOUNDARY : PATH_QUEUE_CLOSEST)],count,first);
#ifdef VORK_METAL
        let lane=WavePrefixSum(1u);
#else
        let lane=WavePrefixCountBits(true);
#endif
        let destination=WaveReadLaneFirst(first)+lane;
        pool[work_column(solid ? PathColumn.CameraBoundarySlots : PathColumn.ClosestSlots,batch.capacity,destination)]=slot;
    }
    void submit(RWStructuredBuffer<uint> pool,PathWorkItem work,PathWorkAddress address) {
        initialize(pool,work,1u,true,true,1.,true);
        batch.set_address(pool,work.ordinal,address);
        enqueue(pool,work.ordinal,(features&(1u<<work_has_solids_shift))!=0u);
    }
};
