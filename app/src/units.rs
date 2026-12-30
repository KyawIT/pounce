//! Units of measurement.

use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dimension {
    Length,
    Area,
    Volume,
    Mass,
    Speed,
    Time,
    Temperature,
    Data,
    Energy,
    Power,
    Pressure,
    Angle,
}

#[derive(Debug)]
pub struct Unit {
    pub dimension: Dimension,
    /// on show; also the first of the names
    pub symbol: &'static str,
    /// further names, in lower case, separated by commas
    names: &'static str,
    /// one of these in the basic unit of its dimension
    pub factor: f64,
    /// where its zero is, in the basic unit
    pub zero: f64,
    /// what to turn it into when nothing else is asked for; empty for nothing
    pub other: &'static str,
}

use Dimension::*;

const fn unit(dimension: Dimension, symbol: &'static str, names: &'static str, factor: f64, other: &'static str) -> Unit {
    Unit { dimension, symbol, names, factor, zero: 0.0, other }
}

const FOOT: f64 = 0.3048;
const POUND: f64 = 0.453_592_37;
const GALLON: f64 = 3.785_411_784;
const HOUR: f64 = 3600.0;

pub const UNITS: &[Unit] = &[
    unit(Length, "mm", "millimeter,millimeters,millimetre,millimetres", 0.001, "in"),
    unit(Length, "cm", "zentimeter,centimeter,centimeters,centimetre,centimetres", 0.01, "in"),
    unit(Length, "dm", "dezimeter,decimeter,decimetre", 0.1, ""),
    unit(Length, "m", "meter,meters,metern,metre,metres", 1.0, "ft"),
    unit(Length, "km", "kilometer,kilometers,kilometern,kilometre,kilometres", 1000.0, "mi"),
    unit(Length, "µm", "μm,um,mikrometer,micrometer,micrometre,micron", 1e-6, ""),
    unit(Length, "nm", "nanometer,nanometre", 1e-9, ""),
    unit(Length, "in", "inch,inches,zoll,\"", FOOT / 12.0, "cm"),
    unit(Length, "ft", "foot,feet,fuß,fuss,'", FOOT, "m"),
    unit(Length, "yd", "yard,yards", 3.0 * FOOT, "m"),
    unit(Length, "mi", "mile,miles,meile,meilen", 5280.0 * FOOT, "km"),
    unit(Length, "sm", "nmi,nautical mile,nautical miles,seemeile,seemeilen", 1852.0, "km"),
    unit(Length, "ly", "lj,light year,light years,lichtjahr,lichtjahre", 9_460_730_472_580_800.0, "km"),
    unit(Area, "mm²", "mm2", 1e-6, ""),
    unit(Area, "cm²", "cm2,qcm", 1e-4, ""),
    unit(Area, "m²", "m2,qm,sqm,quadratmeter,square meters,square metres", 1.0, "ft²"),
    unit(Area, "km²", "km2,qkm,quadratkilometer", 1e6, "mi²"),
    unit(Area, "ha", "hektar,hectare,hectares", 1e4, "ac"),
    unit(Area, "ft²", "ft2,sqft,sq ft,square feet,quadratfuß", FOOT * FOOT, "m²"),
    unit(Area, "ac", "acre,acres", 4_046.856_422_4, "ha"),
    unit(Area, "mi²", "mi2,sq mi,square miles", 5280.0 * 5280.0 * FOOT * FOOT, "km²"),
    unit(Volume, "l", "liter,liters,litern,litre,litres", 1.0, "gal"),
    unit(Volume, "ml", "milliliter,milliliters,millilitre,cm³,cm3", 0.001, "fl oz"),
    unit(Volume, "cl", "zentiliter,centiliter,centilitre", 0.01, ""),
    unit(Volume, "dl", "deziliter,deciliter,decilitre", 0.1, ""),
    unit(Volume, "m³", "m3,kubikmeter,cubic meters,cubic metres", 1000.0, ""),
    unit(Volume, "gal", "gallon,gallons,gallone,gallonen", GALLON, "l"),
    unit(Volume, "pt", "pint,pints", GALLON / 8.0, "ml"),
    unit(Volume, "cup", "cups", GALLON / 16.0, "ml"),
    unit(Volume, "fl oz", "floz,fluid ounce,fluid ounces", GALLON / 128.0, "ml"),
    unit(Volume, "tbsp", "tablespoon,tablespoons,el,esslöffel", GALLON / 256.0, "ml"),
    unit(Volume, "tsp", "teaspoon,teaspoons,tl,teelöffel", GALLON / 768.0, "ml"),
    unit(Mass, "mg", "milligramm,milligram,milligrams", 1e-6, ""),
    unit(Mass, "g", "gramm,gram,grams", 0.001, "oz"),
    unit(Mass, "kg", "kilo,kilos,kilogramm,kilogram,kilograms", 1.0, "lb"),
    unit(Mass, "t", "tonne,tonnen,tonnes", 1000.0, "lb"),
    unit(Mass, "oz", "ounce,ounces,unze,unzen", POUND / 16.0, "g"),
    unit(Mass, "lb", "lbs,pound,pounds", POUND, "kg"),
    unit(Mass, "st", "stone,stones", 14.0 * POUND, "kg"),
    unit(Speed, "km/h", "kmh,kph,kilometer pro stunde", 1.0 / 3.6, "mph"),
    unit(Speed, "m/s", "meter pro sekunde", 1.0, "km/h"),
    unit(Speed, "mph", "mi/h,meilen pro stunde,miles per hour", 5280.0 * FOOT / HOUR, "km/h"),
    unit(Speed, "kn", "knoten,knot,knots,kt", 1852.0 / HOUR, "km/h"),
    unit(Time, "ms", "millisekunde,millisekunden,millisecond,milliseconds", 0.001, ""),
    unit(Time, "s", "sek,sec,sekunde,sekunden,second,seconds", 1.0, ""),
    unit(Time, "min", "minute,minuten,minutes", 60.0, ""),
    unit(Time, "h", "std,stunde,stunden,hour,hours", HOUR, ""),
    unit(Time, "d", "tag,tage,tagen,day,days", 24.0 * HOUR, ""),
    unit(Time, "wk", "woche,wochen,week,weeks", 168.0 * HOUR, ""),
    unit(Time, "a", "yr,jahr,jahre,jahren,year,years", 365.25 * 24.0 * HOUR, ""),
    Unit { dimension: Temperature, symbol: "°C", names: "c,celsius,grad celsius,grad,degrees celsius", factor: 1.0, zero: 273.15, other: "°F" },
    Unit { dimension: Temperature, symbol: "°F", names: "f,fahrenheit,grad fahrenheit,degrees fahrenheit", factor: 5.0 / 9.0, zero: 273.15 - 32.0 * 5.0 / 9.0, other: "°C" },
    Unit { dimension: Temperature, symbol: "K", names: "k,kelvin", factor: 1.0, zero: 0.0, other: "" },
    unit(Data, "bit", "bits", 0.125, ""),
    unit(Data, "B", "b,byte,bytes", 1.0, ""),
    unit(Data, "kB", "kb,kilobyte,kilobytes", 1e3, ""),
    unit(Data, "MB", "mb,megabyte,megabytes", 1e6, ""),
    unit(Data, "GB", "gb,gigabyte,gigabytes", 1e9, "GiB"),
    unit(Data, "TB", "tb,terabyte,terabytes", 1e12, "TiB"),
    unit(Data, "KiB", "kib", 1024.0, ""),
    unit(Data, "MiB", "mib", 1_048_576.0, ""),
    unit(Data, "GiB", "gib", 1_073_741_824.0, "GB"),
    unit(Data, "TiB", "tib", 1_099_511_627_776.0, "TB"),
    unit(Data, "kbit", "kilobit,kilobits", 125.0, ""),
    unit(Data, "Mbit", "mbit,megabit,megabits", 125e3, "MB"),
    unit(Data, "Gbit", "gbit,gigabit,gigabits", 125e6, "MB"),
    unit(Energy, "J", "j,joule,joules", 1.0, ""),
    unit(Energy, "kJ", "kj,kilojoule,kilojoules", 1000.0, "kcal"),
    unit(Energy, "kcal", "kalorien,kilokalorien,calories,kilocalories", 4184.0, "kJ"),
    unit(Energy, "Wh", "wh,wattstunde,wattstunden", 3600.0, ""),
    unit(Energy, "kWh", "kwh,kilowattstunde,kilowattstunden", 3.6e6, ""),
    unit(Power, "W", "w,watt,watts", 1.0, ""),
    unit(Power, "kW", "kw,kilowatt,kilowatts", 1000.0, "PS"),
    unit(Power, "PS", "ps,pferdestärke,pferdestärken", 735.498_75, "kW"),
    unit(Power, "hp", "horsepower", 745.699_871_582_270_2, "kW"),
    unit(Pressure, "Pa", "pa,pascal", 1.0, ""),
    unit(Pressure, "hPa", "hpa,mbar,millibar", 100.0, ""),
    unit(Pressure, "kPa", "kpa", 1000.0, ""),
    unit(Pressure, "bar", "", 1e5, "psi"),
    unit(Pressure, "psi", "", 6_894.757_293_168_361, "bar"),
    unit(Pressure, "atm", "", 101_325.0, "bar"),
    unit(Angle, "°", "deg,degree,degrees", std::f64::consts::PI / 180.0, ""),
    unit(Angle, "rad", "radian,radians", 1.0, "°"),
];

/// The unit whose name `s` begins with, and the length of that name. The longest wins; no letter or digit may follow it.
/// `s` is folded.
pub fn unit_at(s: &str) -> Option<(&'static Unit, usize)> {
    static NAMES: LazyLock<Vec<(String, &Unit)>> = LazyLock::new(|| {
        let mut all: Vec<_> = UNITS.iter().flat_map(|u| u.names.split(',').filter(|n| !n.is_empty()).map(String::from).chain([crate::rank::folded(u.symbol)]).map(move |n| (n, u))).collect();
        all.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
        all
    });
    let whole = |name: &str| s.strip_prefix(name).is_some_and(|rest| !name.ends_with(char::is_alphanumeric) || !rest.starts_with(char::is_alphanumeric));
    NAMES.iter().find(|(name, _)| whole(name)).map(|(name, u)| (*u, name.len()))
}

pub fn by_symbol(symbol: &str) -> Option<&'static Unit> {
    UNITS.iter().find(|u| u.symbol == symbol)
}

impl Unit {
    /// `n` of these in `to`, or None when they measure different things.
    pub fn convert(&self, n: f64, to: &Unit) -> Option<f64> {
        if self.symbol == to.symbol {
            return Some(n);
        }
        (self.dimension == to.dimension).then_some((n * self.factor + (self.zero - to.zero)) / to.factor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_sound() {
        let mut seen = std::collections::HashMap::new();
        for u in UNITS {
            for n in u.names.split(',').filter(|n| !n.is_empty()).map(String::from).chain([crate::rank::folded(u.symbol)]) {
                assert_eq!(crate::rank::folded(&n), n, "names are in lower case");
                assert_eq!(*seen.entry(n.clone()).or_insert(u.symbol), u.symbol, "{n} means two things");
            }
            assert!(u.other.is_empty() || by_symbol(u.other).unwrap().dimension == u.dimension, "{}", u.symbol);
        }
    }

    #[test]
    fn the_longest_whole_name_is_taken() {
        let at = |s| unit_at(s).map(|(u, n)| (u.symbol, n));
        assert_eq!(at("km/h in"), Some(("km/h", 4)));
        assert_eq!(at("m/2"), Some(("m", 1)));
        assert_eq!(at("fl oz"), Some(("fl oz", 5)));
        assert_eq!(at("m2"), Some(("m²", 2)));
        assert_eq!(at("mx"), None);
        assert_eq!(at("°c"), Some(("°C", 3)));
        assert_eq!(at("° + 1"), Some(("°", 2)));
    }
}
