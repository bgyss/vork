import curve_frame;

// Slang emits a C++ implementation of this entry point at build time.
struct ExportFrame {
    float3 diff, chord, incoming, outgoing;
    uint endpoint, joint;
    CurveFrame result;
};

[shader("compute")]
[numthreads(1, 1, 1)]
void vork_export_curve_frame(uniform ExportFrame* args) {
    var tangent=curve_span_tangent(args.diff,args.chord);
    if (args.endpoint!=0) {
        tangent=curve_joint_tangent(args.incoming,args.outgoing,tangent,args.joint!=0);
    }
    args.result=curve_frame(tangent);
}
