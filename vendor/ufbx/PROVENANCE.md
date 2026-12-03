The C implementation and header are from [ufbx v0.20.0](https://github.com/ufbx/ufbx/tree/v0.20.0), used under the MIT option in LICENSE. The Rust sources are from [ufbx-rust db5988e](https://github.com/ufbx/ufbx-rust/tree/db5988ea040378bd9acb26b9f86faf35c17a4955), used under its MIT option. The corresponding C header differs only in the patch version and a comment. Cargo builds the reader from source on each supported target.

The generated MaterialMap binding uses u8 for value_components to match the vendored C header.
