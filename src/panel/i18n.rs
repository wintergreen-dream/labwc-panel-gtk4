use fluent_bundle::{FluentArgs, FluentResource, concurrent::FluentBundle};
use gtk::glib;
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::PathBuf,
    sync::OnceLock,
};
use unic_langid::LanguageIdentifier;

const ENGLISH: &str = include_str!("../../locales/en.ftl");
const BUILTIN: &[(&str, &str)] = &[
    ("ar", include_str!("../../locales/ar.ftl")),
    ("en", ENGLISH),
    ("es", include_str!("../../locales/es.ftl")),
    ("fr", include_str!("../../locales/fr.ftl")),
    ("kk", include_str!("../../locales/kk.ftl")),
    ("ru", include_str!("../../locales/ru.ftl")),
    ("zh-Hans", include_str!("../../locales/zh-Hans.ftl")),
];

pub(super) const GROUP: &str = "interface";
pub(super) const KEY: &str = "language";

type Bundle = FluentBundle<FluentResource>;

struct Catalogs {
    selected: Option<Bundle>,
    english: Bundle,
    default: Bundle,
}

struct Translations {
    catalogs: Catalogs,
    labels: HashMap<String, String>,
}

struct LanguageState {
    configured: OnceLock<Translations>,
    startup: OnceLock<Translations>,
}

impl LanguageState {
    const fn new() -> Self {
        Self {
            configured: OnceLock::new(),
            startup: OnceLock::new(),
        }
    }

    fn initialize(&self, language: &str, folders: &[PathBuf]) {
        self.configured
            .get_or_init(|| Translations::new(language, folders));
    }

    fn current(&self) -> &Translations {
        // Command-line errors may be translated before panel.ini is read.
        // They must not set the interface language for the rest of startup.
        self.configured
            .get()
            .unwrap_or_else(|| self.startup.get_or_init(|| Translations::new("en", &[])))
    }
}

static LANGUAGES: LanguageState = LanguageState::new();

fn directories() -> [PathBuf; 2] {
    [
        glib::user_data_dir().join("labwc-panel/locales"),
        glib::user_config_dir().join("labwc-panel/locales"),
    ]
}

fn tag(value: &str) -> Option<LanguageIdentifier> {
    value.parse().ok()
}

fn bundle(language: LanguageIdentifier, folders: &[PathBuf]) -> Bundle {
    let id = language.to_string();
    let mut bundle = FluentBundle::new_concurrent(vec![language]);
    if let Some((_, source)) = BUILTIN.iter().find(|(key, _)| *key == id) {
        add_resource(&mut bundle, source.to_string(), &id);
    }
    for folder in folders {
        let path = folder.join(format!("{id}.ftl"));
        match fs::read_to_string(&path) {
            Ok(source) => add_resource(&mut bundle, source, &path.display().to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => eprintln!("{}: {error}", path.display()),
        }
    }
    bundle
}

fn add_resource(bundle: &mut Bundle, source: String, origin: &str) {
    match FluentResource::try_new(source) {
        Ok(resource) => bundle.add_resource_overriding(resource),
        Err((resource, errors)) => {
            eprintln!("{origin}: {errors:?}");
            bundle.add_resource_overriding(resource);
        }
    }
}

impl Catalogs {
    fn new(language: &str, folders: &[PathBuf]) -> Self {
        let english = || "en".parse().expect("English language identifier");
        let selected = tag(language)
            .filter(|language| language.to_string() != "en")
            .map(|language| bundle(language, folders));
        Self {
            selected,
            english: bundle(english(), folders),
            default: bundle(english(), &[]),
        }
    }

    fn render(&self, id: &str, args: Option<&FluentArgs<'_>>) -> Option<String> {
        self.selected
            .iter()
            .chain([&self.english, &self.default])
            .find_map(|bundle| render(bundle, id, args))
    }
}

fn render(bundle: &Bundle, id: &str, args: Option<&FluentArgs<'_>>) -> Option<String> {
    let pattern = bundle.get_message(id)?.value()?;
    let mut errors = Vec::new();
    let value = bundle.format_pattern(pattern, args, &mut errors);
    errors.is_empty().then(|| value.into_owned())
}

impl Translations {
    fn new(language: &str, folders: &[PathBuf]) -> Self {
        let catalogs = Catalogs::new(language, folders);
        let labels = ENGLISH
            .lines()
            .filter(|line| !line.starts_with(|c: char| c.is_whitespace() || c == '#'))
            .filter_map(|line| line.split_once('=').map(|(id, _)| id.trim()))
            .filter_map(|id| catalogs.render(id, None).map(|text| (id.to_string(), text)))
            .collect();
        Self { catalogs, labels }
    }

    fn text(&self, id: &'static str) -> &str {
        self.labels.get(id).map_or(id, String::as_str)
    }
}

pub(super) fn initialize(language: &str) {
    LANGUAGES.initialize(language, &directories());
}

pub(super) fn text(id: &'static str) -> &'static str {
    LANGUAGES.current().text(id)
}

pub(super) fn message(id: &str, values: &[(&str, String)]) -> String {
    let mut args = FluentArgs::new();
    for (name, value) in values {
        args.set(*name, value.as_str());
    }
    with_args(id, &args)
}

pub(super) fn count(id: &str, count: usize) -> String {
    let mut args = FluentArgs::new();
    args.set("count", count as f64);
    with_args(id, &args)
}

fn with_args(id: &str, args: &FluentArgs<'_>) -> String {
    LANGUAGES
        .current()
        .catalogs
        .render(id, Some(args))
        .unwrap_or_else(|| id.to_string())
}

pub(super) fn languages() -> Vec<(String, String)> {
    let mut codes = BTreeSet::from_iter(BUILTIN.iter().map(|(code, _)| (*code).to_owned()));
    let folders = directories();
    for folder in &folders {
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("ftl")
                && let Some(code) = path.file_stem().and_then(|stem| stem.to_str())
                && let Some(language) = tag(code)
                && language.to_string() == code
            {
                codes.insert(code.to_owned());
            }
        }
    }
    codes
        .into_iter()
        .filter_map(|code| {
            let language = tag(&code)?;
            let label = render(&bundle(language, &folders), "language-name", None)
                .unwrap_or_else(|| code.clone());
            Some((code, label))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stock(locale: &str) -> Bundle {
        let source = BUILTIN.iter().find(|(id, _)| *id == locale).unwrap().1;
        let resource = FluentResource::try_new(source.to_owned()).unwrap();
        let mut bundle = FluentBundle::new_concurrent(vec![locale.parse().unwrap()]);
        bundle.add_resource(resource).unwrap();
        bundle
    }

    #[test]
    fn bundled_catalogs_are_valid_and_translate_the_same_ids() {
        let reference = stock("en");
        for (locale, _) in BUILTIN {
            let bundle = stock(locale);
            for id in ENGLISH.lines().filter_map(|line| {
                (!line.starts_with(char::is_whitespace))
                    .then_some(line)
                    .and_then(|line| line.split_once(" = ").map(|(id, _)| id))
            }) {
                assert!(
                    reference.has_message(id) && bundle.has_message(id),
                    "{locale}: {id}"
                );
            }
        }
    }

    #[test]
    fn russian_plural_rules_distinguish_one_few_and_many() {
        let bundle = stock("ru");
        let mut args = FluentArgs::new();
        for (count, noun) in [(1, "устройство"), (2, "устройства"), (5, "устройств")]
        {
            args.set("count", count);
            assert!(
                render(&bundle, "connected-devices-count", Some(&args))
                    .unwrap()
                    .ends_with(noun)
            );
        }
    }

    #[test]
    fn saved_language_takes_effect_after_a_startup_lookup() {
        for (code, expected_menu, expected_apps) in [
            ("ar", "القائمة", "كل التطبيقات"),
            ("en", "Menu", "All applications"),
            ("es", "Menú", "Todas las aplicaciones"),
            ("fr", "Menu", "Toutes les applications"),
            ("kk", "Мәзір", "Барлық қолданбалар"),
            ("ru", "Меню", "Все приложения"),
            ("zh-Hans", "菜单", "所有应用"),
        ] {
            let state = LanguageState::new();
            assert_eq!(state.current().text("menu"), "Menu");

            let saved = glib::KeyFile::new();
            saved
                .load_from_data(
                    &format!("[{GROUP}]\n{KEY}={code}\n"),
                    glib::KeyFileFlags::NONE,
                )
                .unwrap();
            state.initialize(saved.string(GROUP, KEY).unwrap().as_str(), &[]);

            assert_eq!(state.current().text("menu"), expected_menu);
            assert_eq!(state.current().text("all-applications"), expected_apps);
            let mut args = FluentArgs::new();
            args.set("id", "example");
            assert_eq!(
                state
                    .current()
                    .catalogs
                    .render("application-not-found", Some(&args)),
                render(&stock(code), "application-not-found", Some(&args))
            );
        }
    }

    #[test]
    fn missing_or_invalid_translation_falls_back_to_english() {
        let mut selected = FluentBundle::new_concurrent(vec!["kk".parse().unwrap()]);
        add_resource(&mut selected, "lock-screen = { $unknown }".into(), "test");
        let catalogs = Catalogs {
            selected: Some(selected),
            english: stock("en"),
            default: stock("en"),
        };
        assert_eq!(catalogs.render("menu", None).as_deref(), Some("Menu"));
        assert_eq!(
            catalogs.render("lock-screen", None).as_deref(),
            Some("Lock screen")
        );
    }
}
