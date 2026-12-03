import vork;
struct Inputs { Geometry body; };

void compute(ComputeContext ctx, Inputs inputs) {
    uint point = ctx.id.x;
    if (point >= offset_count) return;
    uint strand = strand_load(point);
    uint3 tri = geometry_triangle_load(inputs.body, triangle_load(strand));
    float3 a = geometry_POSITION_load(inputs.body, tri.x);
    float3 b = geometry_POSITION_load(inputs.body, tri.y);
    float3 c = geometry_POSITION_load(inputs.body, tri.z);
    float3 w = bary_load(strand);
    float3 root = a*w.x + b*w.y + c*w.z;
    float3 ar = geometry_rest_position(inputs.body, tri.x);
    float3 br = geometry_rest_position(inputs.body, tri.y);
    float3 cr = geometry_rest_position(inputs.body, tri.z);
    float3 nr = cross(br-ar, cr-ar);
    float3 np = cross(b-a, c-a);
    float3 offset = offset_load(point);
    if (dot(nr,nr) > 0. && dot(np,np) > 0.) {
        float3 tr = normalize(br-ar), tp = normalize(b-a);
        nr = normalize(nr);
        np = normalize(np);
        offset = tp*dot(offset,tr) + cross(np,tp)*dot(offset,cross(nr,tr)) + np*dot(offset,nr);
    }
    posed_store(point, root + offset);
}
