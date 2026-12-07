//! Structural bounds for unsigned induction. The front end must prove that a
//! strict guard dominates every back edge and that the continuing block advances
//! the same value by a positive non-wrapping step. An early exit can only shorten the loop.
use naga::{BinaryOperator as Op, Block, Expression as E, Function, Handle, Literal, Module, Statement as S};

/// Upper bound for `i < end; i += stride` over any starting u32. At the
/// largest possible live value, the next increment still has to fit. The
/// bound covers dynamic descriptor ends as long as their maximum is known.
pub(crate) fn strict_unsigned_steps(max_end: u32, stride: u32) -> Option<u32> {
    if stride == 0 { return None; }
    if let Some(last) = max_end.checked_sub(1) {
        last.checked_add(stride)?;
    }
    Some(max_end.div_ceil(stride))
}

fn literal(module: &Module, function: &Function, value: Handle<E>) -> Option<u32> {
    match function.expressions[value] {
        E::Literal(Literal::U32(n)) => Some(n),
        E::Constant(c) => match module.global_expressions[module.constants[c].init] {
            E::Literal(Literal::U32(n)) => Some(n),
            _ => None,
        },
        _ => None,
    }
}

fn body_preserves_counter(body: &Block, function: &Function, variable: Handle<naga::LocalVariable>) -> bool {
    let counter_pointer = |p: Handle<E>| matches!(function.expressions[p], E::LocalVariable(var) if var == variable);
    body.iter().all(|statement| match statement {
        S::Store { pointer, .. } => !counter_pointer(*pointer),
        S::Call { arguments, .. } => !arguments.iter().copied().any(counter_pointer),
        S::Block(inner) => body_preserves_counter(inner, function, variable),
        S::If { accept, reject, .. } => body_preserves_counter(accept, function, variable)
            && body_preserves_counter(reject, function, variable),
        S::Switch { cases, .. } => cases.iter().all(|c| body_preserves_counter(&c.body, function, variable)),
        S::Loop { body, continuing, .. } => body_preserves_counter(body, function, variable)
            && body_preserves_counter(continuing, function, variable),
        S::Emit(_) | S::Break | S::Continue | S::Return { .. } => true,
        _ => false,
    })
}

/// Naga puts a for-loop increment in its continuing block. This also covers
/// continue inside a nested branch, which bypasses any increment in the body.
pub(crate) fn static_limit(module: &Module, function: &Function, body: &Block, continuing: &Block) -> Option<u32> {
    let mut update = continuing.iter().filter(|s| !matches!(s, S::Emit(_)));
    let S::Store { pointer, value } = update.next()? else { return None };
    if update.next().is_some() { return None; }
    let E::LocalVariable(variable) = function.expressions[*pointer] else { return None };
    if !matches!(module.types[function.local_variables[variable].ty].inner,
        naga::TypeInner::Scalar(naga::Scalar { kind: naga::ScalarKind::Uint, width: 4 })) { return None; }
    let E::Binary { op: Op::Add, left, right } = function.expressions[*value] else { return None };
    let counter = |arg| matches!(function.expressions[arg], E::Load { pointer } if matches!(function.expressions[pointer], E::LocalVariable(v) if v == variable));
    let stride = if counter(left) { literal(module, function, right)? }
        else if counter(right) { literal(module, function, left)? }
        else { return None; };
    let S::If { condition, accept, reject } = body.iter().find(|s| !matches!(s, S::Emit(_)))? else { return None };
    let E::Binary { op, left, right } = function.expressions[*condition] else { return None };
    if !counter(left) { return None; }
    let guard_exits = match op {
        Op::Less => matches!(&reject[..], [S::Break]),
        Op::GreaterEqual => matches!(&accept[..], [S::Break]),
        _ => false,
    };
    if !guard_exits || !body_preserves_counter(body, function, variable) { return None; }
    strict_unsigned_steps(literal(module, function, right)?, stride)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bound(source: &str) -> Option<u32> {
        let module = naga::front::wgsl::parse_str(source).unwrap();
        let function = module.functions.iter().last().unwrap().1;
        fn find(body: &Block) -> Option<(&Block, &Block)> {
            body.iter().find_map(|s| match s {
                S::Loop {body, continuing, ..} => Some((body, continuing)),
                S::Block(inner) => find(inner),
                _ => None,
            })
        }
        let (body, continuing) = find(&function.body).unwrap();
        static_limit(&module, function, body, continuing)
    }

    #[test]
    fn monotone_step_is_required_on_every_back_edge() {
        assert_eq!(bound("fn probe(x:u32) {for(var i=0u;i<8192u;i++) {if(i==x){break;} if(x==2u){continue;}}}"), Some(8192));
        assert_eq!(bound("fn probe(x:u32) {for(var i=0u;i<8u;) {if(x==2u){continue;} i++;}}"), None);
        assert_eq!(bound("fn probe(x:u32) {for(var i=0u;i<8u;i++) {if(i==x){i=0u;}}}"), None);
        assert_eq!(bound("fn probe() {for(var i=0u;i<=0xffffffffu;i++) {}}"), None);
        assert_eq!(bound("fn probe() {for(var i=0u;i<7u;i+=2u) {}}"), Some(4));
        assert_eq!(bound("fn probe() {for(var i=0u;i<0xffffffffu;i+=2u) {}}"), None);
    }
}
