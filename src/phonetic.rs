//! Фонетический нормализатор терминов (ядро v2.0).
//!
//! Пайплайн: токенизация с char-offsets -> числа/гибриды -> RU/EN-транслитерация ->
//! фонетическое схлопывание -> fuzzy-сравнение с эталонами/алиасами -> жадная замена
//! самой длинной n-граммы (1..5 токенов).
use crate::glossary::{CompiledGlossary, GlossarySettings, NormalizedText, Replacement};

const MAX_NGRAM: usize = 5;
const MAX_VARIANTS: usize = 10;

#[derive(Debug, Clone)]
struct Token {
    text: String,
    start: usize, // char offset
    end: usize,   // char offset, exclusive
    variants: Vec<String>,
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut start = 0usize;
    for (i, ch) in text.chars().enumerate() {
        if ch.is_alphanumeric() {
            if cur.is_empty() { start = i; }
            cur.push(ch);
        } else if !cur.is_empty() {
            tokens.push(Token { text: std::mem::take(&mut cur), start, end: i, variants: Vec::new() });
        }
    }
    if !cur.is_empty() {
        let end = text.chars().count();
        tokens.push(Token { text: cur, start, end, variants: Vec::new() });
    }
    tokens
}

fn prepare_tokens(tokens: &mut [Token], settings: &GlossarySettings) {
    for t in tokens.iter_mut() {
        if t.variants.is_empty() {
            t.variants = token_key_variants(&t.text, settings);
        }
    }
}

fn char_slice(text: &str, start: usize, end: usize) -> String {
    text.chars().skip(start).take(end.saturating_sub(start)).collect()
}

fn letter_name(lower: &str) -> Option<&'static str> {
    Some(match lower {
        "а" => "а", "бэ" => "б", "вэ" => "в", "гэ" => "г", "дэ" => "д",
        "е" | "э" => "е", "ё" => "ё", "жэ" => "ж", "зэ" => "з", "и" => "и",
        "икс" => "кс", "ка" => "к", "эль" => "л", "эм" => "м", "эн" => "н",
        "о" => "о", "пэ" => "п", "эр" => "р", "эс" => "с", "тэ" => "т",
        "у" => "у", "эф" => "ф", "ха" => "х", "цэ" | "ц" => "с", "чэ" => "ч",
        "ша" => "ш", "ща" => "щ", "ю" => "ю", "я" => "я",
        _ => return None,
    })
}

fn transliterate(lower: &str) -> String {
    let chars: Vec<char> = lower.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let mapped = match two.as_str() {
            "shch" if i + 4 <= chars.len() => Some(("щ", 4)),
            "sch" if i + 3 <= chars.len() => Some(("щ", 3)),
            "ph" => Some(("ф", 2)), "sh" => Some(("ш", 2)), "ch" => Some(("ч", 2)),
            "th" => Some(("т", 2)), "kh" => Some(("х", 2)), "zh" => Some(("ж", 2)),
            "yu" => Some(("ю", 2)), "ya" => Some(("я", 2)), "yo" => Some(("ё", 2)),
            "ts" => Some(("ц", 2)), "dj" => Some(("дж", 2)),
            _ => None,
        };
        if let Some((s, n)) = mapped {
            out.push_str(s);
            i += n;
            continue;
        }
        let c = chars[i];
        match c {
            'a' => out.push('а'), 'b' => out.push('б'), 'c' => out.push('к'),
            'd' => out.push('д'), 'e' => out.push('е'), 'f' => out.push('ф'),
            'g' => out.push('г'), 'h' => out.push('х'), 'i' => out.push('и'),
            'j' => out.push_str("дж"), 'k' => out.push('к'), 'l' => out.push('л'),
            'm' => out.push('м'), 'n' => out.push('н'), 'o' => out.push('о'),
            'p' => out.push('п'), 'q' => out.push('к'), 'r' => out.push('р'),
            's' => out.push('с'), 't' => out.push('т'), 'u' => out.push('у'),
            'v' => out.push('в'), 'w' => out.push('в'), 'x' => out.push_str("кс"),
            'y' => out.push('и'), 'z' => out.push('з'),
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

fn collapse(input: &str) -> String {
    let mapped: Vec<char> = input.chars().filter_map(|c| {
        match c {
            'б' | 'п' => Some('п'), 'в' | 'ф' => Some('ф'), 'г' | 'к' => Some('к'),
            'д' | 'т' => Some('т'), 'з' | 'с' => Some('с'), 'ж' | 'ш' => Some('ш'),
            'о' | 'а' | 'ё' => Some('а'),
            'е' | 'э' | 'я' | 'и' | 'ы' | 'й' => Some('и'),
            'у' | 'ю' => Some('у'),
            'ь' | 'ъ' => None,
            c if c.is_alphanumeric() => Some(c.to_lowercase().next().unwrap_or(c)),
            c if c.is_whitespace() => Some(' '),
            _ => None,
        }
    }).collect();
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in mapped {
        if Some(c) == prev && c != ' ' && !c.is_ascii_digit() { continue; }
        out.push(c);
        prev = Some(c);
    }
    out.trim().to_string()
}

fn is_number_word(s: &str) -> bool {
    matches!(s,
        "ноль" | "нуль" | "один" | "одна" | "одно" | "два" | "две" | "три" | "четыре" |
        "пять" | "шесть" | "семь" | "восемь" | "девять" | "десять" | "одиннадцать" |
        "двенадцать" | "тринадцать" | "четырнадцать" | "пятнадцать" | "шестнадцать" |
        "семнадцать" | "восемнадцать" | "девятнадцать" | "двадцать" | "тридцать" |
        "сорок" | "пятьдесят" | "шестьдесят" | "семьдесят" | "восемьдесят" |
        "девяносто" | "сто" | "двести" | "триста" | "четыреста" | "пятьсот" |
        "шестьсот" | "семьсот" | "восемьсот" | "девятьсот" | "тысяча" | "и"
    )
}

fn is_stopword(token: &str) -> bool {
    matches!(token.to_lowercase().as_str(),
        "и" | "а" | "но" | "или" | "да" | "же" | "ли" | "бы" |
        "в" | "во" | "на" | "с" | "со" | "к" | "ко" | "по" | "у" | "о" | "об" | "от" | "до" | "из" | "за" | "для" |
        "не" | "ни" | "что" | "как" | "это"
    )
}

fn crosses_strong_punctuation(text: &str, tokens: &[Token], start: usize, end: usize) -> bool {
    if end <= start + 1 { return false; }
    let from = tokens[start].end;
    let to = tokens[end - 1].start;
    char_slice(text, from, to).chars().any(|c| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '…'))
}

fn number_value(s: &str) -> Option<i64> {
    Some(match s {
        "ноль" | "нуль" => 0, "один" | "одна" | "одно" => 1, "два" | "две" => 2,
        "три" => 3, "четыре" => 4, "пять" => 5, "шесть" => 6, "семь" => 7,
        "восемь" => 8, "девять" => 9, "десять" => 10, "одиннадцать" => 11,
        "двенадцать" => 12, "тринадцать" => 13, "четырнадцать" => 14,
        "пятнадцать" => 15, "шестнадцать" => 16, "семнадцать" => 17,
        "восемнадцать" => 18, "девятнадцать" => 19, "двадцать" => 20,
        "тридцать" => 30, "сорок" => 40, "пятьдесят" => 50, "шестьдесят" => 60,
        "семьдесят" => 70, "восемьдесят" => 80, "девяносто" => 90, "сто" => 100,
        "двести" => 200, "триста" => 300, "четыреста" => 400, "пятьсот" => 500,
        "шестьсот" => 600, "семьсот" => 700, "восемьсот" => 800, "девятьсот" => 900,
        "тысяча" => 1000,
        _ => return None,
    })
}

fn number_sequence(words: &[String]) -> Option<String> {
    let vals: Vec<i64> = words.iter().filter(|w| w.as_str() != "и").filter_map(|w| number_value(w)).collect();
    if vals.is_empty() { return None; }
    // «два четыре» == 24, «один два» == 12: последовательность цифр без десятков/сотен.
    if vals.len() > 1 && vals.iter().all(|v| (1..=9).contains(v)) {
        return Some(vals.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(""));
    }
    let mut total = 0i64;
    let mut current = 0i64;
    for v in vals {
        if v == 1000 {
            current = if current == 0 { 1 } else { current };
            total += current * 1000;
            current = 0;
        } else if v >= 100 {
            current += v;
        } else if v >= 10 {
            current += v;
        } else {
            current += v;
        }
    }
    Some((total + current).to_string())
}

fn digit_word(c: char) -> Option<&'static str> {
    Some(match c {
        '0' => "ноль", '1' => "один", '2' => "два", '3' => "три", '4' => "четыре",
        '5' => "пять", '6' => "шесть", '7' => "семь", '8' => "восемь", '9' => "девять",
        _ => return None,
    })
}

fn digit_letter(c: char) -> Option<&'static str> {
    Some(match c {
        '0' => "о", '1' => "и", '2' => "д", '3' => "з", '4' => "ч",
        '5' => "п", '6' => "ш", '7' => "с", '8' => "в", '9' => "д",
        _ => return None,
    })
}

fn token_key_variants(text: &str, _settings: &GlossarySettings) -> Vec<String> {
    let lower = text.to_lowercase();
    if let Some(letter) = letter_name(&lower) {
        return vec![collapse(letter)];
    }
    let mut seeds = vec![lower.clone()];
    if lower.contains('c') {
        seeds.push(lower.replace('c', "s"));
    }
    let mut out: Vec<String> = Vec::new();
    for seed in seeds {
        let base = transliterate(&seed);
        let mut variants = vec![base];
        for digit in ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'] {
            if variants.len() >= MAX_VARIANTS { break; }
            if !variants.iter().any(|v| v.contains(digit)) { continue; }
            let current = variants.clone();
            for v in current {
                if let Some(word) = digit_word(digit) {
                    let w = v.replace(digit, word);
                    if !variants.contains(&w) { variants.push(w); }
                }
                if let Some(letter) = digit_letter(digit) {
                    let l = v.replace(digit, letter);
                    if !variants.contains(&l) { variants.push(l); }
                }
                if variants.len() >= MAX_VARIANTS { break; }
            }
        }
        for v in variants {
            let key = collapse(&v);
            if !key.is_empty() && !out.iter().any(|x| x == &key) { out.push(key); }
            if out.len() >= MAX_VARIANTS { break; }
        }
    }
    out
}

fn ngram_key_variants(tokens: &[Token], start: usize, end: usize, settings: &GlossarySettings) -> Vec<String> {
    let mut pieces: Vec<Vec<String>> = Vec::new();
    let mut i = start;
    while i < end {
        let lower = tokens[i].text.to_lowercase();
        if settings.normalize_numbers && is_number_word(&lower) && lower != "и" {
            let mut j = i;
            let mut words = Vec::new();
            while j < end {
                let w = tokens[j].text.to_lowercase();
                if is_number_word(&w) { words.push(w); j += 1; } else { break; }
            }
            if let Some(num) = number_sequence(&words) {
                pieces.push(vec![num]);
                i = j;
                continue;
            }
        }
        let variants = tokens[i].variants.clone();
        if variants.is_empty() { return Vec::new(); }
        pieces.push(variants);
        i += 1;
    }
    if pieces.is_empty() { return Vec::new(); }
    let sep = if settings.ignore_spaces { "" } else { " " };
    let mut combos: Vec<String> = vec![String::new()];
    for variants in pieces {
        let mut next = Vec::new();
        for prefix in &combos {
            for v in &variants {
                let mut s = prefix.clone();
                if !s.is_empty() { s.push_str(sep); }
                s.push_str(v);
                if !next.contains(&s) { next.push(s); }
                if next.len() >= MAX_VARIANTS { break; }
            }
            if next.len() >= MAX_VARIANTS { break; }
        }
        combos = next;
        if combos.is_empty() { return Vec::new(); }
    }
    if settings.ignore_spaces {
        combos.into_iter().map(|s| s.replace(' ', "")).filter(|s| !s.is_empty()).collect()
    } else {
        combos.into_iter().filter(|s| !s.is_empty()).collect()
    }
}

/// Фонетические ключи для эталона/алиаса.
pub fn term_keys(text: &str, settings: &GlossarySettings) -> Vec<String> {
    let mut tokens = tokenize(text);
    if tokens.is_empty() { return Vec::new(); }
    prepare_tokens(&mut tokens, settings);
    ngram_key_variants(&tokens, 0, tokens.len(), settings)
}

/// Optional espeak-ng G2P: returns an additional IPA-derived phonetic key.
/// The grapheme key remains the primary path, so a missing/broken espeak-ng
/// install never breaks the glossary.
pub fn espeak_keys(text: &str, settings: &GlossarySettings) -> Vec<String> {
    if !settings.use_espeak || text.trim().is_empty() { return Vec::new(); }
    let exe = if !settings.espeak_path.trim().is_empty() {
        std::path::PathBuf::from(settings.espeak_path.trim())
    } else {
        find_espeak().unwrap_or_default()
    };
    if exe.as_os_str().is_empty() || !exe.exists() { return Vec::new(); }
    let out = std::process::Command::new(&exe)
        .args(["-q", "--ipa", text])
        .output();
    let Ok(out) = out else { return Vec::new(); };
    if !out.status.success() { return Vec::new(); }
    let ipa = String::from_utf8_lossy(&out.stdout);
    let mapped = ipa_to_cyrillic(&ipa);
    let key = collapse(&mapped);
    if key.is_empty() { Vec::new() } else { vec![key] }
}

fn find_espeak() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in ["espeak-ng.exe", "espeak-ng", "espeak.exe", "espeak"] {
                let p = dir.join(name);
                if p.is_file() { return Some(p); }
            }
        }
    }
    for p in [
        r"C:\Program Files\eSpeak NG\espeak-ng.exe",
        r"C:\Program Files (x86)\eSpeak NG\espeak-ng.exe",
    ] {
        let p = std::path::PathBuf::from(p);
        if p.is_file() { return Some(p); }
    }
    None
}

fn ipa_to_cyrillic(ipa: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = ipa.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        let two = if i + 1 < chars.len() { Some((c, chars[i + 1])) } else { None };
        match two {
            Some(('t', 'ʃ')) => { out.push_str("ч"); i += 2; continue; }
            Some(('d', 'ʒ')) => { out.push_str("дж"); i += 2; continue; }
            Some(('a', 'ɪ')) => { out.push_str("ай"); i += 2; continue; }
            Some(('e', 'ɪ')) => { out.push_str("ей"); i += 2; continue; }
            Some(('o', 'ʊ')) => { out.push_str("оу"); i += 2; continue; }
            _ => {}
        }
        let mapped = match c {
            'ˈ' | 'ˌ' | '.' | '‿' | '|' | '‖' => "",
            'ː' | 'ˑ' => "",
            'a' | 'ɑ' | 'ʌ' | 'ɐ' => "а",
            'æ' => "э",
            'e' | 'ɛ' | 'ə' | 'ɜ' | 'ɘ' => "э",
            'i' | 'ɪ' | 'ɨ' | 'ʏ' | 'y' => "и",
            'o' | 'ɔ' | 'ɒ' | 'ɞ' => "о",
            'u' | 'ʊ' | 'ʉ' => "у",
            'ø' | 'œ' => "ё",
            'p' => "п", 'b' => "б", 't' => "т", 'd' => "д", 'k' => "к", 'ɡ' | 'g' => "г",
            'f' => "ф", 'v' => "в", 's' => "с", 'z' => "з", 'ʃ' => "ш", 'ʒ' => "ж",
            'θ' => "т", 'ð' => "д", 'x' | 'χ' => "х", 'ɣ' => "г", 'h' => "х",
            'm' => "м", 'n' => "н", 'ŋ' => "н", 'l' => "л", 'r' | 'ɾ' | 'ɹ' => "р",
            'j' => "й", 'w' => "в", 'ʔ' => "",
            ' ' | '\n' | '\r' | '\t' => "",
            _ => "",
        };
        out.push_str(mapped);
        i += 1;
    }
    out
}

fn weighted_levenshtein(a: &str, b: &str) -> f32 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() && b.is_empty() { return 1.0; }
    let max_len = a.len().max(b.len()) as f32;
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let dist = prev[b.len()] as f32;
    (1.0 - dist / max_len).clamp(0.0, 1.0)
}

fn jaro_winkler(a: &str, b: &str) -> f32 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() || b.is_empty() { return 0.0; }
    if a == b { return 1.0; }
    let window = (a.len().max(b.len()) / 2).saturating_sub(1);
    let mut b_used = vec![false; b.len()];
    let mut matches_a = Vec::new();
    let mut matches_b = Vec::new();
    for (i, ca) in a.iter().enumerate() {
        let lo = i.saturating_sub(window);
        let hi = (i + window + 1).min(b.len());
        for j in lo..hi {
            if !b_used[j] && *ca == b[j] {
                b_used[j] = true;
                matches_a.push(*ca);
                matches_b.push(b[j]);
                break;
            }
        }
    }
    let m = matches_a.len();
    if m == 0 { return 0.0; }
    let t = matches_a.iter().zip(matches_b.iter()).filter(|(x, y)| x != y).count() as f32 / 2.0;
    let jaro = (m as f32 / a.len() as f32 + m as f32 / b.len() as f32 + (m as f32 - t) / m as f32) / 3.0;
    let prefix = a.iter().zip(b.iter()).take(4).take_while(|(x, y)| x == y).count() as f32;
    (jaro + prefix * 0.1 * (1.0 - jaro)).clamp(0.0, 1.0)
}

/// Сходство двух фонетических ключей, 0..1.
fn similarity_keys(a: &str, b: &str) -> f32 {
    if a.is_empty() || b.is_empty() { return 0.0; }
    (0.7 * weighted_levenshtein(a, b) + 0.3 * jaro_winkler(a, b)).clamp(0.0, 1.0)
}

pub fn similarity(a: &str, b: &str) -> f32 {
    let a = collapse(a);
    let b = collapse(b);
    similarity_keys(&a, &b)
}

/// Применяет глоссарий к тексту, возвращая новый текст и список замен.
pub fn normalize(text: &str, glossary: &CompiledGlossary) -> NormalizedText {
    if text.is_empty() || glossary.is_empty() {
        return NormalizedText { text: text.to_string(), replacements: Vec::new() };
    }
    let mut tokens = tokenize(text);
    if tokens.is_empty() { return NormalizedText { text: text.to_string(), replacements: Vec::new() }; }
    prepare_tokens(&mut tokens, &glossary.settings);
    let mut out = String::new();
    let mut replacements = Vec::new();
    let mut cursor = 0usize;
    let mut i = 0usize;
    while i < tokens.len() {
        let max_len = MAX_NGRAM.min(tokens.len() - i);
        let mut best: Option<(usize, &crate::glossary::CompiledTerm, f32)> = None;
        for len in (1..=max_len).rev() {
            if len > 1 && (is_stopword(&tokens[i].text) || is_stopword(&tokens[i + len - 1].text)) { continue; }
            if crosses_strong_punctuation(text, &tokens, i, i + len) { continue; }
            let variants = ngram_key_variants(&tokens, i, i + len, &glossary.settings);
            if variants.is_empty() { continue; }
            for v in &variants {
                let Some(first) = v.chars().next() else { continue; };
                let Some(indices) = glossary.by_first.get(&first) else { continue; };
                for &idx in indices {
                    let term = &glossary.terms[idx];
                    for k in &term.keys {
                        let (lv, lk) = (v.chars().count(), k.chars().count());
                        let min_len = lv.min(lk);
                        let max_allowed = if min_len <= 4 { 0 } else if min_len <= 8 { 1 } else { 2 };
                        if lv.abs_diff(lk) > max_allowed { continue; }
                        let lev = weighted_levenshtein(v, k);
                        if lev + 0.18 < term.threshold { continue; }
                        let score = (0.7 * lev + 0.3 * jaro_winkler(v, k)).clamp(0.0, 1.0); // similarity_keys inline
                        if score + f32::EPSILON >= term.threshold {
                            if best.as_ref().map(|b| score > b.2 + 1e-6).unwrap_or(true) {
                                best = Some((len, term, score));
                            }
                        }
                    }
                }
            }
            if best.is_some() { break; }
        }
        if let Some((len, term, score)) = best {
            let start = tokens[i].start;
            let end = tokens[i + len - 1].end;
            let from = char_slice(text, start, end);
            if from == term.canonical {
                i += len;
                continue;
            }
            out.push_str(&char_slice(text, cursor, start));
            out.push_str(&term.canonical);
            replacements.push(Replacement {
                start,
                end,
                from,
                to: term.canonical.clone(),
                term_id: term.id.clone(),
                score,
            });
            cursor = end;
            i += len;
        } else {
            i += 1;
        }
    }
    out.push_str(&char_slice(text, cursor, text.chars().count()));
    NormalizedText { text: out, replacements }
}

/// Пересобирает текст из raw и оставшихся замен (для отката).
pub fn render_with_replacements(text: &str, replacements: &[Replacement]) -> String {
    if replacements.is_empty() { return text.to_string(); }
    let mut sorted = replacements.to_vec();
    sorted.sort_by_key(|r| r.start);
    let mut out = String::new();
    let mut cursor = 0usize;
    let total = text.chars().count();
    for r in sorted {
        if r.start < cursor || r.end > total || r.start >= r.end { continue; }
        out.push_str(&char_slice(text, cursor, r.start));
        out.push_str(&r.to);
        cursor = r.end;
    }
    out.push_str(&char_slice(text, cursor, total));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glossary::Glossary;

    fn compiled() -> CompiledGlossary {
        let mut g = Glossary::default();
        g.add_term("Битрикс24", vec!["би трикс".into(), "b3x".into(), "битрикс двадцать четыре".into()], None, true);
        g.add_term("PROTOFON", vec!["прото фон".into()], None, true);
        g.add_term("GigaAM v4", vec!["гига эм".into()], None, true);
        g.add_term("1С", vec!["один эс".into(), "один ц".into()], None, true);
        g.compile()
    }

    #[test]
    fn term_keys_transliterates_and_normalizes_numbers() {
        let s = GlossarySettings::default();
        let keys = term_keys("би трикс двадцать четыре", &s);
        assert!(keys.iter().any(|k| k.contains("трикс24")), "keys={keys:?}");
        let keys = term_keys("b3x", &s);
        assert!(keys.iter().any(|k| k.contains("трикс")), "keys={keys:?}");
    }

    #[test]
    fn normalizes_number_words_and_hybrid_terms() {
        let g = compiled();
        let out = normalize("поставили B3x два четыре и прото фон", &g);
        assert!(out.text.contains("Битрикс24"), "text={}", out.text);
        assert!(out.text.contains("PROTOFON"), "text={}", out.text);
    }

    #[test]
    fn normalizes_tens_and_gigaam() {
        let g = compiled();
        assert!(normalize("би трикс двадцать четыре", &g).text.contains("Битрикс24"));
        assert!(normalize("гига эм", &g).text.contains("GigaAM v4"));
    }

    #[test]
    fn normalizes_one_c_letter_names() {
        let g = compiled();
        assert!(normalize("один эс", &g).text.contains("1С"), "text={}", normalize("один эс", &g).text);
        assert!(normalize("один ц", &g).text.contains("1С"));
    }

    #[test]
    fn does_not_span_comma_or_swallow_conjunction() {
        let g = compiled();
        let out = normalize("гига эм, один эс", &g);
        assert!(out.text.contains("GigaAM v4"), "text={}", out.text);
        assert!(out.text.contains("1С"), "text={}", out.text);
        assert!(!out.text.contains("GigaAM v4 эс"), "text={}", out.text);
        let out2 = normalize("поставили B3x два четыре и прото фон", &g);
        assert!(out2.text.contains("Битрикс24 и PROTOFON"), "text={}", out2.text);
    }

    #[test]
    fn hybrid_term_matches_at_084_threshold_with_extra_digit_variants() {
        let mut g = Glossary::default();
        g.settings.threshold = 0.84;
        g.add_term("Битрикс24", vec!["b3x".into(), "би трикс".into(), "битрикс двадцать четыре".into()], None, true);
        let c = g.compile();
        let out = normalize("B3x два четыре", &c);
        assert_eq!(out.text, "Битрикс24", "reps={:?}", out.replacements);
    }

    #[test]
    fn espeak_is_optional_and_never_breaks_normalization() {
        let mut s = GlossarySettings::default();
        assert!(espeak_keys("GigaAM", &s).is_empty());
        s.use_espeak = true;
        s.espeak_path = r"C:\does-not-exist\espeak-ng.exe".to_string();
        assert!(espeak_keys("GigaAM", &s).is_empty());
        let g = compiled();
        assert!(normalize("гига эм", &g).text.contains("GigaAM v4"));
    }

    #[test]
    fn preserves_punctuation_and_ordinary_words() {
        let g = compiled();
        assert_eq!(normalize("привет", &g).text, "привет");
        let out = normalize("текст, прото фон!", &g);
        assert_eq!(out.text, "текст, PROTOFON!");
        assert_eq!(out.replacements.len(), 1);
        assert_eq!(out.replacements[0].from, "прото фон");
    }

    #[test]
    fn similarity_is_high_for_close_phonetic_keys() {
        assert!(similarity("битрикс", "бтрикс") > 0.8);
        assert!(similarity("битрикс", "птрикс") > 0.8);
        assert!(similarity("битрикс", "автомобиль") < 0.5);
    }

    #[test]
    fn render_with_replacements_restores_remaining_fragments() {
        let text = "текст, прото фон!";
        let reps = vec![Replacement { start: 7, end: 16, from: "прото фон".into(), to: "PROTOFON".into(), term_id: "p".into(), score: 1.0 }];
        assert_eq!(render_with_replacements(text, &reps), "текст, PROTOFON!");
        assert_eq!(render_with_replacements(text, &[]), text);
    }

    #[test]
    #[ignore]
    fn phonetic_perf_under_2ms() {
        let mut g = Glossary::default();
        for i in 0..50 {
            g.add_term(&format!("Термин{i}"), vec![format!("термин {i}")], None, true);
        }
        g.add_term("Битрикс24", vec!["b3x".into(), "би трикс".into()], None, true);
        let c = g.compile();
        let mut text = String::new();
        for i in 0..100 {
            text.push_str("слово ");
            if i == 50 { text.push_str("поставили B3x два четыре и прото фон "); }
        }
        let start = std::time::Instant::now();
        let iterations = 500;
        for _ in 0..iterations { let _ = normalize(&text, &c); }
        let avg_ms = start.elapsed().as_secs_f64() * 1000.0 / iterations as f64;
        eprintln!("phonetic avg = {avg_ms:.3} ms per chunk");
        assert!(avg_ms < 2.0, "normalizer too slow: {avg_ms:.3} ms");
    }
}
