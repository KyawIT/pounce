//! Works out what is typed, if it is a calculation: "2+3*4", "20% of 80", "5 ft 3 in to cm", "100 km/h in mph".

use crate::{
    rank::folded,
    units::{Dimension, Unit, by_symbol, unit_at},
};
use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    /// how the input was understood
    pub question: String,
    pub text: String,
    /// `text` without unit and thousands separators, to use elsewhere
    pub plain: String,
}

#[derive(Clone, Copy, Debug)]
struct Value {
    n: f64,
    /// that `n` counts
    unit: Option<&'static Unit>,
    percent: bool,
}

impl Value {
    fn plain(n: f64) -> Self {
        Self { n, unit: None, percent: false }
    }

    /// The number, when that is all it is.
    fn number(self) -> Option<f64> {
        self.unit.is_none().then_some(self.n)
    }
}

struct Parser<'a> {
    /// folded, so that offsets are the same as in what was typed
    s: &'a str,
    at: usize,
    comma: bool,
    /// numbers found
    numbers: Vec<(Range<usize>, f64)>,
    /// whether anything was done to them
    worked: bool,
}

const CONSTANTS: [(&str, f64); 4] = [("pi", std::f64::consts::PI), ("π", std::f64::consts::PI), ("tau", std::f64::consts::TAU), ("e", std::f64::consts::E)];

type Function = fn(f64) -> f64;

const FUNCTIONS: [(&str, Function); 19] = [
    ("sqrt", f64::sqrt),
    ("wurzel", f64::sqrt),
    ("√", f64::sqrt),
    ("cbrt", f64::cbrt),
    ("sin", f64::sin),
    ("cos", f64::cos),
    ("tan", f64::tan),
    ("asin", f64::asin),
    ("acos", f64::acos),
    ("atan", f64::atan),
    ("ln", f64::ln),
    ("log", f64::log10),
    ("log2", f64::log2),
    ("exp", f64::exp),
    ("abs", f64::abs),
    ("round", f64::round),
    ("runden", f64::round),
    ("floor", f64::floor),
    ("ceil", f64::ceil),
];

/// None unless `typed` is a calculation. `comma`: whether the user writes 1.234,5 rather than 1,234.5.
pub fn answer(typed: &str, comma: bool) -> Option<Answer> {
    let typed = typed.trim();
    if is_date(typed) {
        return None;
    }
    // while the next number is still to come, keep the result so far
    let so_far = typed.trim_end_matches(|c: char| "+-*/×÷·^(= ".contains(c));
    evaluate(typed, comma).or_else(|| evaluate(so_far, comma))
}

/// 2026-12-30 and the like, in which nobody wants to subtract.
fn is_date(s: &str) -> bool {
    let parts: Vec<&str> = s.split(['-', '/']).collect();
    let digits = |p: &&str, n: &[usize]| n.contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
    parts.len() == 3 && ((digits(&parts[0], &[4]) && digits(&parts[1], &[2]) && digits(&parts[2], &[1, 2])) || (digits(&parts[0], &[1, 2]) && digits(&parts[1], &[1, 2]) && digits(&parts[2], &[4])))
}

/// A number, or a calculation that gives one without a unit.
pub fn amount(typed: &str, comma: bool) -> Option<f64> {
    let s = folded(typed);
    let mut p = Parser { s: &s, at: 0, comma, numbers: vec![], worked: false };
    let n = p.sum()?.number()?;
    p.space();
    (p.at == s.len() && !p.numbers.is_empty() && n.is_finite()).then_some(n)
}

fn evaluate(typed: &str, comma: bool) -> Option<Answer> {
    let s = folded(typed);
    let mut p = Parser { s: &s, at: 0, comma, numbers: vec![], worked: false };
    let v = p.sum()?;
    let mut question_ends = typed.len();
    let target = p.target();
    p.space();
    if p.at < s.len() {
        return None;
    }
    let v = match (target, v.unit) {
        (Some(to), Some(from)) => {
            p.worked = true;
            Value { n: from.convert(v.n, to)?, unit: Some(to), percent: false }
        }
        (Some(_), None) => return None,
        // a measure on its own is shown in the unit people elsewhere would use
        (None, Some(from)) if !p.worked => {
            let to = by_symbol(from.other)?;
            p.worked = true;
            Value { n: from.convert(v.n, to)?, unit: Some(to), percent: false }
        }
        (None, _) => v,
    };
    if !p.worked || !v.n.is_finite() {
        return None;
    }
    let mut question = String::new();
    for (range, n) in p.numbers.iter().rev() {
        question = format!("{}{}{question}", format(*n, 15, comma, true), &typed[range.end..question_ends]);
        question_ends = range.start;
    }
    question.insert_str(0, &typed[..question_ends]);
    // a conversion is seldom more exact than its factors, and what is left of rounding should not show
    let digits = if v.unit.is_some() { 10 } else { 14 };
    let number = |grouped| format(v.n, digits, comma, grouped);
    let text = match v.unit {
        Some(u) if u.symbol == "°" => format!("{}°", number(true)),
        Some(u) => format!("{} {}", number(true), u.symbol),
        None => number(true),
    };
    Some(Answer { question, text, plain: number(false) })
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        &self.s[self.at..]
    }

    fn space(&mut self) {
        self.at = self.s.len() - self.rest().trim_start().len();
    }

    /// Goes past `what` if it comes next.
    fn eat(&mut self, what: &str) -> bool {
        self.space();
        let found = self.rest().starts_with(what);
        if found {
            self.at += what.len();
        }
        found
    }

    /// The same for a word, which must not be the beginning of a longer one.
    fn eat_word(&mut self, word: &str) -> bool {
        self.space();
        let found = self.rest().strip_prefix(word).is_some_and(|r| !r.starts_with(char::is_alphanumeric));
        if found {
            self.at += word.len();
        }
        found
    }

    fn unit(&mut self) -> Option<&'static Unit> {
        self.space();
        let (unit, len) = unit_at(self.rest())?;
        self.at += len;
        Some(unit)
    }

    /// "in cm" at the end, or just "cm".
    fn target(&mut self) -> Option<&'static Unit> {
        let start = self.at;
        for word in ["in", "to", "nach", "zu", "as", "als", "=", "->"] {
            if if word.starts_with(char::is_alphabetic) { self.eat_word(word) } else { self.eat(word) } {
                if let Some(u) = self.unit() {
                    return Some(u);
                }
                self.at = start; // "in" was the unit
            }
        }
        self.unit()
    }

    fn sum(&mut self) -> Option<Value> {
        let mut left = self.product()?;
        loop {
            let sign = if self.eat("+") {
                1.0
            } else if self.eat("-") && !self.rest().starts_with('>') || self.eat("−") {
                -1.0
            } else {
                // "->" belongs to the conversion
                if self.at > 0 && self.s[..self.at].ends_with('-') && self.rest().starts_with('>') {
                    self.at -= 1;
                }
                return Some(left);
            };
            let right = self.product()?;
            self.worked = true;
            left = if right.percent && !left.percent {
                // 100 + 20% is 120
                Value { n: left.n * (1.0 + sign * right.n), ..left }
            } else {
                add(left, right, sign)?
            };
        }
    }

    fn product(&mut self) -> Option<Value> {
        let mut left = self.sign()?;
        loop {
            let start = self.at;
            if (self.eat("*") && !self.rest().starts_with('*')) || self.eat("×") || self.eat("·") || self.eat_word("of") || self.eat_word("von") || self.times() {
                let right = self.sign()?;
                left = multiply(left, right)?;
            } else if self.eat("/") || self.eat("÷") {
                let right = self.sign()?;
                left = divide(left, right)?;
            } else if self.eat_word("mod") || self.remainder() {
                let right = self.sign()?;
                left = Value::plain(left.number()?.rem_euclid(right.number()?));
            } else {
                self.at = start;
                // 2(3+4), 2 pi
                self.space();
                let next = self.rest().starts_with('(') || CONSTANTS.iter().any(|(c, _)| starts_word(self.rest(), c)) || FUNCTIONS.iter().any(|(f, _)| starts_word(self.rest(), f));
                if !next || left.unit.is_some() {
                    self.at = start;
                    return Some(left);
                }
                let right = self.sign()?;
                left = multiply(left, right)?;
            }
            self.worked = true;
        }
    }

    /// An "x" between numbers.
    fn times(&mut self) -> bool {
        self.space();
        let found = self.rest().strip_prefix('x').is_some_and(|r| r.trim_start().starts_with(|c: char| c.is_ascii_digit() || c == '('));
        self.at += usize::from(found);
        found
    }

    /// A "%" with a number after it. Any other is a percent sign, which `postfix` has taken.
    fn remainder(&mut self) -> bool {
        self.eat("%")
    }

    fn sign(&mut self) -> Option<Value> {
        if self.eat("-") || self.eat("−") {
            let v = self.sign()?;
            return Some(Value { n: -v.n, ..v });
        }
        if self.eat("+") {
            return self.sign();
        }
        self.power()
    }

    fn power(&mut self) -> Option<Value> {
        let base = self.postfix()?;
        if self.eat("^") || self.eat("**") {
            let exponent = self.sign()?;
            self.worked = true;
            return Some(Value::plain(base.number()?.powf(exponent.number()?)));
        }
        Some(base)
    }

    fn postfix(&mut self) -> Option<Value> {
        let mut v = self.single()?;
        loop {
            self.space();
            if self.rest().starts_with('%') && !self.rest()[1..].trim_start().starts_with(|c: char| c.is_ascii_digit() || c == '(') {
                self.at += 1;
                v = Value { n: v.number()? / 100.0, unit: None, percent: true };
                self.worked = true;
            } else if self.eat("!") {
                v = Value::plain(factorial(v.number()?)?);
                self.worked = true;
            } else if let Some((n, len)) = [("²", 2), ("³", 3)].iter().find(|(c, _)| self.rest().starts_with(c)).map(|(c, n)| (*n, c.len())) {
                self.at += len;
                v = Value::plain(v.number()?.powi(n));
                self.worked = true;
            } else {
                break;
            }
        }
        if v.unit.is_none() && !v.percent {
            let start = self.at;
            v.unit = self.unit();
            if v.unit.is_none() {
                self.at = start;
            }
        }
        // 5 ft 3 in, 1 h 20 min
        while let Some(u) = v.unit.filter(|u| u.dimension != Dimension::Temperature) {
            let (start, count) = (self.at, self.numbers.len());
            self.space();
            let more = self.number().and_then(|n| Some((n, self.unit()?))).filter(|(_, next)| next.dimension == u.dimension && next.factor < u.factor);
            let Some((n, next)) = more else {
                self.at = start;
                self.numbers.truncate(count);
                break;
            };
            v.n += next.convert(n, u)?;
            self.worked = true;
        }
        Some(v)
    }

    fn single(&mut self) -> Option<Value> {
        self.space();
        if self.eat("(") {
            let v = self.sum()?;
            self.space();
            // one that is missing at the end is probably still to come
            return (self.eat(")") || self.rest().is_empty()).then_some(v);
        }
        if let Some(n) = self.number() {
            return Some(Value::plain(n));
        }
        if let Some((name, f)) = FUNCTIONS.iter().filter(|(f, _)| starts_word(self.rest(), f)).max_by_key(|(f, _)| f.len()) {
            self.at += name.len();
            let v = self.power()?;
            self.worked = true;
            let turning = matches!(v.unit, Some(u) if u.dimension == Dimension::Angle) && ["sin", "cos", "tan"].contains(name);
            let n = if turning { v.n * v.unit?.factor } else { v.number()? };
            let r = f(n);
            // sin(pi) is 0, and not 0.00000000000000012
            return Some(Value::plain(if r.abs() < 1e-15 && n.abs() > 1e-10 && name.len() == 3 { 0.0 } else { r }));
        }
        let (name, n) = CONSTANTS.iter().find(|(c, _)| starts_word(self.rest(), c))?;
        self.at += name.len();
        self.worked |= *name != "e"; // which is just a letter, too
        Some(Value::plain(*n))
    }

    /// Reads 1234.5, 1,234.5, 1.234,5 and 1.5e3.
    fn number(&mut self) -> Option<f64> {
        let rest = self.rest();
        let len = rest.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',')).unwrap_or(rest.len());
        let digits = &rest[..len];
        if !digits.bytes().any(|b| b.is_ascii_digit()) {
            return None;
        }
        let (own, foreign) = if self.comma { (',', '.') } else { ('.', ',') };
        // whether it is a number with this decimal point, and thousands set off properly if at all
        let fits = |point: char, separator: char| {
            let (int, fraction) = digits.split_once(point).unwrap_or((digits, ""));
            let mut groups = int.split(separator);
            let first = groups.next().unwrap_or("");
            let grouped = (1..=3).contains(&first.len()) && first != "0" && groups.all(|g| g.len() == 3);
            !int.contains(point) && !fraction.contains([point, separator]) && (grouped || !int.contains(separator))
        };
        // the way of the country goes first: 1.234 is over a thousand to those who write 1,5, but 1.5 is not
        let decimal = if fits(own, foreign) {
            own
        } else if fits(foreign, own) {
            foreign
        } else {
            return None;
        };
        let mut plain: String = digits.chars().filter(|c| c.is_ascii_digit() || *c == decimal).map(|c| if c == decimal { '.' } else { c }).collect();
        let mut end = len;
        // 1.5e3, but not "2 e" or "2em"
        if let Some(e) = rest[len..].strip_prefix('e') {
            let sign = usize::from(e.starts_with(['+', '-']));
            let count = e[sign..].bytes().take_while(u8::is_ascii_digit).count();
            if count > 0 && !e[sign + count..].starts_with(char::is_alphanumeric) {
                end += 1 + sign + count;
                plain += &rest[len..end];
            }
        }
        let n = plain.parse().ok()?;
        self.numbers.push((self.at..self.at + end, n));
        self.at += end;
        Some(n)
    }
}

/// Whether `s` begins with the name `word`. Names of letters must not go on; "sin2" is fine, "sinus" is not.
fn starts_word(s: &str, word: &str) -> bool {
    s.strip_prefix(word).is_some_and(|r| !word.starts_with(|c: char| c.is_ascii_alphabetic()) || !r.starts_with(char::is_alphabetic))
}

fn add(a: Value, b: Value, sign: f64) -> Option<Value> {
    let (right, unit) = match (a.unit, b.unit) {
        (None, None) => (b.n, None),
        // what 20 °C + 5 °C should be, nobody can tell
        (Some(x), Some(y)) if x.dimension != Dimension::Temperature => (y.convert(b.n, x)?, a.unit),
        _ => return None,
    };
    let n = a.n + sign * right;
    // 0.1 + 0.2 - 0.3 is 0; what is left is only rounding
    let noise = n.abs() < 1e-15 * a.n.abs().max(right.abs());
    Some(Value { n: if noise { 0.0 } else { n }, unit, percent: a.percent && b.percent })
}

fn multiply(a: Value, b: Value) -> Option<Value> {
    let unit = match (a.unit, b.unit) {
        (Some(_), Some(_)) => return None,
        (x, y) => x.or(y),
    };
    unit.is_none_or(|u| u.dimension != Dimension::Temperature).then_some(Value { n: a.n * b.n, unit, percent: false })
}

fn divide(a: Value, b: Value) -> Option<Value> {
    if a.unit.or(b.unit).is_some_and(|u| u.dimension == Dimension::Temperature) {
        return None;
    }
    match (a.unit, b.unit) {
        (Some(x), Some(y)) => Some(Value::plain(x.convert(a.n, y)? / b.n)),
        (None, Some(_)) => None,
        _ => Some(Value { n: a.n / b.n, unit: a.unit, percent: false }),
    }
}

fn factorial(n: f64) -> Option<f64> {
    ((0.0..=170.0).contains(&n) && n.fract() == 0.0).then(|| (1..=n as u32).map(f64::from).product())
}

/// Writes `n` with at most `digits` digits that count.
pub fn format(n: f64, digits: usize, comma: bool, grouped: bool) -> String {
    const EXACT: f64 = 9_007_199_254_740_992.0; // whole numbers up to here are held exactly
    let whole = n.fract() == 0.0 && n.abs() < EXACT;
    let rounded = if whole { n } else { format!("{:.*e}", digits - 1, n).parse().unwrap_or(n) };
    let (point, separator) = if comma { (",", '.') } else { (".", ',') };
    if rounded == 0.0 {
        return "0".into();
    }
    if !whole && !(1e-6..1e15).contains(&rounded.abs()) {
        let s = format!("{rounded:e}");
        let (mantissa, exponent) = s.split_once('e').unwrap_or((&s, "0"));
        let mantissa = mantissa.replace('.', point);
        return if grouped { format!("{mantissa} × 10^{exponent}") } else { format!("{mantissa}e{exponent}") };
    }
    let s = format!("{}", rounded.abs());
    let (int, fraction) = s.split_once('.').unwrap_or((&s, ""));
    let mut out = if rounded < 0.0 { "-".to_string() } else { String::new() };
    for (i, c) in int.chars().enumerate() {
        if grouped && i > 0 && (int.len() - i) % 3 == 0 {
            out.push(separator);
        }
        out.push(c);
    }
    if !fraction.is_empty() {
        out += point;
        out += fraction;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en(s: &str) -> String {
        answer(s, false).map_or("none".into(), |a| a.text)
    }

    fn de(s: &str) -> String {
        answer(s, true).map_or("none".into(), |a| a.text)
    }

    #[test]
    fn maths() {
        for (q, a) in [
            ("2+3*4", "14"), ("(2+3)*4", "20"), ("2 + 3 +", "5"), ("2*(3+4", "14"), ("10/4", "2.5"), ("7 - 10", "-3"), ("-2^2", "-4"), ("2^3^2", "512"), ("2**10", "1,024"), ("2^-1", "0.5"),
            ("0.1+0.2", "0.3"), ("0.1+0.2-0.3", "0"), ("1/3", "0.33333333333333"), ("2^64", "1.844674407371 × 10^19"), ("999999999999*9", "8,999,999,999,991"), ("5!", "120"), ("3!!", "720"),
            ("10 mod 3", "1"), ("10 % 3", "1"), ("-1 mod 3", "2"), ("3x4", "12"), ("3 x 4", "12"), ("6 ÷ 3 × 2", "4"), ("2(3+4)", "14"), ("2pi", "6.2831853071796"), ("pi", "3.1415926535898"), ("3²+4²", "25"),
            ("sqrt(16)", "4"), ("√9 + 1", "4"), ("sqrt 16 + 9", "13"), ("sin(pi)", "0"), ("sin(30°)", "0.5"), ("cos 60 deg", "0.5"), ("log(1000)", "3"), ("log2(8)", "3"), ("ln(e)", "1"), ("1.5e3*2", "3,000"), ("1/1000000000", "1 × 10^-9"),
        ] {
            assert_eq!(en(q), a, "{q}");
        }
    }

    #[test]
    fn percent() {
        for (q, a) in [("20% of 80", "16"), ("100 + 20%", "120"), ("100 - 20%", "80"), ("15%", "0.15"), ("50 * 10%", "5"), ("20% + 5%", "0.25"), ("80 kg + 10%", "88 kg"), ("100+20% ", "120")] {
            assert_eq!(en(q), a, "{q}");
        }
        assert_eq!(de("19% von 250"), "47,5");
    }

    #[test]
    fn units() {
        for (q, a) in [
            ("10 km in mi", "6.213711922 mi"), ("10 miles", "16.09344 km"), ("5 ft 3 in to cm", "160.02 cm"), ("5'3\" in cm", "160.02 cm"), ("10 in in cm", "25.4 cm"), ("10 in cm", "25.4 cm"), ("10 in", "25.4 cm"), ("1 m in in", "39.37007874 in"),
            ("20 c in f", "68 °F"), ("-40 °F to °C", "-40 °C"), ("0 K in °C", "-273.15 °C"), ("100 km/h in mph", "62.13711922 mph"), ("2 km + 300 m", "2.3 km"), ("(2+3) km in m", "5,000 m"), ("10 km / 4", "2.5 km"), ("10 km / 500 m", "20"),
            ("1 h 30 min in min", "90 min"), ("1 TB in GiB", "931.3225746 GiB"), ("100 mbit in mb", "12.5 MB"), ("180° in rad", "3.141592654 rad"), ("100 kw -> ps", "135.9621617 PS"), ("1 fl oz", "29.57352956 ml"), ("3 days in hours", "72 h"),
        ] {
            assert_eq!(en(q), a, "{q}");
        }
        assert_eq!(de("5 fuß 3 zoll in cm"), "160,02 cm");
        assert_eq!(de("1,5 Liter in ml"), "1.500 ml");
        assert_eq!(de("20 Grad in Fahrenheit"), "68 °F");
        for q in ["10 km in kg", "10 km + 3", "10 km * 2 km", "20 °C + 5 °C", "5 / 2 km", "3 in 4"] {
            assert_eq!(en(q), "none", "{q}");
        }
    }

    #[test]
    fn numbers_are_read_as_written_in_the_country() {
        assert_eq!(de("1.234,5 + 1"), "1.235,5");
        assert_eq!(de("1,5*2"), "3");
        assert_eq!(de("1.5*2"), "3");
        assert_eq!(de("1.000*2"), "2.000");
        assert_eq!(en("1.000*2"), "2");
        assert_eq!(en("1,000*2"), "2,000");
        assert_eq!(en("0,125*2"), "0.25");
        assert_eq!(de("1,234.5*1"), "1.234,5");
        assert_eq!(de("1.000.000*1"), "1.000.000");
        assert_eq!(en("1.2.3+1"), "none");
        let a = answer("1.000 * 1,5", true).unwrap();
        assert_eq!((a.question.as_str(), a.plain.as_str()), ("1.000 * 1,5", "1500"));
        assert_eq!(answer("1000*1.5", true).unwrap().question, "1.000*1,5");
        assert_eq!(answer("Ä 2+2", true), None);
    }

    #[test]
    fn ordinary_searches_are_no_calculations() {
        for q in ["", " ", "2026", "-5", "e", "report 2026", "report-2026", "2026-12-30", "30/12/2026", "sin", "in", "m", "c", "7z", "3d", "4k", "1/0", "sqrt(-1)", "0/0", "200!", "+", "((", "%", "a+b", "c++", "1.2.3", "x", "mp3", "co2", "log", "5 a", "12:30", "file (2)", "v1.5"] {
            assert_eq!(en(q), "none", "{q}");
            assert_eq!(de(q), "none", "{q}");
        }
    }

    /// Whatever is typed, nothing may crash.
    #[test]
    fn nonsense_is_survived() {
        let bits = ["1", "2.5", ",", ".", "+", "-", "*", "/", "^", "(", ")", "%", "!", " ", "in", "km", "°", "e", "pi", "sin", "√", "²", "x", "ß", "ft", "'", "->", "=", "of", "😀", "1e9", "999"];
        std::thread::scope(|threads| {
            for seed in 1..=4u32 {
                threads.spawn(move || {
                    let mut x = seed;
                    for _ in 0..50_000 {
                        let mut s = String::new();
                        for _ in 0..9 {
                            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                            s += bits[(x >> 16) as usize % bits.len()];
                        }
                        let _ = (answer(&s, true), answer(&s, false));
                    }
                });
            }
        });
        let _ = answer(&"(".repeat(200), true);
        let _ = answer(&"-".repeat(200), true);
    }
}
