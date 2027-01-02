//! The web UI built into `web/dist` is compiled into the binary.

use foundryd::api::assets::WebAssets;

fn entry_script(html: &str) -> &str {
    html.split("src=\"/")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("index.html loads a script")
}

#[test]
fn the_built_web_ui_is_embedded() {
    let index = WebAssets::get("index.html").expect("index.html is embedded");
    let html = String::from_utf8_lossy(&index.data);

    assert!(
        !html.contains("/src/main.tsx"),
        "index.html is the unbuilt source: {html}"
    );

    let script = entry_script(&html);
    assert!(
        WebAssets::get(script).is_some(),
        "the script index.html loads, {script}, is embedded"
    );
}

#[test]
fn the_settings_page_is_not_in_the_script_the_page_opens_with() {
    const ONLY_IN_SETTINGS_ACCOUNTS: &str =
        "Choose how sessions start and manage which accounts each machine can use.";

    let index = WebAssets::get("index.html").expect("index.html is embedded");
    let html = String::from_utf8_lossy(&index.data);
    let entry = entry_script(&html);

    let holders: Vec<String> = WebAssets::iter()
        .filter(|name| name.ends_with(".js"))
        .filter(|name| {
            let file = WebAssets::get(name).expect("a listed file is embedded");
            String::from_utf8_lossy(&file.data).contains(ONLY_IN_SETTINGS_ACCOUNTS)
        })
        .map(|name| name.into_owned())
        .collect();

    assert!(
        !holders.iter().any(|name| name == entry),
        "the entry script {entry} holds the Settings page"
    );
    assert_eq!(
        holders.len(),
        1,
        "one other script holds it, found {holders:?}"
    );
}

#[test]
fn each_page_loaded_when_it_is_needed_has_its_own_script() {
    for page in ["DirectorPage", "Machines", "MachineStorage", "SettingsPage"] {
        let prefix = format!("assets/{page}-");
        assert!(
            WebAssets::iter().any(|name| name.starts_with(&prefix) && name.ends_with(".js")),
            "no script of its own for {page}"
        );
    }
}

#[test]
fn every_script_and_style_is_embedded_with_a_gzip_copy_of_the_same_bytes() {
    let mut scripts = 0;
    for name in WebAssets::iter() {
        let script = name.ends_with(".js");
        if !name.starts_with("assets/") || !(script || name.ends_with(".css")) {
            continue;
        }
        scripts += usize::from(script);
        let plain = WebAssets::get(&name).expect("a listed file is embedded");
        let zipped = WebAssets::get(&format!("{name}.gz"))
            .unwrap_or_else(|| panic!("{name}.gz is not embedded"));
        let deflated = zipped
            .data
            .get(10..zipped.data.len().saturating_sub(8))
            .unwrap_or_else(|| panic!("{name}.gz is too short to be gzip"));
        let inflated = miniz_oxide::inflate::decompress_to_vec(deflated)
            .unwrap_or_else(|e| panic!("{name}.gz does not inflate: {e}"));
        assert!(
            inflated == plain.data[..],
            "{name}.gz does not hold the bytes of {name}"
        );
    }
    assert!(scripts > 0, "no script is embedded under assets/");
}
