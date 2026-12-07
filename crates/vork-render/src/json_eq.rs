/// Compare authored JSON decimals without rounding distinct inputs onto one float.
pub(crate) fn same_number(left: &serde_json::Number, right: &serde_json::Number) -> bool {
    if left == right { return true; }
    fn normalized(number: &serde_json::Number) -> (bool, String, num_bigint::BigInt) {
        let text = number.as_str();
        let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
        let unsigned = mantissa.trim_start_matches('-');
        let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        let digits = format!("{whole}{fraction}");
        let digits = digits.trim_start_matches('0');
        if digits.is_empty() { return (false, String::new(), 0.into()); }
        let significant = digits.trim_end_matches('0');
        let exponent = exponent.parse::<num_bigint::BigInt>().expect("JSON number exponent");
        (text.starts_with('-'), significant.to_owned(),
            exponent + (digits.len() - significant.len()) - fraction.len())
    }
    normalized(left) == normalized(right)
}

/// Compare an atomic edit-path value, including numbers inside rows and objects.
pub(crate) fn same_value(left: &serde_json::Value, right: &serde_json::Value) -> bool {
    use serde_json::Value;
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => same_number(a, b),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_value(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| same_value(v, w)))
        }
        _ => left == right,
    }
}
