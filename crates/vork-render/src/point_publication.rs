//! Raster views of compact point publications. The source point/shape domains
//! remain distinct; virtual vertex indices preserve authored primitive order.
use crate::*;

/// Indirect draws of take point rows: one `DrawIndirectArgs` per object, then
/// one camera-instance word per object. Every draw has first instance zero, so
/// adapters without indirect first-instance support draw only live rows too;
/// its instance stream starts at its object's word, `object + 1`, the camera
/// stream's mapped-object convention. The gather writes each vertex count.
pub(crate) struct PointDraws;
impl PointDraws {
    const COMMAND: u64 = std::mem::size_of::<wgpu::util::DrawIndirectArgs>() as u64;
    pub(crate) fn command(object: u32) -> u64 { u64::from(object) * Self::COMMAND }
    fn vertex_count(object: u32) -> u64 {
        Self::command(object) + std::mem::offset_of!(wgpu::util::DrawIndirectArgs, vertex_count) as u64
    }
    pub(crate) fn instance_stream(objects: usize, object: u32) -> u64 {
        objects as u64 * Self::COMMAND + u64::from(object) * 4
    }
    fn words(vertex_counts: Vec<u32>) -> Vec<u32> {
        let objects = vertex_counts.len();
        let mut words: Vec<u32> = vertex_counts.into_iter().flat_map(|count| [count, 1, 0, 0]).collect();
        words.extend(1..=objects as u32);
        words
    }
}

pub(crate) struct Frame {
    pub buffer: wgpu::Buffer,
    pub commands: Option<wgpu::Buffer>,
    copies: Vec<(wgpu::Buffer,u64,u64,u64)>,
    counts: Vec<(wgpu::Buffer,u64,u64,u64)>,
}

#[derive(Default)]
struct Layout {
    bytes: u64,
    headers: Vec<(u32, [u32; 6])>,
}
impl Layout {
    fn reserve(&mut self, size: u64) -> Result<u32> {
        debug_assert_eq!(size % 4, 0);
        let offset = u32::try_from(self.bytes / 4).context("compact point raster publication offset overflow")?;
        self.bytes = self.bytes.checked_add(size).context("compact point raster publication size overflow")?;
        Ok(offset)
    }

    fn header(&mut self) -> Result<u32> {
        let offset = self.reserve(size_of::<[u32; 6]>() as u64)?;
        ensure!(offset < 1 << 31, "compact point raster publication header exceeds the 31-bit offset range");
        Ok(offset)
    }

    fn admit(&self, limits: &wgpu::Limits) -> Result<()> {
        gpu_memory::storage_binding(limits, "compact point raster publication", self.bytes, "reduce the point pool size")
    }
}

impl Frame {
    pub(crate) fn new(r:&Renderer,s:&InstalledScene,geometry:&[Option<EvaluatedGeometry>])->Result<Self> {
        let active=s.draws.iter().any(|d|d.curves.is_some() && d.rasterized()) || s.draws.iter().zip(geometry).any(|(draw,g)|draw.procedural_points.is_none() && g.as_ref().is_some_and(|g|g.point_domain.is_some()));
        if !active {return Ok(Self {buffer:init(&r.device,"no compact points",&[0;4],wgpu::BufferUsages::STORAGE),commands:None,copies:Vec::new(),counts:Vec::new()});}
        let mut words=vec![0u32;1+s.objects.len()];words[0]=s.objects.len().try_into()?;
        let mut layout = Layout::default();
        layout.reserve(words.len() as u64 * 4)?;
        let mut initial=Vec::new();let mut copies=Vec::new();
        let mut curve_headers=std::collections::HashMap::new();
        let mut commands = false;
        let mut vertex_counts = vec![0; s.objects.len()];
        let mut counts = Vec::new();
        for (draw,geometry) in s.draws.iter().zip(geometry) {
            if let Some(shape)=draw.curves.as_ref().filter(|_|draw.rasterized()) {
                let pose=geometry.as_ref();
                let identity=(std::sync::Arc::as_ptr(shape),pose.map(|g|g.output.buffer.clone()));
                let header=if let Some(&existing)=curve_headers.get(&identity) {existing} else {
                    let header=layout.header()?;
                    let mut append=|source:&wgpu::Buffer,updates:bool|->Result<u32> {
                        let offset=layout.reserve(source.size())?;
                        let copy=(source.clone(),0,u64::from(offset)*4,source.size());
                        if updates {copies.push(copy);} else {initial.push(copy);}
                        Ok(offset)
                    };
                    let map=append(&shape.source,false)?;
                    let rest=append(&shape.controls,false)?;
                    let controls=if let Some(g)=pose {append(&g.output.buffer,true)?} else {rest};
                    let attrs=if let Some(g)=pose {append(g.attributes.as_ref().context("curve attributes")?,true)?}
                        else {append(&draw.attributes,false)?};
                    let history=if let Some(g)=pose {append(&g.previous_output.buffer,true)?} else {0};
                    layout.headers.push((header, [controls,map,attrs,draw.curve_attribute_stride,history,rest]));
                    curve_headers.insert(identity,header);
                    header
                };
                for object in draw.instances.clone() {words[object as usize+1]=header | (1<<31);}
                continue;
            }
            if draw.procedural_points.is_some() {continue;}
            let Some(geometry)=geometry else {continue};
            let Some((capacity,_))=geometry.point_domain else {continue};
            let attributes=geometry.attributes.as_ref().context("compact point attributes")?;
            let header=layout.header()?;
            let position=layout.reserve(geometry.output.size)?;
            initial.push((geometry.output.buffer.clone(),geometry.output.offset,u64::from(position)*4,geometry.output.size));
            copies.push((geometry.output.buffer.clone(),geometry.output.offset+8,u64::from(position)*4+8,u64::from(capacity)*40));
            let attribute=layout.reserve(attributes.size())?;
            copies.push((attributes.clone(),0,u64::from(attribute)*4,attributes.size()));
            let history=layout.reserve(geometry.previous_output.size)?;
            copies.push((geometry.previous_output.buffer.clone(),geometry.previous_output.offset,u64::from(history)*4,geometry.previous_output.size));
            let (connectivity, shape_indices) = if draw.pulled_points {
                let size = draw.indices.size();
                let offset = layout.reserve(size)?;
                initial.push((draw.indices.clone(), 0, u64::from(offset) * 4, size));
                commands = true;
                for object in draw.instances.clone() {
                    if draw.computed {
                        let bounds = geometry.gpu_bounds.as_ref().context("computed point count")?;
                        counts.push((bounds.clone(), crate::computed_geometry::Bounds::byte(crate::computed_geometry::Bounds::POINT_VERTICES),
                            PointDraws::vertex_count(object), 4));
                    } else {
                        vertex_counts[object as usize] = draw.count;
                    }
                }
                (offset, u32::try_from(size / 4)?)
            } else { (0, 0) };
            layout.headers.push((header, [
                position, attribute, history, (draw.layout.attribute_stride()/4) as u32, connectivity, shape_indices,
            ]));
            for object in draw.instances.clone() {words[object as usize+1]=header;}
        }
        layout.admit(&r.device.limits())?;
        let buffer = gpu_memory::buffer(&r.device, &wgpu::BufferDescriptor {
            label: Some("compact point raster publication"),
            size: layout.bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        r.queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&words));
        for (offset, header) in layout.headers {
            r.queue.write_buffer(&buffer, u64::from(offset) * 4, bytemuck::bytes_of(&header));
        }
        let mut encoder=r.device.create_command_encoder(&Default::default());
        for (source,offset,destination,size) in initial {encoder.copy_buffer_to_buffer(&source,offset,&buffer,destination,size);}
        crate::command_finish::Segments::submit(&r.queue,encoder);
        let commands = commands.then(|| init(&r.device, "compact point draws", bytemuck::cast_slice(&PointDraws::words(vertex_counts)),
            wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC));
        Ok(Self {buffer,commands,copies,counts})
    }
    pub(crate) fn encode(&self,encoder:&mut wgpu::CommandEncoder) {
        for (source,offset,destination,size) in &self.copies {encoder.copy_buffer_to_buffer(source,*offset,&self.buffer,*destination,*size);}
        if let Some(commands) = &self.commands {
            for (source, offset, destination, size) in &self.counts {
                encoder.copy_buffer_to_buffer(source, *offset, commands, *destination, *size);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_counts_all_point_payloads_without_host_storage() -> Result<()> {
        let mut layout = Layout::default();
        layout.reserve(5 * 4)?;
        for _ in 0..4 {
            let header = layout.header()?;
            let position = layout.reserve(40_000_008)?;
            let attributes = layout.reserve(16_000_000)?;
            let history = layout.reserve(80_000_000)?;
            layout.headers.push((header, [position, attributes, history, 4, 0, 0]));
        }
        let limits = wgpu::Limits {
            max_storage_buffer_binding_size: 256 << 20,
            max_buffer_size: 1 << 30,
            ..Default::default()
        };
        let error = layout.admit(&limits).unwrap_err().to_string();
        assert!(error.contains("544000148 bytes in one storage binding"), "{error}");
        assert_eq!(layout.headers[0], (5, [11, 10_000_013, 14_000_013, 4, 0, 0]));
        assert_eq!(layout.headers.len(), 4);
        Ok(())
    }
}
