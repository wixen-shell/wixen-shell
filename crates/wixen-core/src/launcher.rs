//! Launcher logic that does not touch Windows: fuzzy matching, the calculator, usage history
//! ("frecency") and small text helpers. The window itself lives in wixen-shell.

use std::collections::HashMap;

// ── Fuzzy matching ───────────────────────────────────────────────────────────────────────────

/// Lower-case and drop the accents of the Latin letters a French user types (é → e...).
pub fn fold(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        _ => c,
    }
}

/// A match: its score (higher is better) and the matched character positions in the text
/// (indexes in `text.chars()`), to highlight them.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub score: i32,
    pub positions: Vec<usize>,
}

const BONUS_FIRST: i32 = 12;
const BONUS_WORD: i32 = 10;
const BONUS_CONSECUTIVE: i32 = 6;
const PENALTY_GAP: i32 = 3;
const BASE: i32 = 4;

/// Is position `i` of `chars` the start of a word ("Visual Studio Code", "wixen-shell.conf",
/// "camelCase")?
fn word_start(chars: &[char], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let (p, c) = (chars[i - 1], chars[i]);
    (!p.is_alphanumeric() && c.is_alphanumeric())
        || (p.is_lowercase() && c.is_uppercase())
        || (!p.is_ascii_digit() && c.is_ascii_digit())
}

/// Fuzzy-match `query` (spaces ignored) against `text`: every query character must appear in
/// order. Word starts and runs of consecutive characters score higher, so "vsc" finds "Visual
/// Studio Code" and "code" ranks "Code" above "Barcode".
pub fn fuzzy(query: &str, text: &str) -> Option<Match> {
    let q: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).map(fold).collect();
    if q.is_empty() {
        return Some(Match {
            score: 0,
            positions: vec![],
        });
    }
    let orig: Vec<char> = text.chars().collect();
    let t: Vec<char> = orig.iter().map(|c| fold(*c)).collect();
    let (n, m) = (q.len(), t.len());
    if n > m {
        return None;
    }
    const NONE: i32 = i32::MIN / 2;
    // score[i][j]: best score with q[i] matched at t[j]; from[i][j]: where q[i-1] was matched.
    let mut score = vec![vec![NONE; m]; n];
    let mut from = vec![vec![usize::MAX; m]; n];
    for i in 0..n {
        // Best score[i-1][k] for k < j - 1 (non-consecutive predecessor), with its k.
        let mut best_prev = (NONE, usize::MAX);
        for j in 0..m {
            if i > 0 && j >= 2 && score[i - 1][j - 2] > best_prev.0 {
                best_prev = (score[i - 1][j - 2], j - 2);
            }
            if t[j] != q[i] {
                continue;
            }
            let bonus = BASE + if j == 0 { BONUS_FIRST } else { 0 } + if word_start(&orig, j) { BONUS_WORD } else { 0 };
            if i == 0 {
                // Unmatched leading characters cost a little (prefer early matches).
                score[0][j] = bonus - (j as i32).min(10);
                continue;
            }
            let consecutive = if j >= 1 && score[i - 1][j - 1] > NONE {
                score[i - 1][j - 1] + BONUS_CONSECUTIVE
            } else {
                NONE
            };
            let gap = if best_prev.0 > NONE {
                best_prev.0 - PENALTY_GAP
            } else {
                NONE
            };
            if consecutive >= gap && consecutive > NONE {
                score[i][j] = consecutive + bonus;
                from[i][j] = j - 1;
            } else if gap > NONE {
                score[i][j] = gap + bonus;
                from[i][j] = best_prev.1;
            }
        }
    }
    let (mut j, best) = (0..m)
        .map(|j| (j, score[n - 1][j]))
        .max_by_key(|x| (x.1, std::cmp::Reverse(x.0)))?;
    if best <= NONE {
        return None;
    }
    let mut positions = vec![0; n];
    for i in (0..n).rev() {
        positions[i] = j;
        if i > 0 {
            j = from[i][j];
        }
    }
    // Whole-word, prefix and exact matches first; long texts a little lower.
    let qs: String = q.iter().collect();
    let ts: String = t.iter().collect();
    let mut s = best - (m as i32 / 8);
    if ts == qs {
        s += 40;
    } else if ts.starts_with(&qs) {
        s += 20;
    } else if ts.contains(&qs) {
        s += 10;
    }
    Some(Match { score: s, positions })
}

// ── File names ───────────────────────────────────────────────────────────────────────────────

/// `s` as it is compared: [`fold`] of each of its characters.
pub fn folded(s: &str) -> String {
    s.chars().map(fold).collect()
}

/// The words of a file search, folded. A path can be typed too: `\` and `/` part them as spaces do.
pub fn file_words(query: &str) -> Vec<String> {
    folded(query)
        .split(|c: char| c.is_whitespace() || c == '\\' || c == '/')
        .filter(|w| !w.is_empty())
        .map(Into::into)
        .collect()
}

/// Match a file against `words`, in any order: its name must contain them, whole, but for those its
/// `folder` contains (one at least in the name). Not letter by letter as [`fuzzy`]: among thousands of
/// names, nearly anything would match. The score is on the same scale, to put both in one list.
/// `folded_name`: `name`, [`folded`] once for all the searches.
pub fn match_file(words: &[String], name: &str, folded_name: &str, folder: &str) -> Option<Match> {
    let (inside, outside): (Vec<&String>, Vec<&String>) = words.iter().partition(|w| folded_name.contains(*w));
    if !outside.is_empty() {
        if inside.is_empty() {
            return None;
        }
        let folder = folded(folder);
        if !outside.iter().all(|w| folder.contains(*w)) {
            return None;
        }
    }
    let mut m = Match {
        score: -4 * outside.len() as i32,
        positions: Vec::new(),
    };
    if inside.is_empty() {
        return Some(m);
    }
    let orig: Vec<char> = name.chars().collect();
    let stem = folded_name.rfind('.').filter(|&i| i > 0).unwrap_or(folded_name.len());
    let mut whole = 0;
    for w in inside {
        // At the start of a word rather than in the middle of one. (Folding keeps the characters' count,
        // not their bytes'.)
        let at = |i: usize| folded_name[..i].chars().count();
        let mut places = folded_name.match_indices(w.as_str()).map(|(i, _)| at(i));
        let first = places.next()?;
        let at = std::iter::once(first)
            .chain(places)
            .find(|&i| word_start(&orig, i))
            .unwrap_or(first);
        let n = w.chars().count();
        m.score += BASE * n as i32 + BONUS_CONSECUTIVE * (n as i32 - 1) - (at as i32).min(10);
        m.score += if at == 0 { BONUS_FIRST } else { 0 };
        m.score += if word_start(&orig, at) { BONUS_WORD } else { 0 };
        whole = whole.max(match at {
            0 if folded_name[..stem] == **w || folded_name == w => 40,
            0 => 20,
            _ => 10,
        });
        m.positions.extend(at..at + n);
    }
    m.score += whole - orig.len() as i32 / 8;
    Some(m)
}

// ── Calculator ───────────────────────────────────────────────────────────────────────────────

/// Evaluate an arithmetic expression: `+ - * / % ^`, parentheses, `,` or `.` as decimal
/// separator, `pi`, `e`, and sqrt, abs, sin, cos, tan, asin, acos, atan, ln, log, exp, round,
/// floor, ceil (angles in radians). None if it is not a valid expression.
pub fn calc(expr: &str) -> Option<f64> {
    // The parser recurses once per '(' or sign: a pasted wall of them would overflow the stack
    // (an abort, so windows on hidden workspaces would stay off-screen).
    if expr.chars().count() > 256 {
        return None;
    }
    let mut p = Calc {
        s: expr
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '\u{202f}' && *c != '\u{a0}')
            .collect(),
        i: 0,
    };
    let v = p.expr()?;
    (p.i == p.s.len() && v.is_finite()).then_some(v)
}

/// Does `input` look like something to compute (an operator or a function, not just a number)?
pub fn looks_like_math(input: &str) -> bool {
    let s = input.trim();
    if s.is_empty() || !(s.chars().any(|c| c.is_ascii_digit()) || s.contains("pi") || s.contains('π')) {
        return false;
    }
    let has_op = s.chars().skip(1).any(|c| "+-*/%^×÷".contains(c)) || s.contains('(');
    has_op
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || " .,+-*/%^()×÷π".contains(c))
}

struct Calc {
    s: Vec<char>,
    i: usize,
}

impl Calc {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        let mut largest = v.abs();
        while let Some(c) = self.peek().filter(|c| "+-".contains(*c)) {
            self.i += 1;
            let t = self.term()?;
            v += if c == '+' { t } else { -t };
            largest = largest.max(t.abs());
        }
        // (0.1 + 0.2 - 0.3: all that is left is rounding.)
        let rounding = v.fract() != 0.0 && v.abs() < largest * 1e-15;
        Some(if rounding { 0.0 } else { v })
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.unary()?;
        while let Some(c) = self.peek() {
            match c {
                '*' | '×' => {
                    self.i += 1;
                    v *= self.unary()?;
                }
                '/' | '÷' => {
                    self.i += 1;
                    let d = self.unary()?;
                    if d == 0.0 {
                        return None;
                    }
                    v /= d;
                }
                '%' => {
                    self.i += 1;
                    let d = self.unary()?;
                    if d == 0.0 {
                        return None;
                    }
                    v %= d;
                }
                _ => break,
            }
        }
        Some(v)
    }

    fn unary(&mut self) -> Option<f64> {
        match self.peek() {
            Some('-') => {
                self.i += 1;
                Some(-self.unary()?)
            }
            Some('+') => {
                self.i += 1;
                self.unary()
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.atom()?;
        if self.peek() == Some('^') {
            self.i += 1;
            // Right-associative, and -x binds tighter than ^ only on the right: 2^-1.
            let exp = self.unary()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn atom(&mut self) -> Option<f64> {
        let c = self.peek()?;
        if c == '(' {
            self.i += 1;
            let v = self.expr()?;
            if self.peek() != Some(')') {
                return None;
            }
            self.i += 1;
            return Some(v);
        }
        if c.is_ascii_digit() || c == '.' || c == ',' {
            let start = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.' || c == ',') {
                self.i += 1;
            }
            let num: String = self.s[start..self.i]
                .iter()
                .map(|c| if *c == ',' { '.' } else { *c })
                .collect();
            return num.parse().ok();
        }
        if c == 'π' {
            self.i += 1;
            return Some(std::f64::consts::PI);
        }
        if c.is_ascii_alphabetic() {
            let start = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_alphanumeric()) {
                self.i += 1;
            }
            let name: String = self.s[start..self.i].iter().collect::<String>().to_ascii_lowercase();
            match name.as_str() {
                "pi" => return Some(std::f64::consts::PI),
                "e" => return Some(std::f64::consts::E),
                _ => {}
            }
            let f: fn(f64) -> f64 = match name.as_str() {
                "sqrt" => f64::sqrt,
                "abs" => f64::abs,
                "sin" => f64::sin,
                "cos" => f64::cos,
                "tan" => f64::tan,
                "asin" => f64::asin,
                "acos" => f64::acos,
                "atan" => f64::atan,
                "ln" => f64::ln,
                "log" => f64::log10,
                "exp" => f64::exp,
                "round" => f64::round,
                "floor" => f64::floor,
                "ceil" => f64::ceil,
                _ => return None,
            };
            let arg = self.atom()?;
            return Some(f(arg));
        }
        None
    }
}

/// French display of a number: `1 234 567,89` (narrow no-break spaces), up to 10 decimals.
pub fn format_number(v: f64) -> String {
    let raw = format_plain(v);
    // `1e-10`: no grouping inside an exponent.
    if raw.contains('e') {
        return raw;
    }
    let (int, frac) = raw
        .split_once(',')
        .map(|(a, b)| (a.to_string(), Some(b.to_string())))
        .unwrap_or((raw.clone(), None));
    let (sign, digits) = int.strip_prefix('-').map(|d| ("-", d)).unwrap_or(("", &int));
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push('\u{202f}');
        }
        grouped.push(c);
    }
    match frac {
        Some(f) => format!("{sign}{grouped},{f}"),
        None => format!("{sign}{grouped}"),
    }
}

/// `1234,5` (comma, no grouping): what gets copied. 15 digits at most: those after are rounding
/// (1234567.1 * 2 would end in ...,2000000002).
pub fn format_plain(v: f64) -> String {
    let v: f64 = format!("{v:.14e}").parse().unwrap_or(v);
    if v.abs() >= 1e15 || (v != 0.0 && v.abs() < 1e-9) {
        return format!("{v:e}").replace('.', ",");
    }
    let decimals = (14.0 - v.abs().log10().floor()).clamp(1.0, 10.0) as usize;
    let s = format!("{v:.decimals$}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    let s = if s == "-0" { "0" } else { s };
    s.replace('.', ",")
}

// ── Usage history ────────────────────────────────────────────────────────────────────────────

/// How often and how recently each entry was launched (`key → (count, last unix secs)`).
#[derive(Clone, Debug, Default)]
pub struct History {
    entries: HashMap<String, (u32, u64)>,
}

impl History {
    /// Parse the saved form: one `count<TAB>last<TAB>key` per line.
    pub fn parse(text: &str) -> History {
        let entries = text
            .lines()
            .filter_map(|l| {
                let mut it = l.splitn(3, '\t');
                let count = it.next()?.parse().ok()?;
                let last = it.next()?.parse().ok()?;
                Some((it.next()?.to_string(), (count, last)))
            })
            .collect();
        History { entries }
    }

    pub fn serialize(&self) -> String {
        let mut v: Vec<_> = self.entries.iter().collect();
        // Most recently used first.
        v.sort_by_key(|(_, (_, last_used))| std::cmp::Reverse(*last_used));
        v.iter()
            .take(500)
            .map(|(k, (c, l))| format!("{c}\t{l}\t{k}\n"))
            .collect()
    }

    pub fn record(&mut self, key: &str, now: u64) {
        let key = key.replace(['\t', '\n', '\r'], " ");
        let e = self.entries.entry(key).or_insert((0, now));
        e.0 = e.0.saturating_add(1);
        e.1 = now;
    }

    /// Ranking bonus: grows with use, fades with time.
    pub fn bonus(&self, key: &str, now: u64) -> i32 {
        let Some((count, last)) = self.entries.get(key) else {
            return 0;
        };
        let age = now.saturating_sub(*last);
        let recency = match age {
            0..=3_600 => 1.0,
            3_601..=86_400 => 0.85,
            86_401..=604_800 => 0.65,
            604_801..=2_592_000 => 0.45,
            _ => 0.3,
        };
        ((*count as f64 + 1.0).ln() * 14.0 * recency).round() as i32
    }

    /// Keys by bonus, best first.
    pub fn top(&self, now: u64) -> Vec<String> {
        let mut v: Vec<(&String, i32)> = self.entries.keys().map(|k| (k, self.bonus(k, now))).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        v.into_iter().map(|(k, _)| k.clone()).collect()
    }
}

// ── Text helpers ─────────────────────────────────────────────────────────────────────────────

/// Percent-encode for a URL query (UTF-8).
pub fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Does `s` look like a web address (`https://...`, `www.x.y`, `site.fr/page`)?
pub fn looks_like_url(s: &str) -> bool {
    let s = s.trim();
    if s.contains(char::is_whitespace) || s.is_empty() {
        return false;
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        return true;
    }
    let host = s.split('/').next().unwrap_or("");
    let labels: Vec<&str> = host.split('.').collect();
    // File names are not addresses.
    const FILE_EXTS: [&str; 24] = [
        "conf", "exe", "txt", "json", "toml", "rs", "lnk", "ini", "log", "md", "pdf", "png", "jpg", "zip", "csv",
        "xml", "yaml", "yml", "dll", "bat", "cmd", "ps1", "docx", "xlsx",
    ];
    let tld = labels.last().map(|t| t.to_ascii_lowercase()).unwrap_or_default();
    if !s.contains('/') && FILE_EXTS.contains(&tld.as_str()) {
        return false;
    }
    labels.len() >= 2
        && labels
            .iter()
            .all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && labels
            .last()
            .is_some_and(|tld| (2..=6).contains(&tld.len()) && tld.chars().all(|c| c.is_ascii_alphabetic()))
        && !s.chars().all(|c| c.is_ascii_digit() || c == '.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_basics() {
        let m = fuzzy("vsc", "Visual Studio Code").unwrap();
        assert_eq!(m.positions, vec![0, 7, 14]);
        assert!(fuzzy("xyz", "Visual Studio Code").is_none());
        assert!(fuzzy("edg", "Microsoft Edge").is_some());
        // Accents and case are ignored.
        assert!(fuzzy("parametres", "Paramètres").is_some());
        assert!(fuzzy("PARAM", "paramètres").is_some());
    }

    #[test]
    fn fuzzy_ranking() {
        let s = |q, t| fuzzy(q, t).map(|m| m.score).unwrap_or(i32::MIN);
        assert!(s("code", "Code") > s("code", "Barcode Generator"));
        assert!(s("term", "Terminal") > s("term", "Microsoft Teams Meeting"));
        assert!(s("vsc", "Visual Studio Code") > s("vsc", "Avast Secure Cleanup"));
        assert!(s("fire", "Firefox") > s("fire", "Microsoft Defender Firewall"));
    }

    #[test]
    fn fuzzy_prefers_word_starts() {
        let m = fuzzy("sc", "Visual Studio Code").unwrap();
        // "S"tudio "C"ode, not "s"tudio and the "c" of nothing else.
        assert_eq!(m.positions, vec![7, 14]);
    }

    #[test]
    fn calculator() {
        assert_eq!(calc("1+2*3"), Some(7.0));
        // Deep nesting is refused, not a stack overflow.
        assert_eq!(calc(&format!("{}1", "(".repeat(100_000))), None);
        assert_eq!(calc(&format!("{}1{}", "(".repeat(100), ")".repeat(100))), Some(1.0));
        assert_eq!(calc("(1+2)*3"), Some(9.0));
        assert_eq!(calc("2^3^2"), Some(512.0));
        assert_eq!(calc("-2^2"), Some(-4.0));
        assert_eq!(calc("2,5*2"), Some(5.0));
        assert_eq!(calc("10 % 4"), Some(2.0));
        assert_eq!(calc("sqrt(16)+abs(-2)"), Some(6.0));
        assert!((calc("2*pi").unwrap() - std::f64::consts::TAU).abs() < 1e-12);
        assert_eq!(calc("1/0"), None);
        assert_eq!(calc("1+"), None);
        assert_eq!(calc("foo(2)"), None);
        assert!(looks_like_math("12*3"));
        assert!(looks_like_math("sqrt(2)"));
        assert!(!looks_like_math("42"));
        assert!(!looks_like_math("firefox"));
        assert!(!looks_like_math("-5"));
    }

    #[test]
    fn number_format() {
        assert_eq!(format_number(1234567.5), "1\u{202f}234\u{202f}567,5");
        assert_eq!(format_number(-1000.0), "-1\u{202f}000");
        assert_eq!(format_number(0.1 + 0.2), "0,3");
        assert!(!format_number(1e-10).contains('\u{202f}'));
        assert_eq!(format_plain(2.0 / 3.0), "0,6666666667");
        assert_eq!(format_plain(-0.0), "0");
    }

    #[test]
    fn results_have_no_digits_of_rounding() {
        let shown = |e: &str| format_plain(calc(e).unwrap());
        assert_eq!(shown("1234567,1*2"), "2469134,2");
        assert_eq!(shown("999999,99+0,01"), "1000000");
        assert_eq!(shown("3*0,0000000001"), "3e-10");
        assert_eq!(shown("1100000000000000,1*3"), "3,3e15");
        // As many as there are, whole numbers too.
        assert_eq!(shown("123456,789012345*1"), "123456,789012345");
        assert_eq!(shown("10^14"), "100000000000000");
        assert_eq!(shown("999999999999999-1"), "999999999999998");
        // All that is left is rounding, or not.
        assert_eq!(shown("0,1+0,2-0,3"), "0");
        assert_eq!(shown("1000000,1-1000000-0,1"), "0");
        assert_eq!(shown("4000000000000001-4000000000000000"), "1");
        assert_eq!(shown("0,0000000003-0,0000000001"), "2e-10");
    }

    #[test]
    fn history() {
        let mut h = History::default();
        h.record("app:a", 1000);
        h.record("app:a", 1000);
        h.record("app:b", 1000);
        assert!(h.bonus("app:a", 1000) > h.bonus("app:b", 1000));
        assert!(h.bonus("app:a", 1000) > h.bonus("app:a", 1000 + 90 * 86_400));
        assert_eq!(h.bonus("app:z", 1000), 0);
        let back = History::parse(&h.serialize());
        assert_eq!(back.top(1000), vec!["app:a".to_string(), "app:b".to_string()]);
    }

    #[test]
    fn urls() {
        assert!(looks_like_url("github.com"));
        assert!(looks_like_url("https://example.org/x?y=1"));
        assert!(looks_like_url("fr.wikipedia.org/wiki/Rust"));
        assert!(!looks_like_url("wixen-shell.conf"));
        assert!(!looks_like_url("1.5"));
        assert!(!looks_like_url("hello world.com"));
        assert_eq!(url_encode("café crème"), "caf%C3%A9+cr%C3%A8me");
    }

    fn file(query: &str, path: &str) -> Option<Match> {
        let (folder, name) = path.rsplit_once('\\').unwrap();
        match_file(&file_words(query), name, &folded(name), folder)
    }

    #[test]
    fn a_file_has_every_word() {
        let path = "C:\\me\\Factures\\Été 2026 EDF.pdf";
        for query in ["edf", "EDF été", "ete 26", "factures edf", "factures\\ete", "2026 pdf"] {
            assert!(file(query, path).is_some(), "{query}");
        }
        // Not letter by letter, nor by its folder alone.
        for query in ["e2e", "factures", "edf gdf", "edf 2025"] {
            assert_eq!(file(query, path), None, "{query}");
        }
        assert_eq!(file("edf", path).unwrap().positions, [9, 10, 11]);
        assert_eq!(file("ete", path).unwrap().positions, [0, 1, 2]);
        assert_eq!(file("", path).unwrap().score, 0);
    }

    #[test]
    fn the_file_named_so_comes_first() {
        let score = |path: &str| file("rapport", path).unwrap().score;
        let ordered = [
            "C:\\me\\Rapport.pdf",
            "C:\\me\\rapport 2026.pdf",
            "C:\\me\\mon rapport.pdf",
            "C:\\me\\monrapport.pdf",
        ];
        assert!(
            ordered.windows(2).all(|p| score(p[0]) > score(p[1])),
            "{:?}",
            ordered.map(score)
        );
        // On the scale of the applications: as good for the same name.
        assert!((score(ordered[0]) - fuzzy("rapport", "Rapport").unwrap().score).abs() <= 2);
        // The start of a word rather than the first place.
        assert_eq!(
            file("port", "C:\\me\\rapport port.txt").unwrap().positions,
            [8, 9, 10, 11]
        );
    }
}
