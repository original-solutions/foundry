pub fn model_from(set: Option<String>) -> String {
    set.filter(|model| !model.is_empty())
        .unwrap_or_else(|| "sonnet".to_string())
}

#[test]
fn the_model_is_sonnet_when_foundry_contract_model_is_unset() {
    assert_eq!(model_from(None), "sonnet");
}

#[test]
fn the_model_is_sonnet_when_foundry_contract_model_is_empty() {
    assert_eq!(model_from(Some(String::new())), "sonnet");
}

#[test]
fn the_model_is_the_one_foundry_contract_model_names() {
    assert_eq!(model_from(Some("glm-4.6".to_string())), "glm-4.6");
}
