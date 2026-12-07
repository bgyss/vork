// Authored drop fixture using the 0.8.0 stage-number wrapper.
static const float METRES_PER_UNIT = 1.;
static const float GRAVITY = 9.81;
static const float CAPILLARY = 7.28e-05;
static const float DOMAIN = 0.15;
static const float MARKER_SPACING = 0.002;
static const float KERNEL_SUPPORT = 0.00538461538462;
static const float CONTACT_OFFSET = 0.000769230769231;
static const float FLIP_BLEND = 0.;
static const float FILM_DIFFUSIVITY = 0.0001;
static const float3 DOMAIN_EXTENT = float3(.15,.05,.05);
static const float3 DOMAIN_ORIGIN = float3(0.);
static const uint3 BIN_DIMS = uint3(60,20,20);
static const uint BIN_RES = 60u;
#include "fluid/config.slang"

float container(float3 p) {return max(-p.y,max(abs(p.x)-.148,abs(p.z)-.048));}
float initial_field(float3 p) {return max(length(p-float3(0,.030,0))-.009,container(p));}
bool initial_marker(uint id,out float3 p) {
    uint3 cell=uint3(id%markers_dims.x,(id/markers_dims.x)%markers_dims.y,id/(markers_dims.x*markers_dims.y));
    float3 offset=(float3(cell)-.5*(float3(markers_dims)-1.))*MARKER_SPACING;
    p=offset+float3(0,.030,0);
    return length(offset)<.009;
}
float3 initial_velocity(float3 p,float dx) {return float3(0,-.2,0);}
float initial_pressure(float3 p) {return 0.;}
bool film_accept(float2 p) {return abs(p.x)<.148 && abs(p.y)<.048;}
float film_height(float2 p) {return 0.;}
float3 boundary_velocity(float3 p,float time,float3 v) {return v;}

struct Inputs {int stage=0;};
#include "fluid/solver.slang"
