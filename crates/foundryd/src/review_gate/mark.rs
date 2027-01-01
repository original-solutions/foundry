use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Mark(String);

impl Mark {
    #[must_use]
    pub fn draw(material: &[&str]) -> Mark {
        Mark::draw_from(material, || uuid::Uuid::new_v4().simple().to_string())
    }

    pub(crate) fn draw_from(material: &[&str], mut next: impl FnMut() -> String) -> Mark {
        loop {
            let mark = Mark(next());
            if !material.iter().any(|text| mark.is_in(text)) {
                return mark;
            }
        }
    }

    #[must_use]
    pub fn is_in(&self, text: &str) -> bool {
        text.to_ascii_lowercase()
            .contains(&self.0.to_ascii_lowercase())
    }

    #[must_use]
    pub fn put_in(&self, prompt: &str) -> String {
        prompt.replace("MARK", &self.0)
    }

    #[must_use]
    pub fn tagged(&self, name: &str, text: &str) -> String {
        let end = if text.is_empty() || text.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        format!("<{name}-{self}>\n{text}{end}</{name}-{self}>\n")
    }
}

impl fmt::Display for Mark {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.0)
    }
}
