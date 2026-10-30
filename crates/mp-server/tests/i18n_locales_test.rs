//! f2 task 5.3: the three locale files carry every error key and the same key set; a missing key
//! stops startup.

use mp_server::errors::{load_i18n, ErrorCode};
use mp_server::i18n::{I18nError, SUPPORTED_LOCALES};

fn locales_dir() -> String {
    format!("{}/locales", env!("CARGO_MANIFEST_DIR"))
}

/// Copies the shipped locale files into a temp dir, letting `edit` change one of them.
fn copy_locales(edit: impl Fn(&str, String) -> String) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for locale in SUPPORTED_LOCALES {
        let src = std::fs::read_to_string(format!("{}/{locale}.toml", locales_dir())).unwrap();
        std::fs::write(dir.path().join(format!("{locale}.toml")), edit(locale, src)).unwrap();
    }
    dir
}

#[test]
fn shipped_locales_load_with_every_error_key() {
    let i18n = load_i18n(&locales_dir()).expect("shipped locales are complete");
    for locale in SUPPORTED_LOCALES {
        for code in ErrorCode::ALL {
            let msg = i18n.error(locale, code.i18n_key());
            assert_ne!(msg, code.i18n_key(), "{locale} lacks {}", code.i18n_key());
        }
    }
}

#[test]
fn three_locales_have_equal_key_sets() {
    // load_i18n rejects any difference; check that an extra key is caught too.
    let dir = copy_locales(|locale, src| {
        if locale == "en-US" {
            src.replace("[success]\n", "[success]\nextra_only_in_en = \"x\"\n")
        } else {
            src
        }
    });
    match load_i18n(dir.path().to_str().unwrap()) {
        Err(I18nError::KeySetMismatch { locale, extra, .. }) => {
            assert_eq!(locale, "en-US");
            assert_eq!(extra, vec!["success.extra_only_in_en".to_string()]);
        }
        other => panic!("expected KeySetMismatch, got {:?}", other.err()),
    }
}

#[test]
fn should_fail_startup_when_ja_jp_missing_key() {
    let dir = copy_locales(|locale, src| {
        if locale == "ja-JP" {
            src.lines()
                .filter(|l| !l.starts_with("\"oauth.redirect\""))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            src
        }
    });
    match load_i18n(dir.path().to_str().unwrap()) {
        Err(I18nError::KeySetMismatch {
            locale, missing, ..
        }) => {
            assert_eq!(locale, "ja-JP");
            assert_eq!(missing, vec!["error.oauth.redirect".to_string()]);
        }
        other => panic!("expected KeySetMismatch, got {:?}", other.err()),
    }
}

#[test]
fn should_fail_startup_when_locale_file_missing() {
    let dir = copy_locales(|_, src| src);
    std::fs::remove_file(dir.path().join("ja-JP.toml")).unwrap();
    assert!(matches!(
        load_i18n(dir.path().to_str().unwrap()),
        Err(I18nError::FileReadError(locale, _)) if locale == "ja-JP"
    ));
}

#[test]
fn should_fail_startup_when_error_key_missing_everywhere() {
    let dir = copy_locales(|_, src| {
        src.lines()
            .filter(|l| !l.starts_with("\"im.quota\""))
            .collect::<Vec<_>>()
            .join("\n")
    });
    match load_i18n(dir.path().to_str().unwrap()) {
        Err(I18nError::KeySetMismatch { missing, .. }) => {
            assert_eq!(missing, vec!["error.im.quota".to_string()]);
        }
        other => panic!("expected KeySetMismatch, got {:?}", other.err()),
    }
}
