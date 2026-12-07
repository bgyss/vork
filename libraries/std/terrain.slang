import vork;
import std.terrain_core;

// @setup-buffer _BED bed_thicknesses {"type":"f32","data":[1.0,2.0]}
struct Inputs {
    Attribute<float> _SLOPE;
    Attribute<float> _CURVATURE;
    Attribute<float> _FLOW;
    Attribute<float> _SOIL;
    Attribute<float> _TALUS;
    Attribute<float> _DEPOSITION;
    Attribute<float> _WEAR;
#ifdef STD_ATTRIBUTE__CLIFF
    Attribute<float> _CLIFF;
#endif
#ifdef STD_ATTRIBUTE__BED
    Attribute<float> _BED;
#endif
#ifdef STD_ATTRIBUTE__HARD_WEAR
    // Layered terrain may bind this auxiliary bake column alongside total wear.
    Attribute<float> _HARD_WEAR;
#endif
};

struct TerrainBeds : ITerrainBeds {
#ifdef STD_ATTRIBUTE__BED
    uint count() { return bed_thicknesses_count; }
    float thickness(uint index) { return bed_thicknesses_load(index); }
#else
    uint count() { return 0; }
    float thickness(uint index) { return 0.; }
#endif
};

Closure surface(ShadingContext ctx, Inputs i) {
    TerrainAttributes columns = TerrainAttributes(
        i._SLOPE,i._CURVATURE,i._FLOW,i._SOIL,i._TALUS,i._DEPOSITION,i._WEAR);
    float bed_height = 0.;
#ifdef STD_ATTRIBUTE__BED
    bed_height = read_attribute(i._BED,ctx).value;
#endif
    float broad_weight = 1.;
#ifdef STD_ATTRIBUTE__CLIFF
    broad_weight -= saturate(read_attribute(i._CLIFF,ctx).value);
#endif
    float4 rock;
    float exposure;
    return terrain_surface(ctx,columns,bed_height,TerrainBeds(),rock,exposure,broad_weight);
}
