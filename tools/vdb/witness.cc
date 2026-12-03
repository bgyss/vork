#include <openvdb/openvdb.h>
#include <openvdb/io/File.h>
#include <nanovdb/tools/CreateNanoGrid.h>
#include <cmath>
#include <filesystem>
#include <fstream>
#include <iostream>

int main(int argc, char** argv) {
    try {
        if (argc != 2) throw std::runtime_error("usage: vork-vdb-witness OUTPUT_DIRECTORY");
        const std::filesystem::path out(argv[1]);
        std::filesystem::create_directories(out);
        openvdb::initialize();
        auto density = openvdb::FloatGrid::create(0.0f);
        auto temperature = openvdb::FloatGrid::create(0.0f);
        auto map = openvdb::math::Transform::createLinearTransform(0.025);
        map->postRotate(0.41, openvdb::math::Z_AXIS);
        map->postTranslate(openvdb::Vec3d(-0.28, 0.20, 0.0));
        density->setName("density");
        temperature->setName("temperature");
        for (auto grid : {density, temperature}) {
            grid->setGridClass(openvdb::GRID_FOG_VOLUME);
            grid->setTransform(map->copy());
        }
        auto d = density->getAccessor();
        auto t = temperature->getAccessor();
        for (int z = -40; z <= 40; ++z) {
            for (int y = -48; y <= 48; ++y) {
                for (int x = -42; x <= 85; ++x) {
                    const openvdb::Coord p(x, y, z);
                    const float radius = std::sqrt(x*x/1156.f + y*y/1936.f + z*z/1296.f);
                    if (radius < 1) {
                        const float ripples = 0.75f + 0.25f * std::sin(x*0.31f + y*0.24f);
                        d.setValue(p, 2.2f * (1 - radius) * ripples);
                        t.setValue(p, 0.16f * (1 - radius));
                    }
                    const int dx = x - 63, dy = y + 8, dz = z - 4;
                    const float hot = 1 - std::sqrt(dx*dx/144.f + dy*dy/324.f + dz*dz/196.f);
                    if (hot > 0) t.setValue(p, 5 * hot);
                }
            }
        }

        openvdb::io::File file((out / "witness.vdb").string());
        file.write(openvdb::GridPtrVec{density, temperature});
        file.close();
        for (auto grid : {density, temperature}) {
            // Export the same original grids directly, before an OpenVDB reader is involved.
            auto nano = nanovdb::tools::createNanoGrid(*grid);
            std::ofstream output(out / (grid->getName() + ".nvdb"), std::ios::binary);
            output.write(reinterpret_cast<const char*>(nano.data()), nano.bufferSize());
            if (!output) throw std::runtime_error("writing raw NanoVDB witness failed");
        }
        return 0;
    } catch (const std::exception& e) {
        std::cerr << "vork-vdb-witness: " << e.what() << '\n';
        return 1;
    }
}
