# Building the take I/O helper

The Linux, Apple Silicon and Windows dependency manifests are in
[dependencies.json](dependencies.json). Build Alembic with `USE_HDF5=OFF`.
Install OpenVDB with its CMake find modules and matching NanoVDB headers. For a source checkout set `NANOVDB_INCLUDE_DIR` in CMake to the directory containing `nanovdb/NanoVDB.h`. With those prefixes available,
build the host executable from the repository root.

```sh
cmake -S tools/take-io -B build/take-io -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_PREFIX_PATH="$TAKE_DEPS" \
  -DCMAKE_MODULE_PATH="$TAKE_DEPS/lib/cmake/OpenVDB"
cmake --build build/take-io --config Release
cmake --install build/take-io --config Release --prefix "$TAKE_PREFIX"
```

Use the CMake module directory under `lib64` if the dependency install selected
that layout. The installed executable goes in `bin` and the upstream license
notices go in `share/vork-take-io`. Set `VORK_TAKE_IO` to its full path when
running an unpackaged engine. Retain the runtime libraries and their upstream
notices with any redistributed helper.
