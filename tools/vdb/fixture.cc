#include <openvdb/openvdb.h>
#include <openvdb/io/File.h>
#include <cmath>
#include <filesystem>
#include <iostream>
int main(int argc, char** argv) {
    try {
        if (argc != 2) throw std::runtime_error("usage: vork-vdb-fixture OUTPUT.vdb");
        openvdb::initialize();
        auto density = openvdb::FloatGrid::create(0.0f);
        density->setName("density");
        density->setGridClass(openvdb::GRID_FOG_VOLUME);
        density->setTransform(openvdb::math::Transform::createLinearTransform(0.125));
        auto color = openvdb::Vec3SGrid::create(openvdb::Vec3s(0));
        color->setName("color");
        color->setTransform(density->transform().copy());
        auto d = density->getAccessor(); auto c = color->getAccessor();
        for (int z=-7; z<=7; ++z) for (int y=-7; y<=7; ++y) for (int x=-7; x<=7; ++x) {
            const float r = std::sqrt(float(x*x+y*y+z*z))/7;
            if (r >= 1) continue;
            const openvdb::Coord p(x,y,z);
            d.setValue(p, (1-r)*2);
            c.setValue(p, openvdb::Vec3s(float(x+7)/14, float(y+7)/14, 0.5f));
        }
        const auto parent = std::filesystem::path(argv[1]).parent_path();
        if (!parent.empty()) std::filesystem::create_directories(parent);
        openvdb::io::File file(argv[1]);
        file.write(openvdb::GridPtrVec{density, color});
        file.close();
        return 0;
    } catch (const std::exception& e) {
        std::cerr << e.what() << '\n'; return 1;
    }
}
