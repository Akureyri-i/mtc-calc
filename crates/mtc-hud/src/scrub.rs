//! Takes the Windows user's own folders and name out of text bound for the log, so a log or a
//! problem report passed around carries no user name.
//!
//! In order: each user folder variable's value (in any letter case, with either slash, in its
//! 8.3 short and its long form) becomes `%VAR%`; the folder after any `\Users\` (another drive, a
//! OneDrive folder) becomes `%USERNAME%`; the user's name, and the profile folder's name, become
//! `%USERNAME%` where they stand as a whole path segment, and everywhere else only when the name
//! cannot be an ordinary word or number of the log (it has a character outside ASCII, or letters
//! mixed with digits or punctuation).

use std::sync::OnceLock;

/// The variables whose values are the user's own folders.
const FOLDER_VARS: [&str; 8] = ["LOCALAPPDATA", "APPDATA", "TEMP", "TMP", "OneDriveCommercial", "OneDriveConsumer", "OneDrive", "USERPROFILE"];
/// A value shorter than this (characters) is not taken: `C:\` for a profile at a drive's root.
const MIN_FOLDER_CHARS: usize = 6;
/// Folders under `\Users\` that belong to nobody.
const SHARED_PROFILES: [&str; 4] = ["Public", "Default", "Default User", "All Users"];
const USER_TOKEN: &str = "%USERNAME%";

pub struct Scrubber {
    /// (value, replacement), longest first.
    folders: Vec<(Vec<char>, String)>,
    /// The user's names: matched as path segments; the bool says also anywhere in the text.
    names: Vec<(Vec<char>, bool)>,
}

static SCRUBBER: OnceLock<Scrubber> = OnceLock::new();

/// `text` with the user's folders and name taken out (the scrubber of this process's user).
pub fn scrub(text: &str) -> String {
    SCRUBBER.get_or_init(Scrubber::of_this_user).apply(text)
}

impl Scrubber {
    fn of_this_user() -> Self {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let folders: Vec<(String, String)> = FOLDER_VARS.iter().filter_map(|&n| var(n).map(|v| (n.to_owned(), v))).collect();
        let mut names: Vec<String> = var("USERNAME").into_iter().collect();
        if let Some(profile) = var("USERPROFILE") {
            for form in path_forms(&profile) {
                if let Some(last) = form.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next() {
                    names.push(last.to_owned());
                }
            }
        }
        Self::new(&folders, &names)
    }

    /// From folder variables (name, value) and the user's names; each folder value is taken in its
    /// 8.3 short and long forms too where the system has them.
    pub fn new(folders: &[(String, String)], names: &[String]) -> Self {
        let mut out: Vec<(Vec<char>, String)> = Vec::new();
        for (var, value) in folders {
            for form in path_forms(value) {
                let form = form.trim_end_matches(['\\', '/']);
                let chars: Vec<char> = form.chars().collect();
                let root = chars.len() <= 3 && chars.get(1) == Some(&':');
                if chars.len() < MIN_FOLDER_CHARS || root || out.iter().any(|(c, _)| same(c, &chars)) {
                    continue;
                }
                out.push((chars, format!("%{var}%")));
            }
        }
        out.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        let mut kept: Vec<(Vec<char>, bool)> = Vec::new();
        for name in names {
            let chars: Vec<char> = name.trim().chars().collect();
            if chars.is_empty() || kept.iter().any(|(c, _)| same(c, &chars)) {
                continue;
            }
            kept.push((chars.clone(), distinctive(&chars)));
        }
        Self { folders: out, names: kept }
    }

    pub fn apply(&self, text: &str) -> String {
        let mut out = text.to_owned();
        if out.contains(['\\', '/']) {
            for (value, token) in &self.folders {
                out = replace(&out, value, token, |t, _, end| at_boundary(t, end));
            }
            out = scrub_users_folder(&out);
            for (name, _) in &self.names {
                out = replace(&out, name, USER_TOKEN, |t, start, end| t[..start].ends_with(is_sep) && at_boundary(t, end));
            }
        }
        for (name, _) in self.names.iter().filter(|n| n.1) {
            out = replace(&out, name, USER_TOKEN, |_, _, _| true);
        }
        out
    }
}

fn is_sep(c: char) -> bool {
    c == '\\' || c == '/'
}

fn same_char(a: char, b: char) -> bool {
    a == b || (is_sep(a) && is_sep(b)) || a.to_lowercase().eq(b.to_lowercase())
}

fn same(a: &[char], b: &[char]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| same_char(x, y))
}

/// Whether a path segment or folder ends at byte `end` of `text`: the end, a slash, or a character
/// a name does not run on into.
fn at_boundary(text: &str, end: usize) -> bool {
    text[end..].chars().next().is_none_or(|c| is_sep(c) || !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '~' | '$')))
}

/// A name that cannot be an ordinary word or number of the log: a character outside ASCII, or
/// letters mixed with digits or punctuation.
fn distinctive(name: &[char]) -> bool {
    let letters = name.iter().any(|c| c.is_ascii_alphabetic());
    let others = name.iter().any(|c| c.is_ascii_digit() || c.is_ascii_punctuation());
    name.iter().any(|c| !c.is_ascii()) || (letters && others && name.len() >= 4)
}

/// `text` with every match of `pat` (letter case and slash insensitive) for which `keep(text,
/// start, end)` holds replaced by `token`.
fn replace(text: &str, pat: &[char], token: &str, keep: impl Fn(&str, usize, usize) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if let Some(end) = match_at(text, i, pat)
            && keep(text, i, end)
        {
            out.push_str(token);
            i = end;
            continue;
        }
        let c = text[i..].chars().next().expect("char at a boundary");
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// The byte where `pat` ends when `text[i..]` starts with it.
fn match_at(text: &str, i: usize, pat: &[char]) -> Option<usize> {
    let mut chars = text[i..].char_indices();
    for &p in pat {
        let (_, c) = chars.next()?;
        if !same_char(c, p) {
            return None;
        }
    }
    Some(chars.next().map_or(text.len(), |(j, _)| i + j))
}

/// The folder after each `\Users\` (any drive, either slash) as `%USERNAME%`, unless it is a
/// shared one or already a variable.
fn scrub_users_folder(text: &str) -> String {
    let users: Vec<char> = "\\Users\\".chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if let Some(seg_start) = match_at(text, i, &users) {
            let rest = &text[seg_start..];
            let seg_len = rest.find(|c: char| is_sep(c) || matches!(c, '"' | '\'' | ')' | ']' | ',' | ';' | '\r' | '\n')).unwrap_or(rest.len());
            let seg = &rest[..seg_len];
            let shared = SHARED_PROFILES.iter().any(|s| s.eq_ignore_ascii_case(seg.trim()));
            out.push_str(&text[i..seg_start]);
            out.push_str(if seg.is_empty() || shared || seg.starts_with('%') { seg } else { USER_TOKEN });
            i = seg_start + seg_len;
            continue;
        }
        let c = text[i..].chars().next().expect("char at a boundary");
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// A path as given and in its 8.3 short and long forms where the system has them.
fn path_forms(path: &str) -> Vec<String> {
    let mut forms = vec![path.to_owned()];
    for form in [short_form(path), long_form(path)].into_iter().flatten() {
        if !forms.iter().any(|f| f.eq_ignore_ascii_case(&form)) {
            forms.push(form);
        }
    }
    forms
}

fn short_form(path: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    let wide = windows::core::HSTRING::from(path);
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetShortPathNameW(&wide, Some(&mut buf)) } as usize;
    (n > 0 && n < buf.len()).then(|| String::from_utf16_lossy(&buf[..n]))
}

fn long_form(path: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::GetLongPathNameW;
    let wide = windows::core::HSTRING::from(path);
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetLongPathNameW(&wide, Some(&mut buf)) } as usize;
    (n > 0 && n < buf.len()).then(|| String::from_utf16_lossy(&buf[..n]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrubber(name: &str) -> Scrubber {
        let profile = format!(r"C:\Users\{name}");
        let folders = [
            ("LOCALAPPDATA".to_owned(), format!(r"{profile}\AppData\Local")),
            ("APPDATA".to_owned(), format!(r"{profile}\AppData\Roaming")),
            ("USERPROFILE".to_owned(), profile.clone()),
        ];
        Scrubber::new(&folders, &[name.to_owned()])
    }

    #[test]
    fn folder_values_in_any_case_and_slash() {
        let s = scrubber("Zhang3");
        assert_eq!(s.apply(r"Log file: C:\Users\Zhang3\AppData\Local\MTC Calculator\logs\hud.log"), r"Log file: %LOCALAPPDATA%\MTC Calculator\logs\hud.log");
        assert_eq!(s.apply("Game fonts: c:/users/zhang3/appdata/local/Roblox/Versions/v/content/fonts"), "Game fonts: %LOCALAPPDATA%/Roblox/Versions/v/content/fonts");
        assert_eq!(s.apply(r"C:\Users\Zhang3\Desktop\x.txt"), r"%USERPROFILE%\Desktop\x.txt");
        // A folder that only starts like a variable's value stays (LocalLow is not Local).
        assert_eq!(s.apply(r"C:\Users\Zhang3\AppData\LocalLow\x"), r"%USERPROFILE%\AppData\LocalLow\x");
    }

    #[test]
    fn the_name_in_other_paths() {
        let s = scrubber("Zhang3");
        assert_eq!(s.apply(r"D:\Users\zhang3\Roblox"), r"D:\Users\%USERNAME%\Roblox");
        assert_eq!(s.apply(r"E:\Games\ZHANG3\Bloxstrap\Versions"), r"E:\Games\%USERNAME%\Bloxstrap\Versions");
        assert_eq!(s.apply(r"C:\Users\Someone Else\OneDrive\fonts"), r"C:\Users\%USERNAME%\OneDrive\fonts");
        assert_eq!(s.apply(r"C:\Users\Public\Desktop"), r"C:\Users\Public\Desktop");
        // A distinctive name goes wherever it stands.
        assert_eq!(s.apply("player zhang3 here"), "player %USERNAME% here");
    }

    #[test]
    fn a_short_or_common_name_only_as_a_path_segment() {
        for name in ["Map", "40917", "Owner"] {
            let s = scrubber(name);
            let line = format!(r"Map: Rohkstov · 40917 frames · Owner row · D:\Games\{name}\fonts");
            assert_eq!(s.apply(&line), format!(r"Map: Rohkstov · 40917 frames · Owner row · D:\Games\{USER_TOKEN}\fonts"), "{name}");
        }
        // Inside a longer segment it stays.
        assert_eq!(scrubber("Map").apply(r"D:\Maps\x"), r"D:\Maps\x");
    }

    #[test]
    fn a_profile_at_a_drive_root_is_not_taken() {
        let s = Scrubber::new(&[("USERPROFILE".to_owned(), r"C:\".to_owned())], &["Bob".to_owned()]);
        assert_eq!(s.apply(r"Log file: C:\MTC\hud.log"), r"Log file: C:\MTC\hud.log");
    }
}
