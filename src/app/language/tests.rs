use super::*;
use crossterm::event::KeyEvent;

fn app(dir: &std::path::Path) -> App {
    App::new(Config {
        root_dirs: vec![],
        write_target_override: Some(dir.join("config.toml")),
        ..Config::default()
    })
    .unwrap()
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    crate::components::test_screen(width, height, |frame| app.draw(frame).unwrap())
}

fn press(app: &mut App, key: KeyCode) -> Option<Action> {
    app.handle_key_event(KeyEvent::from(key)).unwrap();
    std::iter::from_fn(|| app.action_rx.try_recv().ok()).last()
}

#[tokio::test]
async fn picking_a_language_switches_the_screen_and_persists_the_choice() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    assert!(matches!(
        press(&mut app, KeyCode::Char('L')),
        Some(Action::OpenLanguagePicker)
    ));
    app.open_language_picker();
    assert!(screen(&mut app, 120, 40).contains("繁體中文"));

    // English is highlighted first, so the next entry is Traditional Chinese.
    press(&mut app, KeyCode::Down);
    let Some(Action::PickerChose(value)) = press(&mut app, KeyCode::Enter) else {
        panic!("Enter must choose the highlighted language");
    };
    assert_eq!(value, "zh-TW");
    app.picker.hide();
    app.error_message = Some(("Old warning".to_string(), Instant::now()));
    app.commit_language(&value).unwrap();
    assert!(screen(&mut app, 120, 40).contains("語言：繁體中文"));
    let saved: Config =
        toml::from_str(&std::fs::read_to_string(dir.path().join("config.toml")).unwrap()).unwrap();
    assert_eq!(saved.ui.language, "zh-TW");

    app.commit_language("en").unwrap();
    assert!(screen(&mut app, 120, 40).contains("language: English"));
}

#[tokio::test]
async fn a_failed_language_save_keeps_the_previous_interface_and_setting() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    std::fs::create_dir(dir.path().join("config.toml")).unwrap();
    app.commit_language("zh-TW").unwrap();
    assert!(
        app.error_message
            .as_ref()
            .unwrap()
            .0
            .contains("save failed")
    );
    assert_eq!(i18n::active_tag(), "en");
    assert_eq!(app.config.ui.language, "en");
}

#[tokio::test]
async fn the_picker_highlights_the_cli_choice_without_saving_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.config.ui.language = "auto".into();
    crate::activate_language(&mut app.config, Some("zh-TW".into()));
    app.config.save().unwrap();
    let saved: Config =
        toml::from_str(&std::fs::read_to_string(dir.path().join("config.toml")).unwrap()).unwrap();
    assert_eq!(saved.ui.language, "auto");
    app.open_language_picker();
    let Some(Action::PickerChose(value)) = press(&mut app, KeyCode::Enter) else {
        panic!("Enter must choose the highlighted language");
    };
    assert_eq!(value, "zh-TW");
    assert_eq!(app.config.ui.language, "auto");
    app.commit_language("en").unwrap();
    assert_eq!(app.config.effective_language(), "en");
    assert_eq!(i18n::active_tag(), "en");
}

#[tokio::test]
async fn an_existing_custom_binding_on_the_language_key_keeps_working() {
    let mut app = App::new(Config {
        root_dirs: vec![],
        keybindings: toml::from_str::<Config>(
            "[[keybindings]]\nkey = \"L\"\ncommand = \"lazygit\"",
        )
        .unwrap()
        .keybindings,
        ..Config::default()
    })
    .unwrap();
    assert!(matches!(
        press(&mut app, KeyCode::Char('L')),
        Some(Action::RunKeybinding(0))
    ));
}

#[test]
fn placement_labels_are_translated_but_their_values_are_not() {
    let english = crate::session::launcher::herdr_placement_choices();
    i18n::set_language("zh-TW");
    let chinese = crate::session::launcher::herdr_placement_choices();
    i18n::set_language("en");
    for ((en, en_value), (zh, zh_value)) in english.iter().zip(&chinese) {
        assert_ne!(en, zh);
        assert_eq!(en_value, zh_value);
    }
}

#[test]
fn configuration_without_or_with_an_unknown_language_still_loads() {
    let config: Config = toml::from_str("").unwrap();
    assert_eq!(config.ui.language, "en");
    let config: Config = toml::from_str("[ui]\nlanguage = \"tlh\"").unwrap();
    assert!(!i18n::set_language(&config.ui.language));
    assert_eq!(i18n::active_tag(), "en");
}
