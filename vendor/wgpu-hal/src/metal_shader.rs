//! Shared Metal argument-buffer assignment for the native and diagnostic backends.

use alloc::{borrow::ToOwned as _, format, string::String, vec::Vec};

pub(crate) fn place_immediates(size: u32, buffers: &mut u32) -> Option<u32> {
    if size == 0 {
        return None;
    }
    let slot = *buffers;
    *buffers += 1;
    Some(slot)
}

#[cfg_attr(not(metal), allow(dead_code))]
pub(crate) struct BindingSlots {
    pub(crate) buffer: u32,
    pub(crate) slots: [u8; 3],
}

pub(crate) fn place_binding(
    entry: &wgt::BindGroupLayoutEntry,
    stage: wgt::ShaderStages,
    buffers: &mut u32,
    arrays: &mut Vec<(u32, u32)>,
) -> Option<BindingSlots> {
    if !entry.visibility.contains(stage) {
        return None;
    }
    let buffer = *buffers;
    if let Some(count) = entry.count {
        arrays.push((buffer, count.get()));
    }
    let slots = entry.ty.metal_resource_slots(entry.count);
    *buffers += u32::from(slots[0]);
    Some(BindingSlots { buffer, slots })
}

/// Slang's single-field ParameterBlock tables have flexible resource tails.
/// Compile them at pipeline creation using the *declared* binding capacity,
/// never the device limit or the populated prefix. Fixed-size tables and data
/// buffers are not rewritten. Reject unfamiliar declarations rather than guess
/// an ABI. This accepts the pinned Slang form `Table constant* name [[buffer(N)]]`.
pub(crate) fn specialize_argument_arrays(source: &str, counts: &[(u32, u32)]) -> Result<String, String> {
    let mut edits = Vec::new();
    for (start, _) in source.match_indices("struct ") {
        let rest = &source[start + "struct ".len()..];
        let Some((head, rest)) = rest.split_once('{') else { continue };
        if head.contains(';') { continue; } // A forward declaration, not a definition.
        let Some((body, _)) = rest.split_once('}') else { continue };
        if !body.contains("[];") { continue; }
        let name = head.trim();
        let field = body.trim();
        if name.split_whitespace().count() != 1 || field.matches(';').count() != 1
            || !(field.starts_with("texture") || field.starts_with("depth")
                || field.starts_with("sampler ") || field.contains(" device*"))
        {
            return Err(format!("Unsupported flexible Metal argument table: {name}"));
        }
        let parameter = format!("{name} constant*");
        let mut capacity = None;
        for tail in source.split(&parameter).skip(1) {
            // A helper's table pointer has no buffer attribute. Only an entry
            // point's physical slot connects this declaration to the layout.
            let tail = tail.trim_start();
            let Some((_, after_name)) = tail.split_once(char::is_whitespace) else { continue };
            let Some(slot) = after_name.trim_start().strip_prefix("[[buffer(") else { continue };
            let slot: u32 = slot.split_once(")]]").ok_or("Malformed Metal buffer attribute")?.0
                .parse().map_err(|_| "Malformed Metal buffer slot")?;
            let count = counts.iter().find(|&&(index, _)| index == slot)
                .ok_or_else(|| format!("Flexible Metal table {name} at buffer {slot} has no binding-array capacity"))?.1;
            if count == 0 || capacity.is_some_and(|previous| previous != count) {
                return Err(format!("Conflicting Metal argument capacities for {name}"));
            }
            capacity = Some(count);
        }
        let count = capacity.ok_or_else(|| format!("Flexible Metal table {name} has no bound entry parameter"))?;
        let offset = source.len() - rest.len() + body.find("[];").unwrap();
        edits.push((offset, count));
    }
    let mut output = source.to_owned();
    for (offset, count) in edits.into_iter().rev() {
        output.replace_range(offset..offset + 2, &format!("[{count}]"));
    }
    if output.contains("[];") {
        return Err("Unresolved flexible Metal array declaration".into());
    }
    Ok(output)
}
