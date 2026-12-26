//! Answers to calculations and unit conversions typed in the address bar.
use crate::links::fold;

/// Units of the same kind convert into each other. The first name is the one shown.
const UNITS: &[(&str, &[(f64, &str)])] = &[
    (
        "length",
        &[
            (1.0, "m meter meters metre metres metro metros metri metr metry metrow"),
            (
                1000.0,
                "km kilometer kilometers kilometre kilometres kilometro kilometros chilometro chilometri kilometr kilometry kilometrow",
            ),
            (
                0.01,
                "cm centimeter centimeters centimetre centimetres centimetro centimetros centimetri zentimeter centymetr centymetry centymetrow",
            ),
            (
                0.001,
                "mm millimeter millimeters millimetre millimetres milimetro milimetros millimetro millimetri milimetr milimetry milimetrow",
            ),
            (1609.344, "mi mile miles mille milles milla millas miglio miglia meile meilen mila mil milha milhas"),
            (0.9144, "yd yard yards yarda yardas iarda iarde jarda jardas jard"),
            (0.3048, "ft foot feet pied pieds pie pies piede piedi fuss fu\u{df} stopa stop stopy pe pes"),
            (
                0.0254,
                "in inch inches pouce pouces pulgada pulgadas pollice pollici zoll cal cale cali polegada polegadas \"",
            ),
            (1852.0, "nmi"),
        ],
    ),
    (
        "mass",
        &[
            (1.0, "g gram grams gramme grammes gramo gramos grammo grammi gramm gramy gramow grama gramas"),
            (
                1000.0,
                "kg kilo kilos kilogram kilograms kilogramme kilogrammes kilogramo kilogramos chilo chili kilogramm kilogramy quilo quilos",
            ),
            (0.001, "mg milligram milligrams milligramme milligrammes"),
            (1e6, "t tonne tonnes ton tonelada toneladas tonnellata tonnellate tonnen tona tony"),
            (453.59237, "lb lbs pound pounds livre livres libra libras libbra libbre pfund funt funty funtow"),
            (28.349523125, "oz ounce ounces once onces onza onzas oncia unze unzen uncja uncje onca oncas"),
        ],
    ),
    (
        "volume",
        &[
            (1.0, "l liter liters litre litres litro litros litri litr litry litrow"),
            (0.1, "dl"),
            (0.01, "cl centiliter centilitre centilitres"),
            (
                0.001,
                "ml milliliter milliliters millilitre millilitres mililitro mililitros millilitro millilitri mililitr",
            ),
            (1000.0, "m\u{b3} m3"),
            (3.785411784, "gal gallon gallons galon galones gallone gallonen galony galao galoes"),
            (0.473176473, "pt pint pints pinte pintes pinta pintas"),
            (0.2365882365, "cup cups tasse tasses taza tazas"),
            (0.0295735295625, "floz"),
        ],
    ),
    (
        "speed",
        &[(1.0, "km/h kmh kph"), (3.6, "m/s"), (1.609344, "mph mi/h"), (1.852, "kn knot knots noeud noeuds knoten")],
    ),
    (
        "data",
        &[
            (1.0, "B byte bytes octet octets o bajt bajty"),
            (1e3, "kB ko kilobyte kilobytes kilooctet kilooctets"),
            (1e6, "MB mo megabyte megabytes megaoctet megaoctets"),
            (1e9, "GB go gigabyte gigabytes gigaoctet gigaoctets"),
            (1e12, "TB to terabyte terabytes teraoctet teraoctets"),
            (1024.0, "KiB kio"),
            (1048576.0, "MiB mio"),
            (1073741824.0, "GiB gio"),
            (1099511627776.0, "TiB tio"),
        ],
    ),
    (
        "time",
        &[
            (
                1.0,
                "s sec second seconds seconde secondes segundo segundos secondo secondi sekunde sekunden sekunda sekundy sekund",
            ),
            (0.001, "ms"),
            (60.0, "min minute minutes minuto minutos minuti minuten minuta minuty minut"),
            (3600.0, "h hour hours heure heures hora horas ora ore stunde stunden godzina godziny godzin"),
            (86400.0, "d day days jour jours j dia dias giorno giorni tag tage dzien dni"),
            (
                604800.0,
                "week weeks semaine semaines semana semanas settimana settimane woche wochen tydzien tygodnie tygodni",
            ),
        ],
    ),
    (
        "area",
        &[
            (1.0, "m\u{b2} m2"),
            (1e6, "km\u{b2} km2"),
            (1e4, "ha hectare hectares hectarea hectareas ettaro ettari hektar hektary"),
            (4046.8564224, "ac acre acres acro acri"),
            (0.09290304, "ft\u{b2} ft2 sqft"),
        ],
    ),
    ("temperature", &[(1.0, "\u{b0}C c celsius"), (2.0, "\u{b0}F f fahrenheit"), (3.0, "K kelvin")]),
];
/// Words between the two units, in the languages of Lys.
const BETWEEN: [&str; 17] = [
    "en", "in", "to", "into", "as", "vers", "a", "nach", "zu", "na", "w", "em", "para", "=", "->", "\u{2192}",
    "\u{3092}",
];

/// The answer to show for what was typed, if it is a calculation or a conversion.
/// `comma` is whether the language writes decimals after a comma.
pub fn answer(text: &str, comma: bool) -> Option<String> {
    let s = text.trim().trim_end_matches('=').trim_end();
    if s.len() > 200 || !s.contains(|c: char| c.is_ascii_digit()) {
        return None;
    }
    convert(s, comma).or_else(|| calculate(s, comma).map(|v| write(v, 12, comma)))
}

/// Converts `10 km in miles`.
fn convert(s: &str, comma: bool) -> Option<String> {
    let end = s.find(|c: char| !c.is_ascii_digit() && !".,-+ \u{a0}\u{202f}".contains(c))?;
    let value = number(s[..end].trim(), comma)?;
    let words: Vec<&str> = s[end..].split_whitespace().collect();
    let (from, to) = match words[..] {
        [a, b] => (a, b),
        [a, w, b] if BETWEEN.contains(&fold(w).as_str()) => (a, b),
        _ => return None,
    };
    let ((kind, x, _), (other, y, name)) = (unit(from)?, unit(to)?);
    if kind != other {
        return None;
    }
    let v = if kind == "temperature" {
        let celsius = match x as i32 {
            2 => (value - 32.0) / 1.8,
            3 => value - 273.15,
            _ => value,
        };
        match y as i32 {
            2 => celsius * 1.8 + 32.0,
            3 => celsius + 273.15,
            _ => celsius,
        }
    } else {
        value * x / y
    };
    Some(format!("{} {name}", write(v, 6, comma)))
}
fn unit(name: &str) -> Option<(&'static str, f64, &'static str)> {
    let find = |same: &dyn Fn(&str) -> bool| {
        UNITS.iter().find_map(|(kind, units)| {
            let (factor, names) = units.iter().find(|u| u.1.split(' ').any(same))?;
            Some((*kind, *factor, names.split(' ').next()?))
        })
    };
    let folded = fold(name);
    find(&|n| n == name).or_else(|| find(&|n| fold(n) == folded))
}

/// Reads a number written the way of the language, or of English.
fn number(s: &str, comma: bool) -> Option<f64> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let (points, commas) = (s.matches('.').count(), s.matches(',').count());
    let s = match (points, commas) {
        // The last mark is the decimal one, the others group the digits.
        (1.., 1..) if s.rfind('.') > s.rfind(',') => s.replace(',', ""),
        (1.., 1..) => s.replace('.', "").replace(',', "."),
        (2.., 0) => s.replace('.', ""),
        (0, 1) if comma => s.replace(',', "."),
        (0, 1..) => s.replace(',', ""),
        _ => s,
    };
    s.parse().ok().filter(|v: &f64| v.is_finite())
}

/// Writes a number with this many digits at most, without useless zeros.
fn write(v: f64, digits: i32, comma: bool) -> String {
    let size = if v == 0.0 { 0 } else { v.abs().log10().floor() as i32 };
    let mut s = if !(-9..15).contains(&size) {
        format!("{v:e}")
    } else {
        let s = format!("{v:.*}", (digits - 1 - size).clamp(0, 12) as usize);
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').into() } else { s }
    };
    if s == "-0" {
        s = "0".into();
    }
    if comma { s.replace('.', ",") } else { s }
}

fn calculate(s: &str, comma: bool) -> Option<f64> {
    let s = s.replace(['\u{d7}', '\u{22c5}'], "*").replace(['\u{f7}', ':'], "/").replace('\u{2212}', "-");
    let mut p = Parser { text: s.chars().filter(|c| !c.is_whitespace()).collect(), at: 0, comma, operations: 0 };
    let v = p.sum(0)?;
    // A number alone, a date or a phone number is not a calculation.
    let plain = s.chars().all(|c| c.is_ascii_digit() || "-/. ".contains(c));
    let parts = s.split(['-', '/']).count();
    let code = plain && parts > 2 && !s.contains(' ') || plain && s.starts_with('0') && s.contains('-');
    (p.at == p.text.len() && p.operations > 0 && v.is_finite() && !code).then_some(v)
}
struct Parser {
    text: Vec<char>,
    at: usize,
    comma: bool,
    operations: usize,
}
impl Parser {
    fn next(&self) -> Option<char> {
        self.text.get(self.at).copied()
    }
    fn sum(&mut self, depth: usize) -> Option<f64> {
        if depth > 40 {
            return None;
        }
        let mut v = self.product(depth)?;
        while let Some(c @ ('+' | '-')) = self.next() {
            self.at += 1;
            self.operations += 1;
            let start = self.at;
            let mut x = self.product(depth)?;
            // `200 + 10%` adds a tenth of 200.
            let part = &self.text[start..self.at];
            if part.last() == Some(&'%') && part.iter().all(|c| c.is_ascii_digit() || ".,%".contains(*c)) {
                x *= v;
            }
            v = if c == '+' { v + x } else { v - x };
        }
        Some(v)
    }
    fn product(&mut self, depth: usize) -> Option<f64> {
        let mut v = self.signed(depth)?;
        loop {
            match self.next() {
                Some(c @ ('*' | '/')) => {
                    self.at += 1;
                    self.operations += 1;
                    let x = self.signed(depth)?;
                    v = if c == '*' { v * x } else { v / x };
                }
                Some('(') => v *= self.signed(depth)?,
                _ => return Some(v),
            }
        }
    }
    fn signed(&mut self, depth: usize) -> Option<f64> {
        match self.next() {
            Some('-') if depth < 40 => {
                self.at += 1;
                self.signed(depth + 1).map(|v| -v)
            }
            _ => self.power(depth),
        }
    }
    fn power(&mut self, depth: usize) -> Option<f64> {
        let mut v = match self.next()? {
            '(' => {
                self.at += 1;
                let v = self.sum(depth + 1)?;
                if self.next() == Some(')') {
                    self.at += 1;
                } else if self.at < self.text.len() {
                    return None;
                }
                v
            }
            _ => {
                let start = self.at;
                while self.next().is_some_and(|c| c.is_ascii_digit() || c == '.' || c == ',') {
                    self.at += 1;
                }
                number(&self.text[start..self.at].iter().collect::<String>(), self.comma)?
            }
        };
        while self.next() == Some('%') {
            self.at += 1;
            self.operations += 1;
            v /= 100.0;
        }
        if self.next() == Some('^') && depth < 40 {
            self.at += 1;
            self.operations += 1;
            v = v.powf(self.signed(depth + 1)?);
        }
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calculates() {
        for (s, v) in [
            ("25*4", "100"),
            ("2 + 3 * 4", "14"),
            ("(2+3)*4 =", "20"),
            ("10/4", "2.5"),
            ("0.1+0.2", "0.3"),
            ("2^10", "1024"),
            ("-2^2", "-4"),
            ("200+10%", "220"),
            ("15% * 80", "12"),
            ("3 \u{d7} 7", "21"),
            ("1/3", "0.333333333333"),
            ("2(3+4)", "14"),
            ("5-8", "-3"),
        ] {
            assert_eq!(answer(s, false).as_deref(), Some(v), "{s}");
        }
        assert_eq!(answer("1,5*2", true).as_deref(), Some("3"));
        assert_eq!(answer("5/2", true).as_deref(), Some("2,5"));
        assert_eq!(answer("1,000*2", false).as_deref(), Some("2000"));
    }
    #[test]
    fn leaves_the_rest_to_the_search() {
        for s in [
            "25",
            "hello",
            "12/05/2026",
            "2026-12-20",
            "06-12-34-56-78",
            "1/0",
            "3.14",
            "c++",
            "2+",
            "covid-19",
            "10 km in kg",
            "10 km",
            "",
            "top 10",
        ] {
            assert_eq!(answer(s, false), None, "{s}");
        }
        assert_eq!(answer(&"(".repeat(150), false), None);
        assert_eq!(answer(&format!("1{}", "-".repeat(150)), false), None);
    }
    #[test]
    fn converts() {
        for (s, v) in [
            ("10 km in miles", "6.21371 mi"),
            ("10km en milles", "6.21371 mi"),
            ("72 f to c", "22.2222 \u{b0}C"),
            ("0 \u{b0}C in \u{b0}F", "32 \u{b0}F"),
            ("5 pieds en cm", "152.4 cm"),
            ("1 m\u{e8}tre en pouces", "39.3701 in"),
            ("2 GB to MB", "2000 MB"),
            ("1 GiB in MB", "1073.74 MB"),
            ("90 min in h", "1.5 h"),
            ("100 km/h to mph", "62.1371 mph"),
            ("1 lb = kg", "0.453592 kg"),
            ("12 in in cm", "30.48 cm"),
        ] {
            assert_eq!(answer(s, false).unwrap_or("None".into()), v, "{s}");
        }
        assert_eq!(answer("1,5 l en ml", true).as_deref(), Some("1500 ml"));
    }
}
