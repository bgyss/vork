// The Rust take reader selects an exact sample. A JSON header describes packed
// little-endian columns that follow on stdin; decode returns those same columns.
#include <Alembic/AbcGeom/All.h>
#include <Alembic/AbcCoreOgawa/All.h>
#include <openvdb/openvdb.h>
#include <openvdb/io/File.h>
#include <openvdb/tools/VolumeToMesh.h>
#include <boost/property_tree/ptree.hpp>
#include <boost/property_tree/json_parser.hpp>
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <limits>
#include <numeric>
#include <sstream>
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif

namespace abc = Alembic::AbcGeom;
namespace ogawa = Alembic::AbcCoreOgawa;
namespace fs = std::filesystem;
using Tree = boost::property_tree::ptree;

struct Column {
    std::string semantic, scalar;
    size_t width, count;
    std::vector<uint32_t> words;
};

static void require(bool condition, const std::string& message) {
    if (!condition) throw std::runtime_error(message);
}

static Column& column(std::vector<Column>& columns, const std::string& name) {
    auto it = std::find_if(columns.begin(), columns.end(), [&](const Column& c){ return c.semantic == name; });
    require(it != columns.end(), "missing column " + name);
    return *it;
}

template<class T, size_t N>
static std::array<T,N> numbers(const Tree& tree) {
    require(tree.size() == N, "wrong array length");
    std::array<T,N> values;
    size_t i=0;
    for (const auto& entry: tree) values[i++] = entry.second.get_value<T>();
    return values;
}

static void write_mesh(const fs::path& file, const std::string& name, const std::vector<abc::V3f>& positions,
                       const std::vector<int32_t>& indices, const std::vector<int32_t>& counts, double time) {
    abc::OArchive archive(ogawa::WriteArchive(), file.string());
    abc::OPolyMesh mesh(archive.getTop(), name, archive.addTimeSampling(abc::TimeSampling(1.0,time)));
    mesh.getSchema().set(abc::OPolyMeshSchema::Sample(positions,indices,counts));
}

static void grid_io(bool encode, const fs::path& base, const std::string& name, const Tree& topology,
                    Column& data, double time) {
    require(data.scalar == "F32" && data.width == 1, "expected scalar distance grid");
    auto dims = numbers<int32_t,3>(topology.get_child("dimensions"));
    size_t count = 1;
    for (auto dim: dims) {
        require(dim > 0 && size_t(dim) <= data.count / count, "invalid grid dimensions");
        count *= size_t(dim);
    }
    require(count == data.count, "grid dimensions differ from live count");
    auto m = numbers<double,16>(topology.get_child("grid_to_world"));
    openvdb::initialize();
    openvdb::io::File file(base.string()+".vdb");
    if (encode) {
        // Use one actual boundary value as the background. Store every
        // differing voxel, including interior values far from the surface.
        float background;
        std::memcpy(&background, &data.words[0], 4);
        require(std::isfinite(background), "nonfinite grid background");
        auto grid = openvdb::FloatGrid::create(background);
        grid->setName(name);
        grid->setTransform(openvdb::math::Transform::createLinearTransform(openvdb::math::Mat4d(m.data())));
        auto access = grid->getAccessor();
        size_t i=0;
        for (int z=0;z<dims[2];++z) for (int y=0;y<dims[1];++y) for(int x=0;x<dims[0];++x,++i) {
            if (data.words[i] == data.words[0]) continue;
            float v;
            std::memcpy(&v,&data.words[i],4);
            require(std::isfinite(v), "nonfinite grid voxel");
            access.setValue({x,y,z}, v);
        }
        grid->tree().prune();
        file.write(openvdb::GridPtrVec{grid});
        file.close();
        std::vector<openvdb::Vec3s> vertices;
        std::vector<openvdb::Vec4I> quads;
        openvdb::tools::volumeToMesh(*grid,vertices,quads,0.0);
        std::vector<abc::V3f> positions;
        positions.reserve(vertices.size());
        for (auto& p:vertices) positions.emplace_back(p.x(),p.y(),p.z());
        std::vector<int32_t> indices;
        indices.reserve(quads.size()*4);
        for(auto& q:quads) for(int j=0;j<4;++j) indices.push_back(q[j]);
        write_mesh(base.string()+".abc", name,positions,indices,std::vector<int32_t>(quads.size(),4),time);
    } else {
        file.open();
        auto grid = openvdb::gridPtrCast<openvdb::FloatGrid>(file.readGrid(name));
        require(bool(grid), "expected float grid");
        auto expected = openvdb::math::Transform::createLinearTransform(openvdb::math::Mat4d(m.data()));
        require(grid->transform() == *expected, "VDB transform differs from take index");
        auto access = grid->getConstAccessor();
        size_t i=0;
        for (int z=0;z<dims[2];++z) for (int y=0;y<dims[1];++y) for(int x=0;x<dims[0];++x,++i) {
            float v = access.getValue({x,y,z});
            std::memcpy(&data.words[i], &v, 4);
        }
    }
}

static void geometry_io(bool encode, const fs::path& base, const std::string& name, bool points,
                        std::vector<Column>& columns, double time) {
    auto& position = column(columns,"POSITION");
    require(position.scalar == "F32" && position.width == 3, "expected float3 positions");
    const std::string file = base.string()+".abc";
    if (encode) {
        std::vector<abc::V3f> pos(position.count);
        for (size_t i=0;i<pos.size();++i) std::memcpy(&pos[i].x, &position.words[i*3],12);
        abc::OArchive archive(ogawa::WriteArchive(),file);
        auto sampling = archive.addTimeSampling(abc::TimeSampling(1.0,time));
        abc::OCompoundProperty extra;
        abc::OPoints cloud;
        abc::OPolyMesh mesh;
        if (points) {
            cloud = abc::OPoints(archive.getTop(),name,sampling);
            std::vector<uint64_t> ids(pos.size());
            std::iota(ids.begin(),ids.end(),uint64_t(0));
            abc::OFloatGeomParam::Sample widths;
            std::vector<float> diameters;
            for (const auto& c:columns) {
                if (c.semantic=="ids") {
                    require(c.scalar=="U32" && c.width==1 && c.count==ids.size(),"invalid point IDs");
                    std::copy(c.words.begin(),c.words.end(),ids.begin());
                }
                if (c.semantic=="widths") {
                    require(c.scalar=="F32" && c.width==1 && c.count==ids.size(),"invalid point widths");
                    diameters.resize(c.count);
                    if (!diameters.empty()) std::memcpy(diameters.data(),c.words.data(),4*c.count);
                    widths=abc::OFloatGeomParam::Sample(diameters,abc::kVertexScope);
                }
            }
            cloud.getSchema().set(abc::OPointsSchema::Sample(pos,ids,abc::V3fArraySample(),widths));
            extra=cloud.getSchema().getArbGeomParams();
        } else {
            auto& ix = column(columns,"indices");
            require(ix.scalar=="U32" && ix.words.size()%3==0,"expected triangle indices");
            std::vector<int32_t> indices(ix.words.begin(),ix.words.end());
            for (auto i:indices) require(i>=0 && size_t(i)<pos.size(),"invalid triangle index");
            mesh=abc::OPolyMesh(archive.getTop(),name,sampling);
            mesh.getSchema().set(abc::OPolyMeshSchema::Sample(pos,indices,std::vector<int32_t>(indices.size()/3,3)));
            extra=mesh.getSchema().getArbGeomParams();
        }
        for (const auto& c:columns) {
            if (c.semantic=="POSITION" || c.semantic=="indices" || (points && (c.semantic=="ids" || c.semantic=="widths"))) continue;
            auto pod = c.scalar=="F32" ? Alembic::Util::kFloat32POD : c.scalar=="U32" ? Alembic::Util::kUint32POD : Alembic::Util::kInt32POD;
            abc::DataType type(pod,static_cast<uint8_t>(c.width));
            abc::OArrayProperty property(extra,c.semantic,type);
            property.set(abc::AbcA::ArraySample(c.words.data(),type,abc::Dimensions(c.count)));
        }
    } else {
        abc::IArchive archive(ogawa::ReadArchive(),file);
        abc::ICompoundProperty extra;
        abc::P3fArraySamplePtr pos;
        if (points) {
            abc::IPoints cloud(archive.getTop(),name);
            auto sample=cloud.getSchema().getValue();
            pos=sample.getPositions();
            for(auto& c:columns) {
                if(c.semantic=="ids") {
                    auto ids=sample.getIds();
                    require(ids && ids->size()==c.count && c.width==1,"invalid Alembic point IDs");
                    for(size_t i=0;i<c.count;++i) {
                        require((*ids)[i]<=UINT32_MAX,"point ID out of range");
                        c.words[i]=uint32_t((*ids)[i]);
                    }
                }
                if(c.semantic=="widths") {
                    auto widths=cloud.getSchema().getWidthsParam().getExpandedValue().getVals();
                    require(widths && widths->size()==c.count && c.width==1,"invalid Alembic widths");
                    if(c.count) std::memcpy(c.words.data(),widths->get(),4*c.count);
                }
            }
            extra=cloud.getSchema().getArbGeomParams();
        } else {
            abc::IPolyMesh mesh(archive.getTop(),name);
            auto sample=mesh.getSchema().getValue();
            pos=sample.getPositions();
            auto& ix=column(columns,"indices");
            auto indices=sample.getFaceIndices();
            require(indices && indices->size()==ix.words.size(),"invalid Alembic triangle index count");
            for(size_t i=0;i<sample.getFaceCounts()->size();++i) require((*sample.getFaceCounts())[i]==3,"expected triangles");
            if(!ix.words.empty()) std::memcpy(ix.words.data(),indices->get(),ix.words.size()*4);
            extra=mesh.getSchema().getArbGeomParams();
        }
        require(pos && pos->size()==position.count,"Alembic position count differs");
        for(size_t i=0;i<pos->size();++i) std::memcpy(&position.words[3*i],&(*pos)[i].x,12);
        for(auto& c:columns) {
            if (c.semantic=="POSITION" || c.semantic=="indices" || (points && (c.semantic=="ids" || c.semantic=="widths"))) continue;
            abc::IArrayProperty property(extra,c.semantic);
            abc::AbcA::ArraySamplePtr sample;
            property.get(sample);
            auto pod=c.scalar=="F32" ? Alembic::Util::kFloat32POD : c.scalar=="U32" ? Alembic::Util::kUint32POD : Alembic::Util::kInt32POD;
            require(sample && sample->size()==c.count && sample->getDataType()==abc::DataType(pod,uint8_t(c.width)),"Alembic attribute differs: "+c.semantic);
            if(c.count) std::memcpy(c.words.data(),sample->getData(),c.words.size()*4);
        }
    }
}

int main(int argc,char** argv) {
    try {
        require(argc==3 && (std::string(argv[1])=="encode" || std::string(argv[1])=="decode"),"expected encode|decode FILE_STEM");
#ifdef _WIN32
        _setmode(_fileno(stdin),_O_BINARY);
        _setmode(_fileno(stdout),_O_BINARY);
#endif
        bool encode=std::string(argv[1])=="encode";
        std::string line;
        require(bool(std::getline(std::cin,line)),"missing sample header");
        std::istringstream input(line);
        Tree header;
        boost::property_tree::read_json(input,header);
        std::vector<Column> columns;
        for(auto& entry:header.get_child("arrays")) {
            auto& a=entry.second;
            Column c{a.get<std::string>("semantic"),a.get<std::string>("scalar"),a.get<size_t>("components"),a.get<size_t>("count"),{}};
            require(c.width>0 && c.width<=16 && c.count<=UINT32_MAX && c.count<=SIZE_MAX/(c.width*4),"invalid array size");
            c.words.resize(c.count*c.width);
            if(encode && !c.words.empty()) require(bool(std::cin.read(reinterpret_cast<char*>(c.words.data()),c.words.size()*4)),"truncated array");
            columns.push_back(std::move(c));
        }
        auto& topology=header.get_child("topology");
        auto name=header.get<std::string>("name");
        auto time=header.get<double>("seconds");
        if(auto grid=topology.get_child_optional("Grid")) {
            require(columns.size()==1,"expected one grid array");
            grid_io(encode,argv[2],name,*grid,columns[0],time);
        } else {
            bool points=topology.data()=="Points";
            require(points || topology.data()=="Triangles","unknown topology");
            geometry_io(encode,argv[2],name,points,columns,time);
        }
        if(!encode) for(const auto& c:columns) if(!c.words.empty()) {
            require(bool(std::cout.write(reinterpret_cast<const char*>(c.words.data()),c.words.size()*4)),"writing decoded array");
        }
        return 0;
    } catch(const std::exception& e) {
        std::cerr<<"vork-take-io: "<<e.what()<<'\n';
        return 1;
    }
}
