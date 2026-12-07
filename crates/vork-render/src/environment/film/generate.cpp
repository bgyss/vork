// Preintegrate geometry against linear Fresnel basis functions for rough film.
// Build with c++ -std=c++17 -O3 -ffp-contract=off -fopenmp
//     $(python3 atlas_registry.py) generate.cpp -o bake.
// Run bake coefficients.f32 8192, then run pack.py coefficients.f32.
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>

constexpr int mus = COATED_FILM_MU, roughnesses = COATED_FILM_ROUGHNESS;
constexpr int anisotropies = COATED_FILM_ANISOTROPY, azimuths = 3 * COATED_FILM_AZIMUTH_SPANS + 1;
constexpr std::array low_indices = {COATED_FILM_IOR_KNOTS};
constexpr int indices = 2 * low_indices.size() - 1;
constexpr int channels = COATED_FILM_GROUPS * 4, nodes = channels - 1;
constexpr double pi = 3.14159265358979323846;
constexpr double min_alpha = .0001;
// At roughness .2, the normalized grazing domain reaches the normal.
// This row and all coarser rows keep the ordinary cosine grid.
constexpr int grazing_end_row = COATED_FILM_GRAZING_END_ROW;
constexpr double grazing_limit = COATED_FILM_GRAZING_LIMIT;
constexpr double grazing_scale = COATED_FILM_GRAZING_SCALE;
static_assert(COATED_FILM_GRAZING_LIMIT * grazing_end_row * grazing_end_row ==
              (roughnesses - 1) * (roughnesses - 1));

static double view_cosine(int row, int column, double alpha) {
    const double t = static_cast<double>(column)/(mus-1);
    if (row >= grazing_end_row) return std::max(.0000001, std::pow(t, .5*COATED_FILM_MU_MEASURE_POWER));
    // Put the narrow lobes in the same grazing coordinate, mu / alpha.
    if (column == mus-1) return grazing_limit*alpha;
    const double scale = grazing_scale*alpha;
    const double ratio = grazing_scale/(grazing_scale+grazing_limit);
    return std::max(.0000001, scale*(1/std::sqrt(1-t*(1-ratio*ratio))-1));
}

struct Vec {
    double x, y, z;
    Vec operator+(Vec r) const { return {x+r.x, y+r.y, z+r.z}; }
    Vec operator-(Vec r) const { return {x-r.x, y-r.y, z-r.z}; }
    Vec operator*(double s) const { return {x*s, y*s, z*s}; }
    Vec operator*(Vec r) const { return {x*r.x, y*r.y, z*r.z}; }
    double dot(Vec r) const { return x*r.x + y*r.y + z*r.z; }
    Vec cross(Vec r) const { return {y*r.z-z*r.y, z*r.x-x*r.z, x*r.y-y*r.x}; }
    double length() const { return std::sqrt(dot(*this)); }
    Vec unit() const { return *this * (1/length()); }
};
using Coefficients = std::array<float, channels>;
using OpticalSlices = std::array<Coefficients, indices>;

static double radical_inverse(unsigned i) {
    double at = .5, v = 0;
    while (i) {
        if (i & 1) v += at;
        i >>= 1;
        at *= .5;
    }
    return v;
}

static OpticalSlices integrate(Vec view, Vec alpha, const std::vector<Vec>& disk) {
    std::array<std::array<double, channels>, indices> sums {};
    Vec stretched = view*alpha;
    const double length = stretched.length();
    stretched = stretched*(1/length);
    const Vec tangent = stretched.x || stretched.y
        ? Vec{-stretched.y, stretched.x, 0}.unit() : Vec{1,0,0};
    const Vec bitangent = stretched.cross(tangent);
    const double warp = .5*(1+stretched.z);
    const auto escape = [&](Vec exit) {
        if (exit.z <= 0) return 0.;
        return exit.z*(view.z+length)/(exit.z*length+view.z*(exit*alpha).length());
    };
    std::array<double, indices> eta_inverse {};
    for (int i=1; i<indices-1; ++i) {
        const auto q = i<=indices/2 ? low_indices[i] : 1-low_indices[indices-1-i];
        eta_inverse[i] = (1-q)/q;
    }
    double reflection_loss = 0;
    for (auto point : disk) {
        const double y = (1-warp)*point.z + warp*point.y;
        const double z = std::sqrt(std::max(0.,1-point.x*point.x-y*y));
        const Vec h = ((tangent*point.x+bitangent*y+stretched*z)*alpha).unit();
        const double vh = std::clamp(h.dot(view),0.,1.);
        const double reflected = escape(h*(2*vh)-view);
        reflection_loss += 1-reflected;
        for (int i=1; i<indices-1; ++i) {
            const double inverse = eta_inverse[i];
            const double t2 = 1-(1-vh*vh)*inverse*inverse;
            if (t2<=0) continue;
            const double ct = std::sqrt(t2);
            const Vec transmitted = view*inverse-h*(vh*inverse-ct);
            // D = E[1 - R] + E[(1 - F) (R - T)]. TIR uses F=1, so
            // only transmitting facets contribute to the Fresnel basis.
            const double coefficient = reflected-escape(transmitted);
            const double u = std::sqrt(inverse>1 ? ct : vh)*nodes;
            const int lower = std::min(static_cast<int>(u), nodes-1);
            const double weight = u-lower;
            if (lower>0) sums[i][lower] += (1-weight)*coefficient;
            sums[i][lower+1] += weight*coefficient;
        }
    }
    OpticalSlices result {};
    for (int i=0; i<indices; ++i) {
        result[i][0] = reflection_loss/disk.size();
        for (int j=1; j<channels; ++j) result[i][j] = sums[i][j]/disk.size();
    }
    return result;
}

int main(int argc, char** argv) {
    if (argc != 3) return 2;
    int samples = std::atoi(argv[2]);
    if (samples <= 0 || (samples & (samples-1))) return 2;
    std::vector<Vec> disk(samples);
    for (int i=0; i<samples; ++i) {
        const double radius = std::sqrt((i+.5)/samples);
        const double phi = 2*pi*(radical_inverse(i)+.5/samples);
        const double x = radius*std::cos(phi);
        disk[i] = {x,radius*std::sin(phi),std::sqrt(std::max(0.,1-x*x))};
    }
    std::vector<OpticalSlices> data(mus*roughnesses*anisotropies*azimuths);
    #pragma omp parallel for collapse(3) schedule(dynamic)
    for (int a=0; a<anisotropies; ++a) {
        for (int r=0; r<roughnesses; ++r) {
            for (int p=0; p<azimuths; ++p) {
                const double rough = static_cast<double>(r)/(roughnesses-1);
                const double alpha_base = std::max(min_alpha,rough*rough);
                const double t = 1-static_cast<double>(a)/(anisotropies-1);
                // These rows are indexed by the actual post-clamp aspect
                // ratio. Quadratic knots resolve narrow minor axes.
                const double ratio = r<grazing_end_row ? t*t : t;
                const double ax = alpha_base*std::sqrt(2/(1+ratio*ratio));
                const double ay = r<grazing_end_row ? ratio*ax : std::max(min_alpha,ratio*ax);
                const Vec alpha = {ax,ay,1};
                const double phi = (.5*pi)*p/(azimuths-1);
                for (int m=0; m<mus; ++m) {
                    const double mu = view_cosine(r, m, alpha_base);
                    const double sine = std::sqrt(1-mu*mu);
                    const Vec view = {sine*std::cos(phi),sine*std::sin(phi),mu};
                    data[((a*roughnesses+r)*azimuths+p)*mus+m] = integrate(view,alpha,disk);
                }
            }
        }
    }
    auto file = std::fopen(argv[1],"wb");
    if (!file) return 1;
    const auto written = std::fwrite(data.data(),sizeof(OpticalSlices),data.size(),file);
    return std::fclose(file) || written != data.size();
}
