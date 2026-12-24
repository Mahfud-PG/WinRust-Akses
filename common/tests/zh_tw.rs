//! Exercise the production language cache without writing the user's WinRust settings.
use std::{env, fs, process::Command};
use winrust_common::{Lang, lang, reload_lang, shortcuts::Action, tables};

#[test]
fn language_switch_preserves_commands_and_refreshes_labels() {
    let root = env::temp_dir().join(format!("winrust-tw-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let dir = root.join("WinRust");
    fs::create_dir(&dir).unwrap();
    let status = Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "isolated_switch"])
        .env("ProgramData", &root)
        .env("WINRUST_TEST_ROOT", &root)
        .status().unwrap();
    // Windows extensions may create their own directories under the isolated ProgramData.
    fs::remove_dir_all(&root).unwrap();
    assert!(status.success());
}

#[test]
#[ignore = "run with an isolated ProgramData from the parent test"]
fn isolated_switch() {
    let root = std::path::PathBuf::from(env::var_os("WINRUST_TEST_ROOT").unwrap());
    assert_eq!(Some(root.as_os_str()), env::var_os("ProgramData").as_deref());
    for (tag, want, label) in [
        ("en", Lang::En, "Open search"),
        ("\u{feff}zh-TW\r\n", Lang::ZhTw, "開啟檔案搜尋"),
        ("zh_CN", Lang::Zh, "打开文件搜索"),
        ("zh-Hant", Lang::ZhTw, "開啟檔案搜尋"),
        ("invalid", Lang::En, "Open search"),
    ] {
        fs::write(root.join("WinRust/lang.txt"), tag).unwrap();
        reload_lang();
        assert_eq!(lang(), want);
        assert_eq!(Action::SearchOpen.label(), label);
        assert_eq!(Action::SearchOpen.id(), "search.open");
        assert_eq!(tables::start_name("WinRust Notepad"), if want == Lang::ZhTw { "WinRust 記事本" } else { "WinRust Notepad" });
        assert_eq!(tables::start_name("My Notepad"), "My Notepad");
        if want == Lang::ZhTw {
            assert_eq!(tables::extra("Notepad", "Notepad"), "記事本");
            assert_eq!(tables::extra("WinRust Notepad", "WinRust Notepad"), "WinRust 記事本");
            assert_eq!(tables::extra("File search", "File search"), "檔案搜尋");
        }
    }
}
