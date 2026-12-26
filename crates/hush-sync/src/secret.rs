//! Telling keys from ordinary text, and hiding them.

const HIDDEN: &str = "(hidden)";

const PREFIXES: [&str; 17] = [
    "sk-",
    "sk_",
    "pk_live",
    "rk_live",
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "AKIA",
    "AIza",
    "npm_",
    "hf_",
    "eyJ",
    "-----BEGIN",
];

/// Names of variables, headers and options that usually carry a secret.
pub fn is_sensitive_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "token",
        "key",
        "secret",
        "password",
        "passwd",
        "credential",
        "auth",
        "cookie",
        "bearer",
    ]
    .iter()
    .any(|word| name.contains(word))
}

pub fn is_variable(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !looks_like_key(name)
}

pub fn looks_like_key(text: &str) -> bool {
    let lower = text.trim_start().to_ascii_lowercase();
    ["bearer ", "basic "].iter().any(|p| lower.starts_with(p)) || words(text).any(is_key)
}

fn is_separator(c: char) -> bool {
    c.is_whitespace() || "/:=,;&?@'\"()[]{}<>`|#".contains(c)
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(is_separator)
}

fn is_key(word: &str) -> bool {
    let prefixed = |p: &&str| word.starts_with(*p) && word.len() >= p.len() + 8;
    if PREFIXES.iter().any(prefixed) {
        return true;
    }
    let hex = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
    let uuid = word.len() == 36 && word.split('-').map(str::len).eq([8, 4, 4, 4, 12]);
    if uuid && word.split('-').all(hex) {
        return true;
    }
    // Slugs and package names are long too, but made of short words.
    word.split(['-', '_', '.']).any(|run| {
        let digits = run.bytes().filter(u8::is_ascii_digit).count();
        run.len() >= 20 && digits >= 2 && digits < run.len() && entropy(run) > 3.0
    })
}

/// Bits per character.
fn entropy(text: &str) -> f64 {
    let mut counts = [0u32; 256];
    text.bytes().for_each(|b| counts[b as usize] += 1);
    let total = text.len() as f64;
    let share = counts.iter().filter(|n| **n > 0).map(|n| *n as f64 / total);
    share.map(|p| -p * p.log2()).sum()
}

/// The text with everything that looks like a key replaced.
pub fn mask(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut hide_next = false;
    for piece in text.split_inclusive(is_separator) {
        let word = piece.trim_end_matches(is_separator);
        if !word.is_empty() && (is_key(word) || hide_next) {
            out.push_str(HIDDEN);
            out.push_str(&piece[word.len()..]);
        } else {
            out.push_str(piece);
        }
        if !word.is_empty() {
            let lower = word.to_ascii_lowercase();
            hide_next = lower == "bearer" || lower == "basic";
        }
    }
    out
}

/// The variable named by `${NAME}`, `{env:NAME}` or `${credential:NAME}`, and whether
/// `Bearer` stood before it.
pub fn reference(value: &str) -> Option<(&str, bool)> {
    let (rest, bearer) = match value.strip_prefix("Bearer ") {
        Some(rest) => (rest, true),
        None => (value, false),
    };
    let name = ["${credential:", "{env:", "${"]
        .iter()
        .find_map(|open| rest.strip_prefix(open))?
        .strip_suffix('}')?;
    is_variable(name).then_some((name, bearer))
}

/// One value from someone's `env` or `headers`. Only references and values the manifest
/// has too are shown.
pub fn mask_value(value: &str, known: Option<&str>) -> String {
    match reference(value).is_some() || known == Some(value) {
        true => value.into(),
        false => HIDDEN.into(),
    }
}

/// `--token abc` and `--token=abc`, whatever `abc` looks like.
pub fn mask_args(args: &[&str]) -> Vec<String> {
    let mut hide = false;
    args.iter()
        .map(|arg| {
            let option = arg.starts_with('-');
            if std::mem::take(&mut hide) && !option {
                return HIDDEN.into();
            }
            match arg.split_once('=') {
                Some((name, _)) if is_sensitive_name(name) => format!("{name}={HIDDEN}"),
                _ => {
                    hide = option && is_sensitive_name(arg);
                    mask(arg)
                }
            }
        })
        .collect()
}

/// A URL without its user, query values and anything else that looks like a key.
pub fn mask_url(url: &str) -> String {
    let (base, query) = url
        .split_once('?')
        .map_or((url, None), |(b, q)| (b, Some(q)));
    let base = match base.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = rest
                .split_once('/')
                .map_or((rest, None), |(h, p)| (h, Some(p)));
            let host = match host.rsplit_once('@') {
                Some((_, host)) => format!("{HIDDEN}@{host}"),
                None => host.into(),
            };
            let path = path.map(|p| format!("/{}", mask(p))).unwrap_or_default();
            format!("{scheme}://{host}{path}")
        }
        None => mask(base),
    };
    match query {
        None => base,
        Some(query) => {
            let pairs = query.split('&').map(|pair| {
                let name = pair.split('=').next().unwrap_or_default();
                format!("{name}={HIDDEN}")
            });
            format!("{base}?{}", pairs.collect::<Vec<_>>().join("&"))
        }
    }
}

pub fn url_has_login(url: &str) -> bool {
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let host = base.split_once("://").map_or(base, |(_, rest)| rest);
    let host = host.split('/').next().unwrap_or_default();
    let name = |pair: &str| pair.split('=').next().unwrap_or_default().to_owned();
    host.contains('@') || query.split('&').any(|p| is_sensitive_name(&name(p)))
}
