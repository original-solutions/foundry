use std::fmt;
use std::mem;

use serde::{Deserialize, Serialize};

use super::{Persona, Prompts};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Part {
    Shared(String),
    Checker(String),
    Persona(Persona),
    Whole { personas: usize },
}

#[derive(Deserialize, Serialize)]
struct Named {
    id: String,
    name: String,
    on: bool,
}

impl Part {
    #[must_use]
    pub fn parse(text: &str) -> Option<Part> {
        if let Some(personas) = text.strip_prefix("whole ") {
            let count: usize = personas.parse().ok()?;
            return (count.to_string() == personas).then_some(Part::Whole { personas: count });
        }
        let (head, text) = text.split_once('\n')?;
        let text = text.to_owned();
        match head {
            "shared" => Some(Part::Shared(text)),
            "checker" => Some(Part::Checker(text)),
            _ => {
                let Named { id, name, on } =
                    serde_json::from_str(head.strip_prefix("persona ")?).ok()?;
                Some(Part::Persona(Persona {
                    id,
                    name,
                    prompt: text,
                    on,
                }))
            }
        }
    }
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Part::Shared(text) => write!(f, "shared\n{text}"),
            Part::Checker(text) => write!(f, "checker\n{text}"),
            Part::Persona(persona) => {
                let named = Named {
                    id: persona.id.clone(),
                    name: persona.name.clone(),
                    on: persona.on,
                };
                let head = serde_json::to_string(&named).map_err(|_| fmt::Error)?;
                write!(f, "persona {head}\n{}", persona.prompt)
            }
            Part::Whole { personas } => write!(f, "whole {personas}"),
        }
    }
}

impl Prompts {
    #[must_use]
    pub fn parts(&self) -> Vec<Part> {
        let mut parts = vec![
            Part::Shared(self.shared.clone()),
            Part::Checker(self.checker.clone()),
        ];
        parts.extend(self.personas.iter().cloned().map(Part::Persona));
        parts.push(Part::Whole {
            personas: self.personas.len(),
        });
        parts
    }
}

#[derive(Debug, Default)]
pub struct Unwhole {
    shared: Option<String>,
    checker: Option<String>,
    personas: Vec<Persona>,
}

impl Unwhole {
    pub fn take(&mut self, part: Part) -> Option<Prompts> {
        match part {
            Part::Shared(text) => {
                *self = Unwhole {
                    shared: Some(text),
                    ..Unwhole::default()
                };
                None
            }
            Part::Checker(text) => {
                self.checker = Some(text);
                None
            }
            Part::Persona(persona) => {
                self.personas.push(persona);
                None
            }
            Part::Whole { personas } => {
                let held = mem::take(self);
                (held.personas.len() == personas).then_some(())?;
                Some(Prompts {
                    personas: held.personas,
                    shared: held.shared?,
                    checker: held.checker?,
                    chosen: false,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(parts: Vec<Part>) -> Option<Prompts> {
        let mut unwhole = Unwhole::default();
        parts
            .into_iter()
            .map(|part| unwhole.take(Part::parse(&part.to_string()).expect("a part")))
            .last()
            .flatten()
    }

    #[test]
    fn the_parts_of_a_set_of_prompts_make_the_same_set_again() {
        let mut prompts = Prompts::built_in();
        prompts.shared = "  one\n\ntwo \n".to_owned();
        prompts.checker = String::new();
        assert_eq!(taken(prompts.parts()), Some(prompts));
    }

    #[test]
    fn a_set_with_a_part_missing_is_no_set() {
        let whole = Prompts::built_in().parts();
        for missing in 0..whole.len() - 1 {
            let mut parts = whole.clone();
            parts.remove(missing);
            assert_eq!(taken(parts), None, "without part {missing}");
        }
    }

    #[test]
    fn a_set_begun_again_holds_nothing_of_the_one_before() {
        let first = Prompts::built_in();
        let mut second = first.clone();
        second.shared = "other rules".to_owned();
        let mut parts = first.parts();
        parts.truncate(4);
        parts.extend(second.parts());
        assert_eq!(taken(parts), Some(second));
    }
}
