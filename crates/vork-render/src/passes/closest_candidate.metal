using namespace metal::raytracing;
[[host_name("vork_triangle_coverage")]]
[[intersection(triangle,instancing,triangle_data,world_space_data)]]
bool triangle_coverage(uint instance [[instance_id]],uint object [[user_instance_id]],uint primitive [[primitive_id]],
    float2 uv [[barycentric_coord]],float3 direction [[world_space_direction]],float4x3 inverse [[world_to_object_transform]],
    ray_data VorkCoveragePayload& payload [[payload]]) {
    uint words[23]={instance,object,primitive,as_type<uint>(uv.x),as_type<uint>(uv.y),
        as_type<uint>(direction.x),as_type<uint>(direction.y),as_type<uint>(direction.z),
        as_type<uint>(payload.pixel.x),as_type<uint>(payload.pixel.y)};
    words[22]=as_type<uint>(payload.wavelength);
    for(uint row=0;row<3;++row)
        for(uint col=0;col<4;++col) words[10+4*row+col]=as_type<uint>(inverse[col][row]);
