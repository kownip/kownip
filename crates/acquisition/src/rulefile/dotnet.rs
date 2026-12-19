//! Patterns of Sonarr and Radarr. They are written for .NET, and a few plain
//! characters there are syntax in kownip's engines.

/// Why a pattern stays out.
pub(super) const SUBTRACTION: &str =
    "Its pattern has a list in a list, such as [a-z-[aeiou]]. kownip's patterns do not have it.";

/// `pattern` with the same meaning in kownip. Only characters that kownip
/// would read in another way get a backslash, or lose one:
///
/// - `[` inside a list (`[([]`), and a second `&`, `~` or `-` there;
/// - `{` that begins no repeat (`(?<!{)`, and also `a{,3}`);
/// - `\<` and `\>`, plain characters in .NET and word edges in kownip.
pub(super) fn pattern(pattern: &str) -> Result<String, String> {
    let c: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\\' => i = escape(&c, i, &mut out),
            '[' => i = list(&c, i, &mut out)?,
            '{' if !repeats(&c[i..]) => {
                out.push_str("\\{");
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    Ok(out)
}

fn escape(c: &[char], i: usize, out: &mut String) -> usize {
    match c.get(i + 1) {
        Some(edge @ ('<' | '>')) => out.push(*edge),
        // The braces of `\p{L}` are not a repeat.
        Some('p' | 'P') if c.get(i + 2) == Some(&'{') => {
            let end = c[i..].iter().position(|c| *c == '}');
            let end = end.map_or(c.len(), |n| i + n + 1);
            out.extend(&c[i..end]);
            return end;
        }
        Some(other) => out.extend(['\\', *other]),
        None => out.push('\\'),
    }
    i + 2
}

/// Copies the list of characters that starts at `i`, and gives the place
/// after it.
fn list(c: &[char], i: usize, out: &mut String) -> Result<usize, String> {
    out.push('[');
    let mut i = i + 1;
    if c.get(i) == Some(&'^') {
        out.push('^');
        i += 1;
    }
    let first = i;
    while i < c.len() {
        match c[i] {
            '\\' => {
                i = escape(c, i, out);
                continue;
            }
            // In first place it is a plain character.
            ']' if i > first => {
                out.push(']');
                return Ok(i + 1);
            }
            '[' if (i > first + 1 && c[i - 1] == '-') || c.get(i + 1) == Some(&':') => {
                return Err(SUBTRACTION.to_string());
            }
            '[' | ']' => out.extend(['\\', c[i]]),
            twice @ ('&' | '~' | '-') if i > first && c[i - 1] == twice => {
                out.extend(['\\', twice]);
            }
            other => out.push(other),
        }
        i += 1;
    }
    Ok(i)
}

/// Whether the text starts with a repeat: `{2}`, `{2,}` or `{2,5}`.
fn repeats(c: &[char]) -> bool {
    let Some(end) = c.iter().position(|c| *c == '}') else {
        return false;
    };
    let digits = |part: &[char]| part.iter().all(char::is_ascii_digit);
    match c[1..end].iter().position(|c| *c == ',') {
        None => end > 1 && digits(&c[1..end]),
        Some(comma) => comma > 0 && digits(&c[1..=comma]) && digits(&c[comma + 2..end]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_characters_of_dotnet_stay_plain() {
        for (from, to) in [
            (r"\bweb[ ._-]?dl\b", r"\bweb[ ._-]?dl\b"),
            (r"dual[([]x[])]|y", r"dual[(\[]x[\])]|y"),
            (r"[^][]", r"[^\]\[]"),
            (r"[-[]", r"[-\[]"),
            (r"[a&&b~~c]", r"[a&\&b~\~c]"),
            (r"[+--]", r"[+-\-]"),
            (r"[\[\]\\-]", r"[\[\]\\-]"),
            (r"(?<!{)edition", r"(?<!\{)edition"),
            (r"a{2}b{2,}c{2,5}d", r"a{2}b{2,}c{2,5}d"),
            (r"a{,3}{}{x}{", r"a\{,3}\{}\{x}\{"),
            (r"\<b\>[\<]", r"<b>[<]"),
            (r"\p{L}{2}\{", r"\p{L}{2}\{"),
            (r"a\", r"a\"),
        ] {
            assert_eq!(pattern(from).as_deref(), Ok(to), "{from}");
        }
        for out in [r"[a-z-[aeiou]]", r"[[:alpha:]]"] {
            assert_eq!(pattern(out).unwrap_err(), SUBTRACTION, "{out}");
        }
    }
}
