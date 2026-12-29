//! Terminal UI translations.
//!
//! Text lives in `locales/<tag>.toml`; code refers to it by key through
//! [`t!`] and [`t_count!`]. To add a language, add its resource file and one
//! entry in [`LOCALES`]; the picker, `--lang`, and config validation follow.
//!
//! Lookup falls back from the active language to English, then to the key
//! itself, so an incomplete translation never blanks out part of the UI.
//!
//! The active language belongs to the terminal UI process only. `gitpane serve`
//! never activates one, which keeps bridge payloads in English for editors.

use std::collections::HashMap;
use std::fmt::{Display, Write};
use std::sync::OnceLock;
#[cfg(not(test))]
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(test)]
mod tests;

/// Config and CLI value that follows the terminal's locale environment.
pub(crate) const AUTO: &str = "auto";
/// Index of the language used by default and as the fallback for missing keys.
const FALLBACK: usize = 0;

/// One bundled language.
pub(crate) struct Locale {
    /// BCP 47 tag, as written in `[ui] language`.
    pub tag: &'static str,
    /// The language's own name, shown untranslated in the picker.
    pub name: &'static str,
    /// Lowercase tags, besides `tag`, that select this language. An alias also
    /// matches longer tags that extend it (`zh-hant` covers `zh-hant-hk`).
    aliases: &'static [&'static str],
    source: &'static str,
}

pub(crate) static LOCALES: &[Locale] = &[
    Locale {
        tag: "en",
        name: "English",
        aliases: &["en"],
        source: include_str!("locales/en.toml"),
    },
    Locale {
        tag: "zh-TW",
        name: "繁體中文（台灣）",
        aliases: &["zh-tw", "zh-hant", "zh-hk", "zh-mo"],
        source: include_str!("locales/zh-TW.toml"),
    },
];

type Catalog = HashMap<String, String>;

#[cfg(not(test))]
static ACTIVE: AtomicUsize = AtomicUsize::new(FALLBACK);

#[cfg(test)]
thread_local! {
    /// Tests run in parallel, so each one selects a language for its own
    /// thread instead of changing the process-wide value under the others.
    static TEST_ACTIVE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

fn active() -> usize {
    #[cfg(test)]
    return TEST_ACTIVE.get().unwrap_or(FALLBACK);
    #[cfg(not(test))]
    ACTIVE.load(Ordering::Relaxed)
}

fn activate(index: usize) {
    #[cfg(test)]
    TEST_ACTIVE.set(Some(index));
    #[cfg(not(test))]
    ACTIVE.store(index, Ordering::Relaxed);
}

/// Tag of the language currently shown.
pub(crate) fn active_tag() -> &'static str {
    LOCALES[active()].tag
}

/// Activate the language a config or CLI value asks for. Returns `false`, with
/// the default language active, when no bundled language matches.
pub(crate) fn set_language(requested: &str) -> bool {
    let index = if requested.trim().eq_ignore_ascii_case(AUTO) {
        // An unsupported system locale is not a configuration mistake.
        Some(environment_locale(|name| std::env::var(name).ok()).unwrap_or(FALLBACK))
    } else {
        match_locale(requested)
    };
    activate(index.unwrap_or(FALLBACK));
    index.is_some()
}

/// Resolve the POSIX locale variables; the first one set decides.
fn environment_locale(var: impl Fn(&str) -> Option<String>) -> Option<usize> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| var(name).filter(|value| !value.is_empty()))
        .and_then(|value| match_locale(&value))
}

/// Match a tag such as `zh-TW`, `zh_TW.UTF-8`, or `en_US` to a language.
fn match_locale(requested: &str) -> Option<usize> {
    let tag = requested
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .trim()
        .replace('_', "-")
        .to_ascii_lowercase();
    LOCALES
        .iter()
        .position(|locale| locale.tag.eq_ignore_ascii_case(&tag))
        .or_else(|| {
            LOCALES.iter().position(|locale| {
                locale.aliases.iter().any(|alias| {
                    tag.strip_prefix(alias)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
                })
            })
        })
}

fn parse_catalog(source: &str) -> Result<Catalog, String> {
    fn flatten(prefix: &str, table: toml::Table, catalog: &mut Catalog) -> Result<(), String> {
        for (name, value) in table {
            let key = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}.{name}")
            };
            match value {
                toml::Value::Table(table) => flatten(&key, table, catalog)?,
                toml::Value::String(text) => {
                    if catalog.insert(key.clone(), text).is_some() {
                        return Err(format!("duplicate translation key {key}"));
                    }
                }
                _ => return Err(format!("expected text at {key}")),
            }
        }
        Ok(())
    }
    let mut catalog = Catalog::new();
    let table = source
        .parse::<toml::Table>()
        .map_err(|error| error.to_string())?;
    flatten("", table, &mut catalog)?;
    Ok(catalog)
}

fn catalog(index: usize) -> &'static Catalog {
    static CATALOGS: OnceLock<Vec<OnceLock<Catalog>>> = OnceLock::new();
    let catalogs = CATALOGS.get_or_init(|| LOCALES.iter().map(|_| OnceLock::new()).collect());
    catalogs[index].get_or_init(|| {
        parse_catalog(LOCALES[index].source).unwrap_or_else(|error| {
            // Tests reject malformed resources; degrade to the fallback here.
            tracing::error!("invalid {} translations: {error}", LOCALES[index].tag);
            Catalog::new()
        })
    })
}

/// Find a message in preference order. Within one language, a count of one
/// prefers `<key>.one` and then `<key>.other`, so languages without plural
/// forms define only `other`.
fn lookup<'a>(
    catalogs: impl IntoIterator<Item = &'a Catalog>,
    key: &str,
    count: Option<usize>,
) -> Option<&'a str> {
    catalogs.into_iter().find_map(|catalog| {
        let message = match count {
            Some(1) => catalog
                .get(&format!("{key}.one"))
                .or_else(|| catalog.get(&format!("{key}.other"))),
            Some(_) => catalog.get(&format!("{key}.other")),
            None => catalog.get(key),
        };
        message.map(String::as_str)
    })
}

fn message(key: &'static str, count: Option<usize>) -> &'static str {
    let index = active();
    // The fallback catalog is only parsed when it is needed.
    let order = (index != FALLBACK)
        .then_some(index)
        .into_iter()
        .chain([FALLBACK]);
    lookup(order.map(catalog), key, count).unwrap_or(key)
}

/// Text for `key` in the active language. Prefer [`t!`].
pub(crate) fn text(key: &'static str) -> &'static str {
    message(key, None)
}

/// Text for `key` with `{name}` placeholders filled in. Prefer [`t!`].
pub(crate) fn format(key: &'static str, args: &[(&str, &dyn Display)]) -> String {
    interpolate(message(key, None), args)
}

/// Text for `key` in the plural form for `count`. Prefer [`t_count!`].
pub(crate) fn format_count(
    key: &'static str,
    count: usize,
    args: &[(&str, &dyn Display)],
) -> String {
    interpolate(message(key, Some(count)), args)
}

/// Fill placeholders in one pass, so braces inside a value (a branch or file
/// name) are never expanded. Unknown placeholders stay visible.
fn interpolate(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let value = rest.find('}').and_then(|end| {
            let (_, value) = args.iter().find(|(name, _)| *name == &rest[1..end])?;
            Some((end, value))
        });
        match value {
            Some((end, value)) => {
                let _ = write!(out, "{value}");
                rest = &rest[end + 1..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Translate a key. `t!("key")` is a `&'static str`;
/// `t!("key", name = value)` fills placeholders and returns a `String`.
macro_rules! t {
    ($key:literal) => {
        $crate::i18n::text($key)
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::format($key, &[$((stringify!($name), &$value as &dyn std::fmt::Display)),+])
    };
}

/// Translate a key with plural forms (`<key>.one`, `<key>.other`), returning a
/// `String`. The count is available to the message as `{count}`.
macro_rules! t_count {
    ($key:literal, $count:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        let count: usize = $count;
        $crate::i18n::format_count(
            $key,
            count,
            &[("count", &count as &dyn std::fmt::Display) $(, (stringify!($name), &$value as &dyn std::fmt::Display))*],
        )
    }};
}

pub(crate) use {t, t_count};
