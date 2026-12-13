//! Text placeholders with options: `{USERNAME}` and `{LOBBY_NAME}` as they are, or fitted to what a program
//! accepts, e.g. a room nickname of 4-20 characters of `a-z A-Z 0-9 . _ -` and space:
//!
//! `{NAME_<min>_<max>}`, `{NAME_<min>_<max>_"<forbidden>"}`, `{NAME_<min>_<max>_"<forbidden>"_"<fill>"}`
//!
//! 1. Every forbidden character is replaced by `fill`, default `_`, `""` removes them
//! 2. Longer than `max` characters, `0` = no maximum: cut to `max`.
//! 3. Shorter than `min`: filled up with `fill`, `_` if `fill` is empty
//!
//! `forbidden` is written like a regex character class without brackets: single characters and ranges
//! (`a-z`), a leading `^` forbids everything that is NOT listed, `"^a-zA-Z0-9._-"`. `\-`, `\^`, `\\`, `\"` are
//! the literal characters, a `-` at the start or end is literal too. Example for such a nickname:
//! `{USERNAME_4_20_"^a-zA-Z0-9._-"}`.

use std::collections::HashMap;

/// The variables that take options
pub const TEXT_OPTION_VARS: [&str; 2] = ["USERNAME", "LOBBY_NAME"];

/// A set of characters: listed ones and ranges, or everything else, `inverted`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharSet {
    inverted: bool,
    ranges: Vec<(char, char)>,
}

impl CharSet {
    /// Character set from a spec like a-z0-9 or ^a-z
    ///
    /// # Arguments
    /// * `spec` - spec
    ///
    /// # Returns
    /// CharSet
    pub fn parse(spec: &str) -> CharSet {
        // (character, was escaped)
        let mut chars: Vec<(char, bool)> = Vec::new();
        let mut it = spec.chars();
        while let Some(c) = it.next() {
            if c == '\\' {
                match it.next() {
                    Some('n') => chars.push(('\n', true)),
                    Some('t') => chars.push(('\t', true)),
                    Some(other) => chars.push((other, true)),
                    None => chars.push(('\\', true)),
                }
            } else {
                chars.push((c, false));
            }
        }
        let mut inverted = false;
        if chars.first() == Some(&('^', false)) {
            inverted = true;
            chars.remove(0);
        }
        let mut ranges = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            let (c, _) = chars[i];
            let is_range = i + 2 < chars.len() && chars[i + 1] == ('-', false);
            if is_range {
                let (end, _) = chars[i + 2];
                ranges.push(if c <= end { (c, end) } else { (end, c) });
                i += 3;
            } else {
                ranges.push((c, c));
                i += 1;
            }
        }
        CharSet { inverted, ranges }
    }

    /// Helper Method: Character in the ranges
    ///
    /// # Arguments
    /// * `c` - character
    ///
    /// # Returns
    /// true if listed
    fn listed(&self, c: char) -> bool {
        self.ranges.iter().any(|(a, b)| *a <= c && c <= *b)
    }

    /// Whether `c` is forbidden by this set
    ///
    /// # Arguments
    /// * `c` - char
    ///
    /// # Returns
    /// bool
    pub fn forbids(&self, c: char) -> bool {
        self.listed(c) != self.inverted
    }
}

/// Fits `value` to the options, see the module comment
///
/// # Arguments
/// * `value` - &str
/// * `min` - usize
/// * `max` - usize
/// * `forbidden` - Option<&CharSet>
/// * `fill` - &str
///
/// # Returns
/// String
pub fn fit_text(value: &str, min: usize, max: usize, forbidden: Option<&CharSet>, fill: &str) -> String {
    let mut out: Vec<char> = Vec::new();
    for c in value.chars() {
        match forbidden {
            Some(set) if set.forbids(c) => out.extend(fill.chars()),
            _ => out.push(c),
        }
    }
    let max = if max == 0 { usize::MAX } else { max };
    let min = min.min(max);
    out.truncate(max);
    let pad: Vec<char> = if fill.is_empty() { vec!['_'] } else { fill.chars().collect() };
    let mut i = 0;
    while out.len() < min {
        out.push(pad[i % pad.len()]);
        i += 1;
    }
    out.into_iter().collect()
}

/// The parsed options of one placeholder, `{NAME_<min>_<max>}`
#[derive(Debug, PartialEq)]
struct Options {
    name: &'static str,
    min: usize,
    max: usize,
    forbidden: Option<String>,
    fill: Option<String>,
    /// Byte length of the whole placeholder, braces included
    len: usize,
}

/// Helper Method: Reads `""` at the start of `s`, escapes kept for `CharSet::parse`, returns the raw content and the
/// bytes consumed
///
/// # Arguments
/// * `s` - &str
///
/// # Returns
/// Option<(String, usize)>
fn quoted(s: &str) -> Option<(String, usize)> {
    let mut chars = s.char_indices();
    if chars.next()?.1 != '"' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for (i, c) in chars {
        if escaped {
            out.push('\\');
            out.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            return Some((out, i + 1));
        } else {
            out.push(c);
        }
    }
    None
}

/// Helper Method: Leading number of a text
///
/// # Arguments
/// * `s` - text
///
/// # Returns
/// Value and digit count, None without digits
fn number(s: &str) -> Option<(usize, usize)> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    Some((s[..digits].parse().ok()?, digits))
}

/// Helper Method: Parses a placeholder with options at the start of `s`, which starts with `{`
///
/// # Arguments
/// * `s` - &str
///
/// # Returns
/// Option<Options>
fn parse_options(s: &str) -> Option<Options> {
    let body = s.strip_prefix('{')?;
    let name = TEXT_OPTION_VARS.iter().find(|n| body.starts_with(&format!("{}_", n)))?;
    let mut pos = 1 + name.len() + 1;
    let (min, n) = number(&s[pos..])?;
    pos += n;
    let rest = s[pos..].strip_prefix('_')?;
    pos += 1;
    let (max, n) = number(rest)?;
    pos += n;
    let mut quoted_args = Vec::new();
    while quoted_args.len() < 2 {
        let Some(rest) = s[pos..].strip_prefix('_') else { break };
        let (arg, n) = quoted(rest)?;
        quoted_args.push(arg);
        pos += 1 + n;
    }
    if !s[pos..].starts_with('}') {
        return None;
    }
    let mut it = quoted_args.into_iter();
    Some(Options { name, min, max, forbidden: it.next(), fill: it.next(), len: pos + 1 })
}

/// Helper Method: Unescapes the fill text, `\"`, `\\`, `\n`, `\t`
///
/// # Arguments
/// * `raw` - &str
///
/// # Returns
/// String
fn unescape(raw: &str) -> String {
    let mut out = String::new();
    let mut it = raw.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Replaces every placeholder with options in `input`. One whose variable is not available in this phase becomes
/// the plain `{NAME}`, so the usual check reports it as unknown
///
/// # Arguments
/// * `input` - &str
/// * `vars` - &HashMap<String, String>
///
/// # Returns
/// String
pub fn replace_text_options(input: &str, vars: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let candidate = &rest[open..];
        match parse_options(candidate) {
            Some(opt) => {
                match vars.get(opt.name) {
                    Some(value) => {
                        let set = opt.forbidden.as_deref().map(CharSet::parse);
                        let fill = opt.fill.as_deref().map(unescape).unwrap_or_else(|| "_".to_string());
                        out.push_str(&fit_text(value, opt.min, opt.max, set.as_ref(), &fill));
                    }
                    None => out.push_str(&format!("{{{}}}", opt.name)),
                }
                rest = &candidate[opt.len..];
            }
            None => {
                out.push('{');
                rest = &candidate[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[path = "../../tests/library/text_placeholder_test.rs"]
mod tests;
