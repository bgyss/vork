use serde_json::{Value, json};
#[derive(Default)]
pub(super) struct Geometry {
    pub(super) bytes: Vec<u8>,
    pub(super) skins: Vec<Value>,
    pub(super) views: Vec<Value>,
    pub(super) accessors: Vec<Value>,
    pub(super) meshes: Vec<Value>,
}

impl Geometry {
    /// Unsigned 16-bit joint indices, four per vertex (glTF JOINTS_n).
    pub(super) fn joints(&mut self, values: &[[u16; 4]]) -> usize {
        let offset = self.bytes.len();
        for joint in values.iter().flatten() {
            self.bytes.extend(joint.to_le_bytes());
        }
        self.views
            .push(json!({"buffer":0,"byteOffset":offset,"byteLength":self.bytes.len()-offset}));
        self.accessors.push(json!({"bufferView":self.views.len()-1,"componentType":5123,"type":"VEC4","count":values.len()}));
        self.accessors.len() - 1
    }

    pub(super) fn indices(&mut self, indices: &[u32]) -> usize {
        let offset = self.bytes.len();
        for index in indices {
            self.bytes.extend(index.to_le_bytes());
        }
        self.accessors.push(json!({
            "bufferView": self.views.len(),
            "componentType": 5125,
            "type": "SCALAR",
            "count": indices.len(),
        }));
        self.views.push(json!({
            "buffer": 0,
            "byteOffset": offset,
            "byteLength": self.bytes.len() - offset,
        }));
        self.accessors.len() - 1
    }

    pub(super) fn attribute<const N: usize>(
        &mut self,
        values: &[[f32; N]],
        kind: &str,
        bounds: bool,
    ) -> usize {
        let offset = self.bytes.len();
        let mut lo = [f32::INFINITY; N];
        let mut hi = [f32::NEG_INFINITY; N];
        for value in values {
            for (i, &f) in value.iter().enumerate() {
                self.bytes.extend(f.to_le_bytes());
                lo[i] = lo[i].min(f);
                hi[i] = hi[i].max(f);
            }
        }
        let mut accessor = json!({"bufferView":self.views.len(),"componentType":5126,"type":kind,"count":values.len()});
        if bounds {
            accessor["min"] = json!(lo.as_slice());
            accessor["max"] = json!(hi.as_slice());
        }
        self.views
            .push(json!({"buffer":0,"byteOffset":offset,"byteLength":self.bytes.len()-offset}));
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }
}
