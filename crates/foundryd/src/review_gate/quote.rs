use std::collections::BTreeMap;

use super::finding::Site;

const ISSUE: &str = "issue";
const SENTENCE_ENDS: [char; 3] = ['.', '!', '?'];

#[derive(Clone, Debug, Default)]
pub struct Texts {
    pub head: BTreeMap<String, String>,
    pub since: BTreeMap<String, String>,
    pub moved: BTreeMap<String, String>,
    pub issue: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Takes {
    CodeOrIssue,
    Code,
}

impl Texts {
    pub fn finds(&self, quote: &str, at: &str, takes: Takes) -> Result<(), String> {
        let lines = worth_looking_up(quote)?;
        if at.trim() == ISSUE {
            return if takes == Takes::Code {
                Err("only code can show that it is fixed".to_owned())
            } else if self.issue.iter().any(|text| says(text, &lines)) {
                Ok(())
            } else {
                Err("its quote is not in the issue".to_owned())
            };
        }
        let path = path_of(at).ok_or_else(|| format!("{at:?} is not a place to quote from"))?;
        if self
            .head
            .get(&path)
            .is_some_and(|text| holds_lines(text, &lines))
        {
            Ok(())
        } else {
            Err(format!("its quote is not in {path} at the head"))
        }
    }

    pub fn finds_removed(&self, quote: &str, at: &str) -> Result<(), String> {
        let lines = worth_looking_up(quote)?;
        let path = path_of(at).ok_or_else(|| format!("{at:?} is not a place to quote from"))?;
        if !self
            .since
            .get(&path)
            .is_some_and(|text| holds_lines(text, &lines))
        {
            return Err(format!(
                "its quote was not in {path} at the last reviewed head"
            ));
        }
        if [self.head.get(&path), self.moved.get(&path)]
            .into_iter()
            .flatten()
            .flat_map(|text| text.lines())
            .any(|line| tells(line) && lines.contains(&line.trim()))
        {
            return Err(format!("lines of its quote are still in {path}"));
        }
        Ok(())
    }
}

pub(crate) fn path_of(at: &str) -> Option<String> {
    let at = at.trim();
    Site::parse(at)
        .or_else(|| Site::parse(&format!("{at}:1")))
        .map(|site| site.path)
}

fn tells(line: &str) -> bool {
    line.chars().any(char::is_alphanumeric)
}

fn worth_looking_up(quote: &str) -> Result<Vec<&str>, String> {
    let lines: Vec<&str> = quote.trim().lines().map(str::trim).collect();
    if lines.iter().any(|line| tells(line)) {
        Ok(lines)
    } else {
        Err("it has no quote".to_owned())
    }
}

fn holds_lines(text: &str, quote: &[&str]) -> bool {
    let text: Vec<&str> = text.lines().map(str::trim).collect();
    text.windows(quote.len()).any(|window| window == quote)
}

fn says(text: &str, quote: &[&str]) -> bool {
    let text = text.lines().map(str::trim).collect::<Vec<_>>().join("\n");
    let quote = quote.join("\n");
    text.match_indices(&quote).any(|(at, found)| {
        starts_a_sentence(&text[..at]) && ends_one(found, &text[at + found.len()..])
    })
}

fn starts_a_sentence(before: &str) -> bool {
    let line = before.rsplit('\n').next().unwrap_or_default();
    if !tells(line.trim_start_matches(|letter: char| {
        letter.is_ascii_digit() || letter == '.' || letter == ')'
    })) {
        return true;
    }
    let spaced = line.trim_end_matches(['*', '_', '`', '"']);
    let ended = spaced.trim_end();
    ended.len() < spaced.len()
        && ended
            .trim_end_matches(['*', '_', '`', '"'])
            .ends_with(SENTENCE_ENDS)
}

fn ends_one(found: &str, after: &str) -> bool {
    let after = after.trim_start_matches(['*', '_', '`', '"']);
    after.is_empty()
        || after.starts_with('\n')
        || (after.starts_with(SENTENCE_ENDS) && !found.ends_with(SENTENCE_ENDS))
        || (found
            .trim_end_matches(['*', '_', '`', '"'])
            .ends_with(SENTENCE_ENDS)
            && after.starts_with(char::is_whitespace))
}
