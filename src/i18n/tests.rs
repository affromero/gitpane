use super::*;
use std::collections::BTreeSet;

fn catalog_of(entries: &[(&str, &str)]) -> Catalog {
    entries
        .iter()
        .map(|(key, text)| (key.to_string(), text.to_string()))
        .collect()
}

/// Placeholder names in a message, ignoring literal braces.
fn placeholders(text: &str) -> BTreeSet<&str> {
    text.split('{')
        .skip(1)
        .filter_map(|rest| rest.split_once('}').map(|(name, _)| name))
        .filter(|name| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .collect()
}

/// Every key passed to `macro_name!` as a literal in the crate sources.
fn keys_in_sources(macro_name: &str) -> BTreeSet<String> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
    let mut keys = BTreeSet::new();
    for entry in walkdir::WalkDir::new(root) {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "rs")
            || path.starts_with(concat!(env!("CARGO_MANIFEST_DIR"), "/src/i18n"))
        {
            continue;
        }
        let source = std::fs::read_to_string(path).unwrap();
        for (index, _) in source.match_indices(&format!("{macro_name}!(")) {
            // `t!(` is also the tail of `format!(` and `assert!(`.
            if source[..index].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let args = source[index + macro_name.len() + 2..].trim_start();
            let key = args.strip_prefix('"').and_then(|rest| rest.split_once('"'));
            keys.insert(
                key.expect("translation keys must be literals")
                    .0
                    .to_string(),
            );
        }
    }
    keys
}

#[test]
fn every_resource_has_a_language_and_only_text_entries() {
    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/src/i18n/locales");
    let resources: BTreeSet<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".toml"))
        .collect();
    let languages = LOCALES
        .iter()
        .map(|locale| format!("{}.toml", locale.tag))
        .collect();
    assert_eq!(resources, languages);
    assert!(parse_catalog("[menu]\nwrong = true").is_err());
    assert!(parse_catalog("\"menu.open\" = 'one'\n[menu]\nopen = 'two'").is_err());
}

#[test]
fn every_language_parses_and_matches_the_reference_keys_and_placeholders() {
    let reference = parse_catalog(LOCALES[FALLBACK].source).unwrap();
    for locale in LOCALES {
        let messages =
            parse_catalog(locale.source).unwrap_or_else(|error| panic!("{}: {error}", locale.tag));
        for (key, text) in &messages {
            let original = reference
                .get(key)
                .unwrap_or_else(|| panic!("{}: `{key}` is not in en.toml", locale.tag));
            assert_eq!(
                placeholders(text),
                placeholders(original),
                "{}: placeholders of `{key}`",
                locale.tag
            );
            assert!(!text.trim().is_empty(), "{}: `{key}` is blank", locale.tag);
        }
        let missing: Vec<_> = reference
            .keys()
            // Languages without plural forms only define `.other`.
            .filter(|key| !messages.contains_key(*key) && !key.ends_with(".one"))
            .collect();
        assert!(missing.is_empty(), "{}: missing {missing:?}", locale.tag);
    }
}

#[test]
fn source_keys_and_the_reference_catalog_agree() {
    let reference = parse_catalog(LOCALES[FALLBACK].source).unwrap();
    let mut used = keys_in_sources("t");
    for key in keys_in_sources("t_count") {
        used.extend([format!("{key}.one"), format!("{key}.other")]);
    }
    let defined: BTreeSet<String> = reference.into_keys().collect();
    let undefined: Vec<_> = used.difference(&defined).collect();
    assert!(undefined.is_empty(), "missing from en.toml: {undefined:?}");
    let unused: Vec<_> = defined.difference(&used).collect();
    assert!(unused.is_empty(), "unused in en.toml: {unused:?}");
}

#[test]
fn missing_text_falls_back_to_the_default_language_and_then_the_key() {
    let en = catalog_of(&[
        ("a", "A"),
        ("b", "B"),
        ("n.one", "{count} file"),
        ("n.other", "{count} files"),
        ("m.one", "one"),
        ("m.other", "many"),
    ]);
    let zh = catalog_of(&[("a", "甲"), ("n.other", "{count} 個檔案")]);
    let find = |key, count| lookup([&zh, &en], key, count);
    assert_eq!(find("a", None), Some("甲"));
    assert_eq!(find("b", None), Some("B"));
    assert_eq!(find("absent", None), None);
    // A language without a singular form uses its own plural, not English.
    assert_eq!(find("n", Some(1)), Some("{count} 個檔案"));
    assert_eq!(find("m", Some(1)), Some("one"));
    assert_eq!(find("m", Some(2)), Some("many"));
    assert_eq!(text("no.such.key"), "no.such.key");
}

#[test]
fn placeholders_are_filled_once_and_unknown_ones_stay_visible() {
    let args: &[(&str, &dyn Display)] = &[("name", &"{count}"), ("count", &3)];
    assert_eq!(interpolate("{count}：{name}", args), "3：{count}");
    assert_eq!(
        interpolate("stash@{0} {typo} {", args),
        "stash@{0} {typo} {"
    );
}

#[test]
fn language_requests_match_tags_locales_and_aliases() {
    for (requested, expected) in [
        ("en", Some("en")),
        ("en_US.UTF-8", Some("en")),
        ("zh-TW", Some("zh-TW")),
        ("zh_TW.UTF-8", Some("zh-TW")),
        ("zh-TW-x-office", Some("zh-TW")),
        ("ZH-tw", Some("zh-TW")),
        ("zh-Hant-HK", Some("zh-TW")),
        ("zh_HK", Some("zh-TW")),
        // Simplified Chinese readers should not silently get Traditional.
        ("zh-CN", None),
        ("english", None),
        ("C", None),
        ("", None),
    ] {
        let found = match_locale(requested).map(|index| LOCALES[index].tag);
        assert_eq!(found, expected, "{requested}");
    }
    let env = |vars: &'static [(&str, &str)]| {
        environment_locale(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        })
        .map(|index| LOCALES[index].tag)
    };
    assert_eq!(env(&[("LANG", "zh_TW.UTF-8")]), Some("zh-TW"));
    assert_eq!(
        env(&[("LC_ALL", ""), ("LC_MESSAGES", "en_GB"), ("LANG", "zh_TW")]),
        Some("en")
    );
    assert_eq!(env(&[("LC_ALL", "C"), ("LANG", "zh_TW")]), None);
}

#[test]
fn switching_languages_changes_text_and_unknown_languages_use_english() {
    assert_eq!(active_tag(), "en");
    assert_eq!(text("language.title"), "Language");
    assert!(set_language("zh-TW"));
    assert_eq!(text("language.title"), "語言");
    assert_eq!(t!("language.changed", name = "X"), "語言：X");
    // The active filter includes ready and blocked tasks as well.
    let active = text("tasks.filter_active");
    assert_ne!(active, text("tasks.readiness_in_progress"));
    assert!(text("help.cycle_task_state").contains(active));
    assert!(!set_language("xx"));
    assert_eq!(active_tag(), "en");
    assert_eq!(text("language.title"), "Language");
}
