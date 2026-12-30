//! Converts currencies, with rates of the European Central Bank: "20 usd in eur", "€15", "3*4 dollar".

use crate::calc::{self, Answer};
use pounce_index::index::fold;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

/// Code, then names in lower case.
const NAMES: [(&str, &str); 29] = [
    ("EUR", "€,euro,euros"),
    ("USD", "$,us$,dollar,dollars,us-dollar,us dollar"),
    ("GBP", "£,pfund sterling,britische pfund,pound sterling,pounds sterling,british pounds"),
    ("CHF", "sfr,franken,schweizer franken,swiss francs,francs"),
    ("JPY", "¥,yen"),
    ("CNY", "yuan,renminbi,rmb"),
    ("CAD", "kanadische dollar,canadian dollars"),
    ("AUD", "australische dollar,australian dollars"),
    ("NZD", "neuseeland-dollar,new zealand dollars"),
    ("SEK", "schwedische kronen,swedish kronor"),
    ("NOK", "norwegische kronen,norwegian kroner"),
    ("DKK", "dänische kronen,danish kroner"),
    ("ISK", "isländische kronen"),
    ("CZK", "tschechische kronen,czech koruna"),
    ("PLN", "zł,zloty,złoty"),
    ("HUF", "forint"),
    ("RON", "lei"),
    ("TRY", "₺,lira,türkische lira,turkish lira"),
    ("INR", "₹,rupien,rupees"),
    ("KRW", "₩,won"),
    ("ILS", "₪,schekel,shekel"),
    ("BRL", "r$,real,reais"),
    ("MXN", "mexikanische peso,mexican pesos"),
    ("ZAR", "rand"),
    ("THB", "฿,baht"),
    ("SGD", "singapur-dollar,singapore dollars"),
    ("HKD", "hongkong-dollar,hong kong dollars"),
    ("PHP", ""),
    ("IDR", "rupiah"),
];
/// The bank sets new ones once on every working day.
const FRESH: Duration = Duration::from_secs(6 * 3600);

/// What one euro costs.
#[derive(Clone, Debug, PartialEq)]
pub struct Rates {
    pub date: String,
    per_euro: HashMap<String, f64>,
}

impl Rates {
    pub fn read(v: &Value) -> Option<Self> {
        let mut per_euro: HashMap<String, f64> = v["rates"].as_object()?.iter().filter_map(|(k, v)| Some((k.clone(), v.as_f64().filter(|n| *n > 0.0)?))).collect();
        if per_euro.is_empty() {
            return None;
        }
        per_euro.insert("EUR".into(), 1.0);
        Some(Self { date: v["date"].as_str()?.into(), per_euro })
    }

    pub fn load(file: &Path) -> Option<Self> {
        Self::read(&serde_json::from_slice(&fs::read(file).ok()?).ok()?)
    }

    pub fn save(&self, file: &Path) {
        let _ = file.parent().map(fs::create_dir_all);
        let _ = fs::write(file, json!({ "date": self.date, "rates": self.per_euro }).to_string());
    }

    pub fn are_fresh(file: &Path) -> bool {
        fs::metadata(file).and_then(|m| m.modified()).is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or_default() < FRESH)
    }
}

/// The currency at the end of `s`, and what is before it.
fn at_end(s: &str) -> Option<(&'static str, &str)> {
    let s = s.trim_end();
    let names = |(code, names): &'static (&str, &str)| names.split(',').map(String::from).chain([code.to_lowercase()]).filter(|n| !n.is_empty()).map(move |n| (*code, n)).collect::<Vec<_>>();
    NAMES
        .iter()
        .flat_map(names)
        .filter_map(|(code, name)| {
            let before = s.strip_suffix(name.as_str())?;
            // not the end of a longer word
            let whole = !name.starts_with(char::is_alphabetic) || !before.ends_with(char::is_alphabetic);
            whole.then_some((code, before, name.len()))
        })
        .max_by_key(|(_, _, len)| *len)
        .map(|(code, before, _)| (code, before))
}

/// None unless `typed` is about money. `own` is the currency used here.
pub fn answer(typed: &str, rates: &Rates, own: &str, comma: bool, german: bool) -> Option<Answer> {
    let s: String = typed.trim().chars().map(fold).collect();
    let (last, before) = at_end(&s).map_or((None, s.as_str()), |(c, b)| (Some(c), b));
    // "in eur" with an amount before it, or only the amount
    let left = before.trim_end();
    let without_word = ["in", "to", "nach", "zu", "=", "->"].iter().find_map(|w| left.strip_suffix(w).filter(|l| w.starts_with(['=', '-']) || l.ends_with([' ', '€', '$', '£', '¥'])));
    let (amount, from, to) = match (last, without_word, at_end(left)) {
        (Some(to), Some(l), _) if at_end(l).is_some() => at_end(l).map(|(from, a)| (a, from, Some(to)))?,
        (Some(to), Some(l), _) => leading(l).map(|(from, a)| (a, from, Some(to)))?,
        (Some(to), None, Some((from, a))) if !a.trim().is_empty() => (a, from, Some(to)),
        (Some(from), None, _) => (before, from, None),
        (None, ..) => leading(&s).map(|(from, a)| (a, from, None))?,
    };
    let amount = calc::amount(amount, comma)?;
    let to = to.unwrap_or(if from != own && rates.per_euro.contains_key(own) { own } else if from == "USD" { "EUR" } else { "USD" });
    let n = amount * rates.per_euro.get(to)? / rates.per_euro.get(from)?;
    if from == to || !n.is_finite() {
        return None;
    }
    // small sums need more places
    let places = if n.abs() >= 0.1 || n == 0.0 { 100.0 } else { 1_000_000.0 };
    let n = (n * places).round() / places;
    let show = |n: f64, grouped| calc::format(n, 15, comma, grouped);
    Some(Answer { question: format!("{} {from}, {} {}", show(amount, true), if german { "EZB" } else { "ECB" }, rates.date), text: format!("{} {to}", show(n, true)), plain: show(n, false) })
}

/// A sign before the amount: "€15".
fn leading(s: &str) -> Option<(&'static str, &str)> {
    let s = s.trim_start();
    [("USD", "us$"), ("USD", "$"), ("EUR", "€"), ("GBP", "£"), ("JPY", "¥"), ("INR", "₹")].iter().find_map(|(c, sign)| Some((*c, s.strip_prefix(sign)?)))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn rates() -> Rates {
        Rates::read(&json!({ "date": "2026-12-29", "rates": { "USD": 1.25, "GBP": 0.8, "JPY": 160.0, "IDR": 20000 } })).unwrap()
    }

    #[test]
    fn money_is_understood_and_other_things_are_left_alone() {
        let a = |q: &str| answer(q, &rates(), "EUR", true, true).map(|a| a.text);
        for (q, want) in [
            ("10 usd in eur", "8 EUR"),
            ("10 USD", "8 EUR"),
            ("$10", "8 EUR"),
            ("$10 in gbp", "6,4 GBP"),
            ("10€", "12,5 USD"),
            ("€ 1.000,50 in Dollar", "1.250,63 USD"),
            ("2*5 euro nach £", "8 GBP"),
            ("10 eur usd", "12,5 USD"),
            ("10 eur = usd", "12,5 USD"),
            ("1 idr", "0,00005 EUR"),
            ("5 pfund sterling", "6,25 EUR"),
        ] {
            assert_eq!(a(q).as_deref(), Some(want), "{q}");
        }
        for q in ["euro", "10", "eur usd", "10 zar", "10 neuro", "10 eur in eur", "brand 10 usd", "", "in eur", "10 kg", "dollar in euro"] {
            assert_eq!(a(q), None, "{q}");
        }
        let a = answer("1500.5 usd", &rates(), "EUR", false, false).unwrap();
        assert_eq!((a.text.as_str(), a.plain.as_str(), a.question.as_str()), ("1,200.4 EUR", "1200.4", "1,500.5 USD, ECB 2026-12-29"));
    }

    #[test]
    fn rates_are_kept() {
        let file = std::env::temp_dir().join(format!("test-pounce-rates-{}.json", std::process::id()));
        assert!(!Rates::are_fresh(&file) && Rates::load(&file).is_none());
        rates().save(&file);
        assert!(Rates::are_fresh(&file));
        assert_eq!(Rates::load(&file), Some(rates()));
        fs::remove_file(&file).unwrap();
    }
}
