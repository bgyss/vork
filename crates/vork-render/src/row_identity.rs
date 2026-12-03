//! Shared live-row correspondence for previous-pose sampling.
pub(crate) const HASH: &str = "fn row_hash(value:u32)->u32 {var x=value;x^=x>>16u;x*=0x7feb352du;x^=x>>15u;x*=0x846ca68bu;return x^(x>>16u);}\n";

// Entries store row + 1, leaving every u32 value available as an identity.
// A weak compare-exchange can fail spuriously even when the entry is empty.
pub(crate) fn claim(table: &str, base: u64, slots: u64, existing_id: &str, duplicate: &str) -> String {
    let mask = slots - 1;
    format!("var slot=row_hash(id)&{mask}u;
        for(var probe=0u;probe<{slots}u;) {{
            let claim=atomicCompareExchangeWeak(&{table}[{base}u+slot],0u,row+1u);
            if(claim.exchanged) {{break;}}
            if(claim.old_value==0u) {{continue;}}
            if({existing_id}==id) {{{duplicate} break;}}
            slot=(slot+1u)&{mask}u;probe++;
        }}")
}

pub(crate) fn lookup(table: &str, base: u64, slots: u64, existing_id: &str, found: &str) -> String {
    let mask = slots - 1;
    format!("var slot=row_hash(id)&{mask}u;
        for(var probe=0u;probe<{slots}u;probe++) {{
            let entry=atomicLoad(&{table}[{base}u+slot]);
            if(entry==0u) {{break;}}
            if({existing_id}==id) {{{found} break;}}
            slot=(slot+1u)&{mask}u;
        }}")
}
