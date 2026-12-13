//! A payload written as JSON exactly as ECMAScript's `JSON.stringify` writes it, as the kit's
//! `docs/vectors/layer/host.md` specifies for what a listener hears: no space anywhere, a record's members in the order
//! the tree holds them, a number as `Number.prototype.toString` writes it, and a text with only what JSON requires
//! escaped.

use weivel_rust::host::Tree;

/// The payload as `JSON.stringify` writes it.
pub fn payload_json(payload: &Tree) -> String {
    let mut written = String::new();
    write_value(payload, &mut written);
    written
}

fn write_value(value: &Tree, written: &mut String) {
    match value {
        Tree::Null | Tree::Definition(_) => written.push_str("null"),
        Tree::Boolean(flag) => written.push_str(if *flag { "true" } else { "false" }),
        Tree::Number(number) => written.push_str(&ecmascript_number(*number)),
        Tree::Text(text) => write_text(text, written),
        Tree::List(items) => {
            written.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    written.push(',');
                }
                write_value(item, written);
            }
            written.push(']');
        }
        Tree::Record(members) => {
            written.push('{');
            for (index, (key, member)) in members.iter().enumerate() {
                if index > 0 {
                    written.push(',');
                }
                write_text(key, written);
                written.push(':');
                write_value(member, written);
            }
            written.push('}');
        }
    }
}

fn write_text(text: &str, written: &mut String) {
    written.push('"');
    for character in text.chars() {
        match character {
            '"' => written.push_str("\\\""),
            '\\' => written.push_str("\\\\"),
            '\u{8}' => written.push_str("\\b"),
            '\u{c}' => written.push_str("\\f"),
            '\n' => written.push_str("\\n"),
            '\r' => written.push_str("\\r"),
            '\t' => written.push_str("\\t"),
            control if u32::from(control) < 0x20 => {
                written.push_str(&format!("\\u{:04x}", u32::from(control)));
            }
            other => written.push(other),
        }
    }
    written.push('"');
}

/// A finite number as `Number.prototype.toString` writes it: the shortest digits that read back, plain between 1e-7
/// and 1e21, and `d.ddde+n` outside it; negative zero is `0`.
fn ecmascript_number(number: f64) -> String {
    if number == 0.0 {
        return "0".to_owned();
    }
    if number < 0.0 {
        return format!("-{}", ecmascript_number(-number));
    }
    let scientific = format!("{number:e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let point = exponent.parse::<i32>().unwrap_or(0) + 1;
    let count = digits.len() as i32;
    if count <= point && point <= 21 {
        format!("{digits}{}", "0".repeat((point - count) as usize))
    } else if 0 < point && point <= 21 {
        let (whole, fraction) = digits.split_at(point as usize);
        format!("{whole}.{fraction}")
    } else if -6 < point && point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else {
        let (first, rest) = digits.split_at(1);
        let fraction = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let sign = if point > 0 { '+' } else { '-' };
        format!("{first}{fraction}e{sign}{}", (point - 1).abs())
    }
}
