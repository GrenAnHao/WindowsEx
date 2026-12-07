use windows::Win32::Globalization::{CP_ACP, WideCharToMultiByte};

// ---------------------------------------------------------------------------
// Fuzzy Scoring (`fuzzy_score`)
// ---------------------------------------------------------------------------

/// Case-insensitive fuzzy scorer combining exact, prefix, word-boundary substring,
/// word-initial acronym (e.g. `"vsc"` -> `"Visual Studio Code"`), and subsequence matching.
///
/// Higher scores indicate stronger matches; returns `None` when `query` does not match.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q_trimmed = query.trim();
    if q_trimmed.is_empty() {
        return (!candidate.trim().is_empty()).then_some(0);
    }
    let c_trimmed = candidate.trim();
    if c_trimmed.is_empty() {
        return None;
    }

    let q_lower = q_trimmed.to_lowercase();
    let c_lower = c_trimmed.to_lowercase();

    // 1. Exact match
    if q_lower == c_lower {
        return Some(1200);
    }

    // 2. Prefix match
    if c_lower.starts_with(&q_lower) {
        let len_penalty = (c_lower.chars().count().saturating_sub(q_lower.chars().count())) as i32;
        return Some(1000 - (len_penalty * 2).min(200));
    }

    // 3. Substring match (higher bonus if starting at a word boundary)
    if let Some(byte_idx) = c_lower.find(&q_lower) {
        let char_idx = c_lower[..byte_idx].chars().count();
        let at_word_boundary = char_idx == 0
            || c_lower[..byte_idx]
                .chars()
                .next_back()
                .is_some_and(is_word_separator);
        let base = if at_word_boundary { 860 } else { 720 };
        let pos_penalty = (char_idx as i32 * 4).min(160);
        let len_penalty = (c_lower.chars().count() as i32).min(80);
        return Some(base - pos_penalty - len_penalty);
    }

    // 4. Word-initial acronym match (e.g. "vsc" -> "Visual Studio Code", "erb" -> "Empty Recycle Bin")
    let q_chars: Vec<char> = q_lower.chars().filter(|c| !c.is_whitespace()).collect();
    if q_chars.is_empty() {
        return Some(0);
    }

    let initials: Vec<char> = extract_word_initials(c_trimmed);
    if initials.len() >= q_chars.len()
        && let Some(gap) = ordered_subsequence_gap(&q_chars, &initials)
    {
        let exact_acronym_bonus = if initials.len() == q_chars.len() { 80 } else { 0 };
        return Some(780 + exact_acronym_bonus - (gap as i32 * 12).min(150));
    }

    // 4b. Chinese Pinyin initial acronym match (e.g. "wx" -> "微信", "jsq" -> "计算器", "qqyy" -> "QQ音乐")
    if q_chars.iter().all(|c| c.is_ascii_alphabetic())
        && c_trimmed.chars().any(is_cjk_ideograph)
    {
        let py_initials: Vec<char> = extract_pinyin_initials(c_trimmed);
        if py_initials.len() >= q_chars.len() {
            let py_str: String = py_initials.iter().collect();
            if py_str == q_lower {
                return Some(960);
            }
            if py_str.starts_with(&q_lower) {
                let len_penalty = (py_initials.len() - q_chars.len()) as i32 * 4;
                return Some((920 - len_penalty).max(760));
            }
            if let Some(gap) = ordered_subsequence_gap(&q_chars, &py_initials) {
                return Some((820 - (gap as i32 * 12).min(150)).max(600));
            }
        }
    }

    // 5. Ordered fuzzy subsequence across candidate characters
    let c_chars: Vec<char> = c_lower.chars().collect();
    let mut qi = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut score: i32 = 420;

    for (ci, &ch) in c_chars.iter().enumerate() {
        if qi < q_chars.len() && ch == q_chars[qi] {
            if ci == 0 || is_word_separator(c_chars[ci - 1]) {
                score += 24;
            }
            if let Some(prev) = prev_match {
                if ci == prev + 1 {
                    score += 18;
                } else {
                    score -= ((ci - prev - 1) as i32 * 3).min(45);
                }
            } else {
                score -= (ci as i32 * 2).min(40);
            }
            prev_match = Some(ci);
            qi += 1;
        }
    }

    if qi == q_chars.len() {
        let len_penalty = (c_chars.len() as i32).min(60);
        Some((score - len_penalty).max(1))
    } else {
        None
    }
}

fn is_word_separator(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '-' | '_' | '.' | '/' | '\\' | '(' | ')' | ':')
}

fn extract_word_initials(text: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut prev_sep = true;
    let mut prev_lower = false;
    for ch in text.chars() {
        if is_word_separator(ch) {
            prev_sep = true;
            prev_lower = false;
            continue;
        }
        // Capture start of word OR CamelCase humps (e.g. "OneDrive" -> ['o', 'd']).
        if prev_sep || (prev_lower && ch.is_uppercase()) {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
        prev_sep = false;
        prev_lower = ch.is_lowercase();
    }
    out
}

fn ordered_subsequence_gap(needle: &[char], haystack: &[char]) -> Option<usize> {
    let mut ni = 0usize;
    let mut total_gap = 0usize;
    let mut last_idx: Option<usize> = None;
    for (hi, &ch) in haystack.iter().enumerate() {
        if ni < needle.len() && ch == needle[ni] {
            if let Some(prev) = last_idx {
                total_gap += hi - prev - 1;
            } else {
                total_gap += hi;
            }
            last_idx = Some(hi);
            ni += 1;
        }
    }
    (ni == needle.len()).then_some(total_gap)
}

#[inline]
pub(super) fn is_cjk_ideograph(ch: char) -> bool {
    matches!(ch as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

/// Extracts Pinyin initial letters for Chinese ideographs combined with ASCII word/CamelCase initials
/// (e.g. `"微信"` -> `['w','x']`, `"QQ音乐"` -> `['q','q','y','y']`, `"计算器"` -> `['j','s','q']`).
pub fn extract_pinyin_initials(text: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut prev_sep = true;
    let mut prev_lower = false;
    let mut prev_cjk: Option<char> = None;
    for ch in text.chars() {
        if is_word_separator(ch) {
            prev_sep = true;
            prev_lower = false;
            prev_cjk = None;
            continue;
        }
        if is_cjk_ideograph(ch) {
            let contextual = if ch == '乐'
                && matches!(prev_cjk, Some('音' | '民' | '交' | '声' | '弦' | '管' | '雅' | '礼'))
            {
                Some('y')
            } else {
                cjk_pinyin_initial(ch)
            };
            if let Some(init) = contextual {
                out.push(init);
            }
            prev_sep = true;
            prev_lower = false;
            prev_cjk = Some(ch);
            continue;
        }
        if prev_sep || (prev_lower && ch.is_uppercase()) {
            for lc in ch.to_lowercase() {
                if lc.is_ascii_alphanumeric() {
                    out.push(lc);
                }
            }
        }
        prev_sep = false;
        prev_lower = ch.is_lowercase();
        prev_cjk = None;
    }
    out
}

fn cjk_pinyin_initial(ch: char) -> Option<char> {
    // Common Level-2 / polyphonic Windows app name characters not strictly inside GB2312 Level-1
    // primary phonetic order.
    match ch {
        '讯' | '迅' => return Some('x'),
        '哔' => return Some('b'),
        '哩' | '联' | '浏' => return Some('l'),
        '酷' | '夸' => return Some('k'),
        '搜' => return Some('s'),
        '剪' => return Some('j'),
        '钉' | '度' => return Some('d'),
        '飞' => return Some('f'),
        '腾' => return Some('t'),
        '网' | '微' => return Some('w'),
        '易' | '映' => return Some('y'),
        _ => {}
    }

    // Encode single UTF-16 code unit via Windows ANSI/GBK (code page 936; fall back to CP_ACP
    // only on non-PRC code pages, explicitly passing 936 first so GB2312 boundaries always apply).
    let mut u16_buf = [0u16; 2];
    let u16_slice = ch.encode_utf16(&mut u16_buf);
    let mut gbk_buf = [0u8; 4];
    let mut used_default = windows::core::BOOL::default();
    let written = unsafe {
        WideCharToMultiByte(
            936,
            0,
            u16_slice,
            Some(&mut gbk_buf),
            None,
            Some(&mut used_default),
        )
    };
    let written = if written == 0 {
        unsafe { WideCharToMultiByte(CP_ACP, 0, u16_slice, Some(&mut gbk_buf), None, None) }
    } else {
        written
    };
    if written < 2 || used_default.as_bool() {
        return None;
    }
    let code = u16::from_be_bytes([gbk_buf[0], gbk_buf[1]]);
    const GB2312_BOUNDARIES: &[(u16, char)] = &[
        (0xB0A1, 'a'),
        (0xB0C5, 'b'),
        (0xB2C1, 'c'),
        (0xB4EE, 'd'),
        (0xB6EA, 'e'),
        (0xB7A2, 'f'),
        (0xB8C1, 'g'),
        (0xB9FE, 'h'),
        (0xBBF7, 'j'),
        (0xBFA6, 'k'),
        (0xC0AC, 'l'),
        (0xC2E8, 'm'),
        (0xC4C3, 'n'),
        (0xC5B6, 'o'),
        (0xC5BE, 'p'),
        (0xC6DA, 'q'),
        (0xC8BB, 'r'),
        (0xC8F6, 's'),
        (0xCBF0, 't'),
        (0xCDDA, 'w'),
        (0xCEF4, 'x'),
        (0xD1B9, 'y'),
        (0xD4D1, 'z'),
    ];
    if !(0xB0A1..=0xD7F9).contains(&code) {
        return None;
    }
    let mut found = None;
    for &(start, letter) in GB2312_BOUNDARIES {
        if code >= start {
            found = Some(letter);
        } else {
            break;
        }
    }
    found
}
