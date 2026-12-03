using VorkIntersectionTable = raytracing::intersection_function_table<raytracing::instancing,raytracing::triangle_data,raytracing::world_space_data>;
struct VorkTraversal {
    VorkIntersectionTable table;
    VorkCoveragePayload payload;
};
inline float2x4 vork_filtered_intersect(raytracing::instance_acceleration_structure scene,
    float3 origin,float3 direction,float minimum,float maximum,uint mask,float2 pixel,float wavelength,thread VorkTraversal* traversal) {
    raytracing::intersector<raytracing::instancing,raytracing::triangle_data,raytracing::world_space_data> intersector;
    intersector.assume_geometry_type(raytracing::geometry_type::triangle);
    intersector.set_triangle_cull_mode(raytracing::triangle_cull_mode::back);
    traversal->payload.pixel=pixel;
    traversal->payload.wavelength=wavelength;
    auto hit=intersector.intersect(raytracing::ray(origin,direction,minimum,maximum),scene,mask,traversal->table,traversal->payload);
    if(hit.type==raytracing::intersection_type::none) return float2x4(float4(-1,0,0,0),float4(0));
    return float2x4(float4(hit.distance,as_type<float>(hit.instance_id),as_type<float>(hit.user_instance_id),
        as_type<float>(hit.primitive_id)),float4(hit.triangle_barycentric_coord,0,0));
}
