//! The web UI built into `web/dist` is compiled into the binary.

use foundryd::api::assets::WebAssets;

#[test]
fn the_built_web_ui_is_embedded() {
    let index = WebAssets::get("index.html").expect("index.html is embedded");
    let html = String::from_utf8_lossy(&index.data);

    assert!(
        !html.contains("/src/main.tsx"),
        "index.html is the unbuilt source: {html}"
    );

    let script = html
        .split("src=\"/")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("index.html loads a script");
    assert!(
        WebAssets::get(script).is_some(),
        "the script index.html loads, {script}, is embedded"
    );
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
