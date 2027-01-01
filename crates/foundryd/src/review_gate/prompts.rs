use serde::{Deserialize, Serialize};

const SHARED: &str = include_str!("../../../../docs/specs/review-gate/shared.md");
const CHECKER: &str = include_str!("../../../../docs/specs/review-gate/checker.md");

pub const BLIND_READER: &str = "blind-reader";
pub const TEST_INTEGRITY: &str = "test-integrity";

macro_rules! built_in {
    ($($id:literal),+ $(,)?) => {
        pub(crate) const BUILT_IN: &[(&str, &str)] = &[$((
            $id,
            include_str!(concat!("../../../../docs/specs/review-gate/personas/", $id, ".md")),
        )),+];
    };
}

built_in![
    "adversarial",
    "api-contract",
    "blind-reader",
    "bug-analyst",
    "design-system",
    "reliability",
    "security",
    "spec-traceability",
    "technical-quality",
    "test-coverage",
    "test-integrity",
];

const ANSWER_TAGS: [&str; 2] = ["<answer-MARK>", "</answer-MARK>"];
const PERSONA_FIELDS: [&str; 5] = ["findings", "title", "scenario", "severity", "sites"];
const CHECKER_FIELDS: [&str; 11] = [
    "keep", "drop", "open", "from", "id", "status", "also", "quote", "at", "quotes", "removed",
];

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Persona {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub on: bool,
}

impl Persona {
    #[must_use]
    pub fn blind(&self) -> bool {
        self.id == BLIND_READER
    }

    #[must_use]
    pub fn question(&self) -> &str {
        let lines = || {
            self.prompt
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
        };
        lines()
            .find_map(|line| {
                line.strip_prefix("**")?
                    .strip_suffix("**")
                    .filter(|bold| !bold.is_empty() && !bold.contains("**"))
            })
            .or_else(|| lines().next())
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Prompts {
    pub personas: Vec<Persona>,
    pub shared: String,
    pub checker: String,
}

impl Prompts {
    #[must_use]
    pub fn built_in() -> Prompts {
        Prompts {
            personas: BUILT_IN
                .iter()
                .map(|(id, file)| persona(id, file, *id != TEST_INTEGRITY))
                .collect(),
            shared: below_the_rule(SHARED).to_owned(),
            checker: below_the_rule(CHECKER).to_owned(),
        }
    }

    pub fn only(mut self, chosen: &[String]) -> Result<Prompts, String> {
        if let Some(unknown) = chosen
            .iter()
            .find(|id| !self.personas.iter().any(|persona| persona.id == **id))
        {
            let known: Vec<&str> = self.personas.iter().map(|one| one.id.as_str()).collect();
            return Err(format!(
                "{unknown:?} is not a persona here. The personas are {}",
                known.join(", ")
            ));
        }
        for persona in &mut self.personas {
            persona.on = chosen.contains(&persona.id);
        }
        Ok(self)
    }

    pub fn for_repo(&self, review_md: Option<&str>) -> Result<Vec<Persona>, String> {
        let mut personas = self.personas.clone();
        if let Some(text) = review_md {
            let sections = sections(text);
            if sections
                .iter()
                .any(|section| section.heading.eq_ignore_ascii_case("test integrity"))
            {
                personas
                    .iter_mut()
                    .find(|persona| persona.id == TEST_INTEGRITY)
                    .ok_or("`.review.md` turns on test integrity, which this review does not have")?
                    .on = true;
            }
            for section in sections {
                if let Some(name) = own_persona(&section.heading) {
                    personas.push(Persona {
                        id: format!("review-md-{}", slug(name)),
                        name: name.to_owned(),
                        prompt: section.text.trim().to_owned(),
                        on: true,
                    });
                }
            }
        }
        personas.retain(|persona| persona.on);
        if personas.is_empty() {
            return Err("no persona is on".to_owned());
        }
        for (at, persona) in personas.iter().enumerate() {
            if persona.name.trim().is_empty() || persona.prompt.trim().is_empty() {
                return Err(format!("the persona {:?} has no prompt", persona.name));
            }
            if personas[..at].iter().any(|other| other.id == persona.id) {
                return Err(format!("two personas are called {:?}", persona.name));
            }
        }
        Ok(personas)
    }

    pub fn ask_for_answers(&self) -> Result<(), String> {
        asks(&self.shared, &PERSONA_FIELDS).map_err(|what| {
            format!("the shared rules no longer ask for the form of an answer: {what} is missing")
        })?;
        asks(&self.checker, &CHECKER_FIELDS).map_err(|what| {
            format!(
                "the checker's prompt no longer asks for the form of an answer: {what} is missing"
            )
        })
    }
}

fn asks(prompt: &str, fields: &[&str]) -> Result<(), String> {
    let (opening, closing) = (ANSWER_TAGS[0], ANSWER_TAGS[1]);
    let form = prompt
        .split(opening)
        .skip(1)
        .find_map(|after| after.split_once(closing))
        .map(|(form, _)| form)
        .ok_or_else(|| format!("{opening} … {closing}"))?;
    let names = |field: &str| {
        form.split(&format!("\"{field}\""))
            .skip(1)
            .any(|after| after.trim_start().starts_with(':'))
    };
    fields
        .iter()
        .find(|field| !names(field))
        .map_or(Ok(()), |field| Err(format!("\"{field}\"")))
}

fn persona(id: &str, file: &str, on: bool) -> Persona {
    let (heading, prompt) = file.split_once('\n').unwrap_or((file, ""));
    Persona {
        id: id.to_owned(),
        name: heading.trim_start_matches('#').trim().to_owned(),
        prompt: prompt.trim().to_owned(),
        on,
    }
}

fn below_the_rule(file: &str) -> &str {
    file.split_once("\n---\n")
        .map_or(file, |(_, below)| below)
        .trim()
}

struct Section {
    heading: String,
    text: String,
}

fn sections(text: &str) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    let mut open: Option<(char, usize)> = None;
    for line in text.lines() {
        let fence = fence(line.trim_start());
        match open {
            Some((mark, length)) => {
                if fence.is_some_and(|(other, longer)| other == mark && longer >= length) {
                    open = None;
                }
            }
            None => {
                open = fence;
                if let Some(heading) = line.strip_prefix("## ") {
                    sections.push(Section {
                        heading: heading.trim().trim_end_matches('#').trim().to_owned(),
                        text: String::new(),
                    });
                    continue;
                }
            }
        }
        if let Some(section) = sections.last_mut() {
            section.text.push_str(line);
            section.text.push('\n');
        }
    }
    sections
}

fn fence(line: &str) -> Option<(char, usize)> {
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = line
        .chars()
        .position(|c| c != mark)
        .unwrap_or_else(|| line.chars().count());
    (length >= 3).then_some((mark, length))
}

fn own_persona(heading: &str) -> Option<&str> {
    let (kind, name) = heading.split_once(':')?;
    kind.trim()
        .eq_ignore_ascii_case("persona")
        .then(|| name.trim())
}

fn slug(name: &str) -> String {
    name.split(|letter: char| !letter.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}
